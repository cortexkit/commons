# `awaited-work/v1` test vectors

These wire examples ship with the crate and are exposed by the `test-vectors`
feature. `SHA256SUMS` pins their bytes, including this README, in `FILES` order.
All IDs and messages are invented.

- `requests.json`: one valid request envelope per operation, finish and
  progress requests with `notice_record`, open and progress requests with
  `card_id`, a finish request with `more: null`,
  and malformed or unknown members that prevent decoding. The valid finish and
  progress envelopes omit `notice_record` and retain their original bytes; the
  valid open and progress envelopes omit `card_id` and retain their original
  bytes.
- `bounds.json`: valid boundary inputs and invalid inputs that decode but fail
  bounds checks with `invalid_params`. Each rejected input names its field.
  Multibyte strings distinguish scalar counts from byte counts. Notice-record
  examples cover writer syntax and both opaque-id bounds; `card_id` examples
  cover the same printable-ASCII bounds on open and progress.
- `refusals.json`: every v1 refusal code, a writer-mismatch `invalid_params`
  refusal naming `notice_record.writer`, and one future code. All are terminal:
  the caller falls back rather than retrying the unchanged request.
- `replies.json`: item, sync, and list replies with future members, plus all v1
  item states, one future item state, and an open item carrying `card_id`.
