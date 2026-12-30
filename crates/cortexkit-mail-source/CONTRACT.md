# Mail-source matching v1

## Matching

### Addresses

Compare whole bare addresses. The picker supplies the assigned recipient. The
source extracts complete addresses from To and Cc, leaving out entries it cannot
parse. The display name, Bcc, body and other messages in the same conversation
are not evidence. For example, the header `Ada <eve@example.org>` supplies
`eve@example.org`, not `ada@example.org`; the bare address parser does not
accept the whole header as an address.

A bare address is at most 100 bytes, with exactly one `@` and a nonempty part
on each side. The local part is nonempty atoms separated by dots. Each atom
uses ASCII letters, digits or the characters `!#$%&'+-/=^_` plus backtick,
`{|}~`. An apostrophe is a literal character, not a way to quote the address.
The domain is one or more dot-separated ASCII labels of 1–63 bytes each.
Labels use letters, digits and interior hyphens. No lookups are performed.
This syntax rejects display names, comments, angle brackets, lists,
commas, semicolons, quoted local parts, domain literals, wildcards, blanks,
controls and non-ASCII. Nothing is trimmed or converted to punycode.

The key is the entire address in ASCII lowercase. Equality and hashing use
the key, while display and rule serialization keep the accepted spelling.
Dots and `+tag` remain significant. No alias inference or domain suffix
matching is performed. Address debug output omits the spelling and key.

### Subjects

A filter must contain at least one non-whitespace Unicode scalar, contain no
Unicode controls, and have at most 256 Unicode scalars before normalization.
It keeps its original spelling. The source supplies a decoded, unfolded Subject
or no subject if it cannot obtain a usable value. No subject fails a configured
filter; it does not affect a rule without that filter.

On each side, normalize to NFC, lowercase each Unicode scalar without a locale
or surrounding context, map final sigma (`ς`) to ordinary sigma (`σ`), then
normalize to NFC again. Thus `ΟΣ` and `ος` match each other in either direction.
This is not full case folding: `ẞ` matches `ß`, not `SS`, and `İ` becomes `i`
followed by a combining dot, not plain `i`. Compare by literal substring, not
regular expression. Accents, punctuation, and spaces are not stripped. NFC
composes `cafe` followed by a combining acute accent into `café`; when a mark
does not compose, a candidate ending immediately before a Unicode combining
mark is also refused. This keeps a prefix from matching by dropping that mark.
Later candidates are still eligible. There is no word-boundary requirement.

### Rules and messages

A rule is a JSON object with exactly `"all_new": true`, or with `"from"`,
`"subject_contains"`, or both. `from` is a list of 1–32 bare addresses with no
duplicate keys. `subject_contains` is one subject filter string. Values cannot
be null, and unrecognized and duplicate member names are refused, even if the
repeated values agree. Parse the raw JSON text with `Rule::from_json` or direct
Serde deserialization. A JSON map or value that has already discarded
duplicate names is not a suitable validation boundary.

`matches` checks a single parsed message without considering receipt time.
The assigned recipient must be in the parsed To/Cc list and all the configured
filters must match that same message. A From constraint needs exactly one
unambiguous sender that matches a listed address; a missing, malformed or
conflicting sender is unusable. Without a From constraint, the sender does not
matter. From is not proof of identity. `all_new` still requires the recipient
and does not bypass the receipt/history checks in `admits`.

### Receipt times and history

A history is a JSON array of 1–1,000 objects, oldest first, each with exactly
`revision`, `effective_ms` and `rule`. A revision is opaque, nonempty ASCII
decimal text. Preserve leading zeros; no numeric order or uniqueness is
inferred from revisions. `effective_ms` is a signed 64-bit integer UTC epoch
millisecond. Effective times must strictly increase; empty, oversized and
unordered histories, including equal effective times, are refused. Objects
and nested rules reject nulls, unknown names and duplicate names. Parse raw
JSON with `RuleHistory::from_json` or directly with Serde.

The source must check that any recorded `until_ms` boundaries prove continuity
and supply only a contiguous segment of one assignment's history ending at its
current rule. A gap, stale current rule, or unknown ordering is not permission;
do not infer a missing rule interval or join history across a gap. The crate
does not receive interval end times and cannot verify history continuity itself.

Receipt must be a trustworthy provider time, not the sender's Date or the time
of local sync. An exact instant uses equal bounds; otherwise pass the inclusive
range of all possible times. Reversed ranges are refused. A missing receipt is
a no. For millisecond precision, use the milliseconds directly. For second
precision, round both bounds and all effective times down to integer seconds
(including negatives, so −1 ms is in second −1). Find the last rule whose
activation tick is at or before the latest possible tick. If no such rule
exists, or the earliest possible tick is not **strictly after** that rule's
activation tick, refuse. The entire activation or change tick belongs to
neither rule. A range that could touch a change tick or cross into another
rule's interval is refused. Otherwise both that receipt-time rule and the last
(current) rule must match the one message.

Before releasing anything, the source must verify the message is in the
selected account's Inbox, not junk, sent mail or a draft, and that the
assignment and authorization are current. The crate does not fetch mailbox
data, establish provider identity or grant permission.

## Errors

Error enums expose stable snake_case `code()` values and display only a code.
Raw JSON helpers use `invalid_json` for syntax failures and `invalid_rule_shape`
or `invalid_history_shape` for invalid member types or shapes, including unknown
and duplicate members. Nested rules that cannot be read as part of a history
are an invalid history shape. Validation errors may report a more specific
code. None of these errors quote input.
