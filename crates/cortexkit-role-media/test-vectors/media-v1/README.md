# Media v1 shared vectors

JSON files are UTF-8. Test quantities are decimal strings, never numbers.
Tokens are placeholders, not credentials. `SHA256SUMS` covers every other file.

`attribution.json` names the `media.submit` and `media.stream_transcribe` wire
operations and includes requests with and without `agent_id`. Its usage records
cover a relayed call with stated agent and daemon-stamped device, local
dictation with a stated agent and null device, and an absent caller. Caller is
record content, not identity or permission; absent caller means unknown owner.

`job-shapes.json` contains image submits by size and by aspect ratio, video
submits with and without a soundtrack, and the expected fields for invalid
shapes. `describe.json` includes image and video engine facts for matching, and
answers with and without `preferred`, the list of engines on this computer that come
first. An empty list and an absent one are both valid, but say different things
(`media.describe.preferred`): `preferred_empty_list` and `no_preferred_list`. The row
`preferred_empty_means_absent` holds the same value as `preferred_empty_list`; its name
is wrong and stays only because it was published. The rejected `preferred` lists name the entry in `field`.

`prepare.json` has requests of `media.prepare`, all of which answer `{}`, also for a kind or
model that the provider doesn't have, and malformed ones with the field they name.

`call-usage.json` is one attached voice-front call with routed realtime token
usage and billed companion transcription seconds. Both records carry the same
admission decision; the companion is not the model named by that decision.
Record ids are derived from the principal/call/provider/model tuple and redeliver
unchanged.
The duplicate-model refusal recipe selects records by zero-based `record_indices`.

Large examples are deterministic expansion recipes, not abbreviated wire values:

- chunks: generate exactly `decoded_bytes` copies of the byte `byte`, then
  standard padded base64-encode the result. The cases name 2,097,152 and
  2,097,153 decoded bytes. Reads use the stated length without expansion.
- budgets: each inline recipe becomes a media value with that many copies of
  byte 97, its actual sha256 and base64. Both inline values are individually
  legal. `text_bytes` becomes that many ASCII `a` characters in synthesis text.
- usage bounds: expand every string to `scalar_limit` copies of U+1F600,
  including open enum strings and map keys, except quantity, which is
  `9223372036.854775807`. Quantities have separate decimal bounds:
  at most 9 fractional digits and a coefficient (all digits with the decimal
  point removed) at most 9223372036854775807.
  `refused_records` names the malformed records and their refusal code and field.
  Distinct selector keys replace the first scalar with the
  corresponding U+1F601 through U+1F610. Failure.message uses 1,024 scalars;
  failure.detail has field and limit at 256 scalars each. Status and closed
  enums remain the stated values, so they cannot reach the generic string
  bound. Selectors and measurements each have 16 entries. The test validates
  the expanded record, increments each string/entry bound independently and
  rejects it. The local basis and other statuses are separate literal vectors.
- usage size: the oversize recipe expands failure.detail to contain the stated
  number of string-valued members, each the stated UTF-8 byte length. Tests
  construct records at 262,143, 262,144 and 262,145 encoded bytes. The size check
  rejects the latter two (the record bound is strictly less than 262,144).

Hand-off message expected strings are literal output bytes, not computed by the
helper under test. Each listed line break occurs in framing and transcript text.
The two send ids share one call id but have different principals. Usage feed
vectors deliberately include entries with both record/raw and with neither.
Realtime vectors keep the original watch event without tool and add ask, hand_off
and an unknown tool. Refusal vectors include both known front_unavailable reasons
and an unknown reason, all preserved verbatim as permanent refusals.
Realtime token answers name their protocol and cover absent and HTTPS connect_url members; the URL
over-length recipe fills to total_bytes, including the prefix. Stream invalid
data expands decoded_bytes copies of byte, then standard padded base64-encodes
them; each invalid frame refuses on data without consuming retry_seq.

| File | Gemini Live examples |
| --- | --- |
| `gemini-live.json` | Protocol offer and answer, protocol refusal, requests that offer no protocol, requests with an unknown purpose and their refusal, relayed tool and its three fixed results, tool names with and without the vendor's prefix, report and acknowledgement, final reports, a `say` push, incomplete usage, examples rejected for invalid lengths, counts, or member values, and a conflicting report repeat. |

Each `refused` row starts with the named `source`. Replace the value at `pointer`
with `value`, delete it for `remove`, repeat the string `repeat` or the array
member `array_item` `count` times, or generate `distinct` strings named `p0`,
`p1`, and so on. The expected refusal is permanent, with code `invalid_params`
unless the row supplies a `code`, and with the stated `field`. A row marked
`decode_refused` fails decoding before validation.

Both `token_requests_offering_none` are valid and end in `protocol_unsupported`.
Both `token_requests_unknown_purpose` give the refusal `purpose_unsupported`. The
two `tool_requests_same_tool` ask for the same tool, so either one is an equal
repeat of the other. In `tool_names`, `name` is what the vendor sent and
`function_result_name` the name the caller returns its result under.

For `padding`, use compact JSON with no trailing newline. For tool arguments,
replace the argument object with `{"padding":""}`. For the report, replace
`usage` with a list containing that object and count the encoded report without
`call_id`. For call end, replace the final reports with `parts` reports numbered
from 1, each with empty `transcript` and `said` lists and one such object in
`usage`. Subtract the encoded size of this scaffold from `bytes`, distribute
that many ASCII `a` characters as evenly as possible among the padding strings
(earliest strings take any remainder), and fill them. The encoded-size boundary
for call end counts the entire request. For `report_conflict`, apply
`report_request` first and then submit the conflicting request.

`openai-live.json` holds an `openai_live` token request with `offer_sdp`, its
answer without `token` and `token_ref`, an answer on another protocol, the
`offer_sdp` refusal, a call_ended with `video_ms`, and the call's usage record
with and without the `input_video` measurement. Its SDP is synthetic: every
address is in the documentation ranges 192.0.2.0/24 and 198.51.100.0/24, and
the ICE credentials and fingerprints are placeholders. Its `refused` rows use
the recipe language above, with three additions. `fill` replaces the value with
`prefix` followed by copies of `byte` up to `total_bytes` bytes, and the same
fill one byte shorter is accepted. `accepted` is a value at the same pointer
that passes the check. A `value` at a pointer the source lacks adds that
member. The `token_request` rows check the offer a provider requires on an
`openai_live` call, not the request's general validation.

Generated synthetic WAV fixtures and their generator belong to the conformance
kit, not the wire-contract crate. No recorded voice is shipped here.
