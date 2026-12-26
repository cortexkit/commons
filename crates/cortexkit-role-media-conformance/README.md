# media-provider/v1 conformance kit

> [!WARNING]
> **Alpha.** cortexkit-role-media-conformance is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Breaking: `call_as` now returns the raw RESPONSE body; adapters stop unwrapping.
`StreamObservation::answer` also returns the raw terminal RESPONSE body, not the
decoded answer. STREAM_DATA event bodies and referenced output-object contents
stay unwrapped.

Each kit version pins one exact `cortexkit-role-media` version. Implement `MediaSubject`
in an adapter and call `run_case(&fresh_subject, case_name)` for each entry of `CASES`.
Each case needs an isolated, empty provider store and a Tokio runtime with time
enabled. `Outcome::Failed` includes the case name; `NotApplicable` names an
unsupported optional capability. Default setup/observation hooks return explicit
errors naming the hook. They never silently skip coverage.

`call_as` sends a real request under the supplied route principal. It returns the
unmodified RESPONSE-body JSON value on success, including `{"result": <answer>}`,
or `SubjectError::refused` with the complete ERROR body on refusal;
transport/setup failures use `SubjectError::new`. The runner uses
`cortexkit_role_media::wire::read_reply` and reports `bare_answer` or `extra_keys`
when the provider omits the envelope or adds top-level keys. Never unwrap or
fabricate an envelope in the adapter. When implemented, `configure_engines` installs
exactly the supplied facts in describe and the manifest declaration. Fixed-catalog
adapters return `SubjectError::unsupported("configure_engines")`; synthetic cases
(`wire_extension`, `describe_matches_engine_declaration`, `describe_checker_codes`)
then report `NotApplicable` with a reason, while other cases use the fixed catalog.
Other configuration errors remain failures. `engine_inputs` records
each engine attempt, including the actual forwarded bias. A script's failure
ends one attempt, and its remaining steps are available to the next attempt.
`hold_engine` prevents new attempts starting; `Pause` blocks one already started.
`release_engine` unblocks both. Transcripts come from scripts, not recognition
accuracy. Engine output scripts may intentionally be malformed or oversized.

For local job providers, return `Capabilities::new().with_local_provider(true)`
from `MediaSubject::capabilities`, together with any other supported capabilities.
The mode defaults to false. The kit marks job-kind fixture engines as local while
keeping their model names and other facts, and runs the same replay, result,
failure, cancellation, restart and retention assertions without waiting for billing.
Under the contract's `media.usage.attempt` rule, local work need not write records;
supplied records must still satisfy the usage rules and are checked, not ignored.
If describe declares no `usage_feed`, the kit treats local work as writing no record
and does not call `usage.read`.
Remote routing/admission cases and vendor usage/feed cases that require a persisted
job record report `NotApplicable` with a reason. `usage_feed_oversize_entry_acks`
runs only when describe declares `usage_feed`: it seeds oversized or undecodable
bytes directly into the feed rather than requiring a job to write a record.
The mode does not change streaming or realtime engine fixtures or their billing
requirements.

Live calls run on the protocols you declare: set
`Capabilities::with_gemini_live_model(model)`,
`Capabilities::with_openai_live_model(model)`, or both. Every case about a rule of
`realtime.token` and its calls that holds on both protocols runs once per declared
model. `live_call_token_repeat_other_call`, one of them, also installs a second
realtime model, `<live model>-other`, and a second agent, `other-agent`, that
`alice` may use. Cases about one protocol need its model. Without the model a case
needs, it reports `NotApplicable`; with it, missing hooks or behavior are failures.

A `gemini_live` call has one admission, made for its first `realtime.token`. The
kit counts what reaches routing for each repeat: exactly one renewal of that
admission, and nothing on a timer or at `realtime.call_started`. Three cases change
what comes back or let time pass, so forward routing's answers whole, with the
account and credential they name:

- `gemini_live_renewal_refused`: routing refuses the renewal.
- `gemini_live_renewal_other_account`: routing answers another `account_id`, then
  another `credential_id`. The pin in that answer is the call's present one.
- `gemini_live_unattached_lapse`: the admission lapses before `call_started`.

The cases about ending a call also restart the provider, before and after the
caller's `call_ended`. A call that ran at the restart answers with `failure` code
`module_restarted` from then on; one the caller had already ended answers as before.
A provider may release the admission of a call that ends before `call_started`, or
leave it to lapse; `call_ended_unrecorded` accepts both. The two
`stream_realtime_` cases always run their stream half. The kit installs a realtime
fixture with each given model name.

A provider with only `openai_live` has no token and no `realtime.call_started`, so
the `call_started_` cases and `realtime_token_bound_to_call` need a `gemini_live`
model. `call_usage_duplicate_model` still requires an `openai_live` model, but
not a companion. On `openai_live`, the usage cases script billed audio seconds
for the routed model alone by default. Set
`Capabilities::with_openai_live_companion_model(model)` if the provider uses a
companion model that can bill separately. The cases then script routed-model
audio tokens and companion audio seconds, including observed and zero billed
companion usage that must not produce companion records.

Route pending `realtime.tool_call` requests concurrently with other traffic
and let `advance_clock` fire their timeouts. The test agent's conversation runner
leaves the kit's `ask` unanswered. Deliver `push_voice_front_reply(principal, call_id, text)` to
the normal agent reply path, and let the provider decide whether the watch should
carry it.

Gemini case usage events are kit-defined fixtures, not a Google wire format.
`{"type":"kit_turn","input_tokens":N}` contributes `N` billed input tokens
per turn, summed over applied sequences. `{"type":"kit_totals","input_tokens":N}`
marks end-of-call totals and replaces that sum. Expose the resulting billed
`input` / `token` measurement in the normal usage feed. Without applied totals,
the ended record carries `incomplete: true`.

For an `openai_live` model the adapter forwards its provider's vendor
traffic for these calls to the `RecordingVendor` it receives in
`configure_peers`: each vendor session the provider creates from a caller's
offer goes through `create_live_session(offer_sdp)`, whose
`(vendor_session_id, answer_sdp)` the provider answers as the vendor's, and each
session the provider ends goes through `close_live_session(vendor_session_id)`.
In the other direction it feeds the provider what the vendor would send on that
session: each request for help drained by `take_tool_calls(vendor_session_id)`,
and, when the session ends, the usage from `live_usage(vendor_session_id)`.
The kit reads `live_sessions()` to check that an equal offer repeat creates no
second session and that a different offer ends the session. Camera time is the
billed `caller_reported` `input_video` measurement in seconds; the kit compares
its decimal value, so `1.25` and `1.250` are equal. Let `advance_clock` drive
the attached duration the provider measures.

Some vendors take an attempt as an asynchronous job of their own, which goes on while the
provider restarts. If the provider uses one, name its job kind with
`Capabilities::with_vendor_job_kind(kind)` to run `restart_with_vendor_job_ends_once`. The
kit then scripts `ScriptStep::VendorJob` for the engine of that kind. The adapter's vendor
calls `RecordingVendor::start_job` for every request of the provider that starts new work
and answers it with the returned id; it answers a question about that id from
`job_output(vendor_job_id)`, where `None` means that the job still runs, and forwards a
cancel to `cancel_job`. Keep these jobs over the provider's `restart`: they are the
vendor's, not the provider's. A provider may give the attempt up as `module_restarted` or
go on with it. The case checks that each admitted attempt has one start at the vendor, one
usage record, one `admission_started` and one `run_finished`, and that an attempt that goes
on keeps its number and asks routing for no new admission. Without the kind the case
reports `NotApplicable`.

If the provider lists engines that come before online ones, implement
`configure_preferred(list)` and `preferred_declaration()` for
`describe_preferred_matches_declaration`. The first makes exactly the given engines the
ones to list, best first, by whatever decides it in the provider: the person's choice, an
installed model, enough speed. The second reads the list back from the published
declaration. The case installs two local engines, changes the list three times, and wants
describe and the declaration to follow each time. Without `configure_preferred` or
`configure_engines` it reports `NotApplicable`.

A local engine without `bias_limit` takes a job or a stream with `bias` and drops it.
`bias_local_without_limit` runs on the first local `transcribe` engine without a limit in
describe and is `NotApplicable` when there is none. It also checks through `engine_inputs`
that no term and no prompt reached the engine. `bias_local_sends_preferred` runs on the same
engine: a provider that takes the job must have the member `preferred` in describe and in its
declaration, also as an empty list, because a router sends it such a job only then. Implement
`declares_preferred()` for it, which says whether the published declaration has the member;
without the hook the case reports `NotApplicable`. `stream_bias_local_without_limit` marks the
stream engine as local and checks the answer alone, because no hook shows a stream's bias.

Implement `configure_media_rule(kind, rule)` to run the `privacy_` cases. It sets
the person's media rule for one kind at the place where the provider itself reads
it, not in a context pack: a pack only tells callers about the rule. The cases
change the rule while a job is queued and between two token requests, so the
provider must read it each time. Without the hook the cases report
`NotApplicable`. Every other case runs remote engines, so an adapter whose provider
defaults to `local_only` allows remote engines for all kinds in its setup. The token
case runs once per declared live model. The kit sees an actual vendor call for a
token only on `openai_live`; on `gemini_live` it checks that routing, which comes
before any vendor call, was never asked.

Output cases that require undeclared engine kinds report `NotApplicable` with the
missing kinds. Input-limit probes use the transcription engine's declared limits
and language; a byte limit over 16 MiB reports `NotApplicable` rather than sending
an unbounded probe. Unsupported-fact checks exercise only declared job kinds and
require unsupported kinds to name `kind` in their refusal.

`open_stream` opens the real `media.stream_transcribe` request under its route
principal and returns only after acceptance or an opening ERROR. The request
stays open for STREAM_DATA events and its terminal RESPONSE. Audio and end
frames are ordinary `media.stream_audio` requests sent through `call_as`, with
`stream_id` in every request; their replies acknowledge held frames with `{}`.
The legacy `send_stream_frame` hook is deprecated and no longer used by cases.
`poll_stream`
drains events without blocking and reports whether the transport has closed and
its raw terminal RESPONSE body, if any, including the `result` envelope. A restart
closes an accepted stream without an answer. `close_stream` closes the caller's
open request. These are adapter hooks,
not additional wire methods. The stream cases use the same 30-second polling
ceiling as job cases.

`stream_audio_inputs` observes decoded chunks actually forwarded to the engine
in consumption order, not arrival order. Do not sort or synthesize this
observation in the adapter. The reorder case sends seq 7 through 1 before seq 0,
then verifies that the engine saw their bytes in seq order 0 through 7, regardless
of engine chunk boundaries. The window is independent for
each `(principal, stream_id)`, from next expected seq through next seq plus 7;
buffered frames never advance it across a gap. At most eight audio requests may
remain unanswered per stream. Audio may use a different route from the open
request: preserve principal lookup, not route-local stream state. Unknown,
closed and foreign streams all refuse with `stream_closed`. The crossing frame
gets its own `input_too_large` ERROR and never reaches the engine; the open
request also ends with that failure and the prior finals.

Audio can arrive before the separate open request. For a never-accepted
`(principal, stream_id)`, hold it for up to 2,000 ms; an accepted open releases
held frames in seq order under the normal window and limit rules. A refused
open or grace expiry answers each held frame `stream_closed`. Ended ids refuse
immediately, with no grace. Waiting frames count toward the eight-unanswered
window, and at most four unopened ids per principal may hold frames; a fifth id
refuses immediately. Another principal's stream never changes these rules.

An oversize or invalidly encoded audio frame instead gets `invalid_params` on
`data`, leaves the stream open and does not consume its sequence or count toward
cumulative limits. The caller may retry the same sequence with valid audio.

Both stream operations are `mutate` management operations, available only to
local callers on the computer. Realtime tokens match only engines of kind
`realtime`. Duplicate engines key on kind, provider and model, so the same model
may be declared once per kind.

`open_watch` subscribes to the real `realtime.watch` transport for a recorded
call; `poll_watch` drains pushes without blocking. The case opens a watch after
attachment, makes the vendor's voice ask for help, and then ends the call. On
`gemini_live` it sends `realtime.tool_call`; on `openai_live` it queues a request
with `RecordingVendor::push_tool_call`. Forward the notifications drained by
`take_tool_calls` through the provider's normal vendor-event handling, not a
fabricated watch answer.

`configure_voice_front(agent_id, unavailable_reason)` sets up head fork readiness:
`None` makes it ready, `fork_unsupported` means its runner lacks fork answers,
and `fork_refused` means preparing the fork was refused. Configure the real head
fixture, not a fabricated token refusal. The cases check token refusal order,
reason preservation, no admission/usage/call and same-id retry. The default hook fails by name until an adapter implements it.
`open_stream` uses `media.stream_transcribe`; `open_watch` opens a long-lived push
watch, not a serial request.

`refuse_next_stream` injects one pre-acceptance `realtime_lane_full` ERROR and
rejects any other code with an error naming the hook. The first-frame case checks
only refusal semantics, never a provider's lane capacity; routing refusals come
from the routing peer instead. Stream `Partial`/`Final` scripts contain the
event members without `type`. `Output` can supply engine-level terminal metadata,
including a deliberately contradictory `{segments, no_speech: true}` answer.
The speech-check verdict is honored only when `has_speech_check` is true.
`engine_inputs` returns each forwarded kind's input object, including the actual
`bias` object; phrase bias forwards retained terms and omits `prompt` entirely.

Forward decoded `route.account_for` and `route.account_observe` requests to the
provided `RecordingRoutingPeer::call`, then wrap its decoded answer in the
routing wire envelope in a transport adapter. The peer answers synthetic account
ids, never credentials. Each renewal carries the account pin's id and generation
from the preceding admission or renewal answer. A refused renewal keeps its number,
so the next one takes the number after it.
`advance_clock` advances the shared peer clock and fires every due provider timer
before returning. Status polling uses a separate wall clock (30 seconds, every
50 ms), never advancing provider time to make work finish. The vendor peer keeps
the `openai_live` sessions the provider created and their scripted usage.

`RecordingVendor::live_usage` returns either a plain measurement array, meaning
routed-model usage only, or an object
`{"models":[{"provider":"fixture","model":"<routed model>","measurements":[...]}]}`.
The object scripts per-model billing: write the routed model's record even without
billed usage, and write a companion's record only when it has a nonzero billed
quantity. All records keep the call's admission decision id. `None` means the
vendor reported no usage.

## Current coverage

This kit covers job, object, usage/feed, stream, bias/pack, realtime token/call/watch
and reply-envelope/wire-extension cases. Unary and terminal-stream envelope cases
reject bare answers and extra top-level keys by name. The rule map lists every
`[pinned]` rule id from the
[media contract](../cortexkit-role-media/CONTRACT.md). Its completeness test rejects
missing or extra ids, unknown cases, pinned rules lacking marker-position ids and
exemptions that differ between the contract and the rule map. The five exemptions
include recounting bias with the engine's tokenizer after combining terms and
prompt (`not_observable`), and local-only stream management classification
(`not_observable`: the adapter has no management-op classification and no
remote-computer caller). The other exemptions are the hand-off message,
hand-off send-id and pack privacy helpers (`caller_side`, checked by the contract
crate's helper tests). Shared admission cases cover
jobs, queued/running streams, unattached tokens and attached calls, including
renewals, principal-scoped keys, lapse and exactly-once release.

The meta-tests run every mapped case against a conforming stateful fake and a
faulty fake and require the faulty result to name that case. Empty transcripts,
empty media, corrupt chunk reads, decimal rounding, excess fractional digits
and coefficient overflow have independent focused faults. Synthetic WAV fixtures,
exact durations and regeneration instructions
live under `test-vectors/media-v1/`. No recorded speech ships.

### Narrowings

The wire-extension case drives unknown engine kind, latency class and bias unit
through configured engine facts and the provider's describe answer, and rejects
an unknown member in a status request. It does not inject unknown describe groups
or job statuses into a provider that does not produce them. Groups, job status,
refusal class, charge basis, authentication method, measurement unit/role and
watch type share the contract crate's `open_enum!` decoder; its exhaustive
unknown-value round-trip tests cover those other enum paths, not this provider
case.

The watch case checks principal admission, tool-call then ended push order,
call ids, timestamps, optional string tools only on tool_call pushes, and that
what the token answer keeps secret (the pass and `connect_url` on `gemini_live`,
the addresses in the offer and answer on `openai_live`) never appears in a push or
an admission refusal. It does not observe the timing of `started`: watch admission requires
an already recorded call, and the contract does not require replay on subscription.
The adapter boundary does not capture provider logs or Debug output.
