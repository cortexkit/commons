# `session-description/v1` test vectors

These package-local bytes are normative examples, exposed by the
`test-vectors` feature. `FILES` lists every file except SHA256SUMS; that file
pins their SHA-256 bytes in FILES order, including this README. All ids and
names are made up.

- `requests.json`: both valid requests, and requests refused as
  `invalid_params`.
- `answers.json`: `members` lists every member of an answer, and no other
  exists. `answers` round-trip exactly, `null` members included.
  `read_leniently` carries unknown members at every level, among them the ones
  that may never be in an answer, with what a reader makes of it.
  `missing_members_of` is a full answer: without any single one of its members
  it is malformed.
- `callers.json`: who asks about what, and the refusal, or `null` for an
  answer. Every refusal of a caller that may not ask is the same body as the
  one for a ref that never existed.
- `constancy.json`: a first answer and later ones for the same scope ref,
  epoch and plan id. `allowed` says whether the later one keeps the rule.
- `refusals.json`: every refusal with its retry class, and one code of a later
  version.
