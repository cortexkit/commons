# cortexkit-role-llm-runner-conformance

> [!WARNING]
> **Alpha.** cortexkit-role-llm-runner-conformance is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

The five `adopt_import_*` cases check that the owner's first plan takes effect
without changing imported messages, that a named sender can start the first
run, and that refusals, replay and drift work as specified. Enable
`supports_adopt_import` and use
`import_session_for_adopt` to import a few messages for the attested plain-scope
owner through the real import path, before any send or adoption. Install a view
if admission needs it, and supply a plan known to fail admission and its error
code. Capture actual model requests so the kit can tell that adoption did not
call the model. The sender case requires both `head_sender` and `delivery_order`.
It uses a plan with an explicit `model`; if the adapter cannot capture the model
selection at dispatch, only that rule is inapplicable.

### Keeping optional items across a refresh

Declare `Capability::KeptItems` with `session_change`, and implement
`kept_items_fixture` using a scripted tool catalog and the daemon stand-in. The
fixture's first-send plan names one optional tool item with a preset; its
healthy catalog offers `SCRIPTED_TOOL`. Record incoming catalog fetches with
`KeptItemsFixture::record_fetch`. A catalog refusal or timeout must not disable
ordinary tool calls. For the timeout case, withhold the reply through the
runner's or transport's own short test deadline. For `UnknownModule`, have the
daemon stand-in report no such module, not a temporarily stopped provider.

Capture the actual model-facing tool definitions and texts in `model_requests`,
and preserve the scripted provider, fetch journal and chat across the restart
case. Tool removal and recovery run immediately or use `session.flush_prefix`
when the session needs a prefix rebuild. If an adapter cannot arrange an
outcome, return `None` for that fixture to report a named coverage gap.
Declare `Capability::ToolVersions` if it is on the wire. The refetch refusal
case also uses `upfront_durable_state` to verify that the runner wrote nothing,
and retries the exact same request once the catalog is healthy.

### Adopting while a change waits

`adopt_while_a_change_waits` uses the host-start fixture and a
`RefreshVariant::ChangedTools` plan on a runner declaring `adopt` and
`session_change`. Supply distinct original, refreshed and alternate host plans.
The case uses `on_prefix_rebuild` and starts no run. If the change is already
applied at the first baseline read after refresh, the case is inapplicable.
While it waits, adoption must name the requested plan without moving the
change or writing messages, and a third plan must report drift against the
latest accepted plan. An exact repeat must give back the original reply.

Version **0.17.78** pins runner **0.8.64**. Checked `session.head` replies
reject `model.default_variant` alongside `model.variant`.

`tool_routes_*` cases use `tool_routes_plan_fields` for one scripted item with
a `remote: true` tool and a second provider, `conformance-route-target`.
Supply the default catalog's independent pin, the offered schema captured at
the model boundary, target provider/body observations and native durable
admission snapshots. The checks cover refusals of malformed routing members
and marked-tool schema clashes without durable writes, the model's optional
string routing property without an enum, and one stripped dispatch with the
default pin. The probes do not cover restart recovery, a held call whose
target computer goes offline, or late results arriving from that target.
Undeclared optional groups are inapplicable, including the routed-plan admission
case, rather than missing test fixtures that change the subject's verdict.

`fork_tools_*` cases use `configure_fork_tools` to freeze one marked tool,
one listed but unmarked tool and one unlisted marked tool. Return the model
provider id so framing can be checked against `role.describe.fork_tools`.
Supply raw model requests, actual received tool bodies with attested head-route
and transport facts, the independent default pin, and native fork result text.
These cases check the two tool gates, continued fixed refusals, the eight-request
cap, frozen bytes, framing placement and ask identity. Fixtures without these
optional scenario hooks report inapplicable, never a pass. A live run checks
the fixture's provider placement; internal faulty-runner tests exercise both
placements. Head and compaction isolation remain unchanged; existing fork
cases keep checking the head-isolation observations they already cover.
The routed-fork case requires both groups and configures a routing argument
on the marked tool. It must get the fixed unavailable result without reaching
either provider; quick questions only call the item's own provider.

Version **0.17.67** pins runner **0.8.56**. Adapters declaring `send_promote`
also declare `steer` at the same level. The `send_promote_*` checks use held
tool calls, captured model requests, ordinary send receipts, named plan senders,
and `hold_retention_queue` / `release_retention_queue` to park an idle queue.
Promotion replay runs on its own state root and restarts the runner. These
observations must come from the runner and provider, never reconstructed
promotion replies. Without the group or without steer on the session's harness,
the operation must refuse `unsupported`.

Version **0.17.62** pins runner **0.8.52**. Runners declaring `plan_facts` provide
`prepare_system_text_facts` (by default sharing `prepare_system_text_default`)
and `system_text_default_observation`. The fixture installs a named system-text
item, including its facts, and the exact provider manifest tokens supplied by
the case. Capture actual `tool.catalog.facts` bytes independently of the plan in
`SystemTextDefaultObservation.provider_facts`, one entry per fetch, using `None`
for an omitted member. Never reconstruct observations from fixture inputs.
The cases check plan admission, exact forwarding for opt-in providers, omission
for legacy providers, and malformed refusal before any fetch or state write.
Runners not declaring `plan_facts` are not tested on plan facts. The host-fact
describe case validates the runner's per-harness declarations even without plans.

Version **0.17.45** pins runner **0.8.36**. Four `host_start_*` cases run only
when the live describe lists `harness.host_start` in its top-level `extensions`.
Opt-in adapters provide `host_start_model`, both original and alternate
`host_plan` fixtures, and an attested plain-scope owner from `owner_stamp`.
The cases send the real operation; they do not use `start_host_session`.
The refusal case requires `session.head` to keep the contract's empty success
answer for a never-written session: `history_version` is 0 and `last_run_state`
is absent. A new `send_id` with a different plan must then start the same session
successfully, proving that the refusal left no plan record.

Seven cleared-ride cases are skipped
unless the adapter opts in with `turn_system_cleared_supported` and the runner
explicitly lists `turn_system_cleared` in `delivery_order_modes`. Opt-in adapters
implement `configure_turn_system_cleared_route`: select a confirmed or
unconfirmed route for a new fixture, or switch an existing session's route
through its real plan path with a prompt rebuild. They observe
`ModelRequestObservation::cleared_system_text` from provider clearing markers,
not delivery modes, alongside `system_text`. The plan-note case additionally
uses `plan_notes_fixture`. The cases cover recorded cleared rides, fallback,
free-text authority, plan-note exclusion and fixed delivery classes across
route switches.

Plan sender fixtures use bare module ids. Fixtures for a person sending during
a yielded tool call (`call_yield`) grant that sender `idle_start`; those
fixtures need no runner change.
The message-mark retry case checks
refusal of changed marks and replay of identical marks. The optional
`admission_reports` describe token has no capability prerequisites.

Adapters that flatten tool-output media to text must implement the defaulted
`media_refs_tool_output_pointer` hook. It identifies only the tool output's
exact JSON pointer in each native read message. Missing references there are
accepted only when the output is byte-identical to inline; any served media
reference must match descriptors' SHA-256, byte size and kind. Outside the
identified outputs, comparisons are unchanged. The default `None` identifies
no exception and retains strict comparison everywhere.

The optional `tool_media_refs` group opts in only on `session.read` requests
with `media: "media_refs", tool_media: "refs"`. Its cases are inapplicable
without the declaration and never send the member to a non-declaring runner.
Declaring adapters supply the same output-pointer hook for blocks, ordinary
media-refs and opted-in reads; `owned-broca` output paths are recognized
directly. The kit compares owned-broca output exactly with blocks. Other
schemas must serve references matching descriptors. Missing references or
remaining omission markers for nameable media fail the opted-in check, and
the rest of each message must remain unchanged. Reads without the member
keep their previous payloads, including after an opted-in read.

Version **0.17.28** pins runner **0.8.24**. Mid-step `"live"` attaches
(including absent or null `from`) replay the current step's real durable
controls in cursor order before the display snapshot. This is required of
every `streaming` runner, without a new describe group. The typed-event
probes need `live_events`, `streaming`, queue and transcript reads; the
in-flight probe additionally needs `HoldToolCalls`. It holds a later tool
call in the same run so replay of an earlier step cannot pass as current-step
replay. Faulty fakes omit controls, include an earlier step, put controls
after the snapshot, or replay controls while idle, and fail by case name.

### Live-attach narrowings

The kit does not implement a reader and cannot observe whether its durable
tool/run state survives `display_reset`, including a leniently decoded unknown
event. There is no separate mid-step-reset case: the adapter cannot inject a
reset during a held call or observe an ongoing stream after its quiet boundary.
The attach case rejects controls re-sent after the attach snapshot's reset
within the collected stream, but does not claim to test later provider-retry
resets or reader-side retractions. Readers must preserve durable control state
before runners enable replay; older runners may still omit the running call.

Version **0.17.25** pins runner **0.8.21**. `read_display_facts_send_id` checks
the opt-in `send_ids` guarantee: exact keyed-send ids and returned unkeyed
submission ids on opted-in reads and raw history. It is not applicable without
`send_ids`; `read_display_facts_send_id_when_present` instead accepts absence
on non-declaring runners and rejects any incorrect served id. Readers rely only
on declaring runners or a present field. Default reads and message bytes stay
unchanged. The probes need `message_senders`, `read_display_facts`,
`host_history`, `delivery_order` with
`idle_start`, queue/read support, `head_sender_identities` for two distinct
module routes, and `send_fields_with_plan` for a plan granting the second module
permission to send. Missing fixtures are not applicable. Refusing optional unkeyed sends, or returning no
submission id, leaves only that exact-id subcase not applicable.

The `cache_policy` cases are N/A without the declared group and send no cache
requests to such a runner. Declaring runners are checked for plan/creating-send
decoding, exact pre-acceptance refusals, continuation and both-location refusal,
including routing-key length, printable-ASCII and string-type checks,
and actual lifetime (`ttl_ms` or `implicit`) plus warming state on step hints
where `step_events` is available. Plan cases additionally need a plan fixture.
The four `keep_warm_*` cases additionally require an idle-warming fixture:

- `keep_warm_auto_warms_idle_session`: a provider request arrives before the
  cache lifetime ends, resending the last real request's cache prefix without
  changing the transcript or counting another real step. Members outside the
  prefix, such as the output cap, may differ.
- `keep_warm_auto_stops_at_one_rewrite`: exactly one rewrite's worth of cache
  touches is sent, rejecting both early stopping and an extra warm.
- `keep_warm_auto_rearms_after_real_request`: a second kit-driven real request
  resets the exhausted budget and warming resumes with its new prefix.
- `keep_warm_off_sends_no_warms`: explicit `off` sends no idle requests.

The kit owns every real send and classifies requests received while it is idle;
adapters never label a request warm or real. `configure_keep_warm_prices`
installs the kit's cache-read/write prices and reports the rates actually used.
`advance_warm_clock` moves the scheduler clock and settles due requests in
chronological order. `keep_warm_requests` returns a cursor-based journal from
the independent scripted provider, with clock times, exact request and cache
prefix bytes, and response usage. All three hooks default to `Ok(None)` (not
applicable). Opt in only when the fixture supports idle warming; declaring
`cache_policy` alone promises admission, not provider warming support. The
fixture uses an explicit lifetime and integral prices so three cache reads cost
exactly one rewrite. The kit sets a 10 s lifetime through
`set_observed_cache_lifetime`, unless `fixture_cache_lifetime` reports the
lifetime the subject's requests already carry (for a runner whose lifetimes come
from the vendor's cache policy); the cases then size their clock steps from that
value instead. The checks allow any cadence that touches before expiry;
the recommended interval in §9.3.5 of the [runner contract](../cortexkit-role-llm-runner/CONTRACT.md)
is informative, not a mandatory schedule.

Local-time windows, the `always`/`hours` count cap, session-end stopping and real
provider cache expiry still need runner-specific tests. Controlled scheduler
time does not claim to exercise wall-clock scheduling or tool-wait warming.

`LlmRunnerSubject::cache_policy_zone()` supplies an IANA zone the runner knows,
defaulting to `Etc/UTC`; an adapter can override it. Zone knowledge is not
discoverable through the flag-only capability, so the kit uses this fixture
for hours requests instead of requiring every runner to know the same zone.
The unknown-zone refusal still uses the invented name `Example/Nowhere`.
Cache-key cases check admission and unchanged state on refusal, not the
provider's routing-hint mapping or cache hits.

The independent `history_intake` group needs only `session.head`. The intake
cases use the defaulted `begin_history_intake`, `advance_history_intake` and
`finish_history_intake` hooks to hold a growing native-history import. The
prefix and send cases require read/send/run fixture operations, check raw
history where served, and grade absent fixtures not applicable. Provider
observations establish that an accepted send starts only after all imported
entries have been stored. On runners serving `session.subscribe`, the
`history_intake_ended_event` case checks for exactly one durable completion
control with a cursor after the final import, and for a head with no intake
marker afterward. Override `history_intake_predates_ended_event` only if the
runner implements a contract older than 0.10.95. The default checks the event
without interpreting the runner's implementation version string.

For `follows_folder` (§9.37), implement `arrange_follows_folder` to give the
session a scope with an existing workdir, then arrange the requested later
epoch or leave the latest live epoch stored while the owner stops answering.
The adapter supplies and owns the directories and file, returns the exact
path named by the epoch, and can return `None` when it cannot arrange a
scenario. Leave the old directory in place for the move. For the queued
refusal, stage the new epoch so it takes effect only after the held run ends
and before the next queued run starts. Implement `follows_folder_run_workdir`
for the successful-run cases: report the directory observed at actual run
execution, independently of the configured path. The cases check the moved
and stored workdirs, unchanged earlier message identities, and direct and
queued refusal when the live path is missing or not a directory.

The folderless waiting cases use `prepare_follows_folder_empty_scope` to distinguish
a `head` scope, unknown workdir history, a previously local workdir, and a
non-head session started here without one. A blocked direct send must return
`transient` without writing or starting work. The separate idle-queue cases
require `delivery_order`: an `idle_start` send stays pending, then the original
send runs in the new directory without resubmission. Lack of ordered delivery
does not skip the direct cases. Report actual model calls with `model_invocations`.

Implement `prepare_follows_folder_epoch` to supply real owner stamps at
distinct epochs of the same scope. The kit acknowledges a move with
`session.head`, then probes from the older stamp, including with a silent scope
service and after a runner restart. The restart check uses `kill_runner` so a
shutdown flush cannot make an earlier acknowledgment look durable. The `hold_follows_folder_start`,
`await_follows_folder_start` and `release_follows_folder_start` hooks let the
kit read head after a direct or queued start checks its folder but before it
records a run. At that boundary head must wait, refuse with `transient`, or
identify the in-flight turn; it cannot report idle. With
`prepare_follows_folder_foreign`, the kit checks that a usable path carried in
from another computer cannot start work while its owner is silent. Missing
fixtures for declared `follows_folder` cases are reported as not checked.

For `billing_owner` (§9.40), `arrange_billing_scope` may restart the CortexKit
service (not the runner) to change the payer for the same scope ref. Keep the
budget peer and its observations; the kit reopens its management routes. For
`billing_owner_same` and `billing_owner_unlinked`, arrange the epoch change
without interrupting the tool call: neither change requires replacing a
linked payer. `billing_owner_queued` and `billing_owner_in_flight` hold a
provider request that does not cross the service, so it can still finish.

`billing_owner_agent`, `billing_owner_project`, `billing_owner_new_link`,
`billing_owner_returned`, and `billing_owner_changed_while_down` use
`install_card_withdrawal_budget_peer` with the billing-scope fixture. The peer
grants one paid step and keeps the next question pending on a spending card.
It advertises `budget-run-approval/v1` through the adapter. Once the payer
changes, the kit makes the answer allowing without requiring any open call
to survive. In the first three cases, the runner may recheck the same question
but must not send another provider request, keep a grant from a recheck, or
rewrite finished history; it releases the original hold with `ended_run_id`.
If the adapter can't combine the two fixtures, these five cases are not
applicable.

Version **0.17.19** pins `cortexkit-role-llm-runner =0.8.15`. The independent
`media_refs_*` cases use the defaulted `media_tool_result` fixture and check
media references, unchanged large inline payloads, descriptor identities, and
raw history where served. The `plan_notes_*` cases use the defaulted
`plan_notes_fixture` hook: configure a stable prefix, initial plan offering the
removed tool, and a pending plan removing that tool and changing system text.
Observe note text at the model endpoint through `model_requests`, and calls at
the tool provider, never reconstructed from the fixture or management replies.
Absent optional fixtures are graded not applicable, not passed. Faulty fake
runners exercise every new check, including replacing the short system note
with the entire new system text.

Version **0.17.42** pins `cortexkit-role-llm-runner =0.8.34` for carried-agent
attribution checks. With `notice_with_speaks_for`,
`notice_with_speaks_for_served` checks named and unnamed agent notices plus a
named non-notice brief across entry surfaces; `notice_with_speaks_for_retry`
checks changed, added and removed names and exact replay without writes.
Without the group, `message_marks_both_refused` still requires refusal naming
`notice`, and `notice_with_speaks_for_name_undeclared` requires refusal naming
`speaks_for.name`. All use a scope-owner route and need `message_marks`, `queue`
and `transcript_reads`; the served case additionally needs `read_display_facts`,
`history_display` and `host_history`. Each new check has an intentionally
incorrect fake rejected by the check's name. Compaction-provider and
compaction-runner protocol checks remain outside this kit.

Version **0.17.31** pins `cortexkit-role-llm-runner =0.8.27`. The six
`notice_keep_*` cases check owner acceptance and read/history/display marks,
required `notice`, non-owner refusal before writes, undeclared refusal even for
false, false-as-absent, and refusal of kept tool-result rides naming `delivery`.
Only the undeclared probe applies without `notice_keep`; it is inapplicable
when the group is declared. The owner-only probe needs the optional
`scoped_session_start_stamps` hook, which supplies a non-owner carrier and the
scope owner under the same plain scope; without it the probe is inapplicable. A subject
declaring `notice_keep` supplies an owner stamp on a real scope owned by that
principal. Entry-surface probes need `host_history`, and the ride-refusal probe
needs `delivery_order`; all need `queue` and `transcript_reads`. Roll out runners
and providers that decode `keep` before core sends it; core sends it only to
runners declaring `notice_keep`.

Version **0.17.14** pins `cortexkit-role-llm-runner =0.8.12` and adds
`message_marks_served`, `message_marks_both_refused`, and
`message_marks_speaks_for_owner_only`. All three require `message_marks`; only
the owner-only case needs the optional non-owner carrier route hook.

The served-marks case also needs `read_display_facts`, `history_display`,
`host_history`, `queue` and `transcript_reads`; both refusal cases need `queue`
and `transcript_reads`. A subject declaring `message_marks` supplies an
`owner_stamp()` on a real scoped route owned by that principal. The owner-only
case uses `send_fields_with_plan` to grant the carrier an `idle_start` send when
`delivery_order` is declared; that hook is already required by `delivery_order`.

Version **0.17.13** pins `cortexkit-role-llm-runner =0.8.11`. The six
`notices_*` cases are inapplicable without `notices`; they check
entry-free delivery, unchanged host output, exact reader/display facts and
live events, provider append bytes and the tool-result-only authority rule.
Facts include the carrying `call_key` and `delivered_as: "tool_result"`;
delivery events include the notice text. The sender-binding case also checks
raw read entries when `read_display_facts` is declared.
Adapters implement `notices_stored_output` by reading native storage
independently of runner reads, returning `(mid, part, call_key, output)`.
They record actual provider texts in `ModelRequestObservation.rendered`
and all system/developer texts in `system_text: Some(...)`. An unobserved
authority list (`None`) cannot pass the authority check. These checks use
held scripted tool calls, never inferred delivery or provider configuration.

The `head_selection_*` cases check inherited plan tiers, explicit send-tier
overrides, immediate head visibility, that the head choice stays unchanged
when an unsupported model or tier is refused, and unchanged refreshes after
host-side switches. These refresh-based cases require both `plans` and
`session_change`. Implement
`head_selection_models(session)` with a selectable model and an unavailable
one; the selectable route supports fast but not ultrafast when `service_tier`
is declared. With a missing group or model-fixture hook, the report marks
each affected case `Inapplicable` with its name and reason, never passed.
The ordering case also uses `switch_head_model`, whose default is unsupported.

The head-selection cases do not yet check:

- which model a run actually used;
- that a creating send's `plan.model` drives its first run;
- that a send's own model selection overrides the recorded selection.

Version **0.17.10** pins `cortexkit-role-llm-runner =0.8.8`, adding opt-in sender
attribution checks and deliberately faulty relay implementations.
The role remains
`llm-runner/v1` after the breaking 0.8 release. The runner's
[CONTRACT.md](../cortexkit-role-llm-runner/CONTRACT.md) is normative; the public
`CASES` registry names every executable case, its requirements and what it
checks.

The suite drives a **real runner** over its actual management route, through
its `cortexkit-role-harness` adapter, with a scripted model and tool provider.
The in-process fake under `tests/fake` tests the suite itself, never a runner's
production compliance. A production runner uses this crate as a dev-dependency.

### First-send plan retries

- `send_id_retry_first_send_sparse_plan` and
  `send_id_retry_first_send_explicit_plan_model` repeat the exact first-send
  parameters without waiting or reading the transcript.
- The corresponding `_settled` cases repeat the send after `run.result` shows
  that the run ended, still without reading the transcript.
- The corresponding `_written_once` cases retry before and after the run ends
  and check that the prompt was written once and no second run started.
- `send_id_reuse_first_send_changed_plan_model` requires `send_id_reuse` when
  the same key is used with a different selectable model.

These cases use `mid_run_model_fixture` or `head_selection_models` on a runner
declaring `head_selection`. The first send's plan contains only `model`; the
explicit cases add one variant or tier supplied by the fixture. The changed
case needs two selectable models from `mid_run_model_fixture`. Missing fixtures
are reported as inapplicable. When the adapter captures model requests, the
identical-retry cases also check that the retries make no second model request.

### Call-fixed tag reads

The `tag_read_*` cases resolve a person's multi-part message with its app id,
retain that answer after a cut or a number-reusing undo, and check foreign
calls, unseen tags, non-owner routes and undeclared selectors by refusal name.
The unseen-tag probe checks both an unassigned number and a number assigned
only after the citing call. Cases use `run.tool_calls` to obtain real keys.
Only the undeclared probe applies without `tag_read`.

The history case captures a tag before a compaction cut hides its entry from
the citing request. The runner must resolve the tag with `window: "history"`
and return `unknown_tag` with `window: "request"` or no window. The case is
inapplicable unless the adapter can observe the tag and produce the cut.
Without `tag_read_history`, the runner must refuse either explicit value with
`invalid_params` naming `window`.

`seed_tag_read_person` seeds a host-typed entry, not a module send, and defaults
to unsupported. `shown_part_number` observes actual model-visible numbers,
never numbers reconstructed from ordinals. Cut and undo probes use the existing
native fixture hooks and are inapplicable when those hooks cannot produce the
required cut or number reuse. A declaring adapter supplies an owner stamp with
a daemon-attested plain session scope. Display facts are always on in tag answers.

## Changes from 0.16

- Remove compaction-provider/v1 fixtures, dependency and cases: Setup, descent,
  notices, views, due/pending promises, rides, ceiling-provider handling,
  checkpoint anchors and copied-checkpoint fork detection.
- Remove the tags/resolve and model-view cases and their adapter hooks.
  Compaction-runner conformance belongs to the compaction protocol's kit,
  not this one.
- Count active-path host records (excluding markers) from 1 under
  [compaction W4.1/W4.2](../cortexkit-role-compaction/CONTRACT.md#w4-the-neutral-part-model) and read the whole active path,
  including entries below native host markers. Zero is an alias for the
  first entry, not a distinct ordinal.
- Replace lineage-bound reads with required `history_version` and
  `incarnation` cache identity on heads and pages. Stale after-mid cursors
  fail `history_changed`.
- Keep no-provider archive pruning, with served part keys. Provider-enrolled
  sessions cannot prune until the compaction contract defines acceptance;
  the former Setup ready.accepts permission and post-prune Setup/view tests
  are gone.
- Add run-fixed routing-decision, route-bound user-command, both send-status
  names, and the 64 KiB tool-result replacement checks.

## Running the suite

Implement `LlmRunnerSubject` and its harness/route associated types. Then call
`run_suite(&subject, empty_work_directory)` or `run_suite_with` with progress
options. The directory must be empty. The suite owns a crash driver and
records which advertised kill points were actually reached.

For a test of one area, `SuiteOptions::only` chooses the cases by name, and the
others cost nothing. The verdict of such a run is never a pass, so assert on the
outcome of each case and keep one whole run beside it.

The report has a named outcome for every case. Missing capability requirements
are skipped; an unsupported optional fixture is not applicable by name, never
passed. A simulated kill does not satisfy the suite's real-process-kill
requirement. Do not infer success only from the absence of an individual case
failure: inspect the report's verdict and kill ledger too.

A case that is skipped although no capability is missing lacks a fixture of the
adapter. The verdict is no full pass then and names the case, for example
`fixture_for:rich_ui_stamp_head_at_cursor` in its `not run` list
(`Capability::CaseFixture`).

The runner adapter supplies:

- attested owner and stranger route identities and one route per session;
- scripted model turns and exact provider tool answers, with held-call
  release/count observations kept outside the runner's process and stores;
- runner-owned send/plan fields, serializer-profile decoding, and native part
  replacement where a case requires it;
- the real persistence and restart path, never a test-only acknowledgement
  standing in for a durable write;
- optional native-history, marker, revert, retention-clock and pruning hooks
  only when the host can really create those situations.

Observe model requests at the model endpoint and provider calls at the
provider. Never rebuild expected observations from the runner's configuration
or its management replies. Native body decoding belongs to the adapter;
opaque part keys come from the served envelope, not a reader's invented index.

## Structured reasons for a refused send (`causes`)

`causes_refused_send` applies only when `role.describe` declares `causes`
(contract §6.1.3). The adapter's `causes_refusal_routes` opens the real routes
for a send the runner will refuse before starting work, for example because
its model is unavailable. The same send is refused on both routes. On the route
that names `causes/v1`, the first `detail.causes` entry explicitly names
`llm-runner` and matches its published list. The outer code and message match
the control route, which may also carry causes.

## Spending limits without a person waiting (`on_spend_limit`)

Contract §9.33 lets a `session.send` carry `on_spend_limit: "refuse"` so that a
run nobody waits for ends at a person's spending limit instead of pausing on a
card. Five cases check it; all five are not applicable (`Inapplicable`) when
the runner does not declare `on_spend_limit`:

- `on_spend_limit_refuse_before_start`: with the limit already reached before
  the first model step, either `session.send` refuses `spend_limit_reached`
  with the `budget/v1` limit detail and stores nothing, or the accepted send
  ends `not_delivered` with reason `spend_limit_reached` and its run ends
  `error` with that code and detail without a model step. It never pauses.
- `on_spend_limit_refuse_mid_run`: when the limit is reached after the first
  step's tool results, the run ends `error` with `provider_code:
  "spend_limit_reached"`, that limit in `error.detail` and no `cause`. The
  tool result stays in the transcript and no further model request is made.
- `on_spend_limit_absent_pauses`: without `on_spend_limit`, a spending limit
  before the first model step still pauses the run (`state: "paused"`,
  `reason: "spend_limit"`, matching `spend_limit` detail on `run.result`,
  `session.head.last_run_spend_limit` and `run.status` where `run_status` is
  declared).
- `on_spend_limit_send_id_reuse`: re-sending a `send_id` with another
  `on_spend_limit` refuses `send_id_reuse` naming `on_spend_limit` and writes
  nothing; absent and `"wait"` are interchangeable on retries in both
  directions. Needs no spending-limit hook.
- `on_spend_limit_invalid_refused`: `null`, an unknown word or a non-string
  `on_spend_limit` refuses `invalid_params` naming `on_spend_limit`, writing
  nothing and starting no model step. Needs no spending-limit hook.

The first three cases need the new optional hook
`LlmRunnerSubject::prepare_spend_limit(session, point, limit)`, where `point`
is a `SpendLimitPoint` (`BeforeFirstStep` or `AfterToolResults`) and `limit` is
a `budget/v1` `SpendLimit` JSON object. The adapter arranges for the runner's
real spending checks (routing's `spend_limit_reached` answer or a `budget/v1`
`refuse` verdict) to refuse from `point` onwards, carrying `limit` in
`detail.limit` (routing) or `limit` (budget verdict). Earlier checks must pass
normally, especially for `AfterToolResults` so the first model step and its
tools finish first. The hook must drive the real path and must not decide for
the runner whether a card is filed or the run pauses. Its default returns
`false`, which makes the three spending-limit cases `Inapplicable`; `false`
from an override does the same.

## A person's no to a spending card

The five `spend_declined_*` cases do not require `on_spend_limit` and never
send that member. To opt in before these checks become the default in a later
kit version, add the harness-only `Capability::SpendDeclined` to the adapter's
`capabilities()`; do not add a word to `role.describe`.

| Case | What it checks |
| --- | --- |
| `spend_declined_first_step` | A pending card is rechecked with the same spending request ID. A no ends the run with the owner's limit, no usage, and no further spending check or model request. |
| `spend_declined_receipt` | A send declined before handoff stays `not_delivered` with the same detail on status and replay, including after an orderly harness restart. If its words were in the chat already, its receipt stays as it was and the run says `nothing_ran`. |
| `spend_declined_mid_run` | A no to the second step preserves the first step and its tool result. A runner with `run_usage` reports usage even for a response with zero tokens. |
| `spend_declined_next_send` | The next queued send starts and asks about its own spending under a fresh request ID. |
| `spend_declined_other_key` | A no on the present key's own limit does not send routing another search for a key. This case also needs `other_key_at_limit`. |

Wire `install_card_withdrawal_budget_peer` for the live cases and drive
`SpendingKeyProbe::Declined` for the routing case. Use the runner's ordinary
card rechecks and forward actual budget requests to the scripted owner; the
case, not the adapter, answers the card.

## Tool withdrawal on cancellation (`run_cancel`)

The cancellation cases reuse `install_call_yield` and `observe_call_yield`
to capture the dispatched call's key and the provider's `tool.withdraw`
requests. For these cases, wire `tool.withdraw` on the same scripted provider
and retain every withdrawal it receives for the session. The `held_calls`
cases also use `install_held_reply`: a person's stop withdraws `consent`, and
`run_cancel_withdraw_waiting_background_call` checks that it also withdraws a
call held as `running` when the run is still waiting for its result.

`run_cancel_withdraw_leaves_background_call` needs `call_yield`. A person's
steer triggers a yield, and the provider answers with `held` set to `running`
and `yielded: true`. The adapter holds and observes the next model step so
the kit can cancel after the call has closed but before the run ends. This
time the call must not be withdrawn. The `session.stop_all` case needs
`stop_all` and sends no reason in the request.

The retry case uses `reject_tool_withdraw_reason` to make the same provider
refuse `arguments.reason` on the first withdrawal. The kit expects one retry
that removes only the reason, and checks that the run ends cancelled.

Override `run_cancel_predates_person_stopped` only if the runner implements a
contract older than 0.10.120. This skips the checks requiring the new reason
to reach the provider or be retried on refusal. The absent-reason,
unknown-reason and handed-back call checks still run with their usual
prerequisites. The kit does not interpret the runner's implementation version
string.

## Spending card withdrawal (`card_withdrawal`)

Declare `Capability::CardWithdrawal` when the runner advertises
`card_withdrawal` ([runner contract §6.2](../cortexkit-role-llm-runner/CONTRACT.md#62-run_cancel-runcancel)).
Without the group, the seven cases report N/A.

- `card_withdrawal_budget`: cancel acknowledges and ends the paused run even
  while the owner has not answered withdrawal. `budget.withdraw` must name
  the card's `request_id`; a release cannot take back this first, holdless card.
- `card_withdrawal_routing`: cancel cleans up the admission that filed the card
  via `route.account_release`.
- `card_withdrawal_retry`: an unreadable reply is retried under the same ID;
  a readable reply stops retries.
- `card_withdrawal_restart`: the runner is cut after the terminal event is
  published but before withdrawal is sent. Recovery on the same state root
  withdraws the card without another cancel.
- `card_withdrawal_late_yes`: `withdrawn: false` is a readable answer and
  does not lead to another verdict. Separately, an already in-flight verdict
  that arrives as `allow` after cancellation must have its hold released.
  Neither result starts a model step or a tool in the ended run.
- `card_withdrawal_next_run`: the owner can start another run on a different
  model while the old withdrawal has no answer. Its spending question uses
  a fresh ID.
- `card_withdrawal_interrupt`: `delivery: "interrupt"` also ends the pause
  and withdraws its card.

Implement `install_card_withdrawal_budget_peer` to direct real runner-owned
spending requests to `CardWithdrawalBudgetPeer::request`. Advertise
`budget/v1`, `budget-card-wait/v1` and `budget-unpriced/v1` on the fake owner.
Forward raw replies unchanged, including the deliberately unreadable one.
The peer can hold one response while answering other requests; keep normal
approval rechecks enabled so the kit can hold a verdict across cancel. Keep
the peer installed across restart. The default returns `Ok(false)`, reporting
the missing budget fixture rather than passing its cases.

The routing case reuses `routed_account_fixture`, `install_routing_peer` and
`routing_peer_error_replies`; preserve the authenticated caller and emit the
scripted spending refusal as an ERROR. The late-answer case uses the existing
model and tool counters, and the next-run case uses `model_requests` and
changes the model with `switch_head_model`, or through `session.refresh` with the
first model of `head_selection_models` when the host can't switch. For the restart case, declare `CARD_WITHDRAWAL_CUT` through
`Harness::declared_points` and implement it with `kill_at` and `restart`. Without
that cut (or without a way to select the second model), the respective case
reports N/A. No case orders the cancel reply against the withdrawal request.

## End-of-turn reminders (`answer_check`)

Declare `Capability::AnswerCheck` when the runner advertises `answer_check`
([runner contract §9.42](../cortexkit-role-llm-runner/CONTRACT.md#942-answer_check-one-reminder-when-a-persons-message-got-no-answer)).
The kit uses the usual scripted tool (`conformance_echo`) as the answer tool.

- `answer_check_reminds_once`: one stored host note and one extra request in the same still-active run. The final reply comes from the extra request.
- `answer_check_answered`: a successful answer-tool call suppresses the reminder.
- `answer_check_failed_call_is_no_answer`: a failed result and a pre-dispatch denial both leave the message unanswered.
- `answer_check_message_during_the_last_reply`: a reply already in flight cannot answer a new steer, even if it emits an answer call.
- `answer_check_result_after_message`: a successful result delivered late does not answer a message the call never saw.
- `answer_check_only_a_persons_message_counts`: notices, `speaks_for` messages and unmarked senders do not trigger the check.
- `answer_check_waiting_message_goes_first`: a waiting steer is delivered before the runner considers reminding.
- `answer_check_never_waits`: a refusing or silent budget owner cannot make the extra step file a card, pause or expose `awaits`.
- `answer_check_not_for_other_endings_structured`: a structured-output run does not get a reminder.
- `answer_check_not_for_other_endings_step_limit`: a run ended by the step limit does not get a reminder.
- `answer_check_not_for_other_endings_cancelled`: a cancelled run does not get a reminder.
- `answer_check_not_for_other_endings_fork`: a side question does not get a reminder.
- `answer_check_restart`: cuts on either side of the reminder write leave one stored reminder and one extra request after recovery.
- `answer_check_restart_after_failure`: recovery after the extra step's recorded failure completes without another request.
- `answer_check_keeps_its_bytes`: later requests carry the same reminder at the same place.
- `answer_check_refuses_wrong_plans`: malformed members are refused by field without admission writes.
- `answer_check_undeclared_plan_refused`: a valid member is also refused by field without writes when the runner declares plans but not this group.
- `answer_check_no_tool_no_check`: the named tool must actually be offered.
- `answer_check_extra_step_fails_before_output`: a failed extra step ends `completed` without `awaits` and leaves the reminder in history.

Supply `send_fields_with_plan` that merges the case's members verbatim with a
plan offering the scripted tool. The kit marks the module named by the owner
route's authenticated principal as a person where needed; supply a plain scope owner (directly or through
`scoped_session_start_stamps`) for the `speaks_for` probe. For plan refusals,
`call_yield_admission_state` supplies the independent before/after snapshot.

Declare `RenderedModelInput` and record `model_requests` in ingress order,
outside the runner, keeping the received text and tool results, including
native call ids. Where model input has no error bit, expose the stored bit
through `stored_tool_result_is_error` instead. For the side question, also
capture `raw_model_requests` with fork ids. Use the existing denial, tool-error,
held-call and model-failure fixtures; the extra-step failure script keeps
returning a provider error through ordinary retries and emits no output.

Use `hold_model_request` to arm a hold before the first send by the request's
one-based ingress number; report receipt and release through `await_model_step`
and `release_model_step`. The kit checks live run ordering and reads `run.status`
while the extra request is held. Where `step_events` is declared, it checks
published `step.finished.v1` using `step_event_observation`. To check the
reminder's authority, report whether the route supports turn-scoped system text
directly after an assistant reply via `answer_check_system_after_reply`, and
capture actual system/developer texts in `model_requests`.

Reuse `install_card_withdrawal_budget_peer` for `answer_check_never_waits`.
Forward real verdicts to the scripted owner: it allows the first step, then
refuses the extra step or leaves its question unanswered. The fixture does not
decide whether the runner waits or opens a card.

For recovery, declare `ANSWER_CHECK_AFTER_END` just after storing the model's
end, `ANSWER_CHECK_AFTER_REMINDER` after committing the reminder and its once
flag but before dispatch, and `ANSWER_CHECK_AFTER_FAILURE` after recording the
extra step's exhausted failure but before sealing the run. Arm through
`kill_at`, restart on the same state root, and preserve the model request log
outside it. Unavailable fixtures and required groups leave their cases N/A.

## Waiting for an account (`wait_for_account`)

Contract §9.35 lets an app add `wait_for_account: true` to `session.send` so
the runner keeps a person's words when no account can take them and sends
them by itself once an account can. Twelve cases check it; all twelve are not
applicable (`Inapplicable`) when the runner does not declare `wait_for_account`
(also `Capability::WaitForAccount`):

- `wait_for_account_pending_awaits`: `session.send` answers `pending` with
  `send_awaits` matching the armed cause from the first answer on, and keeps
  answering that on status and repeat reads. Checked for every cause from
  `AccountWaitCause`'s waiting variants that the adapter can arrange.
- `wait_for_account_head_waiting_send`: with two `wait_for_account` sends
  waiting, `session.head.waiting_send` names the oldest one's `send_id` and
  carries the same `awaits` as its `send_awaits`; after the account frees and
  both run, `waiting_send` is absent.
- `wait_for_account_delivered_once`: the message makes no model request while
  the account is limited, goes out exactly once by itself when the account
  becomes free (no new `session.send` from the kit), and extra resends don't
  start another run.
- `wait_for_account_repeat_keeps_first_decision`: a repeat of an accepted
  `send_id` without or with the member answers the first send's state, keeps
  the stored member (and its `send_awaits` while pending) and never starts a
  second run — never `send_id_reuse`. Checked in both directions, while
  pending and after delivery.
- `wait_for_account_repeat_after_refusal`: a send refused without the member
  writes nothing, runs no model step and answers `unknown_send` on
  `session.send_status` where declared; repeating the same `send_id` and body
  with `wait_for_account: true` is accepted `pending` and later runs once.
- `wait_for_account_order`: a later send without the member is accepted
  `pending` behind the waiting send (not refused for the account), does not
  overtake it, and when its turn comes is judged by its own member: a staged
  pre-step refusal of its own run ends it `not_delivered` with `start_refused`
  and the staged run error, never left `pending`.
- `wait_for_account_absent_refuses`: with nothing waiting ahead, a send
  without the member is refused with the refusal code the adapter reports for
  that state and writes nothing.
- `wait_for_account_final_refusals`: `model_unknown`, `provider_not_signed_in`
  and `account_selection_final` refuse a send carrying `wait_for_account: true`
  with that code and `ModelUnavailableDetail` where the code is
  `model_unknown` or `provider_not_signed_in`, storing nothing and running no
  model step. Where an adapter also supports arming a prior account wait and
  switching it to a final cause, the waiting send ends `not_delivered` with
  `start_refused` and a non-wait `provider_code` on its error run.
- `wait_for_account_invalid_refused`: `wait_for_account` `false`, `null`,
  strings, numbers, arrays and objects each refuse `invalid_params` naming
  `wait_for_account`; `wait_for_account: true` with omitted or `null` `send_id`
  refuses `invalid_params` naming `send_id`. Nothing is written or run. Needs
  no account-wait hook.
- `wait_for_account_retract`: with `retract` also declared, the waiting send's
  `submission_id` is withdrawn by `session.retract` to `retracted`, leaves
  `waiting_send` and answers `send_retracted` on re-send; it never goes out
  after release. `Inapplicable` without `retract`.
- `wait_for_account_expires_at_ms`: on a `delivery_order` `idle_start` list
  (`expires_at_ms` is only legal beside a list, §9.7), a waiting send still
  ends `expired` at its deadline, leaves `waiting_send` and never goes out
  when the account later frees. `Inapplicable` without `delivery_order` and
  `idle_start` declared, `Capability::RetentionClock`, a non-`None`
  `delivery_clock_now_ms`, or `prepare_account_wait`.
- `wait_for_account_session_hold`: with `session_hold` also declared, a
  `wait_for_account` send is accepted `pending` on a held chat and stays
  `pending` without a model request even after the account becomes free; after
  `session.hold` lifts it goes out once. `waiting_send` is absent during the hold and
  back afterwards with the same `since_ms`. `Inapplicable` without `session_hold`.

Cases needing an account or final admission state call two optional hooks on
`LlmRunnerSubject`:

- `prepare_account_wait(session, cause)` takes an `AccountWaitCause`
  (exported at the crate root, `Copy`): `AccountLimit { next_ms }`,
  `AccountFree`, `ConcurrencyFull { next_ms }`, `RoutingHold { next_ms }`,
  `SignInEnded` for causes that can wait, and `ModelUnknown`,
  `ProviderNotSignedIn`, `RoutingFinal` for causes waiting cannot change.
  Return `Ok(Some(code))` once the state applies to `session` now, including
  to sends already waiting for an account on it, where `code` is the
  `session.send` refusal code a send without `wait_for_account` gets when its
  turn is due (`account_limit_exhausted`, `account_selection_refused` or
  `concurrency_full` for waiting causes; `model_unknown`,
  `provider_not_signed_in` or `account_selection_final` for the matching
  final cause). Return `Ok(None)` if you cannot arrange `cause` or cannot
  apply it to sends already waiting. The state holds until
  `release_account_wait` or the next `prepare_account_wait` on that session
  (drive `next_ms` through routing's reset time; the hook does not expire on
  wall clock by itself). Default `Ok(None)`.
- `release_account_wait(session)` lifts that state so an account can take the
  next request now (send routing a change notification if the runner waits
  for one to recheck). Return `Ok(true)` once lifted; the runner then moves on
  by itself without another `session.send` from the kit. Default `Ok(false)`.

Both hooks must drive the runner's real routing, account-selection or sign-in
path and must not synthesize management replies. Any case needing one of these
hooks is `Inapplicable` when it returns the default. `wait_for_account_order`
also calls `hold_next_model_step` (`Inapplicable` on `NO_MODEL_HOLD`) and
`stage_start_refusal` (checks FIFO order with a narrowing note if the adapter
returns `None` or cannot hold a model step).

## New named cases

| Case | What an incorrect runner must not do |
|---|---|
| `wait_for_account_pending_awaits` | Refuse a `wait_for_account: true` send over a supported account wait, omit or misname `send_awaits`, or show it only on later answers. |
| `wait_for_account_head_waiting_send` | Omit `waiting_send`, name a newer send rather than the oldest, put different `awaits` from `send_awaits`, or keep it after the send ran. |
| `wait_for_account_delivered_once` | Send while the account is still limited, fail to send by itself once free, or deliver or run it twice. |
| `wait_for_account_repeat_keeps_first_decision` | Refuse a repeat of an accepted `send_id` as `send_id_reuse` because `wait_for_account` differs, drop the stored member on repeat, or start a second run. |
| `wait_for_account_repeat_after_refusal` | Store a refused send, refuse its later repeat with `wait_for_account: true` because of that refusal, or deliver it more than once. |
| `wait_for_account_order` | Refuse a plain send for the account while queued behind an account-waiting send, let it overtake, or keep it waiting past its own run's refusal. |
| `wait_for_account_absent_refuses` | Accept or queue a due send without `wait_for_account` over an account limit, answer with another code, or write anything for it. |
| `wait_for_account_final_refusals` | Accept or keep waiting on `model_unknown`, `provider_not_signed_in` or `account_selection_final` with the member, or end a turned-final wait without `start_refused` and its run error. |
| `wait_for_account_invalid_refused` | Accept `wait_for_account` as `false`, `null` or another non-`true` value, accept `wait_for_account: true` without `send_id`, or misname the refused field. |
| `wait_for_account_retract` | Refuse to withdraw a waiting `wait_for_account` send, leave it on `waiting_send`, resend it, or deliver it once the account frees. |
| `wait_for_account_expires_at_ms` | Let `wait_for_account` override the sender's `expires_at_ms` so the send runs after its deadline or when the account later frees. |
| `wait_for_account_session_hold` | Start a `wait_for_account` send's turn while `session_hold` is on, even after its account became free. |
| `compaction_add_takes_effect_next_run` | Refuse addition of the adapter's valid compaction item, apply it before the next run, or fail to report its generation and manifest digest applied after that run. |
| `compaction_remove_is_refused` | Accept removal, refuse with anything other than `invalid_params` at `plan.compaction_item`, or change the baseline or head on refusal. |
| `compaction_switch_accept_or_refuse` | Refuse a valid item switch with anything other than `invalid_params` at `plan.compaction_item`, write on refusal, or fail to apply an accepted switch at the next run. Applied-view retention is not observable here. |
| `live_attach_replays_step_controls` | Omit current-step controls, change their cursors/order, replay an earlier step, or send controls after the display snapshot while a tool call is held. |
| `live_attach_idle_unchanged` | Replay any control event on an idle `"live"`, absent-from or null-from attach. |
| `cache_policy_plan_key_accepted` | Reject a valid plan cache key, including the 1- and 128-byte boundaries. |
| `cache_policy_send_key_accepted` | Reject a valid planless creating-send cache key, including the length boundaries. |
| `cache_policy_plan_key_empty_refused` | Accept an empty key, name any field other than `plan.cache.key`, or write before refusal. |
| `cache_policy_send_key_empty_refused` | Accept an empty key, name any field other than `cache.key`, or write before refusal. |
| `cache_policy_plan_key_oversized_refused` | Accept a 129-byte plan key or lose its exact pre-acceptance refusal field. |
| `cache_policy_send_key_oversized_refused` | Accept a 129-byte creating-send key or lose its exact pre-acceptance refusal field. |
| `cache_policy_plan_key_space_refused` | Accept a plan key containing a space or lose its exact pre-acceptance refusal field. |
| `cache_policy_send_key_space_refused` | Accept a creating-send key containing a space or lose its exact pre-acceptance refusal field. |
| `cache_policy_plan_key_control_refused` | Accept a plan key containing controls, DEL or non-ASCII bytes, or misname its refusal field. |
| `cache_policy_send_key_control_refused` | Accept a creating-send key containing controls, DEL or non-ASCII bytes, or misname its refusal field. |
| `cache_policy_plan_key_non_string_refused` | Accept a non-string plan key (including null) or lose its exact pre-acceptance refusal field. |
| `cache_policy_send_key_non_string_refused` | Accept a non-string creating-send key (including null) or lose its exact pre-acceptance refusal field. |
| `history_version_on_read_pages` | Omit the rewrite version from a read page. |
| `stale_read_cursor_history_changed` | Answer a stale after-mid cursor instead of refusing `history_changed`. |
| `read_from_ordinal_zero` | Skip the first entry when the request starts at zero. |
| `incarnation_on_every_page` | Omit the required session-record identity or disagree with the head's cache pair. |
| `read_below_host_marker` | Hide or renumber entries from reads when a native marker is written. |
| `route_decision_id_fixed_per_run` | Accept a joining send with another decision id. |
| `user_commands_without_session_ref` | Require a session selector in either route-bound command operation. |
| `send_status_both_names` | Serve only one of the canonical and compatibility operation names. |
| `archive_pruning_part_keys` | Name a pruned part absent from its entry's served keys. |
| `archive_pruning_provider_blocks_pruning` | Prune a plan with a compaction provider before acceptance is specified. |
| `tool_result_too_large_is_error` | Under the earlier rule (`tool_result_cut` undeclared): cut provider output short or lose the synthetic reason, measured bytes, limit or discard text. Inapplicable to a runner declaring `tool_result_cut`. |
| `tool_result_too_large_not_repeated` | Dispatch an oversized-result call again, under either size rule. |
| `tool_result_cut_over_bytes` | Keep more or less than the first 51,200 bytes of a one-line result one byte over, store anything but the kept text, at most two line-break bytes of the runner's join, the note's own `\n` and exactly the note, misrecord `lines_omitted`/`bytes_omitted`, or omit the display tool result's `cut`. |
| `tool_result_cut_note_starts_its_line` | Store the note part of that cut without its leading `\n`, or as anything but that `\n` and exactly the note. |
| `tool_result_cut_over_lines` | Keep anything but the first 2,000 CRLF lines of a 2,001-line result (counting a `\r` as a line end or splitting a CRLF pair), change the note, or misrecord the counts. |
| `tool_result_cut_error_keeps_code` | Turn a cut `tool-result/v1` error reply into a success or lose its `errorCode`. |
| `tool_result_cut_refusal` | Replace a cut refusal's code with `tool_result_too_large`, keep anything but its first 51,200 bytes, or put the note anywhere but on its own line after them. Inapplicable to a runner declaring `tool_result_host_limit`. |
| `tool_result_cut_host_legacy_error` | Under `tool_result_host_limit`: leave a legacy failed body over the host's limit but within the shared limits whole, keep anything but what `cut_legacy_for_host` keeps, change the note or the counts, or turn it into a success. |
| `tool_result_cut_host_refusal_rendered` | Under `tool_result_host_limit`: cut a refusal's plain message to the host's limit while handing the host a longer rendering, store anything but the message `cut_refusal_for_host_rendered` gives with the adapter's rendering, or misrecord the counts. |
| `output_refs_without_compaction_unknown_tag` | Resolve a reply reference without `plan.compaction_item`, change its `unresolved` / `unknown_tag` record after another tool output, or serve content for it instead of `unknown_ref`. |
| `scoped_session_start_owner_only` | Admit a non-owner carrier's session-creating send under a plain scope, or show a visible session after refusing `scope_owner_mismatch`: the owner must see an empty read and head, and no ready baseline. |
| `display_without_limits_is_whole` | Cut arguments or a kept non-error tool result without requested limits; the fixture exceeds the app's 16,384-byte result bound but stays below the pre-render provider acceptance limit. Error-result truncation is not exercised. |
| `read_display_facts_created_at` | Omit or change a recorded host creation time, substitute `written_at` or `completed_at`, or expose it without the opt-in. |
| `read_display_facts_display_reasoning_opt_in` | Serve `display_reasoning` on a default `session.read` without `include_display_facts`, or on raw `session.history`. |
| `read_display_facts_display_reasoning_reply_only` | Serve `display_reasoning` on a non-reply entry (user, tool or system role). |
| `read_display_facts_display_reasoning_non_empty` | Serve a `display_reasoning` block with empty `text`. Inapplicable when no blocks are served. |
| `read_display_facts_display_reasoning_part_key` | Use a stored part key or a bare number as `display_reasoning` `part`. Inapplicable when no blocks are served or stored keys are unknown. |
| `read_display_facts_display_reasoning_unique_part` | Repeat a `part` key inside `display_reasoning`. Inapplicable when no blocks are served. |
| `read_display_facts_display_reasoning_before_order` | Let `display_reasoning` `before` fall between two blocks. Inapplicable when no blocks are served. |
| `read_display_facts_display_reasoning_before_bound` | Serve `before` past the stored part count when `part_keys` or `part_digests` is served. Inapplicable when no blocks or no keys are served. |
| `read_display_facts_display_reasoning_projection` | Put a block in the wrong place on a `session.history` display row (or omit it), disagreeing with `project_with_facts` with `ProjectionFacts::with_display_reasoning` of the raw or read entry, without limits or with `APP_LIMITS`. Inapplicable when no blocks are served. |
| `read_display_facts_display_reasoning_identity` | Change `message` bytes, `digest`, `part_digests`, `part_keys` or `history_version` between default and opted-in reads when `display_reasoning` is served. Inapplicable when no blocks are served. |
| `read_display_facts_live_id` | Serve a malformed `live_id`, a stored `mid` as one, the same one on two messages, one that a later read loses, or any without declaring `live_ids`. A runner that serves none passes. |
| `read_display_facts_joined_sends` | Serve a `joined_sends` list that breaks a rule of `CONTRACT.md` §4.2 (`ReadMessage::check_joined_sends`), or any without declaring `message_senders`. A runner that serves none passes. Inapplicable when a list is served and the adapter names no shared serializer profile, because the ranges need the texts of the parts. |
| `read_display_facts_live_id_and_joined_sends_on_rows` | Serve a display row whose `live_id` or `joined_sends` differ from the opted-in read entry, or that doesn't hold the words of every item, or serve either member on raw `session.history`. |
| `session_retention_release_expect_current` | On a runner declaring `release_expect`, refuse a release whose `expect` equals a fresh head, or answer `pending` without `released` on the head. |
| `session_retention_release_expect_revision_changed` | Release despite a send after the head read (only `last_ordinal` differs), another incarnation or history_version, or an `expect` without `last_ordinal` on a written transcript; name another code, omit or change `detail.head` from a fresh head read, or record a release while refusing. |
| `session_retention_release_expect_run_active` | Release a matching head while a send is queued or a held run is active, name another `detail.state`, or record a release while refusing. Paused runs are not exercised. |
| `session_retention_release_expect_repeat` | Compare a stale `expect` after the session was already released, instead of answering `pending` (or `absent` once deleted) as an unconditional repeat does. |
| `session_retention_release_expect_undeclared` | On a runner declaring `session_retention` without `release_expect`, ignore `expect` instead of refusing `invalid_params {field: "expect"}`, or record a release while refusing. |
| `immediate_send_turn_receipt` | Answer a plain send that started a run from idle, or its `session.send_status` where declared, without `delivered: {as: "turn", ref}`, with a `ref` or `run_id` naming any run but the one the suite then sees the send start. A first reply of `pending` makes the case inapplicable. |
| `immediate_interrupt_turn_receipt` | The same, for an `interrupt` send to an idle session, including answering it `as: "step"`. Runs when `interrupt` is declared. |
| `immediate_idle_start_turn_receipt` | The same, for a `[steer, idle_start]` list sent to an idle session, which must start its run through `idle_start`. Runs when `steer` and `idle_start` are declared list modes. |
| `steer_list_receipt_waits_for_step` | Answer a `[steer, idle_start]` list sent while a run waits on a held tool call, or its `session.send_status`, with `step`, `turn` or `unknown` before a step carried it (or `pending` on a `guaranteed` runner); or, once the run's next step carried it, answer anything but `delivered: {as: "step", ref}` with `ref` the `mid` that `session.read` serves for the steered message, and `run_id` the joined run under `run_ops` and none without. |

The compaction-change cases require `Plans`, `SessionChange`, queued runs,
run operations and transcript reads. An adapter can supply a valid opening plan
with a compaction item its runner can serve through the optional
`compaction_change_plan(session)` hook. Only these cases use that plan, so other
cases need not run under compaction. The hook defaults to `None`, falling back to
`send_fields(session, true)`'s plan. If neither source supplies a compaction item,
all three are inapplicable, with both fixture sources named in the reason.
Addition starts without that item and refreshes with the full plan; removal
starts with it and refreshes without it.

For switching, the optional `compaction_switch_plan(session)` hook supplies a
second valid plan with a different compaction item. It defaults to `None`,
falling back to `refresh_plan(session, ChangedTools)`. If neither provides a
different item, that case is inapplicable and names both sources. The switch is
sent as a plan refresh with policy `immediately` (apply at the next run), so the
session's stated refresh rungs must offer `immediately` for the replacement's
tools; otherwise the case is inapplicable. Both defaulted hooks preserve
compatibility with existing adapters.
`session.baseline` exposes generations and manifest digests, not the raw applied
plan or its item, and these checks cannot observe provider Setup or the applied
view. In particular they cannot prove the [compaction contract's W2.5
rule](../cortexkit-role-compaction/CONTRACT.md) preserving the old view until the
new provider applies its own; that needs a compaction provider. The plan-fixture
hooks add no compaction provider or runner protocol operations.

Each new case is exercised against a deliberately faulty fake and verifies
rejection under the case's name. The unnumbered-reference case has
immediate- and late-resolution fakes; no fake reaches its `unknown_ref`
read check. Existing unrelated admission, send receipts,
run results, usage, display/live events, attachments, retention, cancellation,
structured output, tool identity and crash guarantees remain in the registry.

`scoped_session_start_stamps()` optionally supplies carrier and owner stamps
under the same daemon-admitted plain scope, with no flow or run id. The adapter
must open real routes with those stamps. Without the hook, the scoped-start
case and `message_marks_speaks_for_owner_only` report `Inapplicable` by name;
the other message-mark cases still run. Flow and run scope creation is optional
under the contract, so no case requires admission there without a fixture.
`flow_session_start_stamps()` optionally supplies a real flow-scope opener and
owner. The `frozen_plan_senders_send_refused` and
`frozen_plan_senders_refresh_refused` cases require `invalid_params` naming
`plan.senders` for a plan naming anyone but that opener, with unchanged head,
history and baseline. Without real flow-scope routes they are inapplicable by
name. `reports_read_completed_at()` enables `read_display_facts_completed_at`:
a finished assistant entry has a host finish stamp, and user entries have none.
The case does not compare it to other timestamps: `written_at` can be first
ingest rather than creation time. Without host finish reporting that
case is inapplicable, without skipping the other display-fact checks.
`seed_host_created_at(session, mid, created_at_ms)` sets the host's recorded
creation time for an existing entry, independently of the read route. The
`read_display_facts_created_at` case seeds user and assistant times at least
60 seconds from any `written_at` or `completed_at` the initial read returns,
then requires exact values with the opt-in and absence without it. When the
hook returns false (the default), that case is `Inapplicable` with a reason
naming the hook, never passed.

The `read_display_facts_display_reasoning_*` cases check a reply's
`display_reasoning` display fact on any serializer profile (`cortexkit-role-llm-runner`
`CONTRACT.md` §4.2 and §4.7). They script a reasoning reply and read
`session.read` both with and without `include_display_facts`, observing what
the runner serves on its own without an adapter method that plants reasoning
in storage. `opt_in` and `reply_only` pass on a conforming runner even when it never
serves `display_reasoning`. The other seven rules inspect served blocks and are
`Inapplicable` when no `display_reasoning` blocks were served (`part_key` and
`before_bound` also when the needed stored keys were not served). When a runner
declares `read_display_facts`, `display_row_is_the_profile_projection` also
passes each read entry's `display_reasoning` blocks through
`ProjectionFacts::with_display_reasoning` so display rows carrying those
reasoning parts are compared against the projection of the raw entry with its
facts.

`reply_model` (`cortexkit-role-llm-runner` `CONTRACT.md` §4.2) is covered by the
existing `read_display_facts_opt_in_envelope`, `read_display_facts_default_absent`
and `display_row_is_the_profile_projection` cases rather than cases of its own:
it is checked on opted-in reads for value validity (decode) and an assistant role,
never served without the opt-in, and checked against matched display rows' roles.
A runner that never sends `reply_model` passes all three cases; its absence means
unknown.

`live_id` and `joined_sends` have three cases of their own, and
`read_display_facts_default_absent` refuses both on a default read. The kit can't
make a host join sends or name a message late, so the cases check only what the
runner serves for one prompt and one reply. A runner whose host does either adds
its own test for that situation with `ReadMessage::check_joined_sends`.
These cases observe public wire replies, not storage. The scoped-start case
checks that refusal leaves no visible session. The frozen-plan cases check
that refusal leaves the existing session's head, history and baseline
unchanged.

The whole-display case uses a kept non-error result above the app's result
bound and below the provider acceptance limit. It does not exercise error-result
truncation. CONTRACT §11.3.1 measures pre-render provider output, so that limit
does not bound rendered display text.

The run-fixed routing-decision case uses `route_decision_id_fixture(session)`.
Its default literal suits runners without routing accounts. A routing-backed
adapter overrides it with a valid decision seeded in routing for the session's
provider and model; the test does not synthesize routing replies.

### Runner-owned routed accounts

Declare `Capability::RoutedAccounts` when the runner advertises the
`routed_accounts` group. Live discovery validates its 1–64 distinct auth-method
tokens with the runner contract's helper. Two cases require three new hooks;
each hook's default is an error naming the missing hook, not a pass or skip:

- `routing_runner_declaration()` returns the raw routing `runner` slot.
  `routed_accounts_follows_account_choice` requires its
  `follows_account_choice` member to be the JSON boolean `true`.
- `routed_account_fixture(method)` returns public ids
  `{provider, account_id, credential_id}`. Provision a credential of that
  method in the runner's own store that the scripted model accepts. Never
  return credential secrets.
- `install_routing_peer(session, peer)` directs that session's actual
  `route.account_for` and `route.account_observe` requests to a cloneable
  `RecordingRoutingPeer`. Configure the session's plan/model for
  `peer.method()` and `peer.fixture()` before its first send. Call
  `peer.request(authenticated_runner, operation, body)` with actual incoming
  bodies and the calling runner's identity from the route; return the peer's
  JSON RESPONSE body (`{result: ...}`) to the runner. Do not synthesize calls
  from management requests or model observations.

`routed_accounts_account_for` starts a fresh scripted run for **each** listed
method and requires an `account_for` admission naming the fixture provider and
a model invocation. The recording peer answers admit/renew with the fixture's
account ids and records all received bodies. Observation replay is per calling
runner: the first `event_id` receives a fresh observation id, `duplicate: false`,
`bound: true` and empty `effects`; repeats return that first id with
`duplicate: true` and empty `effects`, even if the retried body differs.

Without the capability the two cases are skipped by name. `NARROWINGS` records
that the live cases do not exercise automatic renewal, release timing,
`auth.pool`/credential forwarding, or independently inspect which secret reached
the provider. The peer's unit tests cover admit/renew replies and observation
replay; deliberately faulty runners missing `account_for` or the declaration
flag are rejected by the corresponding case's name.

Declare `Capability::AccountRoute` only with `RoutedAccounts` when the runner
advertises `account_route`. The two `account_route_*` cases are inapplicable
without it. `RecordingRoutingPeer::account_route()` exposes the kit's optional
synthetic routing names; `fixture()` continues to describe the vendor model's
provisioned account and credential. When route names are set, the peer accepts
`route.account_for` only under those names and returns the route provider with
the fixture's credential id. No new adapter hook is required.

`account_route_names_the_route` proves that the runner forwards `account_route`
verbatim rather than its vendor names; it does not prove that the runner can
load a pooled key. The kit mints unique `kit-pool-` route names, derived from
the vendor fixture's provider and a per-case model suffix. When `head.model`
is present it also checks both names differ; otherwise distinctness rests on
the minted prefix, without requiring new model metadata.
`account_route_fixed_per_run` holds a run and checks that a
different joining value refuses `invalid_params` naming `account_route`
without writing a message. Both cases have deliberately faulty runners that
fail under the violated case's name. Automatic renewal and reassignment are
not driven by these cases.

## Part numbers without the removed tags group

The retained `delivery_order_template_part_gone_refused` and numbered
`output_refs_*` fixtures need the number actually shown for a message/part.
They are **not applicable** when the kit's opening plan has no
`compaction_item`. The kit and adapter decide applicability from the opening
plan's `compaction_item`, never from the runner's answer. If the plan has a
compaction item, missing shown numbers still fail the existing assertions. Implement
`shown_part_number(session, mid, part)` using the runner's captured request
mapping, whose numbers follow
[compaction A3, Tag numbers](../cortexkit-role-compaction/CONTRACT.md#a3-tag-numbers). The kit does not compute numbers
from read ordinals or part keys and does not call `session.resolve`.
`part_digests` itself supplies descriptor keys in stored order; no duplicate
tag-row identity surface is required.

`output_refs_unsupported_plan` does not require numbers. The separate
`output_refs_without_compaction_unknown_tag` case removes `compaction_item`
from the adapter's output-reference plan, writes a reply reference after a
tool output, and checks `state: "unresolved"`, `reason: "unknown_tag"` and
`tag: "1"` (§9.13). It appends another tool output and checks the original
records are unchanged. `session.output_ref_read` must refuse `unknown_ref`
both before and after that append. The numbered `output_refs_*` fixtures and
`output_refs_without_compaction_unknown_tag` require the runner to declare
`output_refs`; the unsupported-plan case runs on non-advertisers.

## Oversized results and historical snapshot fixtures

`media_descriptors_largest_first` and `media_descriptors_stable_across_pages`
put their aggregate fallback text in one **assistant message**, not a tool
result. The 19 mixed-size or 14 equal-size parts each fit `PART_INLINE_MAX`
but together exceed `DESCRIPTOR_MESSAGE_MAX`. The former checks largest-first
selection (including the earlier-part tie break); the latter requires exactly
two `text_ref`s for its 14 assistant text parts, not counting the image's
`media_ref`, and identical read messages on single-message pages with
`max_bytes: 1024`.
The aggregate text is assistant output, so it does not consume the
provider-result budget, and no host has to keep separate text parts inside
one tool result. `media_descriptors_largest_first` runs without tools, so a
host context guard triggered by oversized tool arguments cannot prevent it
from running.

`media_descriptors_frame_budget` keeps two sibling calls with over-threshold
arguments. A descriptors read must serve their combined message with both
`args_ref`s, while an inline read must refuse `reply_too_large`. A typed
context-limit ending makes this case inapplicable if the host did not
journal both arguments; if both were journaled, it still checks the reads.
The image must use a negotiated result format that leaves image bytes out
of the model-visible measure (`tool-result/v1` image parts). The kit's guard
checks text bytes in its reference fixture schema, not every adapter's wire
result.

`oversized_tool_result` decodes the actual native stored size-error result,
including its reason, `bytes`, `limit`, error state and model-visible text.
The deliberately faulty fixtures either truncate a successful output or
actually dispatch the provider call twice. Under the earlier rule, a completed
result over 65,536 model-visible bytes must instead be discarded whole,
without a retry.

## The runner's cut

A runner that applies llm-runner §11.3.1's cut declares the harness
capability `Capability::ToolResultCut` (printed `tool_result_cut`); one that
still discards leaves it undeclared, and `tool_result_too_large_is_error`
keeps checking the discard. The `tool_result_cut_` cases need the adapter's
`cut_tool_result` hook, which decodes the call's stored cut result from a
native read message: its model-visible text (the kept text and the note,
joined as the runner joins text parts), error state and code, and the
`lines_omitted` and `bytes_omitted` stored with it. When the runner also
declares `history_display`, the over-bytes and over-lines cases check the
display tool result's `cut` member.

An adapter whose runner stores a result's text parts separately should also
report the stored note part, its leading `\n` included, with
`ToolResultCutObservation::with_note_part`.
`tool_result_cut_note_starts_its_line` checks that the note part after kept
text that doesn't end with a line break starts with its own `\n`, so the note
starts its own line wherever apps join the parts without a separator; without
the note part the case is inapplicable.

`tool_result_cut_error_keeps_code` scripts
`ScriptedToolOutcome::ErrorResult { code, text }`: the scripted provider
answers with a `tool-result/v1` error reply (one text part, `isError: true`,
`errorCode`). `tool_result_cut_refusal` scripts `ProviderError` with an
over-limit message. An adapter whose `set_scripted_tool_outcome` refuses the
outcome makes that case inapplicable, never failed.

### Hooks first, then the cut

A runner that calls a result's `post_tool` hooks before it cuts the result
(llm-runner §11.3.1) declares the harness capability
`Capability::ToolResultHooksFirst` (printed `tool_result_hooks_first`), with
`tool_result_cut`. Until it does, the `tool_result_hooks_first_*` cases are
inapplicable and its verdict stays what it was.

Two hooks are needed:

- `install_post_tool_hooks` puts the kit's `ScriptedPostToolHook`s into the
  session's plan, in order, before its first send, each with its `declaration()`
  as the frozen subscription and its `grant()` in `user_grants`. Serve each one
  as a real step-transform provider: give `request()` the params of every
  `transform.hook` request and send back what it returns. It may wait, because
  a case holds the answer to look at the runner meanwhile, or to kill it.
- `stored_tool_result` decodes the call's result as the runner stored it: text,
  error state and code, number of images, program data and cut facts.

Three more let the kit look where text from before a hook must not be, and
kill the runner while a hook has a result. Without them a case passes with the
unsearched place named, or is inapplicable: `post_tool_durable_state` (the
bytes on disk), `session_entries_replies` (the compaction contract's
`session.entries`, which only the session's compaction provider may read) and
`kill_runner`, with `set_tool_reply_custody` for the tool provider's side.

The expected blocks, text and counts are those of
`tool_result_limit::HookedResult`, so a runner that uses it needs no other
arithmetic. The cases search every readable surface for any eight characters in
a row of the text a hook removed: `session.read` and `session.history` (with
`include_originals`, too), display rows, events live and replayed,
`session.entries`, model requests and the store.

What they can't observe: the runner's log files, unless the adapter puts them
into `post_tool_durable_state`; receipts and digests, which are checked only as
stored bytes; an export or a save while the session is frozen for a move; and
the copies of the tool's provider, which the contract leaves out. A refusal
that reaches a hook, the interim answer of a held call and a host's own limit
that the added text fills have no live case; the shared library's tests cover
their arithmetic.

### Hooks that a person allows and takes back

Four role groups have cases here: `pre_user_replace` (llm-runner §11.2),
`hooks_at_acceptance` (§10.2), `hook_structured` (§11.3.1) and `stopped_reply`
(§6.2), declared as `Capability::PreUserReplace`, `HooksAtAcceptance`,
`HookStructured` and `StoppedReply`. Until an
adapter declares one, its cases are inapplicable.
`post_tool_replace_asked_last` goes with `ToolResultHooksFirst`.

- `install_step_hooks` puts the kit's `ScriptedHookProvider`s into every plan
  that the adapter builds for the session from then on, and none of an earlier
  call. The kit checks the plan of `send_fields` and refuses to grade one that
  doesn't carry them. Serve each module as a real provider that stays up after a
  later call, and give `receive()` the params of every `transform.hook` request.
- `step_hooks_refresh_plan` gives a refresh plan with the providers installed
  last and another description of the scripted tool, which makes the change wait
  for a rebuild. With both descriptions the kit sees which plan's tools a model
  request carries.
- `submit_picture_message` brings in a message with a picture between two texts
  the way a person does it, because `session.send` can't carry one.

The replaced word is searched for in the same places as above, and in
`session.head`. `kill_runner` serves the two restart cases, and
`hold_next_model_stream` the two about a stopped reply, which compare the next
model request with that of a session whose reply wasn't stopped.

### The saved output

A runner that declares `saved_output` (llm-runner §11.3.1) lists
`Capability::SavedOutput` with `tool_result_cut`. The `saved_output_*` cases
need two hooks beside `stored_tool_result`:

- `offer_output_read` puts a tool with the tag `output.read/v1` into the
  session's plan before its first send. Offer one in no other session: every
  other case expects the note that names no file.
- `saved_output_place` says where the runner saves that session's outputs: its
  data folder, its module id, and the harness and session of the routes. Give
  the runner a data folder of its own for the run.

The kit reads the folder itself and takes from the role crate only the names
and the note, which that crate's samples pin. The cases for text after hooks,
for a repeated call and for the hook bound need scripted hooks
(`install_post_tool_hooks`) and are inapplicable without them. The case for
`keep: "none"` needs `session_retention`.

What the cases don't check: how long files stay and how large the folder gets,
the removal with the session's rows, access lists on Windows, and links on the
way. The tests of the shared writer cover those.

### Program data is not model input

If the runner keeps no program data after the hooks finish, override
`keeps_program_data` to return `false`. Decode the actual stored result in
`stored_tool_result`, including any `structured_content` the runner did keep;
the hook cases check that it is absent. A hook that asks for program data must
still receive it. Leave the default `true` if the runner keeps the data.

The `tool_result_cut_program_data_*` cases send raw legacy envelopes to the
runner, paired with absent, small, and 60 KiB `structuredContent` payloads.
For successful replies `ScriptedToolCall.result` is the provider's body, not
text for an adapter to quote or wrap. The failed-reply case uses the optional
`LegacyErrorResult` outcome.

The cases check the resulting tool text and error state at model ingress via
`model_requests` with `tool_results` populated. Without that observation the
cases are inapplicable, unless the adapter already requires it for
`run_tool_calls` or supplies a native empty control for the fixture. When
`raw_model_requests` supplies captures, the kit also
checks the whole request for the program-data marker, including fields
outside the tool result. Without raw capture it can check only the observed
text. The expected cut notes and stored omission counts come from the tool's
selected text, not its envelope or the display rows.

`tool_result_cut_program_data_empty` checks both successful legacy arrays
`[]` and `[ {"type":"text","text":""} ]` with all three program-data sizes.
Direct adapters leave `native_empty_control` at `None` and must observe
exactly empty model text. If a native host renders empty content, obtain
the control text from actual model ingress in a separate run without the
runner adapter or program data, using the same native host version, tool,
launch settings and exact content array. Return that observation through
`native_empty_control` once per shape, before any managed trial of that
shape. Do not infer the text or take it from the subject's own answer.

With a control, the kit requires model text to match it exactly, including
whitespace. It also requires `native_tool_result_content` to return the
exact submitted content array captured at the runner-to-host handoff for
that managed session and target tool call. Do not reconstruct the array
from the fixture, stored state or the model observation. A missing,
ambiguous or failed capture fails the case. This path applies only to the
two successful empty fixtures; it does not change the other checks.

A model protocol with no tool-result error bit can override
`model_reports_tool_result_status` to return `false`. The adapter must then
decode the native status from `session.read` using
`stored_tool_result_is_error`; the kit requires one matching status for every
mixed-envelope result, even if it wasn't cut. The kit never infers status
from text or fills in the observed wire fields from history. It still checks
the wire text and any observed code and bit across the paired replies, and
never accepts an observed error bit on a successful result. This fallback
applies only to the program-data cases.

These live checks cover immediate legacy text results, failures, empty
content and fixed errors for missing or malformed content. They do not prove
program-facing delivery, media or part ordering, negotiated mixed replies,
late replies, import, or replay. A separate shared-cutter test covers intact
typed program data, error status/code and image placement across the cut.
The malformed controls include a status-only body, `{}`, a body with only
`structuredContent`, and a malformed text part. They allow only the fixed
no-content error and the fixed `outcome_unknown` caution and code rendering.
A text-only protocol may omit the separate code, but any rendered code suffix
must be exactly `\ncode: outcome_unknown`. The text must still match across
paired replies.

### A host's own limit

A runner that also cuts failed results to its host's own limit (llm-runner
§11.3.1, "A host's own limit for failed results") declares the harness
capability `Capability::ToolResultHostLimit` (printed
`tool_result_host_limit`), with `tool_result_cut`. Its adapter implements
`host_error_limit`, returning the limit the runner cuts to (for Claude Code,
`tool_result_limit::CLAUDE_CODE_TEXT_ERROR_LIMIT`); a host-limit case fails
when the capability is declared and that hook returns `None`. When the runner
hands its host a refusal rendered rather than as its plain message (for
example as a JSON object holding the code and the message), the adapter also
implements `render_refusal_for_host`, returning exactly the text the host
receives; `None` means the plain message.

`tool_result_cut_host_legacy_error` scripts
`ScriptedToolOutcome::LegacyErrorResult { body }`, a failed reply not in
`tool-result/v1`, over the host's limit but within the shared limits. The
expected cut passes only the selected `output` string to
`tool_result_limit::cut_legacy_for_host`, never the wrapper.
`tool_result_cut_host_refusal_rendered` scripts a `ProviderError` whose
message is full of quotes, backslashes, control characters, line breaks and
characters outside the BMP, and expects exactly the message
`tool_result_limit::cut_refusal_for_host_rendered` gives with the adapter's
rendering, whose rendering fits the host's limit. Either is inapplicable when
the adapter can't script its outcome. A runner declaring
`tool_result_host_limit` cuts refusals to its host's limit, so
`tool_result_cut_refusal`, which expects 51,200 bytes kept, is inapplicable
to it.

An adapter whose host also caps successful text-only results reports that
limit through the optional `host_success_limit` hook. The success cases still
exercise the shared thresholds but expect the shorter host-fitted output and
note where needed. The default checks the shared limits alone.

The retained `output_refs_snapshot_size` and `output_refs_snapshot_budget`
cases test their original snapshot thresholds, which can exceed 64 KiB.
They use `fixture_seed_historical_tool_output`, a **fixture-only** import of
stored output that predates the provider-result limit or was imported. The
hook never dispatches a provider or exempts a newly returned result from size
enforcement. An adapter without it grades the affected case not applicable
by name. Do not lower the snapshot thresholds to make these cases reachable.

## Archive-pruning fixtures

`archive_pruning_fixture` supplies independently scripted original/served
native parts, with every declared kind in two messages and an unaffected
part. Its boolean chooses whether the plan names a compaction provider; it
installs no provider protocol. `prune_archived_session` exercises the real
maintenance path, including the active-run and queued-send exclusions.

Every affected raw/read and raw/display history page repeats
`pruned_reasoning`. `part_digests`, when present, publishes the stored-order
keys; otherwise `part_keys` does. Readers match the listed part to those
keys and never synthesize one. `reasoning_pruned` remains on head/read pages,
with a durable generation, highest touched ordinal and commit time.

## Fork-answer fixtures

`ForkAnswer` adapters capture each raw model request through
`raw_model_requests`, attributing it to the head (`None`) or the issued
`fork_id`. Record unmodified JSON bytes, not a parsed and reserialized value.
Keep the observations outside the runner's state root across
restarts; a reconstructed digest is not an independent observation.
`advance_fork_clock` must complete due idle expiries before returning and
must not complete held model calls. The default hooks fail with their names.
The base-removal case uses `revert_session`; an adapter without that fixture
reports the rule inapplicable by name. Compaction isolation is deliberately
not observable in this kit. `rule-map.json` records that exception and the
executable cases for every pinned `fork_answer` rule.

`fork_answer_cleans_answer` needs a session whose requests show part numbers, as
`shown_part_number` reports them for the head's own entries. Otherwise it is inapplicable.

`ForkEffort` adapters declare `fork_effort` only with `fork_answer`. The kit
checks acceptance of `low`, `medium` and `high`, invalid effort refusal naming
`effort`, and the value set and hint bound of any `effort_applied`. A runner
without `fork_effort` must refuse the member. Recorded cache evidence, actual
cache preservation and the head's own effort are deliberately not observable;
an absent `effort_applied` is valid when the runner cannot safely lower effort.

The frozen request's conversation prefix, tools and settings are compared
lexically, including whitespace and member order. Only explicit Anthropic
content-block `cache_control` markers may relocate; the fork cannot add more
breakpoints than its head used or exceed four. A failure names the first
differing byte offset in the compared prefix or settings with both excerpts.

`configure_fork_head_key` optionally sets a 256-character routing key before
the first head send. Its default returns false, making only the bounded-key
case inapplicable with the hook's name. `routing_peer_error_replies` also
defaults to false: the wrong-account and wrong-tier checks still run, but
scripted routing-refusal mapping is inapplicable. Adapters opting in must send
a recording peer's `{"error": ErrorBody}` answer as an ERROR frame, not a
RESPONSE containing an error-shaped object. `set_account_refusal` scripts
those errors; `set_account_override` scripts a successful but wrong credential
or service-tier choice without changing admission-id replays.
The stepped-down-tier scenario starts the head at `fast` through the existing
`service_tier` group and `configure_service_tier` fixture. Without that fixture,
credential and tier mismatch checks still run, while the stepped-down scenario
is reported as an inapplicable rule rather than a plain pass.

## Signed tool-set-change fixtures (0.17.44)

`signed_tool_change_observation(session, change)` is optional and defaults to
`Ok(None)`: all five checks are then not applicable, never failed. It enables
`signed_tool_edit_strips`, `signed_tool_reorder_keeps`,
`signed_tool_deferred_addition_strips`, `signed_tool_note_keeps`, and
`signed_tool_resume_identical`.

Implement the hook against a live prefix-bound route and scripted model. Its
Rust documentation lists the exact refresh and restart steps. Capture raw
Messages-shaped request JSON at model ingress, not from runner state, preserving
the original bytes. Return the requests before and after the change, and for
resume the same pending request after a host restart without new input. Include
unique ASCII markers for the earlier signed reasoning, its signature and ordinary
transcript text. Do not apply a compaction view that independently strips those
signed parts. Adapters without that wire shape or replay control return `None`.

The kit, not the adapter, decides the result: it compares sets of tool name,
description and RFC 8785 canonical input schema, verifies signed markers are
stripped for edits and unreferenced deferred additions but retained for reorders
and appended system tool notes with byte-identical tools and earlier messages,
keeps the ordinary-text control, and compares resume bytes exactly. Each check
has an intentionally incorrect fixture runner rejected by name. This seam does
not claim executable coverage of durable-write atomicity, every relaunch path,
offline rebuild, or compaction capability negotiation.

## Tool outcome fixtures (0.17.93)

The kit pins runner `=0.9.10`. `tool_outcome_continues_turn` uses the existing
`RunToolCalls`, `Queue` and `TranscriptReads` capability gate. When these apply,
the adapter must provide both fixtures; missing support fails the named case.

- Implement `set_scripted_tool_outcome(session, arguments, outcome)`. For
  `ProviderError`, the scripted provider receives the call and answers with an
  error carrying the supplied message. For `CutOff`, it receives the call and
  closes the route without replying, leaving the runner and model up. Count the
  dispatch in `tool_invocations` in both cases.
- Populate `ModelRequestObservation::tool_results` in `model_requests` from the
  request actually received by the scripted model. Record the native call ID,
  error flag, result reason (when present) and model-visible text. Do not infer
  any of these from the script, transcript or terminal run state.

The kit checks that each outcome reaches the next model request, that the next
scripted answer completes the run, and that the provider received only one call.

## Step limits and liveness (0.18.1)

`step_liveness_shape` uses the existing held-model hooks on a runner declaring
`step_liveness` and `run_status`. Hold before the first response record,
including any keepalive, and resolve `await_model_step` once the request
reaches the provider. The case checks the `awaiting_response` shape, not elapsed
deadlines or transitions into other phases.

- `cut_call_not_run` and `three_cut_steps_end_run` use `run_tool_calls` and
  `run_ops`. Opt in with `supports_tool_argument_prefixes()` (default `false`).
  For each call with `ScriptedTurn::tool_argument_prefix(call_id)`, stream that
  raw prefix instead of the structured `arguments`; do not repair the JSON or
  close the call normally. End the step with the scripted length reason in
  `model_finish_reason_source()`'s vocabulary. Leave complete siblings alone.
  Use the existing `tool_invocations` and `model_requests` observations,
  including actual model-visible tool results. The checks require the reason
  and nonempty error text, but do not grade the wording of the recovery advice.
- `runner_enforced_cap` requires both `max_output_tokens` and `finish_reason`.
  Implement `configure_runner_enforced_cap(session)` to select a real provider
  path that takes no request cap. Return `false` (the default) if the fixture
  is unavailable. Stream the text in small deltas (one word per delta is
  enough) and finish normally if the runner keeps reading. Do not truncate
  in the adapter or fill in a cap in `model_requests` if none was received.
  The fixture offers 1,024 copies of `hello ` with a caller cap of 16 tokens.
  The case allows up to eight of these six-byte words per token (768 bytes
  total) for estimator and delta-boundary differences. It checks the final
  output, not how many bytes the transport buffered before it stopped.

When either optional fixture is unavailable, its cases are not applicable.

## Scope and verdicts

The kit tests behavior through public routes and genuinely independent
observations. Native marker creation and imports are optional fixture hooks;
the kit does not claim provider-protocol conformance through them. Resident
memory and per-host integration still need the runner owner's measurements.
The public `NARROWINGS` inventory records boundaries of executable coverage.

## Sender attribution (0.17.10)

The kit pins runner `=0.8.8`. `sender_attribution` requires `delivery_order`,
`read_display_facts` and `history_display`. The `sender_attribution_*` cases
check exact stored header bytes, verified read/history facts, photo-only sends,
plan-authored templates, unaffected senders, tampered prefixes and header-free
rows. They are not applicable without the group; the complementary
`sender_attribution_undeclared_refused` case instead runs on an undeclaring
runner with delivery-order support. Every case rejects a deliberately faulty
fake and reports the violated case's stable name as failed.

Adapters supply their existing `plan_sender`, `send_fields_with_plan` and
stored-order `read_parts` hooks. For `sender_attribution`, also implement
`tamper_attribution_prefix`: change the stored first prefix byte to `!` without
changing its recorded metadata, independently of read replies. The photo-only
case additionally needs `media_only_send` and the upload fixture; otherwise it
is explicitly not applicable. Default reads omit the fact, opted-in reads keep
the full body, raw history carries the verified fact without a new request
flag, and display rows remove only a verified prefix. The kit observes stored
bytes through reads; it does not inspect the model's request or exercise a plan
refresh between intake and storage.

## Runner restart and tool drain

`restart_resumes_drained_call` needs `Queue`, `RunOps` and `HoldToolCalls`.
The kit drops the handle to drive an ordinary planned stop, lets the runner
settle the dispatched call at drain, then restarts on the same root. The
provider never releases its reply. The original run must complete with the
scripted second turn, without a new send or a second dispatch.

`interrupt_reason_shutdown_durable` also needs `InterruptReason`,
`TranscriptReads` and `ZeroDrainStop` (`zero_drain_stop`). An adapter declaring
`ZeroDrainStop` implements `stop_with_zero_drain`: run the real planned stop
with zero tool drain time and wait for it to stop. The dispatched call must
still have no recorded result when the stop seals the run. The kit then
restarts it and checks for durable `runner_shutdown` on the read surfaces.
The capability is a kit fixture, not a `role.describe` group.

## Host-preserving runner restarts

Runner 0.8.18's additive `restart_survival` group is checked by kit 0.17.22.
The adapter's `host_survives_restart()` defaults to false: the eight
`restart_survival_*` cases are then not applicable. An adapter returning
true must expose the group (including its `interrupt_reason` and
`live_events` dependencies), and implement
`restart_survival_observation`. A missing hook fails, rather than earning a pass.

The kit selects a model-step, held-tool, send-handoff, unknown-host or recovering
experiment, and runs it with both crash and orderly restarts on isolated roots.
The hook drives real management routes and restarts only the runner process.
It returns unmodified replies/frames and host/provider records kept outside the
runner's process and state root; configured scripts are not evidence of execution.
Use a reply-custody provider for held keyed calls. Hold send confirmation after
handoff, then replay the same send_id and count all handoffs. For event experiments,
lose live text in the gap, finish with the supplied marker as stored assistant
text, and emit no newer live text deltas after reconnect; include the first run's
end and a later run's start/end in the captured control stream.

The checks cover natural completion with the same run_id, keyed execution once,
final send receipt replay without double handoff, stored-cursor continuity,
unchanged history identity, ordered catch-up with a display gap, immediate
unknown-host Stop, and stored reads/no-write mutation refusal during reattach.
For unknown-host Stop, keep another session active on the same host: resolving
liveness must interrupt only the stopped session's turn, never kill the shared
host. Faulty in-process runners exercise every check by name.

For surviving-host adapters only, `crash_at_DispatchIntent`,
`run_result_interrupted_not_cancelled`, `interrupt_reason_shutdown_durable`
and `restart_resumes_drained_call` are not applicable: those cases cut or
settle a call that a surviving host can keep in flight. Other crash
properties, including durable identity and replay, remain applicable.

## Readers of one run's answers

On a runner declaring `app_readers`, the cases
`app_readers_listed_reader_gets_run_answers`,
`app_readers_unlisted_reader_refused_run_answers` and
`app_readers_sender_gets_only_runs_it_opened` check who gets `run.result` and
`run.tool_calls` (contract §9.19, `app_readers.run_reads`). They need the
routes of `head_sender_identities` and no new hook. The same rule covers
`run.admission`, but that is a runner's own operation: the contract doesn't
define its request, so the kit never sends it. Test it in the runner itself,
for example against `app_readers::admit`.

`app_readers_awaited_account_hidden` also needs `run_awaits` and the hook
`prepare_awaited_account`: let the session's first run wait for a person on a
named account, and return the label that the owner sees in `awaits.person.on`.
The default returns `None`, and the case is then not applicable.

## Format names before a move

A runner declaring `sealed_history` must pass
`sealed_history_formats_cover_reads`: its describe answer names the formats it
can read, for every store in `reads` (contract §9.31.1). A runner without
`formats` fails, because this kit checks exactly one contract version.

`sealed_history_head_and_freeze_formats_agree` also needs `harness_move` and
the hook `prepare_sealed_move`: make the session one that the runner can seal,
and return the `sealed` member for `harness_move.freeze`. The kit compares
`session.head.sealed_formats` with the idle freeze's `sealed.formats` and then
aborts the move. The default returns `None`, and the case is then not
applicable.
