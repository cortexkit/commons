# Live usage step feed — contract v1

Apps follow prompt-cache diagnostics live through two operations served by the
usage feed provider: a subscription that only says new steps exist, and a paged
read that returns them. Apps talk only to the usage feed provider. It combines
the steps it reads from harness stores with the `step.finished.v1` events
runners publish on the bus. A step a runner announces is in the feed within
seconds; billing never comes from this feed.

This crate holds the shapes (Rust types), the vectors in
`test-vectors/usage-steps-v1/`, and the public `LatestRows` type, the
last-row-wins helper.

## Transport

A request body is `{"method": <operation>, "params": <object>}`. A success is
a Response frame whose body is `{"result": <reply>}`. A refusal is an Error
frame whose body is `{"code": <code>, "message": <text>}`, plus `detail` where
a code below names one. `code` is a closed string from this document;
`message` is for people and is not a stable interface. A request object is
closed: an unknown member is refused `malformed`. An optional request member
also accepts `null`.

## Who may read

The provider decides from the principal the local daemon attested when the
route was bound. It admits exactly these:

- `Principal::Direct`: a client of this computer's daemon running as the same
  user.
- A route whose attested principal is the reserved principal of the
  federation module (the module that relays paired devices) and whose device
  label begins `fed-phone:`.

Every other caller is refused `not_permitted`. That includes the federation
module's routes whose device label begins `fed-sim:` (simulators) or
`fed-computer:` (other computers), or carries any other label.

## Cursors

Cursors are opaque strings. They are ordered by the provider's commits, are
stable across restarts and are never reused. Apps pass them back as `after`
and never parse them or compare their order.

## Order and reconnect rules

1. Subscribe first, and hold the notices that arrive.
2. Read history with `usage.steps.read`: from your last cursor if you hold
   one, otherwise without `after`. Follow `next` until it is null, then read
   again from the reply's `through` whenever a notice arrives.
3. Drop rows already seen: apply rows in the order reads return them and keep
   the last row per identity, so a row seen twice replaces itself.
4. After any reconnect, read once more a few seconds later: a step that has
   just finished can take a few seconds to be committed.

## `usage.steps.subscribe`

Request: `{}`, or `{"harness": "<producer>", "session": "<session>"}` to
follow one session. `harness` and `session` come together or not at all; a
request naming one without the other is refused `invalid_request`. Any member
the lists below do not name is refused `malformed`.

Unfiltered, each notice is one StreamData frame:

```json
{"through": "c0000110"}
```

`through` is the newest committed cursor. Notices are coalesced: at most four
a second, and a notice may cover many steps or none that the caller may see.
A notice carries no rows.

Filtered, a notice is sent only when a row whose `harness` and `session` equal
the request's is committed. Coalescing and the endings below are unchanged: a
`through` is still the newest committed cursor of the whole feed, not of the
session, so a filtered subscriber resumes exactly like an unfiltered one.

| How it ends | Meaning |
|---|---|
| StreamEnd | The provider is stopping or the route closed. Subscribe again. |
| Error `lagged`, detail `{"through": "<last notified cursor>"}` | The subscriber fell behind its queue bound. Subscribe again and read from the last cursor it holds. |
| Caller's Cancel | Ended by the caller. The provider may still send a last Error `cancelled`, which the daemon may drop. A reader treats `cancelled` after its own Cancel as the normal end, never as a failure. |

Opening refusals: `not_permitted`, `subscription_capacity` (more than 16 open
subscriptions), `draining` (the provider is stopping), `malformed`,
`invalid_request` (the request names `harness` without `session`, or `session`
without `harness`).

## `usage.steps.read`

Request: `{"after": "<cursor>", "limit": 200}`. Both members are optional.
Without `after`, the read starts at the oldest row the feed still holds. The
feed holds the rows committed in the last 24 hours. `limit` defaults to 200,
with a maximum of 1,000.

A read may also name `harness` and `session`. They come together or not at
all; a request naming one without the other is refused `invalid_request`.

- Unfiltered (no `harness`), the read returns every row of the feed.
- Filtered, the read returns only the rows whose `harness` and `session` equal
the request's, matched exactly: no normalisation, no prefix matching.

Reply:

```json
{"rows": [<row>, ...], "next": "<cursor>" | null, "through": "<cursor>"}
```

- `rows` are oldest first.
- `next` is the cursor to pass as `after` for the following page, or null
  when the reply reached `through`.
- `through` is the newest committed cursor.

A filtered read keeps both meanings: `limit` bounds the rows returned, and a
filtered page holds at most `limit` matching rows; the provider reads past
non-matching rows to fill it. `through` stays the newest committed cursor of
the whole feed, not the newest matching row, so a filtered reader resumes
exactly like an unfiltered one. A filtered page is therefore never empty with
`next` non-null: an empty `rows` with `next` null means no matching row was
committed up to `through`.

Refusals:

| Code | Condition |
|---|---|
| `malformed` | The request does not decode, or it carries an unknown member. |
| `invalid_request` | `limit` is 0; `after` is not a cursor the provider issued; or the request names `harness` without `session`, or `session` without `harness`. |
| `range_too_large` | `limit` is above 1,000. |
| `cursor_expired` | `after` is older than the feed holds. Detail `{"through": "<newest cursor>"}`. Reload per-session history with `usage.cache.sessions` and `usage.cache.steps`, then read from `through`. |
| `not_permitted` | The caller is not admitted (see [Who may read](#who-may-read)). |

The session filter narrows which rows a read returns. It grants nothing: who
may read is decided as before (see [Who may read](#who-may-read)).

### Session filter and older providers

A request object is closed: a provider that predates the session filter does
not know `harness` or `session`, so it refuses a filtered request
`malformed`. There is no version member to ask it first. So a client that
sends `harness` and `session` and gets `malformed` back knows only that the
provider cannot filter yet. It must never fall back to an unfiltered read and
treat the rows it returns as that session's: those rows are every agent's. A
client that meets `malformed` this way shows the session as not available
from this provider, or reads unfiltered and marks the rows unfiltered, never
attributing them to the session.

## The row

A row's identity is `harness` plus `step_ref`. A producer never reuses a
`step_ref` within its `harness`, for as long as it runs, across sessions and
across a restore, reinstall or anything else that restarts its own counters. A
producer whose ids could repeat after such a restart folds what makes them
distinct (an install or lineage id, for example) into `step_ref` itself.
Consumers key on `harness` plus `step_ref` alone and never need a lineage
member. When any field of a step
changes (a runner-announced step later recorded from its log, a finish reason
that arrives late, or a verdict recomputed because an earlier step of its
session arrived late), the whole row is sent again at a new cursor. **The last
row per identity wins; a reader replaces, never appends.**

Rows carry no content: never prompt text, tool names or error text.

Required members:

| Member | Type | Meaning |
|---|---|---|
| `cursor` | string (cursor) | This row's feed position. |
| `harness` | string | The producer: a feed host name from this crate's `FEED_HOSTS`, or a runner's module id. |
| `source` | string | `file` for a step read from a harness store or a runner's durable log; `runner` for a step known so far only from a runner's bus event. |
| `step_ref` | string | The producer's own id for the step. For a step a runner announced, see [Runner steps](#runner-steps). |
| `session` | string | The producer's session. |
| `occurred_at_ms` | integer, Unix ms | When the step happened. Steps without a time are not in the feed. |
| `prompt` | integer | Input plus cache read plus cache write. |
| `verdict` | string | See [Verdict](#verdict). |
| `prompt_dropped` | boolean | See [Verdict](#verdict). |

Optional members, omitted when unknown and never zero for unknown:

| Member | Type | Meaning |
|---|---|---|
| `message_id` | string | The host's own content-free identifier for the message within its session, when the host has one; see below. |
| `run_id` | string | Runner steps only. |
| `route_decision_id` | string | The run's routing decision id, absent when the run had none. |
| `started_at_ms` | unsigned integer, Unix ms | The step's request start: the step event's `started_at_ms`. This is distinct from the general `occurred_at_ms` timestamp. |
| `finished_at_ms` | unsigned integer, Unix ms | Completion time: the step event's `finished_at_ms`. |
| `account_ref` | string | Lowercase hex SHA-256, exactly 64 characters (`[0-9a-f]`), of the UTF-8 bytes `cortexkit.account_ref.v1` + `0x00` + routing's admitted `account_id` + `0x00` + routing's admitted `credential_id`, both exactly as admission returned them. Use the runner's `step_events::account_ref` helper. Absent when routing did not admit the run. Never send raw ids, because vault ids can carry account labels. |
| `cache_ttl_ms` | unsigned integer, ms | The shortest lifetime among the request's cache breakpoints, from the step event's `cache.ttl_ms`. |
| `cache_implicit` | boolean | The step event's `cache.implicit`: true means an implicit cache with no provable lifetime. Producers never send false. |
| `warm_up` | boolean | True for a keep-warm request the runner sent itself; runners whose warm-ups never become steps never send it. |
| `view_version` | unsigned integer | Applied compaction view used to render the request, exactly the compaction contract's `last_prompt_view`: ≥1 names an applied view, 0 means no view applied. A host rendering some requests without asking the runner reports the view of the last request that did ask, never the newest view. |
| `tools_digest`, `system_digest` | string | Opaque per-runner digests, 1–128 visible ASCII bytes (`0x21`–`0x7E`). Equal only when the tool list or system text, respectively, received by the provider was byte-identical, ignoring cache markers. Compare only within the same runner and session, never across runners. |
| `signed_floor` | string | Stable entry id of the session's newest signed floor (runner contract §11.1.1), using the step event's `message_id` grammar: 1–256 visible ASCII bytes (`0x21`–`0x7E`). Sent on every step once the session has a floor. |
| `cause` | string | The rewrite explanation computed once by the usage-feed provider using `cause::rewrite_cause`; see [Rewrite cause](#rewrite-cause). Unknown values are kept as received. |
| `provider` | string | |
| `model` | string | |
| `input` | integer | Input tokens neither read from nor written to the prompt cache. |
| `cache_read` | integer | Cached tokens read. |
| `cache_write` | integer | Cache tokens written, the sum of every cache lifetime. |
| `cache_write_5m` | integer | Present only when the source split cache writes by lifetime. |
| `cache_write_1h` | integer | Present only when the source split cache writes by lifetime. |
| `output` | integer | Output tokens, reasoning included. |
| `reasoning` | integer | The part of `output` the provider reports as reasoning; present only when the source reports it. |
| `estimated` | array of strings | For a stopped step only: the counter members of this row (`input`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `output`, `reasoning`) that are the producer's estimates, copied from the runner's `estimated` (runner contract §14.3, **Usage of a stopped step**). Absent when every present counter was reported. |
| `finish` | string | The producer's finish or stop reason. |
| `context_limit` | integer | The model's context limit, where the producer reports it. |
| `request_body_len` | integer | Request body length, where the producer reports it. |
| `sent_to_last_content_ms` | unsigned integer, ms | From sending the model request to its last content. |
| `first_to_last_content_ms` | unsigned integer, ms | From the first to the last content of the same model call. |
| `retention` | number | Non-negative; never rounded or clamped. See [Verdict](#verdict). |
| `request_size` | string | `smaller` or `not_smaller`; see [Verdict](#verdict). |

`account_ref` values are equal exactly when the same account and credential
served both steps, and stay stable for at least 30 days for that account and
credential.

`message_id` is the host's own message identifier (OpenCode's message id or
Pi's entry id), present only when the host has such an id. A producer never
invents one. It is unique only within its session: a consumer joins a row to
its message using the session identity (`harness` plus `session`) together
with `message_id`, never `message_id` alone. It is not a step identity:
`harness` plus `step_ref` remains the row's identity. Consumers must not parse
`step_ref` to recover a message id; its format is not promised.

`input` excludes both `cache_read` and `cache_write`: the three counts are
disjoint. When all three components are known, `prompt` equals their sum;
summing only present components can give a partial total, and an omitted
component remains unknown, not zero. The usage-feed provider normalizes source
counts that still include cache reads or writes in the prompt or input count:
it subtracts those included counts before reporting `input`. Already-normalized
runner counts pass through unchanged; the same tokens never appear in two
fields. If a source reports the same cache writes under two names, the
usage-feed provider reports them once. A reader computing cost prices the three
fields separately and never subtracts one from another. This is the same rule
the runner contract pins for `input_tokens`, `cached_input_tokens` and
`cache_write_tokens`.

`reasoning` is a breakdown of `output`, never an addition to it: it counts
output the provider reports as reasoning, and that output is already inside
`output`. So `reasoning <= output` whenever both are present. A reader
computing cost charges `output` once and never adds `reasoning` on top. A
missing `reasoning` means not reported, not zero. This is the same rule the
runner contract pins for `reasoning_tokens` and `output_tokens`.

A row with `estimated` is a stopped step's usage: the provider billed it,
and part of it is the runner's estimate. A reader prices it like any other row
and may show its cost as estimated. An estimated `output` is a lower bound,
because reasoning that never streamed is not counted.

`cache_write` is the sum of every cache lifetime.

Both content times are unsigned integer milliseconds. Zero is a measured
value; absence means unknown, never zero. When both times are present,
`first_to_last_content_ms <= sent_to_last_content_ms`. Under `per_attempt`
granularity the send is the recorded attempt's send; under
`per_completed_step` it is the step's last attempt's send. Tool time falls
outside a model call and has no row member.

Readers still decode a row whose `reasoning` exceeds its `output` or whose
`first_to_last_content_ms` exceeds its `sent_to_last_content_ms`; such a row
breaks a rule on the provider's side. `StepRow::check_counts` names it, for
the provider's own tests. Readers ignore unknown row members, so the optional
timing and routing members need no special rollout.

### Provider service tiers

- Optional `service_tier_applied` is the abstract level actually put on the
  model request: `fast`, `ultrafast`, `priority`, `flex` or `spot`, omitted for `standard` (also the
  meaning of absence). Provider-specific request mapping belongs to a runner.
- Optional `service_tier_served` is set only on a reported wire: a runner
  discovery entry with `served: "reported"`, which permits served metadata only
  when that response states it (runner CONTRACT §9.3.2). Map known values to the
  six levels above, otherwise keep the provider's value verbatim. A runner never
  copies applied into served; unknown wires never report served.
- A provider-stated `service_tier_served` determines pricing. Without a report,
  use the level requested from the provider and label the estimate requested.
  For unreported Flex and Spot, use the Standard price without rewriting the
  applied level. First require a published price for the requested level. If a
  required rate is missing, leave the call unpriced. Absence of applied means
  Standard; an unfamiliar value does not.
  Both members are omitted when absent, leaving existing
  row bytes unchanged. They are not carried by `step.finished.v1` yet; a
  consumer reads them from these rows, not from that closed bus event.

- Tier fields are open strings on
  [`cortexkit_usage_steps::StepRow`](https://docs.rs/cortexkit-usage-steps/latest/cortexkit_usage_steps/struct.StepRow.html):
  readers retain unfamiliar levels. Producers emit non-standard applied levels, omit
  standard, and validate with `StepRow::check_closed`. A runner may obtain the
  strings from `cortexkit_role_llm_runner::service_tier::ServiceTier::as_str`.
  This producer check is not part of decoding.
  Served remains open for unmapped provider values. The runner contract is a
  dev-dependency only, used to keep row spellings equal through drift tests;
  usage-steps needs no runner crate at runtime.

### Runner steps

A step a runner announces on the bus (`step.finished.v1`, runner contract
§14.3) is served live before any durable read records it. Its row must carry
the identity of the row the provider later records from a durable read, or
the last-row-wins rule could not replace it. The identity comes from the
event's §14.3 members:

- **The event carries `harness_step_ref`.** The runner declared
  `step_events.history_key: "harness"`, and the host's own store is the
  durable source. The row's `harness` is the feed host name that this crate's
  `feed_host_for_harness` table maps the event's `harness` to, and `step_ref`
  is the event's `harness_step_ref` (the host's own record id). The closed
  table maps every `FEED_HOSTS` name to itself and `opencode2` to `opencode`,
  because both OpenCode stores record as `opencode`. An unmapped host yields
  no live row; its durable row stands alone. Adding a host is a patch to
  this table. The event's `harness` stays the runner binding's harness,
  since the runner computes `session_ref` from it. The provider's later
  read of the host store replaces the live row.
- **The event carries no `harness_step_ref`.** `harness` is the event's
  `runner` (the runner's module id) and `step_ref` is the event's
  `attempt_id`: the id the runner gave that provider attempt, unique and never
  reused, which it also writes in its own durable step record (the runner
  contract requires `attempt_id` on every event without `harness_step_ref`).
  The event's `run_id`, `step_id` and `attempt` are not part of the identity,
  because that triple can repeat after a session is restored. The provider
  records one row per attempt actually sent, because a billed retry is spend
  and its cache behaviour differs. An event with neither member has no
  identity, and the provider drops it. For a runner that is its own
  durable source (`history_key: "step_ref"`), that is the identity the
  provider gives the attempt when it reads the runner's step log, so the
  durable row replaces the live one. For a runner keyed by its host (`history_key:
  "harness"`) whose step has no host record, the row stays a separate
  live-only row with `source: "runner"` and is never joined to a host row.

`live_row_identity` in this crate computes the pair from those members.

From runner contract 0.8.37, `step.finished.v1` carries optional `message_id`:
the same assistant-message `mid` the runner serves in `session.read` and
`session.entries`. The row's `message_id` copies that event member when
present and stays absent when it is absent. It is not derived from
`harness_step_ref` or `attempt_id` and does not change the row's identity.

### Pi steps

A Pi step's host record id is the key from this crate's `pi_step_ref`, which
also merges fork copies of one call across session files. Runners publishing
Pi steps under `history_key: "harness"` send that key as `harness_step_ref`,
and providers record Pi rows under the same key. A bare journal entry id is
only unique within one session file and is not a row identity.

### Claude Code steps

A Claude Code step's host record id is the API request id from this crate's
`claude_code_step_ref`: the `requestId` Claude Code writes on the transcript
entry for the call, kept verbatim. The runner reads the same request id from
the response and sends it as `harness_step_ref` on `step.finished.v1`, and
providers record Claude Code rows from the transcript under the same key, so
the recorded row replaces the live one. On both rows `session` is the session
id the apps know for that conversation, never Claude Code's own internal
session id; a provider reading the transcript maps Claude Code's id to that
session before recording the row. The Anthropic message id may still ride on
the event as `step_id`, but it is not the row identity. When the upstream
sent no request id (for example a gateway that strips the header), both sides
pass the reply's Anthropic message id through `claude_code_step_ref` instead,
so the live and recorded rows still share a key; with neither id there is no
`harness_step_ref`. An empty id, or one containing whitespace or a control
character, gives no key; such a step has no host record rather than a
repaired one.

### Readers and new members

The provider may add optional row members within v1. Any member it adds
carries no content: identifiers, counts, model names, times or flags only,
never prompt text, tool names or error text. Readers ignore members they don't
know, on a row, a reply or a notice. Removing or retyping a member, or
changing a threshold, is a new contract version.

In this crate, `StepRow`, `ReadReply` and `Notice` ignore unknown members when
decoding, and `StepRow::check_closed`, `ReadReply::check_closed` and
`Notice::check_closed` name any member outside the published lists, for the
provider's own tests. Requests stay strict.

## Verdict

`prompt`, `retention`, `verdict`, `prompt_dropped` and `request_size` are
computed over the step's whole session in time order, so a row's verdict does
not depend on the page it arrives in.

Verdict values: `cold_start`, `stable`, `warning`, `bust`, `full_bust`,
`unknown`. `unknown` is a real verdict: the cache's health cannot be judged for
this step. A value a reader does not recognize is a newer verdict; the reader
shows it as received rather than treating it as `unknown` (in this crate,
`Verdict::Other`).

Rules, in order:

- A step without a stored cache read is `unknown`. It is also never the
  baseline the next step is compared with.
- In a session where no step ever read a positive number of cached tokens,
  every step is `unknown`. Codex is the exception.
- The session's first step is `cold_start`.
- Otherwise, the step is compared with the last earlier step that reported its
  cache. When there is none, or that step read zero, the verdict is `stable`
  with no `retention`. Otherwise, `expected` is that step's cache read plus its
  growth, which is its cache write when positive and otherwise its uncached
  input. `retention` is this step's cache read divided by `expected`.
- `retention` is a non-negative number, never rounded or clamped. Because it
  is this step's cache read divided by the expected cache, it can exceed 1
  when a step reads more than expected.
- Codex reports no cache writes, so its `retention` is the cache read divided
  by the cache read plus the uncached input. When that sum is zero, the
  verdict is `unknown`.
- A cache read of zero is `full_bust`. Otherwise, a `retention` of at least
  **0.95** is `stable`, at least **0.80** is `warning`, and anything lower is
  `bust`.
- `prompt_dropped` is true when `prompt` is at least **15,000** tokens smaller
  than that earlier step's prompt.
- On a prompt drop, `request_size` is present when both adjacent steps report
  body lengths: `smaller` when the current body is shorter, otherwise
  `not_smaller`.

The thresholds 0.95 and 0.80 and the 15,000-token prompt drop are part of this
contract's version: changing one is a new contract version.

## Rewrite cause

`cause::rewrite_cause(prev: Option<&StepRow>, row: &StepRow) -> Option<Cause>`
is the shared explanation. `prev` is the same session's previous row in feed
order, warm-ups included. Compare only rows of the same runner, because
digests are runner-local. The usage-feed provider runs the function once and
serves the result as `cause` on each row. Stored `cause` values are not inputs
to the function.

The function returns none unless the verdict is `warning`, `bust` or
`full_bust`. For those verdicts the first matching rule wins. A missing fact
on either row skips that comparison: unknown never counts as changed.

1. `account_or_model_changed`: both providers or both models are present and
   different, or both account references are present and different.
2. `cache_expired`: only for `bust` or `full_bust`, with `row.started_at_ms`,
   `prev.finished_at_ms` and `prev.cache_ttl_ms` present, and the start minus
   the previous completion strictly exceeds the previous shortest cache TTL.
   A start before completion does not establish expiry. `occurred_at_ms` is
   not a substitute for a missing request start.
3. `tools_or_system_changed`: both tool digests or both system digests are
   present and different.
4. `view_changed`: both applied view versions are present and different.
5. `signed_floor_moved`: both signed-floor entry ids are present and different.
6. `unexplained`, including when no previous row exists.

A changed account or model empties the whole cache. Expiry can empty it too,
or expire a shorter conversation breakpoint while a longer-lived tools and
system prefix survives. These explanations precede comparisons of the
prompt prefix from its head: tools/system, applied view, then signed floor.
An expiry fact never explains a `warning` by itself. `Cause` is an open set
like `Verdict`: unfamiliar strings round-trip unchanged.

## Vectors

`test-vectors/usage-steps-v1/` holds the normative bytes, indexed by
`cases.json` and pinned by `SHA256SUMS`; its README describes each case.
`test-vectors/pi-step-ref-v1/` pins the shared Pi key derivation, including
timestamp parsing and the distinction between absent and zero usage counts.
`test-vectors/rewrite-cause-v1/cases.json` holds previous/current row pairs
and their expected cause or null, pinned by its `SHA256SUMS`.
