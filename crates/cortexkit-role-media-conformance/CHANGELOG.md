# Changelog

## 0.3.14

- New case `realtime_token_takes_languages`: a provider with the group `realtime_languages` refuses malformed lists, leaves out a language it doesn't know, and answers a repeat with other languages.
- Media contract 0.3.14.

## 0.3.13

- New case `prepare_starts_nothing`: a provider that knows `media.prepare` answers `{}`, also for a kind or model that it doesn't have, starts, records and admits nothing, and refuses a member it doesn't know. A provider without the operation passes.
- Media contract 0.3.13.

## 0.3.12

- `MediaSubject::stream_principal` lets an adapter name the principals behind the kit's two stream callers, for a provider that admits only some callers to streams. Adapters without it keep `alice` and `bob`.
- Media contract 0.3.12.

## 0.3.11

- Media contract 0.3.11.

## 0.3.10

- **For media providers:** the rule map records that checks for `spending_unsettled` need a budget owner outside the kit.

## 0.3.9

- **For media providers:** takes in `cortexkit-role-media` 0.3.9. Checks are unchanged.

## 0.3.8

- Uses `cortexkit-role-media` 0.3.8.
- `SubjectError::refused` leaves `detail.causes` out of the body, so a provider that says why it refused
  passes the cases that compare a refusal as a whole. **For adapters:** hand over the body as sent.

## 0.3.7

- Uses `cortexkit-role-media` 0.3.7.
- New case `bias_local_sends_preferred`: a provider that takes `bias` for a local engine without
  `bias_limit` has the member `preferred` in describe and in the declaration, also as an empty list.
  Without it a router sends the person's words to another engine, or refuses the voice message.
  **For adapters:** not applicable until the adapter implements the new hook `declares_preferred`.
  `preferred_declaration` stays as it is.

## 0.3.6

- Uses `cortexkit-role-media` 0.3.6.

## 0.3.5

- Uses `cortexkit-role-media` 0.3.5.
- New case `restart_with_vendor_job_ends_once`: the provider restarts while a vendor works on a job
  that it has accepted. The attempt ends once, as `module_restarted` or as the same attempt that
  went on, and the vendor gets no second start for it. **For adapters:** the case is not applicable
  until the adapter names the kind with `Capabilities::with_vendor_job_kind` and plays the new
  `ScriptStep::VendorJob` through `RecordingVendor::start_job`, `job_output` and `cancel_job`.

- New case `describe_preferred_matches_declaration`: the list of engines that come first is the same
  in describe and in the declaration, in the same order, also after an entry was taken out or put
  back. **For adapters:** not applicable until the adapter implements the new hooks
  `configure_preferred` and `preferred_declaration`.
- New case `submit_words_without_word_times`: an engine without word times answers a job with
  `words: true` with its text and empty `words`. Not applicable without the group `word_times`.
- New cases `bias_local_without_limit` and `stream_bias_local_without_limit`: a job or a stream with
  `bias` on a local engine without `bias_limit` runs and reports every term as dropped. A provider
  that still refuses it fails them. `submit_refuses_outside_declared_facts` therefore wants the
  refusal of `input.bias` only from online engines. `describe_checker_codes` knows
  `preferred_invalid`.

## 0.3.4

- `refused_submit_not_remembered` also asks for a transient refusal when routing answers
  `routing_not_ready` or `catalog_withdrawn`. Uses `cortexkit-role-media` 0.3.3.

## 0.3.3

- Uses `cortexkit-role-media` 0.3.2. The cases are the same.

## 0.3.2

- A `gemini_live` call keeps the admission of its first token. Every repeat of
  `realtime.token`, before and after `call_started`, must send routing exactly one
  renewal of it: numbered `<admission_id>/renew/<n>` from 1, with the pin of the
  latest answer and without `decision_id`. A provider that admits the call again, as
  0.3.1 demanded, now fails `stream_realtime_admission_lifecycle` and
  `gemini_live_token_repeat`. So does one that renews by itself, on a timer or at
  `call_started`.
- `gemini_live_token_repeat` also sends the first request's `decision_id`, another
  one, and one that is too long, which must give `invalid_params`.
- `gemini_live_renewal_refused` and `gemini_live_renewal_other_account` are new:
  when routing refuses the renewal, or answers another account or credential, the
  repeat gives `routing_refused` and no token. The call keeps the time it had, and
  the next granted repeat works.
- `gemini_live_unattached_lapse` is new: a call whose admission lapses before
  `call_started` has ended without a record, and a repeat gives `call_id_reuse`.
- `call_end_writes_one_record` and `ended_call_never_reattaches`: a call that ran
  when the provider restarted must answer every `call_ended` with `failure` code
  `module_restarted`. One that had ended before the restart answers as before, with
  no `failure`. 0.3.1 refused that `failure`.
- `call_ended_unrecorded` accepts a provider that releases the admission of an
  unattached `gemini_live` call at once, and one that leaves it to lapse. It refuses
  a second release and any record.
- `realtime_token_uses_requested_model` looks at the call's admission, no longer at
  the last request to routing, which can be a renewal.

## 0.3.1

- Run `openai_live` usage cases with routed-model seconds by default; adapters
  can opt into per-model billing fixtures with `with_openai_live_companion_model`.

## 0.3.0

- Pin cortexkit-role-media 0.3.0.
- Breaking for adapters: the general cases about live calls run on the models set
  with `with_gemini_live_model` and `with_openai_live_model`, once per model. An
  adapter that sets neither gets `NotApplicable` for them. No case uses the
  realtime models `realtime-a` and `realtime-b` any more.
- Breaking for adapters: `RecordingVendor::open_session` and `session` are gone.
  On an `openai_live` session, feed the provider the usage from
  `RecordingVendor::live_usage`, which the kit sets with `script_live_usage`, and
  the requests for help from `take_tool_calls`.
- `realtime_token_refuses_unknown_purpose`: `purpose: "dictation"`, or another
  unknown purpose, gives permanent `unsupported` with field `purpose`, without
  admission, usage or vendor call, and the call_id stays usable. It replaces
  `realtime_front_dictation`.
- `gemini_live_tool_name_prefix`: `thinker:ask` and `thinker:hand_off` are handled
  as `ask` and `hand_off`, in the answer, the watch event and a repeat.
- `live_call_token_repeat_other_call`, once per live model: a repeat with another
  `model` or `agent_id` gives permanent `call_id_reuse`, one with an unknown
  purpose stays `unsupported`, and one that doesn't offer the call's protocol
  gives `protocol_unsupported`. None of them makes an admission, writes usage or
  reaches the vendor, and the call goes on. A repeat with another `decision_id`,
  or with fewer protocols that still include the call's, is answered. For this
  case the kit installs a second realtime model, `<live model>-other`, and
  configures a second agent of `alice`, `other-agent`. An adapter without
  `configure_engines` gets `NotApplicable`.
- `openai_live_protocol_before_admission` is new. It and the `gemini_live` case
  check an absent list, an empty list and a list of other protocols.
- `realtime_dictation_requires_realtime_engine` is now
  `realtime_token_requires_realtime_engine`, and
  `openai_live_video_other_protocol` is now
  `call_ended_refuses_other_protocol_members`, which also checks `final` on
  `openai_live`.
- `realtime_token_refuses_recorded_call` and `gemini_live_no_say_on_dictation` are
  gone with their rules. A recorded call takes a repeat on both protocols
  (`gemini_live_token_repeat`, `openai_live_offer_repeat`); only another offer is
  refused (`openai_live_offer_change_ends_call`).
- `stream_realtime_admission_lifecycle` also checks that a provider never renews a
  `gemini_live` admission itself, and that a repeated token does renew the call.
- `objects_retained_for_one_hour` and `committed_upload_is_object` send the
  request with conflicting object facts before the job that uses the object, since
  a provider short of space may give up an ended job's inputs.

## 0.2.20

- Pin cortexkit-role-media 0.2.3.
- Rule map: `media.privacy.enforced`. Four cases check that the provider keeps
  the person's media rule itself: a remote job, stream and token are refused with
  permanent `privacy_local_only`, without members and with no routing admission,
  vendor call or usage row; invalid members, an unsupported model and an unknown
  agent keep their own refusals; the refused ids stay usable; a repeat of an
  accepted job returns it; a queued job fails with the same code; and a repeated
  token is checked again without ending the running call.
- `MediaSubject` gains `configure_media_rule(kind, rule)`. Its default can't set
  the rule, so adapters that don't implement it compile unchanged and get
  `NotApplicable` for the four cases.

## 0.2.19

- Pin cortexkit-role-media 0.2.2.
- Opt-in `openai_live` cases through `Capabilities::with_openai_live_model`:
  the offer is refused before admission without consuming call_id, an equal
  offer repeat answers the recorded answer with no second vendor session, a
  different offer ends the call and its vendor session, call_started gives
  token_call_mismatch, `video_ms` is refused on another protocol and recorded
  as the smaller of it and the attached duration (billed, `caller_reported`,
  role `input_video`), a call ended without it is `incomplete`, relayed tool
  calls and reports give unknown_call, and the watch sends no `say`.
- `RecordingVendor` gains `create_live_session`, `close_live_session` and
  `live_sessions` (with `LiveSession`), which adapters that declare an
  `openai_live` model forward their provider's vendor creates and closes to.
- Rule map: `media.realtime.offer` and `media.realtime.video`.

## 0.2.18

- Pass the Gemini Live dictation no-`say` case when `realtime.token` refuses
  dictation with permanent `unsupported` naming `model`. When a token is
  issued, the case still attaches and checks that no `say` event is sent.

## 0.2.17

- Pin cortexkit-role-media 0.2.1.
- Opt-in Gemini Live cases through `Capabilities::with_gemini_live_model`.
  Exercise protocol refusal order, token repeats, relayed tool deadlines and
  idempotency, report and final usage, ended calls, and dictation watches.
  Adapters deliver test agent replies through `push_voice_front_reply`.

## 0.2.16

- Pin media `=0.2.0`. Check both image request forms, malformed image and
  video shapes, exact matching against declared aspect ratios and resolutions,
  and video audio requirements.

## 0.2.15

- Pin media `=0.1.15` (budget request ids on usage and terminal failures on
  realtime call end). No check changes.

## 0.2.14

- Pin media `=0.1.14` (spend-limit refusals and failures). No check changes.

## 0.2.13

- Pin media `=0.1.13`. Add a scripted reader reset scenario and a provider case
  that validates optional usage-feed identities. These checks are additive;
  existing provider adapters need no changes.

## 0.2.12

- Pin media `=0.1.12` and add `submit_agent_id_usage_attribution`, covering
  submits with and without a stated agent, stable replay, `agent_id` reuse
  refusal, unknown attribution when absent, and usage records echoing the stated
  agent. A deliberately incorrect implementation fails this named case.
- Propagate stated agents through the fake provider's job, stream, voice-front
  and dictation records, including companion-model records and unchanged
  redelivery. Local streams have no device attribution.
- Readers first: use media 0.1.12 providers before sending request `agent_id`,
  and media 0.1.12 readers before relying on typed `caller` attribution. Any
  reader on an older version that refuses unknown members must adopt 0.1.12
  before any provider emits `caller`. Older strict request readers refuse
  `agent_id`; Rust usage-record readers tolerate but discard `caller`. Absent
  new members preserve the old wire bytes.

## 0.2.11

- Select unsupported languages, formats, voices, sizes, resolutions and
  qualities using the engine's declared catalog rather than assuming specific
  values are unsupported. Skip only the language probe when no language limit
  is declared or every language candidate is supported; the other fact checks
  still run. Report the case as not applicable when no fact can be probed.
- Keep the media contract pin at `=0.1.11`.

## 0.2.10

- Support fixed catalogs through the existing unsupported `configure_engines`
  hook response. Synthetic-declaration cases become not applicable, with reasons;
  other cases use the provider's declared catalog.
- Do not call `usage.read` for local providers that declare no `usage_feed`, and
  skip direct usage-entry seeding when that group is absent. Declared feeds keep
  their existing record checks.
- Derive transcription input-limit probes and language from describe, using
  uploads for larger probes and reporting limits over the 16 MiB test budget as
  not applicable.
- Report output cases for undeclared engine kinds as not applicable. Check
  unsupported input facts only for declared kinds, and require undeclared kinds
  to refuse on `kind`.
- Keep the media contract pin at `=0.1.11`.

## 0.2.9

- Add the opt-in `Capabilities::with_local_provider(true)` job mode. Job engines
  are local, terminal and replay cases skip billing waits, and optional supplied
  usage records still undergo the media contract's record checks.
- Report remote routing/admission and record-dependent vendor usage/feed cases
  as not applicable in local mode, with reasons. Remote mode remains the default.
- Keep the media contract pin at `=0.1.11`, whose `media.usage.attempt` rule allows
  local work to omit usage records.

## 0.2.8

- Pin media `=0.1.11` and include the principal in attached-call usage record ids
  in the reference provider. Check distinct record ids for the same call under
  different principals.
- Exercise realtime watch tools on voice-front calls rather than dictation
  calls, preserving principal isolation, refusal redaction and end events.
- Reject providers that forward vendor tool calls through a dictation watch.

## 0.2.7

- Pin media 0.1.10 and check attached-call usage per billed model, including
  routed token usage and companion transcription seconds, stable redelivery,
  admission decision attribution and duplicate-model rejection.

## 0.2.6

- Pin media `=0.1.9` with per-frame invalid-data refusals and optional token
  `connect_url`, preserving absent-member compatibility and readers-first rollout.
- Check that oversize and invalidly encoded audio frames refuse on `data`,
  leave the stream and sequence open for a valid retry, never reach the engine
  and do not count toward cumulative limits. Reject faulty providers that
  consume the refused sequence or close the stream.
- Check audio arriving before its open, unknown-id grace expiry and immediate
  refusal for ended ids. Extend the reference provider with principal-scoped
  open waiting, ordered release, the eight-request window and four-id cap.

## 0.2.5

- Pin media 0.1.8 and change stream adapters to open a long-lived request and
  send ordinary `media.stream_audio` requests, observing their own replies.
- Check in-window reordering, out-of-window refusal, principal isolation and
  crossing-frame limit refusals, with independent faulty-provider tests.
- Refresh the streaming rule map, vectors and adapter guidance.
- Check that dictation tokens refuse transcription-only engine declarations,
  then accept the same model when it is also declared with kind `realtime`.

## 0.2.4

- Pin media `=0.1.7` for voice-front availability refusals, optional open watch
  tools and pinned `media.stream_transcribe` / `realtime.watch` operation names.
- Add `configure_voice_front` to set agent-head fork readiness. Its default
  returns a named hook error, so adapters cannot silently skip coverage.
- Check refusal reasons, ordering before routing and after identity/id/member
  checks, no admission or usage writes, no recorded call, same-id retries, and
  dictation independence, with deliberately faulty subjects for each case.
- Validate watch tool shape and presence only on tool_call pushes, with faulty
  subjects for non-string tools and tools on ended pushes.

## 0.2.3

- Pin media `=0.1.6` with the closed measurement source `request_derived`, billed
  only on done records without a vendor-reported billed quantity for that role
  and unit. Failed, cancelled and ended records carry it only as observed.
- Add a request-derived usage-preservation case. A faulty subject that
  rewrites the measurement's source fails that case, and the kit's own tests
  check that it does.
- Readers first: upgrade the usage reader to decode `request_derived` before
  any provider emits it; an older reader exposes undecodable records as `raw`
  in the usage feed.

## 0.2.2

- Pin media `=0.1.5` with the token measurement roles `input_image`,
  `output_image`, `output_video` and `cache_read`.
- Add one usage-preservation case per new role, with independent faulty
  subjects that rewrite the role. Unknown roles remain accepted by the open
  contract decoder.

## 0.2.1

- Pin media `=0.1.4`, whose engine identity is `(kind, provider, model)` and whose
  engine set may change at runtime with describe and the declaration kept equal.
- Compare describe/declaration sets by the full identity. Exercise the same
  kind and model under two providers, declaration order independence, missing
  providers and duplicated provider identities with focused faulty subjects.
- Routers must run `cortexkit-role-routing` 0.7.12 or later before providers
  declare the same `(kind, model)` under two providers; older parsers reject the
  pair and refuse the whole declaration.

## 0.2.0

Breaking: `call_as` now returns the raw RESPONSE body; adapters stop unwrapping.
`StreamObservation::answer` now returns the raw terminal RESPONSE body too.
Both include `{"result": <answer>}`; STREAM_DATA event bodies and referenced
output-object contents stay unwrapped. Refusals still carry the complete ERROR
body through `SubjectError::refused`.

- Pin media `=0.1.3` and check success bodies centrally with `wire::read_reply`.
- Add `reply_envelope` and `stream_reply_envelope` cases with independent bare
  and extra-key faulty providers, mapped to the pinned reply-envelope rule.
- Bump the kit's minor version because existing adapters returning decoded
  answers must change to preserve the provider's RESPONSE body.

## 0.1.2

- Pin media `=0.1.2`, which newly refuses quantities whose coefficient (all
  digits with the decimal point removed) exceeds 9223372036854775807, including
  `9223372036.854775808` and `9223372036854775807.999999999`, even with at most
  9 fractional digits. The refusal remains `invalid_usage_record`, field `quantity`.
- Correct 0.1.1's wrong stated reason: bounding only the whole part and fraction
  length did not ensure exact ledger storage as one signed 64-bit coefficient
  and a scale of at most 9. Use valid exact decimals in the kit fixtures.
- Keep the 10-fractional-digit faulty provider in `usage_quantity_bounds` and
  add `usage_quantity_coefficient_bounds` with an independent coefficient-overflow
  faulty provider. Ship as a patch because no producer emits media usage yet.

## 0.1.1

- Pin media `=0.1.1`, which newly refuses usage quantities with more than
  9 fractional digits or a whole part above 9223372036854775807. Use bounded
  exact decimals in fixtures and check that a provider emitting 10 fractional
  digits fails the named `usage_quantity_bounds` case.
- Ship the stricter validation as a patch because no producer emits media usage
  yet, so no deployed value is affected.

## 0.1.0

- Initial subject interface, generated audio fixtures, and job, object, usage and
  job-admission conformance cases for media-provider/v1.
- Add stream transport hooks and stream, bias/pack, realtime token, call lifecycle
  and shared stream/call admission cases, each checked against focused faulty fakes.
- Complete the rule map and exemption checks for every pinned media rule, with
  wire-extension and realtime-watch cases defended by focused faulty fakes.
