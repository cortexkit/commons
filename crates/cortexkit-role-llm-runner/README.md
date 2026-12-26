# cortexkit-role-llm-runner

> [!WARNING]
> **Alpha.** cortexkit-role-llm-runner is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Version **0.8.20** adds opt-in `send_ids`, requiring `message_senders` and
`read_display_facts`, to guarantee caller-visible `send_id` beside `sender` on
opted-in raw reads and raw history. Readers rely on declaring runners or a
present field, never treat absence on non-declaring runners as a negative
claim, and keep message bytes and digests unchanged. See CONTRACT §4.2.

Version **0.8.19** adds opt-in `cache_policy`: request a cache lifetime and
warming mode in `plan.cache`, or on the creating send of a planless session.
`cache::check` validates shape; a runner validates zones and maps provider
support without refusing an unsupported request. Optional `StepFinished.cache`
reports actual lifetime and session warming state. Step-hint readers upgrade
to 0.8.19 before a runner emits this new closed-body member. See CONTRACT
§9.3.5 and §14.3.

Version **0.8.15** adds independent opt-in `media_refs`, `plan_notes` and
`history_intake`.
`media_refs` preserves inline text, arguments, reasoning and paging while
replacing byte-backed media with refs readable through `session.media_read`.
Send the mode only to declaring runners; older runners refuse it.
`plan_notes` delivers short plan-change notes without rewriting the applied
surface until a reconcile point. Use `plan_notes::PlanNotesRefreshRequest`
for the same refresh operation, with `notes_until_rebuild` and a short
owner-written `system_note` exactly when system text changes. The exhaustive
legacy `RefreshRequest` remains source-compatible. See CONTRACT §4.2 and §10.2.
`history_intake` marks a growing initial import of host history on the head.
Readers wait for its absence before seeding a new-message boundary; accepted
sends wait for the complete imported history before their runs start (§4.3).

Version **0.8.12** adds opt-in `message_marks`: `speaks_for` labels an agent's
words carried by the scope owner, while `notice: true` marks a module's own
automatic message. Marks are served beside sender facts on opted-in reads and
history, never in bodies or checksums. Unmarked module messages remain visible.
See CONTRACT §9.7.2 for the reader rule.

Version **0.8.11** calls the reader-facing group and facts `notices` and the
live event `notice_delivered`. Notice facts name the carrying `call_key`
and `delivered_as: "tool_result"`; events include the notice text. Module
senders also appear on opted-in raw read entries and raw history entries
under `message_senders` and `read_display_facts`. Subscribe resumes distinguish
malformed and expired cursors, and reject every cursor from before a store
restore. Tool-result rides remain durable runner records, not
transcript entries. `rides::append` and `rides::append_to_content` pin the
exact shared append bytes and content-list placement. System-form rides use
the existing template-authority and provider-position rules, with route
support recorded per session/model. The opt-in `notices` group adds
reader/display facts and `notice_delivered` events without changing history
identity or checksums. See CONTRACT §9.7 for rendering, views and retention.

The opt-in `head_selection` group accepts a strict `plan.model` selection for
later runs (or the creating send's first run). `head_selection::check_plan`
validates it using discovery plus a side-effect-free host route resolver;
unavailable models and unsupported tiers refuse before acceptance. The next
choice appears immediately on `session.head.model` and optional top-level
`service_tier`. Explicit send choices override defaults for that run, and an
unchanged plan refresh never resets a later host-side switch. See CONTRACT
§9.3.4 for timing, precedence and refusal details.

Wire types, small validation helpers and checksum-pinned vectors for
`llm-runner/v1`: transcript reads, run results, subscriptions, session sends
and the frozen session baseline. Version **0.8.5** adds opt-in `created_at`
read facts: the host's recorded message creation time, for any role, served
verbatim beside `mid` and never substituted with runner ingest time. Default
read bytes, stored bodies and content digests stay unchanged. Host clocks can
step, so readers should clamp displayed durations rather than assume creation
precedes completion. Version 0.8.3 adds frozen-plan sender
checks, completion and reasoning-summary read facts, readable Responses summary
projection, and stored-surface recovery rules for host restarts. Version 0.8.2
adds scoped session-start checks and frozen sender/attribute mismatch helpers.
Version 0.8.1 accepts and discards two
0.7 input members during migration to the breaking 0.8 contract: `session_ref`
on `session.user_command` and `lineage_id` on `session.read`. Replies and
numbering follow 0.8. The role capability name remains `llm-runner/v1`.

[CONTRACT.md](CONTRACT.md) is the complete normative contract. The separate
`cortexkit-role-llm-runner-conformance` 0.17.6 crate drives real runners over
their management routes; this crate has no transport or runtime.

## Compaction and entry counting

Compaction is defined by `cortexkit-role-compaction`:
`compaction-runner/v1` and `compaction-provider/v2`. This crate no longer
publishes the compaction-provider/v1 integration, checkpoint/anchor APIs,
lineages, negotiated truncate edits, tag rows or `session.resolve`.
`model_view` reads and replacement-entry pages are removed too. A plan still
names its provider with `compaction_item {provider, preset, params}`. The
session-role preset is required; omission is refused at admission as
`invalid_params` naming `plan.compaction_item.preset`. It is passed unchanged
to Setup, never invented or defaulted.

Ordinals follow compaction W4.1/W4.2 entries, from **1** over the whole active
path. Marker records are not entries; a finished OpenCode 1 compaction pair
is a marker, while dead steps and unfinished pairs remain entries.
`serializer_profile` provides:

- `opencode1_session_projection`, ordering hydrated `{info, parts}` rows by
  creation time and id and recognizing completed compaction pairs;
- `opencode_v2_session_projection`, using native `seq` order and excluding
  idle, agent-switched and background-shell controls;
- `pi_session_projection`, walking the active branch and counting every
  message role, custom message and branch summary;
- `native_log_ordinals`, counting all native messages except host markers.

Part numbering, tag notation and cleaning belong only to the compaction
contract. A `delivery_order` template's `part_tag` slot remains: its `shown`
callback supplies the part's compaction A3 number. Templates do not count.

## Reads and cache identity

`session.read` serves the whole active path, including entries below the
latest host marker, from the host's own store. `from_ordinal: 0` and `1` both
start at the first entry. A marker hides entries from the model, never from
reads. `session.head.first_ordinal` and `cut` describe that model boundary.
Every history and display entry has a required ordinal; neither operation
serves markers or control records as entries.

Every head and every read/history page carries required `history_version`
and `incarnation`. Readers bind cached pages to that pair. A rewrite raises
the version; appends and cuts do not. Incarnation is minted with the runner's
session record and is new if that record was discarded and the session
returns. A durable per-id high-water outside discarded/restored data prevents
reallocating an old version to replacement history, as well as pair reuse.
An `after_mid` cursor carries `history_version`;
a mismatch is `history_changed`, never a fallback to tail.

A host-backed runner may keep each served message's digest and a `stripped`
flag instead of its body. `served_bytes::served_body` applies the profile's
fixed strip list; `check_served` detects changed rebuilt bytes. The runner
refuses `served_bytes_changed` with `{mid}` and raises `history_version`
before serving rewritten content. `opencode-aisdk` strips user-message
`info.summary`; the other profiles' lists are empty.

Descriptors publish their own opaque part keys in `part_digests`, one per
stored top-level part in order. They do not depend on tag rows. Readers
never construct part keys from array indexes or native part ids.

## Run settings and results

`SendRequest::route_decision_id` is typed beside `service_tier` and fixed per
run. An explicit different value on a joining send is refused by name on
every runner. Runners using routing accounts forward it to `route.account_for`
as `decision_id`; an unknown or expired
decision ends the run before a model call under `routing_decision_refused`.
There is no fallback allocation, and the caller alone reports that decision.
Other runners ignore only forwarding and reporting.

The opt-in `account_route` group requires `routed_accounts` and accepts
`SendRequest::account_route`, built with `AccountRoute::new(provider, model)`
and `with_account_route`. A caller acting on a routing select answer passes
its route provider and model for account admission, renewal and reassignment,
not the vendor names used for the model call. Without it, the runner uses its
own names. The value is fixed per run like `route_decision_id`; an omitted
joining value inherits it, and a different value refuses before writing.
Callers never send it to a runner without the group.

The opt-in `on_spend_limit` group (`capabilities::ON_SPEND_LIMIT`, CONTRACT
§9.33) adds `session.send` member `on_spend_limit: "wait" | "refuse"`
(`send::OnSpendLimit`, `SendRequest::on_spend_limit`, `with_on_spend_limit`).
Absent means `wait`: a run that reaches a person's spending limit pauses as
before. With `refuse` the run never pauses for `spend_limit`: before its first
model step `session.send` either refuses `spend_limit_reached`
(`errors::SPEND_LIMIT_REACHED`, `errors::provider_codes::SPEND_LIMIT_REACHED`)
with the `budget/v1` `{limit, card_id?}` detail and stores nothing, or the send
ends `not_delivered` with `send::REASON_SPEND_LIMIT_REACHED` and its run ends
`error` without a model step; in the middle of the run it ends `error` with
that code and detail, keeps finished work, starts no further tool or model
request and leaves `cause` absent. `null` or another word refuses
`invalid_params` naming `on_spend_limit`. On a `send_id` retry absent counts
as `wait` (`SendRequest::same_on_spend_limit`); another value is `send_id_reuse`
naming `on_spend_limit`. Senders send it only to runners declaring
`capabilities::ON_SPEND_LIMIT`, which `check_describe` checks for `session.send`.

The opt-in `wait_for_account` group (`capabilities::WAIT_FOR_ACCOUNT`, CONTRACT
§9.35) lets an app hand a person's message to a runner even while no account
can take it. `session.send` takes only an absent member or `wait_for_account: true`
(`SendRequest::wait_for_account`, `with_wait_for_account`, `wait_for_account`);
`false`, `null` and every other value are refused `invalid_params` naming
`wait_for_account`, and the member requires a `send_id` (`invalid_params`
naming `send_id` without one). The runner accepts a send that would be refused
for `account_limit_exhausted`, `account_selection_refused`, `concurrency_full`
or a renewable ended sign-in as `pending` with `send_awaits` from the first
answer on, and sends it by itself when an account can take it. On `session.head`,
`waiting_send` (`wait_for_account::WaitingSend`, `HeadMeta::waiting_send`,
`with_waiting_send`) names the oldest such send and repeats its `send_awaits`;
absent means none waits. A repeat of an accepted `send_id` with or without the
member answers that send's state and keeps the stored member (never
`send_id_reuse`), and a refused send can be sent again as a new decision under
the same `send_id` with the member. Send the member only to a runner declaring
`capabilities::WAIT_FOR_ACCOUNT`, which `check_describe` checks for `session.send`
and `session.head`.

A runner measures every provider result before rendering with tool-provider's
shared model-visible measures: 51,200 bytes and 2,000 lines, inclusive
(tool-provider 0.15.38). `tool_result_limit::cut` (with `cut_legacy` and
`cut_refusal`) cuts a result over either limit once at intake: it keeps the
start, appends one fixed note (`cut_note`), returns `{lines_omitted,
bytes_omitted}` for the display tool result's `cut` member, and leaves
`isError`, `errorCode`, `held` and `structuredContent` alone. Render only
`tool_result_limit::project` or `project_legacy` after selection, even if the
cut returned `None`; never forward the original tool envelope. Keep its
program data separately. For a malformed legacy payload, render the fixed
`NO_MODEL_FACING_CONTENT` error; for dimensionless legacy images, use the
adapter's media capture before applying limits to the resulting parts.
An adapter that expects an envelope uses `cut_legacy_envelope` and
`project_legacy_envelope`, for which `{}` is missing content, not standalone
JSON.

A runner that declares `saved_output` also saves the whole text of a cut
result in a file for up to seven days and names the file in the note, so that
a tool with the tag `output.read/v1` can open it. Turn on the crate's feature
`saved-output-files` for the writer, `saved_output::SavedOutputs`, and finish
each result with a `finish_*_saving` function of
`tool_result_limit::HookedResult`. Call `clean` when the runner starts and
after each saved result is stored, and `forget` when a session's rows go. The
file holds plain text; a runner that encrypts its chats says so in its
documentation. A tool provider needs no feature: `saved_output::opens` says
whether a path is an output of the session its route is bound to. See CONTRACT
§11.3.1.

A runner whose providers don't fit yet may keep the earlier rule (deprecated `enforce` and
its helpers): output over 65,536 bytes (`LEGACY_DISCARD_BYTES`) becomes a
whole error result with reason `tool_result_too_large`, measured `bytes` and
`limit`, explicitly saying the tool ran, its output was discarded, and the
call must not be repeated just to see it. Use `typed_size_error` before
`enforce` to record synthetic discard metadata separately from program data.
Under either rule output is never
redispatched, held first replies stay pending and refusals remain refusals.

The optional `send_status` group serves `session.send_status` and the
`send.status` alias until the next breaking release. Newly encoded
user-command bodies omit `session_ref`; their route is already session-bound,
and 0.8.1 discards a legacy `session_ref` on input.

## Archive pruning and immutable output references

`archive_prunes_reasoning` still declares the exact native pruning kinds.
Head/read `reasoning_pruned` and per-page `pruned_reasoning` are retained.
Each served entry publishes its stored-order keys in `part_digests`, or in
`part_keys` when digests are absent. Every listed pruned part names a served
key. Parts keep their type, position, identity and write-time digest.

A runner whose plan names a compaction provider does not prune reasoning
until the compaction contract defines provider acceptance. Sessions without
a provider may prune under CONTRACT §9.14.1. The old Setup acceptance and
post-prune view machinery are removed.

`output_refs` no longer requires the removed `tags` group. It captures the
writing request's part-number mapping, addresses stored parts by message/part
identity and retains immutable snapshots. It never re-resolves an old record
against a later request.

## Vectors and validation

Enable `test-vectors` to compile the shipped vectors into the public `vectors`
module. `vectors::FILES` is the ordered inventory, and `SHA256SUMS` hashes each
file's exact bytes. Public extensible wire types have constructors and are
non-exhaustive. Decode requests strictly where omission would change the
question; decode reply extensions leniently, as CONTRACT §13 specifies.
