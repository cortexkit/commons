# Changelog

## 0.3.14

- **For voice calls:** `realtime.token` takes `languages`, the person's languages in their own order, so the voice begins in the right one instead of guessing from the first word (`media.realtime.languages`). A provider that takes them lists the group `realtime_languages`.

## 0.3.13

- **For apps and media providers:** `media.prepare {kind, model?}` says that a job will probably come soon, for example when a person begins to record, so a local engine can load its model in time (`media.jobs.prepare`). A provider may ignore it, and older ones refuse an unknown operation, which callers don't show. New: `PrepareRequest`, `PrepareAnswer`, and `prepare.json` among the samples.

## 0.3.12

- **For media providers:** a provider may admit fewer local callers to live transcription and stream audio, and refuses the others as `not_admitted`. Text only.

## 0.3.11

- **For speech engines:** with a phrase limit, an engine keeps fewer names than its limit when its prompt has no room for all of them, and reports it in `bias_applied`. It no longer has to fail the recording. Text only.

## 0.3.10

- **For media providers:** use the transient `spending_unsettled` refusal or failure with retry advice when earlier spending could not be checked in time.

## 0.3.9

- **For media providers:** when a required spending check cannot answer, wait as `budget/v1` specifies and report `spend_check_unavailable` with a retry time, not a reached limit.

## 0.3.8

- `causes` beside `failure` in `StatusAnswer`, `WatchEvent` and `StreamFailure`
  (`media.failure.causes`): why it failed, in the shared form of `cortexkit-causes`. Kept as sent.
  `Failure`, the usage record and every code are unchanged.
- Contract: `detail.causes` may stand in every refusal, also in one whose members a rule pins exactly.

## 0.3.7

- No code change. **For the media provider:** `Describe::with_preferred(vec![])` writes
  `"preferred": []`, and without the call the member is absent. A router from
  `cortexkit-role-routing` 0.10.13 on sends `bias` to your local engine without `bias_limit` only
  where your declaration has the member, unless the engine is listed. A test now holds that an
  empty list is written.
- New sample `preferred_empty_list` in `describe.json`. The same row stays under its published name
  `preferred_empty_means_absent`, which is wrong: the two say different things.

## 0.3.6

- `incomplete` on a job's usage record goes only to a usage reader that declares the new capability
  `media-usage-incomplete/v1` (`USAGE_INCOMPLETE_CAPABILITY`, `media.feed.incomplete`). For any
  other reader the provider leaves the member out of `usage.read` and keeps the full record.
  **For readers:** the same `record_id` with and without `incomplete: true` is one record; keep
  `true`, in either order.

## 0.3.5

0.3.4 was never published: it asked for a `cortexkit-role-budget` that was too old for it.

- `errors::spend_limit_failure_detail` always names the `reason`, as a refused submit does. Without it
  an app couldn't tell a reached limit from other computers' spending that couldn't be checked.
- `check_usage_record` accepts `incomplete` on the failed or cancelled record of a job attempt that
  was sent and may be billed, when the provider can't learn the amount. It still refuses it on a
  done job, on a stream and on local work. **Readers first:** the usage reader stores and shows
  `incomplete` on a job's record before any provider sends it there.
- Describe and the declaration can carry `preferred`: engines on this computer that come before
  online ones, best first (`Describe::with_preferred`, `PreferredEngine`). The checker refuses a
  repeated entry, one that names no engine with `local: true` of the same answer, and a malformed
  one as `preferred_invalid`. An empty list puts no engine first, as none does, but says to the
  router that this provider takes `bias` for a local engine without `bias_limit`. **Always send
  the member**, also empty.
- An engine with `local: true` and no `bias_limit` takes a job or stream with `bias`, drops every
  term and the prompt, and reports that (`Engine::accepts_bias`, `bias::drop_bias`). For every
  online engine without a limit, `bias` stays refused.
- **For the media provider:** build describe and the declaration from the same list, keep both
  equal, and take an entry out as soon as the person chooses otherwise, the model is removed or it
  is too slow on this computer. Stop refusing `bias` for local engines without a limit.
  **Nobody has to go first:** a router from `cortexkit-role-routing` 0.7.9 on ignores the list
  until it declares the group `select_media_preferred`, by which it says that it puts the listed
  engines first; until then it may still pass over a local engine without a limit for a request
  with `bias: true`. Older routers refuse a declaration with any member besides
  `engines`.
- A usage record's `caller` can say what the person did (`UsageCaller::with_purpose`): `voice_call`,
  `dictation` or `voice_message`. `UsagePurpose` is an open word and only a label. Readers that
  don't know it ignore it.
- A caller can ask for word times: `words: true` in a transcribe input
  (`TranscribeInput::with_words`), new group `word_times` (`Group::WordTimes`). An engine without
  word times answers `words: []` and refuses nothing. **For the media provider:** read the member,
  then list the group. **For apps:** send it only to a provider that lists the group; an older one
  refuses the whole job. Nobody has to go first.
- New rule `media.jobs.resume` in the contract: once a vendor has accepted an attempt as a job of
  its own, a provider may go on with that same attempt after a restart, so that nobody pays twice
  for it. It may, but it doesn't have to. A caller waits for a job's status, and sends a
  replacement only for a job that has ended.

## 0.3.3

- `errors::routing_refusal_class` and the contract count `routing_not_ready` and
  `catalog_withdrawn` as transient, as the routing contract does. An app told the person that a
  job had failed, although a second try some seconds later would have worked.

## 0.3.2

- The message size checks measure a value without building its encoding, so
  checking a large message takes no extra memory.

## 0.3.1

- A `gemini_live` call has one admission. A repeated `realtime.token` renews it and
  no longer makes a new one, so the call stays on the account whose key it runs on,
  and it can last longer than its routing decision.
- An ended answer after a restart carries `failure` with code `module_restarted`, if
  the restart ended the call.
- `call_ended` before `call_started` may release the call's admission at once.
- The contract says that a refused renewal uses up its number, that a renewal
  answered with another account is refused as transient, and that neither a lapse
  before `call_started` nor a silence timeout gives a `failure`.

## 0.3.0

- Breaking: the call protocol `openai_realtime` is gone. Live calls run on
  `gemini_live` or `openai_live`. `CallProtocol::OpenAiRealtime` no longer
  exists; the string still decodes, as an unknown protocol.
- Breaking: the realtime purpose `dictation` is gone, and `voice_front` is the
  only one. `media.stream_transcribe`, live dictation on the computer, does not
  change. A provider refuses `realtime.token` with any other purpose as
  permanent `unsupported` with field `purpose`, where it checks the members,
  before any key, admission or cost. `RealtimePurpose` is now an open enum, so
  such a request decodes; it is no longer `Copy`. `TokenRequest::validate`
  reports the purpose, and `errors::purpose_unsupported` builds the refusal.
- Breaking: a request without `protocols`, or with an empty list, offers no
  protocol and ends in `protocol_unsupported`. It used to mean
  `openai_realtime`. Callers must list what they can carry. An empty list is
  valid now.
- Breaking: an answer always names its `protocol`, and one without it doesn't
  decode. `TokenAnswer::protocol` is no longer an `Option`, `TokenAnswer::new`
  takes the protocol as its last argument, and `with_protocol` is gone.
- On `gemini_live` Google may prefix a function's name with `thinker:`. A
  provider ignores the prefix in `realtime.tool_call`, so a caller may send the
  name either way. A caller returns its `function_result` to the vendor under
  the name without the prefix, or the vendor closes the connection. Add
  `realtime::tool_name_without_prefix`, `realtime::GEMINI_TOOL_PREFIX` and
  `ToolCallRequest::tool`, which a provider uses in place of `name`.
- Contract: `realtime.call_started` checks the vendor's id only against the
  call's `interaction_id`, and the provider starts no renewal on `gemini_live`,
  where the caller renews by asking for a token again. `connect_url` is where a
  caller opens a `gemini_live` call. Debug output of a token answer never prints
  it.
- Contract: a provider that is short of space may give up, before it refuses with
  `queue_full`, inputs of ended jobs and open uploads without an append for 600
  seconds (`media.objects.retention`). A caller that gets `unknown_object` or
  `upload_gone` uploads again. It never gives up a job's result while
  `media.jobs.idempotent` promises it to be readable, even when an ended job took
  that object as an input.
- Contract: a repeat of `realtime.token` for a recorded call with another
  `model`, `agent_id` or `purpose` is refused with permanent `call_id_reuse`, on
  `gemini_live` and on `openai_live`, before any admission, token or vendor call,
  and the recorded call goes on. On `openai_live` this comes before the offer is
  compared, which still ends the call when it differs. A caller that wants
  another model or agent starts a new call with a new `call_id`. `decision_id`
  and `protocols` may differ, but `protocols` must still offer the call's
  protocol.
- `cortexkit-role-routing` 0.10 keeps re-exporting media 0.2's engine types, so
  a program that uses it together with media 0.3 has two separate Rust `Engine`
  types until routing's next breaking release. Their JSON is the same.

## 0.2.3

- Contract: the provider itself keeps the person's media rule (new rule
  `media.privacy.enforced`). A remote engine for a kind the person keeps local
  is refused with permanent `privacy_local_only`, before routing admission,
  spend, vendor call or stored row. A caller's own check only spares the person
  that refusal.
- Add `errors::PRIVACY_LOCAL_ONLY` and the refusal builder
  `errors::privacy_local_only`, and the refusal's vector in `refusals.json`.

## 0.2.2

- Types for `openai_live`: `CallProtocol::OpenAiLive`; `TokenRequest` gains
  `offer_sdp` with `check_offer_sdp` and the refusal builder
  `errors::offer_sdp_invalid`; `TokenAnswer` gains `answer_sdp` and
  `vendor_session_id` and the `TokenAnswer::openai_live` constructor, and
  omits `token` and `token_ref` from the wire when they are empty.
  `TokenAnswer::validate` requires both empty on an `openai_live` answer and
  both non-empty on every other one. `CallEndedRequest` gains `video_ms`
  (0 to 86,400,000), `Source` gains `CallerReported`, and `MeasurementRole`
  gains `InputVideo`. Debug never prints `offer_sdp` or `answer_sdp`.
  Answers and requests without the new members keep their 0.2.1 wire bytes.
- Contract: camera time on an `openai_live` call is a billed
  `caller_reported` measurement with the new open role `input_video` and unit
  `second`; with no `video_ms` the call's record has no `input_video`
  measurement and carries `incomplete: true` (`media.realtime.video`,
  `media.usage.record`).
- Contract: a third realtime call protocol, `openai_live` (OpenAI GPT-Live),
  where the provider creates the vendor session from the caller's WebRTC offer
  with its own key and joins it from its own server connection.
  `realtime.token` gains `offer_sdp` (request) and `answer_sdp` /
  `vendor_session_id` (answer); `token` and `token_ref` are absent on that
  protocol only. There is no call_started on it: the provider attaches the
  call itself. call_ended gains `video_ms`, the caller's measured camera time
  (new rules `media.realtime.offer` and `media.realtime.video`), and usage
  records gain the source `caller_reported`. The call has no renegotiation:
  a caller whose media connection needs a new offer ends the call and starts a
  new one.
- Contract text only: on `gemini_live` the caller renews the call permission
  by repeating `realtime.token`, and the provider does not renew it on its
  own (`media.realtime.token_ref`), and a provider that cannot tell whether
  its own vendor create succeeded ends the call rather than risk a second paid
  vendor call. `media.realtime.lapse` now says the
  provider can end the vendor call only after the caller's connection is
  gone, so the caller ends it on `ended` and the provider retries its cancel
  until it succeeds or the vendor's session limit passes; usage billed after
  the provider's end isn't in the call's records. `media.feed.retention`
  defines an installed usage reader as one configured in `supervisor.list`,
  enabled or not, and keeps every entry when that read fails.

## 0.2.1

- Contract: `gemini_live` realtime calls, where the provider creates the
  vendor call and the phone carries it alone. `realtime.token` gains
  `protocols` (request) and `protocol` / `interaction_id` (answer), with
  `protocol_unsupported`; one vendor call per (principal, call_id). New
  `realtime.tool_call` and `realtime.call_report` (idempotent per
  `tool_call_id` and `seq`), the `say` watch event, `final` on
  call_ended, the lapse rules, and `incomplete` on usage records.
- Contract: `media.feed.retention` lets a provider delete acknowledged
  entries after a stated grace period, or entries older than 30 days when
  no usage reader is installed; `head_seq` is the highest seq ever issued
  and pruning never lowers it.
- Add typed validators, a `protocol_unsupported` refusal builder, fixed tool
  result constants, and `CallReports` to apply reports once and deduplicate
  transcript lines and `said` ids. Reject explicit `incomplete: false` on decode.

## 0.2.0

- Image requests carry either `size` or `aspect_ratio`, with optional
  `resolution` only on the ratio form. In Rust, use `ImageInput::new(prompt)`
  with `with_size` or `with_aspect_ratio` instead of passing size to `new`.
- Add optional `aspect_ratio` and `audio` to video requests, and
  `aspect_ratios` and `audio` to engine declarations. Ratios match exactly;
  only `audio: true` requires soundtrack support.
- Add job input and engine fact checks. Upgrade providers before sending
  requests with the new members; requests using only `size` stay unchanged.

## 0.1.15

- Use a provider-minted budget request id to match paid media usage to its
  hold. Usage records carry it in optional `budget_request_id`, not in a
  caller-chosen work id.
- Add optional `failure` to realtime ended events and answers so provider-ended
  calls can report a terminal failure such as `spend_limit_reached`.

## 0.1.14

- Name `spend_limit_reached` for paid media. Request refusals carry the shared
  `budget/v1` detail; terminal failures carry the limit as string members of
  the existing detail map.

## 0.1.13

- Add optional `feed: {id, head_seq}` to `usage.read`. This additive change
  lets readers reset stale cursors when numbering changes or moves backwards.
  Replies without `feed` keep their old wire shape and behavior. Readers must
  support `feed` before providers emit it.

## 0.1.12

- Add optional usage-record `caller` attribution with a stated nullable
  `agent_id` and nullable relayed `device` (`class`, `fingerprint`, `pairing_id`,
  `name`). Absent attribution means unknown ownership, never nobody. Caller is
  immutable record content and follows the existing string bounds and
  contradiction quarantine.
- Add optional `agent_id` to `SubmitRequest` and `StreamRequest`, include it in
  submit idempotency comparison and copy it onto usage produced by jobs and
  streams. The existing realtime token `agent_id` feeds voice-front and dictation
  records the same way. Device attribution comes only from daemon-stamped
  federated scope, never request bodies; neither member changes route identity
  or permissions.
- Pin the `media.submit`, `media.stream_transcribe` and `realtime.token` wire
  operation names and add attribution vectors for relayed calls, local
  dictation, requests with and without `agent_id`, and records without `caller`.
- Readers first: a reader on an older version that refuses unknown members must
  adopt 0.1.12 before any provider emits `caller`. Providers must adopt 0.1.12
  before callers send `agent_id`, because older strict request decoders refuse
  the new member. Rust usage-record readers tolerate unknown members but discard
  `caller`; readers that expose typed attribution must adopt 0.1.12 before
  relying on it. Requests and records without the new members keep their old
  bytes.

## 0.1.11

- Include the principal when deriving attached-call usage record ids so calls
  with the same id under different principals cannot collide.
- Clarify that realtime watch `tool_call` events occur only on voice-front
  calls, never on dictation calls.

## 0.1.10

- Attached voice-front calls write one ended usage record per billed model,
  always including the routed model and including billed companion models.
  Derive stable record ids from call, provider and model, and carry the admission's
  decision id on every record, even when a companion model differs from the
  decision's model. Jobs, streams and dictation retain one record per attempt.
- Add `check_call_usage_records` for one call's record set, rejecting duplicate
  provider/model pairs with `invalid_usage_record` on `model` without changing
  usage-feed validation. Include two-model call and duplicate-model vectors.

## 0.1.9

- Refuse oversize or invalidly encoded stream audio with `invalid_params` on
  `data`, without holding, transcribing, counting or consuming its sequence;
  keep the stream open so the same sequence can be retried with valid audio.
  Distinguish this refusal from terminal cumulative input limits.
- Add optional HTTPS `connect_url` to token answers, bounded to 2,048 bytes and
  derived from the token's catalog base. Keep absent-member compatibility,
  constructor-based creation and token Debug redaction; deploy phone readers
  before providers send the new member.
- Extend shared realtime vectors and decoder regression coverage.
- Hold audio arriving before its open for up to 2,000 ms, scoped by principal
  and stream id. Apply sequence and limit rules on acceptance; refuse held
  requests if the open is refused or the grace expires. Ended ids have no grace;
  waiting frames share the eight-request window, with at most four unopened ids
  held per principal.

## 0.1.8

- Replace multi-frame streaming input with an open `media.stream_transcribe`
  request and ordinary `media.stream_audio` requests, each acknowledging a held
  frame with `{}`. Keep events and the open request's terminal answer unchanged.
  Deprecate, but retain, the old `AudioFrame` and `EndFrame` types.
- Pin a per-stream eight-request reorder window and principal-scoped lookup;
  unknown, foreign and closed streams refuse audio with `stream_closed`.
  Refuse the frame crossing cumulative byte or duration limits in its own reply
  with `input_too_large`, and end the open request with that failure.
- Both stream operations are local-only mutate management operations. Dictation
  token models also declare a realtime engine; tokens match only that kind and
  duplicate engines key on kind, provider and model.

## 0.1.7

- Refuse voice-front tokens with permanent `front_unavailable {reason}` when
  the head runner lacks fork answers (`fork_unsupported`) or fork preparation
  was refused (`fork_refused`). Check after principal, reused id and members,
  before routing; write nothing and allow the same call id to retry. Dictation
  is unaffected. Unknown reasons remain visible verbatim.
- Add optional open `WatchTool` (`ask`, `hand_off`) to `WatchEvent` and
  `check_watch_event` for tool-only-on-tool-call validation. Missing tool keeps
  the old wire bytes unchanged. Rust 0.1.6 readers already tolerate and discard
  tool; producers must check other-language readers before sending it.
- Pin `media.stream_transcribe` and `realtime.watch` wire operation names and
  explain that watch is a long-lived push operation, not a serial request.
- Extend shared realtime/refusal vectors and regression tests.

## 0.1.6

- Add `Source::RequestDerived` (`request_derived`) for quantities computed from
  the request as sent under the vendor's first-party documented billing rule.
  The vendor's counting definition wins; an otherwise undefined text-character
  count defaults to Unicode scalar values after truncation or normalization.
- Allow billed request-derived usage only on `done` records and only when the
  vendor reply has no defined billed quantity for the same role and unit.
  Failed, cancelled and ended records carry it only as observed. Record checks
  reject non-done billing and concurrent vendor-reply/request-derived billing
  for the same role and unit. Observed usage stays unpriced; billed usage uses
  the same catalog rate, such as `rate.input.per_character`, regardless of source.
- Readers first: the source set is closed. Upgrade the usage reader to decode
  `request_derived` before any provider emits it; older readers expose
  undecodable records as `raw` in the usage feed. Add a shared usage vector and
  round-trip and refusal tests.

## 0.1.5

- Add open measurement roles `input_image`, `output_image`, `output_video` and
  `cache_read`, all in tokens. `cache_read` reports text input tokens served
  from the vendor's cache, including in media jobs.
- Document exact same-named token billing rates and the unit-billed
  `rate.<role>.per_<unit>` lookup. Unknown roles still round-trip unchanged;
  readers do not need an upgrade before engines emit the new names.

## 0.1.4

- Key engine identity and describe/declaration set equality by
  `(kind, provider, model)`. The same kind and model may be served through
  different providers; a repeated full identity remains `duplicate_engine`.
- Allow the engine set to change while a provider runs, keeping describe and
  the declaration equal and listing only engines it can run right now. Update
  the declaration through `catalog.update_role_declarations` when the daemon
  advertises it in `HELLO_ACK`; otherwise change it only at start. Remove a lost
  engine before refusing its jobs where possible; accepted jobs keep their rules.
- Readers first: media 0.1.3 readers, and routing's declaration parser before
  `cortexkit-role-routing` 0.7.12, reject the same `(kind, model)` under two
  providers as `duplicate_engine`. Do not declare such a pair until the router
  runs routing 0.7.12 or later.
- Add shared describe identity vectors without changing existing vector bytes.

## 0.1.3

- Pin every successful reply, including a streamed call's terminal reply, to a
  RESPONSE body exactly `{"result": <answer>}`. STREAM_DATA event bodies and
  referenced output-object contents stay unwrapped; refusals remain ERROR
  frames `{code, message, detail}`.
- Add `wire::reply_body`, `wire::read_reply` and `wire::ReplyShapeError`, parallel
  to routing's helpers, refusing bare answers and extra top-level keys by name.

## 0.1.2

- Newly refuse usage quantities whose coefficient (all digits with the decimal
  point removed) exceeds 9223372036854775807, even with at most 9 fractional
  digits, as `invalid_usage_record` with field `quantity`. For example,
  `9223372036.854775808` and `9223372036854775807.999999999` are now malformed.
- Correct 0.1.1's wrong claim that bounding only the whole part and fractional
  digit count lets a fixed-point ledger store every valid quantity exactly.
  The ledger needs the entire coefficient to fit one signed 64-bit integer,
  together with a scale of at most 9. Decimal shape rules are unchanged.
- Ship as a patch because no producer emits media usage yet. Add the valid
  coefficient edge `9223372036.854775807` and move the old whole-plus-fraction
  sample to the refusal vectors; the whole-number maximum remains valid.

## 0.1.1

- Newly refuse usage quantities with more than 9 fractional digits or a whole
  part above 9223372036854775807, as `invalid_usage_record` with field `quantity`,
  so the fixed-point ledger can store valid quantities exactly. Decimal shape rules
  are unchanged.
- Ship the stricter validation as a patch because no producer emits media usage
  yet, so no deployed value is affected. Add valid bound-edge and refused
  just-over vectors.

## 0.1.0

- Publish the media-provider/v1 contract, typed wire values, describe and payload
  checks, bias trimming and voice-front helpers with shared test vectors.
