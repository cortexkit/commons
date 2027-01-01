# llm-runner/v1 vectors for runner 0.8.58

`session-outline.json` follows one invented chat through the Conversation and
Activity selections. It includes the display and raw facts, refusals for
outline and exact-ordinal history requests, and a sealed-first border, its
fallback, and an exact-ordinal display page shortened by the byte cap.
`tests/session_outline.rs` checks the selections and wire facts.

`session-hold.json` samples the hold and wake replies, a stale revision, a
pending send waiting for the person, and the companion start refusal,
sign-in cause and fork retry detail. `tests/session_hold.rs` checks them.

`tool-result-model-payload.json` pins model-only extraction for legacy tool
replies, including empty and media-only results, invalid payloads, and
standalone JSON. The `tool_result_limit` tests pair the same visible text
with varied program data and expand the shared byte and line boundaries
from repeated units for both legacy and negotiated replies.

`step-events.json` includes estimated usage after a stop, an input-only
estimate after a crash, and refused estimate lists. `run_status.usage_stopped.json`
shows a cancelled run whose only model step was stopped.

`send.json` and `send-status.json` sample a proven never-sent `host_refused`
send without a delivery receipt. `run-result.json` samples unreadable
attachments, invalid host configuration, unsupported host versions and
managed-policy refusals, including the `host_policy_refused` provider code
and the policy's own detail code. The wire tests and conformance kit decode
and round-trip these samples; runner implementations enforce the proof,
retirement and no-automatic-resend rules.

The `host_refused` run-error samples pin the named `errors::causes` values
`attachment_unreadable`, `host_configuration_invalid`,
`host_version_unsupported` and `host_policy_refused`. The conformance kit
checks each constant against its wire name before round-tripping the samples.

`catalog-withdrawn.json` has the exact answers when the model list is withdrawn
(CONTRACT §14.8): a refused send, a queued send that never ran, and runs that
stopped after one step, each on every surface that reports it.

`spend-check-wait.json` samples a `spend_check_wait` declaration, a paused run
with and without a deadline, its session head, a waiting and an undelivered
send, a retryable run ending, and a side-question refusal (CONTRACT §9.36).

`on-spend-limit.json` samples the `on_spend_limit` group (CONTRACT §9.33):
`role.describe` declaring `on_spend_limit` (with no discovery metadata), a
`session.send` carrying `on_spend_limit: "refuse"`, the `spend_limit_reached`
refusal carrying `budget/v1`'s `{limit}` detail, a `session.send_status` answer
`not_delivered` with reason `spend_limit_reached`, and the matching `run.result`
that ended `error` with `provider_code: "spend_limit_reached"`, the same `detail`
and no `cause`. `src/send.rs` and `src/errors.rs` tests decode and round-trip
the samples and check them against the typed builders and constants; `errors.json`
also lists `spend_limit_reached` as not retryable and not an account wait.

`wait-for-account.json` samples the `wait_for_account` group (CONTRACT §9.35):
`role.describe` declaring `wait_for_account`, a `session.send` with
`wait_for_account: true` and its `send_id`, `pending` replies with `send_awaits`
for `account_limit` (with `next_ms`), `account_free` (without `next_ms`),
`concurrency_full` and an ended sign-in (`auth_required` with `person` and
`sign_in`), a `session.head` with `waiting_send` carrying that same `awaits`,
the `invalid_params` refusals naming `wait_for_account` (`false`, `null`, a
non-boolean value) and `send_id` (missing with the member), and a `not_delivered`
send ending `start_refused` with its `run_id` and matching error `run.result`.
`tests/wait_for_account.rs` decodes each sample through the public wire types
and encodes it back unchanged; accounts, models and ids are invented placeholders.

`send-status.json` also samples `host_unavailable` beside `host_refused`,
paired with the `run-result.json` sample carrying cause `host_unreachable`
and provider code `provider_error`. The conformance kit decodes and
round-trips both unavailable-host samples.

The `run-vault-1` samples in `send.json`, `send-status.json` and
`run-result.json` follow one send (CONTRACT §9): it waits for a reloading
credential vault, and after five minutes it ends as not delivered with a
retryable run error.

`send-receipts.json` pairs the `session.send` reply with the
`session.send_status` answer for the same send. Its `immediate_starts`
samples are a plain send to an idle session, an `interrupt` send to an idle
session, and a `[steer, idle_start]` list that starts its run through
`idle_start`. Each answers `delivered: {as: "turn", ref: R}` with `run_id`
R, where R is the sample's `run`. For contrast, `steer_before_step` samples
the same list while it waits for a running run's next step: no `delivered`
on a `guaranteed` runner, and `pending` on a `confirm` one.
`steer_after_step` samples the list once a step has carried it:
`as: "step"` with a `ref`, and `run_id` the joined run only when the runner
declares `run_ops`. The `send` wire tests decode and round-trip every
sample and check these rules.

`send-promote.json` pins session-bound promotion requests, all four outcomes,
strict request refusals and the request-id reuse refusal. The `send_promote`
wire tests round-trip these samples; promotion never adds a send state.

`selected-turn.json` pins the replacement send, its refusals, and its
`not_delivered` and `not_promoted` replies.

`call-input-receipt.json` pins strict requests and replies for §9.30,
including an opaque send identifier and malformed bodies. The synthetic
`seen` reply checks its wire shape, not the runner's evidence of model input.
The raw response samples store wire text as JSON strings: pass their `body`
bytes directly to `call_input_receipt::read_reply`, without parsing the body
into a value that can discard duplicate fields.
`call-input-receipt-describe.json` checks the optional group with and without
its required operation and preserves an unknown group.

`run-awaits.json` pins reader-facing waits across status, head, subscribe and
applicable terminal results, including open strings and malformed bounded fields.

`run_status.account_limit.json` pins a run paused for an account limit,
its original structured error and the earliest automatic resume time. The
resume floor slightly follows the account's reset for scheduling. The
`account_limit` integration tests round-trip this status and the related
head, control-event and result shapes, including older bodies without a floor.

`spending-placement-changed.json` shows the same final cause on a refused
send, a queued send refused at its own admission, and a run that ended when
it tried to resume. None of the three goes on to send to the model.

`display-host-codes.json` pins both exact interrupt codes, an unknown code
retained verbatim with text fallback, and an uncoded host part. It also covers
assistant fallback boundary/usage signatures, a malformed boundary that remains
a host part without `model_fallback`, and a durable runner replacement record
with no host parts. Each opted-in read entry's key-based `host_parts` and optional
`model_fallback` agree with its display row. Invalid cases cover a code without
`host: true`, a stray host-part key, duplicate keys, and system or tool entries.
The `host_code` integration tests consume these cases; shared projections infer
neither host marks nor fallback notes.

`display-host-parts.json` pins an Anthropic user body projected unchanged,
then explicitly marked by its runner with a leading `host: true` part. Reader
cases cover false-as-absent, mixed host/sender text, host-only entries and native
`synthetic` rows. Tag-read answers carry `host: true` for a resolved host part;
a sender citation quotes only its resolved part, never its host neighbour.
The `display::tests::host_parts_` and `host_parts_tag_read_` tests consume these
cases; shared projections perform no marker detection.

`tag-read.json` pins the call-fixed request, answer and named refusals. Its
`window_requests` examples show both explicit selectors: `"request"` keeps the
default request window, and `"history"` includes parts below compaction cuts.
`window_invalid` names malformed values; `window_refusals` requires a runner
without `tag_read_history` to refuse either explicit selector naming `window`.

`display-synthetic-host-codes.json` pins an OpenCode 2 native `synthetic`
continuation row, its read facts and its tag-read answer, all carrying
`continued_after_interruption`. A system row with a code must be refused.
Synthetic parts remain host text with or without marks. Runners emit these
facts only after readers pass these samples; 0.8.47 readers refuse them.
The `host_code` integration tests and conformance host-part tests consume
these cases.

`message-marks-retry.json` pins whole-object speaker comparison, changed notice
and keep refusal fields, identical marks, and false/absent retry equivalence.
The mark retry-identity unit test consumes these cases without hashing marks.

`notice-yield.json` pins `yields` plan entries and urgent `yield` sends. It
covers marks on owner and non-owner senders, unscoped plans, group gating,
steer-first delivery, notice and speaker marks, malformed values and
false-as-absent sends. The `notice_yield` integration tests exercise send and
both refresh helpers.

`cache-policy.json` covers accepted cache requests, shape-refusal fields,
an unknown-zone runner refusal, and actual explicit/implicit step cache reports
with warming stop reasons. The crate checks shape only; zone recognition is
the runner's responsibility. Cache unit tests and the conformance kit consume
these bytes. No vector simulates real-time warming.

`result-rides.json` pins `rides::append` and `rides::append_to_content`:
exact two-newline separators, untrimmed UTF-8 text, multiple rides, and text
placement in one-text, image/text, trailing-image and empty content lists.
System-form rides use the existing `turn-system-rendering.json` vectors.

`read-display-facts.json` also holds `display_reasoning` samples, each a read
page and the display row it gives through `display::project_with_facts` with
`ProjectionFacts::with_display_reasoning`:
`display_reasoning_page` and `display_reasoning_row` are a `gemini-steps` `model`
step whose host kept the reasoning outside `parts` (`part: "thought"`, `before: 0`).
`display_reasoning_claude_page` and `display_reasoning_claude_row` are an
`anthropic-messages` (Claude Code) reply that kept no unsigned reasoning in its
body, carrying two `left_out` blocks at `before` 1 and 3 (in front of stored part
1 and after all three stored parts) with opaque `part_keys` (`part-a`, `part-b`,
`part-c`). In both rows the blocks appear as `reasoning` parts with their own
`part` keys while stored parts keep their ids (`0`, `1`, `2`) and `text` joins
only text parts. The `display_reasoning` integration tests consume them.

`read-display-facts.json` also holds `reply_model_page`, an assistant entry
carrying `reply_model: {provider, model}` (`sample-provider` /
`sample-answer-model`) naming the model that wrote the reply. The `reply_model`
integration tests round-trip it, check `ReplyModel::display` gives
`sample-provider/sample-answer-model`, and check that removing the fact leaves
the `assistant_page` bytes unchanged.

`read-display-facts.json` also holds `live_id_page`, the same assistant entry
with `live_id: "live-7f3a"`, the provisional id its words were streamed under
before the host named the message. Removing the fact leaves the
`assistant_page` bytes unchanged.

`joined-sends.json` holds user messages into which a host wrote several sent
messages. Each `accepted` case has the opted-in read entry, the display row that
`display::project_with_facts` gives for it, and the exact `words` of each item:
- two sends joined by a line break in one part;
- two parts, each with the Claude Code mid-turn frame around one send. Its ranges
  count in the whole stored text, and the row shows the words without the frame;
- three sends, of which the last is a module's notice.

Each `refused` case has one fault. `at: "decode"` names a list that no read entry
or display row decodes with; `at: "check"` one that only
`ReadMessage::check_joined_sends` can refuse, because it needs the entry's role
or the text of its parts. `reason` is the exact text. All words and ids are made
up. The `joined_sends` integration tests consume both files.

`changed-by.json` holds a user message that two granted modules changed before
it was stored: the read entry, the history entry, the display row (without its
`parts`) and the two live events, each with the same `changed_by`. A picture
stands between its two texts. Each `refused` case has one fault, as in
`joined-sends.json`. The `changed_by` integration tests consume it.

`hooks-at-acceptance.json` says which plan decides the hooks of a new message or
run while a refresh waits: `providers` are the step-transform items to call and
`user_grants` the grants that count, both from the latest accepted plan;
`reduction_owner` and `plan_id` are those of the plan in force. Each `in_force`
case has the plan a run started with, the plan accepted since, the hooks that may
still be `asked` for each hook call with the `ops` they may answer with, and the
`user_grants` that still count: what was taken away is gone at once, what was added waits for the next run. The
`session_change` unit tests consume it.

The role capability remains `llm-runner/v1`; 0.8.0 is a breaking contract
release. `src/vectors.rs::FILES` is the exact ordered inventory and
`SHA256SUMS` hashes the raw bytes in that order. The unit tests round-trip the
wire shapes and check the literal expectations. Enable the `test-vectors`
feature to use the same inventory from another crate.

`host-start.json` samples the strict host-start request and reply, a describe
advertising the optional harness operation alongside an unknown extension,
and a non-retryable `host_unavailable` refusal. `host_start` unit tests decode
and round-trip these shapes; the conformance kit checks creation and repeats.

## Fork answer vectors

`fork-answer.json` pins the fork prepare, ask and end wire shapes, per-ask
usage, open finishes, ask bounds, optional closed effort hints and applied
effort values, invalid effort shapes, and valid and malformed `fork_callers`
plans. `fork_answer::tests` checks these vectors, including verbatim plan
preservation without the group. The eight fork codes and their retry bits
live in `errors.json`.

## Read and identity vectors

`call-outcomes.json` shows an opted-in read and display page after the first
of two parallel calls finishes, its matching live event, and a read after
the batch's results arrive. It also shows an error and a call closed without
an answer or synthetic output.

`read-requests.json`, `read-pages.json`, `head.json`, `history.json`, and the
head/display extension vectors use one-based entry ordinals and required
`history_version`/`incarnation`. Zero is a range-start alias for the first
entry, not a message ordinal. Stale after-mid cursors are refused
`history_changed`. Native marker boundaries are model boundaries, never read
bounds. The vector identities are opaque; neither a mid nor a part key may
be derived from an ordinal by a reader.

`head.json` includes selections with a documented `model.default_variant`,
an explicit `model.variant`, and neither when the runner sends no effort.

`read-renumbering-switch.json` illustrates one session before and after it
adopts 0.8 numbering. The same two messages move from ordinals 0,1 to 1,2.
The before page carries `lineage_id` and neither `history_version` nor
`incarnation`. The after page omits `lineage_id`, carries `incarnation`, and
reports `history_version: 5`, above the old head's version 4, which the
wrapper records as `history_version_before_switch`. It illustrates the
shapes; it does not run an upgrade.

`read-descriptors.json` pins in-place payload references and write-time
message/part digests. Digest rows themselves publish stored-order opaque
part keys; no tag-row pairing is required. Unknown request fields remain
strict. Model-view pages, replacement-entry sources, tag rows, resolve and
v1 checkpoint/negotiated-edit vectors were removed.

## Native profile provenance

- `pi-1.3.0-1.4.0.jsonl`, `pi-session.json` and `display-pi.json` cover active
  branches, message roles, custom messages, branch summaries, edits and native
  compaction markers. See `README-pi.md` for capture provenance.
- The OpenCode 2 rows-only recordings are unchanged host records. Their
  expected projections in `opencode-v2-session.json` follow compaction W4.2:
  `seq` order; one-based entries; no idle, agent-switched or background-shell
  entries; compaction rows are markers. See `README-opencode-v2.md`.
- OpenCode 1's W4.2 row rules and native-log counting have explicit fixtures
  in the serializer-profile unit tests. Dead steps count; completed compaction
  pairs do not. Unfinished pairs and error/abort part projection are tested.

Source-capture files remain byte-for-byte recordings. A helper's expected
entry projection is separate from a capture and changes when the contract's
entry selection changes. Descriptor part counts describe native stored
containers, not a second ordinal counting scheme.

## Pruning and result limits

`archive-prunes-reasoning.json`, `reasoning-pruned.json` and
`reasoning-pruned-profiles.json` pin native original/served payloads,
write-time digests and retained head/read prune state. Provider-plan pruning
is gated off until the compaction contract defines acceptance. The old
Setup/view restoration vectors are not part of 0.8.0. Archive-pruning entries
carry their keys in `part_digests`, or `part_keys` when digests are absent.

Provider result sizes use tool-provider's published measures. Boundary, cut
and held-result tests are in `tool_result_limit`; a result over 51,200 bytes or
2,000 lines is cut, keeping its start and appending one note. Under the earlier
rule, oversized output becomes `tool_result_too_large`, with measured bytes and
the 65,536-byte limit, not a truncated success or another dispatch.

## Other retained surfaces

The other files cover admission/baselines, plans, sends and receipts, run
results/status/cancel/usage, subscriptions, delivery templates and senders,
attachments, immutable output references, user commands, retention,
structured output, tool identity, display/live events and rich-UI stamps.
`plan-compaction-preset.json` pins the required explicit session-role preset
and its named admission refusal. Encoded user-command bodies have no session_ref.
The send-status describe vectors require both canonical session.send_status
and its send.status alias for the optional group.

`session-retention.json` also pins conditional release (runner 0.10.40):
`release.expect_requests` holds `session.release` requests carrying `expect`
with and without `last_ordinal`, `codes` lists `revision_changed` and
`run_active` as not retryable, and `refusals` samples `revision_changed` with
its `detail.head` and `run_active` with each `detail.state` (`active`,
`paused`, `queued`).

Template `part_tag` slots and output references use the writing request's
compaction A3 numbers, supplied by the runner. These vectors do not define a
second numbering function or a compaction-runner conformance suite.

- `restart-survival.json` (runner 0.8.18): opt-in discovery with required
  dependencies/ops, degraded `host: "unknown"` head, `host_unknown` Stop result,
  retryable recovery refusal, inconclusive final send receipt and natural run
  completion. `tests/restart_survival.rs` checks dependency/operation validation,
  open head-state decoding and interrupted-reason round trips. Interrupted
  reasons remain open strings for older readers.
