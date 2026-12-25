# Fleet records v1

This contract describes `cortexkit-fleet-records` 0.2.7. Its permission
record containers and signatures are incompatible with 0.1.0. Versions before
0.2.2 refuse a container with `digests` as `record_invalid`. Versions before
0.2.3 refuse a canonical `fleet-deny/v1` or `fleet-deny-lift/v1` record as
`kind_unexpected`, and a result with the reason `deny_unknown` as
`record_invalid`. Versions before 0.2.4 refuse a result with the reason
`needs_check` as `record_invalid`. Update every reader before anything writes either
of these kinds or a result with either of these reasons. Versions before 0.2.6 refuse a
revoke or a deny that is dated more than five minutes ahead as `issued_in_future` until
its time comes. That goes away by itself, so the order of the updates doesn't matter.
Versions before 0.2.7 refuse `digests` on a setting or a lift as `record_invalid`; see
"One signature for a whole card" for who has to be updated first.

Fleet records carry signed permission decisions and settings across machines.
A grant allows, a revoke takes a grant back, a deny forbids until a lift ends it.
Computer-signed results report what a guard did with a record. This contract
does not govern transport, local admission or storage, the schema of a grant's or
deny's payload, or how a person approves, revokes, denies or allows again.

## Encoding and signed container

Grants, revokes, settings, denies and lifts use a JSON container
`{record, signer, signature, digests?, payload?}`. Results use `{record, signature}`;
a result must not carry a container signer. `record` is the record object,
not a quoted string. Its UTF-8 bytes must be RFC 8785 JSON
Canonicalization Scheme (JCS) and at most 16 KiB. The consumer re-encodes the
parsed record and refuses differing bytes. JCS uses ECMAScript number
spellings and sorts object keys by UTF-16 code units. The outer container
need not be canonical, but its entire input is at most 109,910 bytes
(16 KiB + 87,382 + 1,024 + 5,120 for `digests`). `signature` and, when present, `payload` are
unpadded base64url. The signature text is at most 512 characters. Size
violations are `record_invalid` at check 1, before decoding the fields.
There is no payload on a revoke, lift or result; a container that has one is
`record_invalid`.

A grant's or deny's payload or a setting's value is a detached, JCS-encoded JSON value
of at most 64 KiB after base64url decoding. Records and detached values allow
at most 127 nested JSON objects or arrays, counting the root object or array
as depth one. Exceeding the limit is `record_invalid` for a record and
`payload_not_canonical` for a detached value. The detached value's digest is
lowercase SHA-256 hex of its exact bytes. The verifier checks canonical form
without interpreting the schema. Unknown members are refused at every level of the
container and record; the detached payload's own schema is not checked here.

Record ids and references to them are exactly 32 lowercase hex characters
(128 random bits for a new id). Digests and key fingerprints are exactly 64
lowercase hex characters. All signed integers must be in `0..=2^53−1`
inclusive so they round-trip losslessly in RFC 8785. Times are unsigned
milliseconds since the Unix epoch. Machine ids, including `box_id` and
`machine_id`, are exactly 32 lowercase hex characters. A `computers` list
contains 1–64 machine ids, sorted bytewise and unique.

## Record members

The signature binds the record's `kind`, directly for results and through the
record digest for all other kinds. A verifier refuses a kind it
wasn't asked for.
All members in the following tables are required unless marked optional.

| Kind | Members in addition to `kind` |
| --- | --- |
| `fleet-grant/v1` | `id`, `fleet_id`, `issuer`, `computers`, `payload_digest`, `issued_at_ms`, `deliver_until_ms` |
| `fleet-revoke/v1` | `id`, `fleet_id`, `issuer`, `computers`, `cancels`, `issued_at_ms` |
| `fleet-setting/v1` | `id`, `fleet_id`, `issuer`, `subject`, `value_digest`, `supersedes`, `generation`, `issued_at_ms` |
| `fleet-deny/v1` | `id`, `fleet_id`, `issuer`, `computers`, `payload_digest`, `issued_at_ms` |
| `fleet-deny-lift/v1` | `id`, `fleet_id`, `issuer`, `computers`, `lifts`, `issued_at_ms` |
| `fleet-record-result/v1` | `fleet_id`, `record_id`, `record_digest`, `machine_id`, `guard`, `state`, `reason?`, `superseded_by?`, `revision`, `at_ms` |

A container names its signer as `signer: {key: "device", fingerprint}` or
`{key: "computer", box_id}`. The kind decides which of them may sign:

| Kind | Device | Computer |
| --- | --- | --- |
| `fleet-grant/v1`, `fleet-setting/v1` | yes | no |
| `fleet-revoke/v1`, `fleet-deny/v1` | yes | yes |
| `fleet-deny-lift/v1` | yes | no |

So a computer can take a permission away or forbid something, and never allow it,
not even by lifting a deny. The signer is
not a record member and does not change the id. `fleet_id` identifies the fleet;
`issuer` identifies the guard that minted the permission record and enforces
it. A grant must list machines. A revoke, deny or lift may use either a list or the
literal string `"fleet"`. A setting applies to the entire fleet and has no
`computers` member. Its `subject` is `{guard, key}`. The first generation is
`1` with `supersedes: null`; a successor names the preceding setting id and
uses the preceding generation plus one. A setting cannot supersede its own
id. A grant's `deliver_until_ms` cannot precede `issued_at_ms`. Either case
is `record_invalid` at check 1.

A revoke's `cancels` list contains 1–64 objects. Each contains either
`grant_id` or `subject` (a `<kind>:<id>` string), and may narrow that cancel
with `row_key`, `action_id`, or both. The grant doesn't carry `row_key`.
The guard derives it from the payload row as
`<holder>|<subject.kind>:<subject.id>|<resource.key or *>`.

A deny forbids what its detached payload describes. It has no member that
allows, replaces or ends by itself, and no expiry. A lift's `lifts` list contains
1–64 objects `{deny_id, deny_digest}`, sorted bytewise by `deny_id` with no id
twice. `deny_digest` is the SHA-256 digest of the deny's canonical bytes. A lift
ends each deny whole; it can't narrow one to a row or an action.

A revoke can't name a deny and a lift can't name a grant: `deny_id` in `cancels`
and `grant_id` in `lifts` are unknown members, so the record is
`record_invalid`. The library can't tell what an id belongs to. The id of a deny
under `grant_id`, or of a grant under `deny_id`, matches no record there and has
no effect.

A result's `record_digest` is the SHA-256 digest of the reported record's
canonical bytes. `guard` names the reporter. Allowed states are `applied`,
`applied_overridden`, `waiting`, `refused`, `expired`, `removed`, and `superseded`.
`waiting` means this computer can't yet resolve the record and requires a
`reason` of `signer_unknown`, `guard_unavailable`, `deny_unknown` or `needs_check`.
These reasons are retryable, not terminal. With `refused`, `reason` is optional and may be a
refusal code or a guard-defined string that the library does not enumerate.
With `superseded`, `reason` may be `generation_conflict`.
Other states omit `reason`.
`deny_unknown` answers only a lift: a deny that it names isn't here yet. The
guard keeps the lift and reports `applied` when the deny arrives. A result doesn't
carry the kind of the record it answers, so the library accepts this reason on any
`waiting` result. The reader knows which record it asked about. It treats
`deny_unknown` on anything but a lift like an unknown reason and refuses the
result.
`needs_check` answers only a grant that was signed by a tap (see "Keys that sign
without a check"): this computer asks for more. A person can sign the same
permission again with the device's first key, and then it counts. The reader treats
the reason on anything but a grant like an unknown one.

These states answer a deny or a lift:

| Record | States |
| --- | --- |
| Deny | `applied`, `waiting`, `refused`, and `removed` once it is lifted |
| Lift | `applied`, `waiting`, `refused` |

`superseded_by`, when present with `superseded`, names the winning setting.
`at_ms` is the report timestamp. Local delivery states such as `queued`,
`pending` and `unconfirmed` are not signed results. A result has no
`signer` member: its signing key is bound to the
`machine_id` in the result.

## Keys and signatures

For every kind but a result, sign the RFC 8785 bytes of
`{"kind":"fleet-signature/v1","record_digest":"<sha256>","signer":<signer object>}`.
`record_digest` is exactly 64 lowercase hex characters of SHA-256 of the JCS
record bytes. `signing_input(record, signer)` builds this envelope. The
verifier reconstructs it from the canonical record bytes and the container
signer. A signature made with a different envelope kind, digest or signer
does not verify. A result instead signs its JCS record bytes directly, with
the distinct signed kind `fleet-record-result/v1`. There is no prefix in
either signing input.

### One signature for a whole card

A person who approves a card with several permissions checks once, and the
device signs once. The same holds for a card with several settings to confirm, or
several denies to lift. For 2 to 64 grants, settings and lifts, in any mix, sign the
RFC 8785 bytes of
`{"digests":["<sha256>",…],"kind":"signature-list/v1","signer":<signer object>}`.
`list_signing_input(digests, signer)` sorts the digests, refuses a double and
builds this text.
`digests` holds the same digest of each record as above, in strictly
ascending order, so one set of records has exactly one text. The signer is a
device.

Each grant, setting and lift still travels in a container of its own, which carries
the whole list as `digests` beside that one signature. So each can be verified,
stored, sent to another computer and removed without the others. Nothing in the
signature says which computers or times count: that stands in each record, and
its digest covers it. `encode_list_container` builds such a container. All other
rules of a kind stay as they are: a setting still needs its value beside it, and a
lift has no payload.

The number 64 is `MAX_DIGESTS`. Take it from the library, and tell the person
before you ask when there are more. A computer whose library is older than 0.2.5
refuses a list of more than 32, so nobody signs a longer one before every
computer that verifies has the newer library.

A library older than 0.2.7 refuses a list on a setting or a lift as `record_invalid`.
So nobody signs one before every computer that verifies this kind has the newer
library. Settings are verified by the CortexKit service alone; lifts by every program
that enforces permissions.

The verifier refuses a list with fewer than 2 or more than 64 entries, an entry
that isn't a lowercase SHA-256 hex, entries that aren't strictly ascending, and
a list on a revoke, a deny or a result, and a list beside a signer that isn't a device
(`record_invalid`, check 1).
At check 7 it refuses a list without the digest of this record's own bytes, and
then checks the signature over the list's text (`signature_invalid`).
A record that is signed alone keeps `fleet-signature/v1`. The two texts differ in `kind`, so
neither signature can pass as the other.

An entry can also be the digest of another JCS document that the same card
approves and that another contract defines, one that names its own type. This
crate can't tell and doesn't need to: it only looks for the record it verifies.
Whoever verifies the other document does it with `verify_list`: the list has the
shape above and holds the document's digest, and the signature verifies against
the signer's registered key. Whether that device may still approve is its own
check.

### Keys

Select the device algorithm from the registered key's length:

- **65 bytes**: uncompressed P-256 SEC1 point starting `04`; ASN.1 DER ECDSA
  signature over SHA-256. Valid signatures with either high or low S are accepted.
- **294 bytes**: exact RSA SubjectPublicKeyInfo DER with a 2048-bit modulus
  (top modulus bit set) and exponent 65537; 256-byte RSASSA-PKCS1-v1_5
  signature over SHA-256.

The device fingerprint is lowercase SHA-256 hex of the exact key bytes.
Computer keys are Ed25519: a 32-byte public key bound to the computer and a
64-byte signature. `KeyBook::device` supplies locally trusted keys with
their latest registration time and latest removal, if any. Retain removed
keys and their removal timestamps so revokes, denies and lifts can verify and
re-registration does not undo a removal. `KeyBook::computer` supplies all trusted Ed25519
key versions for the box (empty means unknown). Any listed version can
verify a signature, including one made before key rotation. Retain the keys of a
computer that has left the fleet, so that its revokes and denies still count. Do
not trust a
key provided by a record or add a device key based on another computer's claim.

### Keys that sign without a check

A device's key asks for the person's face, finger or password each time it signs.
For everyday permissions a device can have a second key that signs after a tap. The
signature can't show which of the two it was, so the key book has to.

- **Two lists.** `KeyBook::device` gives the first keys, `KeyBook::tap_device` the
  second ones. A book that doesn't have the second list leaves the function out and
  answers "unknown". A key that stands in both lists is unknown to both functions
  below, because nobody can tell what its signature is worth.
- **`verify` takes no tap.** It asks the first list, so a record signed with a second
  key is `signer_unknown`, as for every version of this crate before 0.2.4.
- **`verify_tapped` takes nothing else.** It asks the second list and accepts one
  form only: a grant with a signature of its own. A setting, a revoke, a deny, a
  lift, anything signed in a list, and a computer as the signer are
  `signer_form_refused` at check 4. All other checks are those of `verify`, in the
  same order.
- **What a tap may allow isn't decided here.** The caller asks the payload library
  whether the permission is an everyday one, and the computer's own setting whether
  a tap is enough. A caller of `verify_tapped` that asks neither would accept a tap
  for everything.
- **The first key's end is the second one's.** The book gives a second key the later
  of two removals: its own, and the removal or replacement of the first key it was
  registered with. A second key without a known first key isn't in the book.

A reader calls `verify` first, and `verify_tapped` only when the refusal is
`signer_unknown`. If that refuses with `signer_unknown` too, nobody knows the key.

## Verification order

`verify` checks every kind but results, and `verify_tapped` a grant that was signed
by a tap. The first failed check wins:

| # | Check | Refusals |
|---|---|---|
| 1 | Decode and validate the shape (including the container signer) and sizes; require canonical record bytes and an expected kind. Results are not accepted here. | `record_invalid`, `record_not_canonical`, `kind_unexpected` |
| 2 | The fleet matches. | `fleet_mismatch` |
| 3 | The record addresses this machine. A grant scoped to `"fleet"` is always refused. | `not_addressed`, `fleet_scope_refused` |
| 4 | The signer form is allowed for the kind. | `signer_form_refused` |
| 5 | The signing key is known. | `signer_unknown` |
| 6 | For grants, settings and lifts, check the device's removal history and current registration. A lift signed before the latest removal passes. Revokes and denies skip this check. | `signer_removed`, `signer_unknown` |
| 7 | With `digests`, the record's own digest is in the list. The signature over the envelope, or over the list's text, verifies against the registered key. | `signature_invalid` |
| 8 | `issued_at_ms` is no more than five minutes ahead of the receiver's current time. For a revoke and a deny it may be up to 48 hours ahead, because a phone or computer whose clock is wrong must not delay a "no". | `issued_in_future` |
| 9 | A grant's delivery deadline is at most seven days after `issued_at_ms`. When the caller says this is the first apply, refuse if the current time is strictly after the deadline. No other kind has a delivery deadline: a deny or lift counts whenever it arrives. | `window_too_long`, `expired` |
| 10 | For a grant, setting or deny, the detached value is present, JCS-canonical, and matches its signed digest, in that order. | `payload_missing`, `payload_not_canonical`, `payload_digest_mismatch` |

A reconnect keeps a device registration's original timestamp. A removal at
or after the latest registration means the device is unpaired. The table
shows checks 5 and 6 for device signatures; **Continue** means the signature
and later checks must still pass. First registration may be after signing.

| Device key state | `issued_at_ms` relative to removal | Grant | Setting | Revoke | Deny | Lift |
|---|---|---|---|---|---|---|
| Unknown | No known removal | `signer_unknown` | `signer_unknown` | `signer_unknown` | `signer_unknown` | `signer_unknown` |
| Registered, never removed | No removal | Continue | Continue | Continue | Continue | Continue |
| Removed, still unpaired | Before removal | `signer_removed` | `signer_removed` | Continue | Continue | Continue |
| Removed, still unpaired | At or after removal | `signer_unknown` | `signer_unknown` | Continue | Continue | `signer_unknown` |
| Re-registered | Before latest removal | `signer_removed` | `signer_removed` | Continue | Continue | Continue |
| Re-registered | At or after latest removal | Continue | Continue | Continue | Continue | Continue |

A lift signed before its device was removed goes on, because otherwise the denies
that it ended would be back on every computer that joins later. While the device
stays unpaired, it can't end a deny issued after the removal, not even with a false
date: a lift dated before its deny doesn't count, and one dated at or after the
removal is refused.

The guard checks the decoded payload's identity, issuer, and machines against the
record, validates payload data such as `replaces`, and derives labels and
effects from its own vocabulary; the wire verifier does not do those checks.

`result::verify` checks the result shape, canonical bytes, and kind; fleet
match; key lookup by `machine_id`; Ed25519 signature against the trusted key
versions; `at_ms` no more than five minutes ahead; and the caller's expected
record id, digest, machine id, and issuer (`expected_guard`, checked against
the signed `guard`). All four bindings must match or the result is refused
as `result_mismatch`. The guard
answers the same state on redelivery of the same record id and digest. Its
revision rises by one when the answer changes. Readers keep the highest
verified revision per `(record_id, machine_id)`. At equal revisions the
greater SHA-256 of the canonical result bytes wins. There is no separate
state rank: a newer `waiting` can replace an older result, and a newer
resolution replaces `waiting`.

## Bucket keys

`bucket_key` returns `grant.<id>`, `revoke.<id>`, `deny.<id>`, `lift.<id>`, or
`setting.<subject_key>` for permission records. Two different records can share an
id and so a key; the key alone doesn't identify a deny, its digest does. `setting_subject_key` is the first 32 lowercase hex
digits of SHA-256 of the JCS `SettingSubject` object `{guard, key}`. For
results, `bucket_key` delegates to `result_key(id, machine_id)`, which returns
`<id>.<machine_id>`. These ID-taking helpers return a `KeyError` for a
malformed ID. Changing the signer or signature does not change the key.

## Effective grants

Feed `effective` the accumulated grants and removals applied on this machine,
including expired or revoked grants that replaced others. A grant stops giving
permissions at its payload's `expires_at_ms`; absent expiry means until
revoked. Each cancel removes only matching row/actions from the matching
grant. A grant-id cancel always matches that exact grant. It also matches
its direct and indirect replacements issued **strictly before** the removal.
A replacement issued at or after the removal is not covered by that inherited
cancel. A subject cancel matches that subject only on grants issued strictly
before the removal. A removal can count before its own date (check 8), and it reaches
grants by that date all the same. Whoever allows the same again has to date the new
grant at or after the removal. Any `row_key` or `action_id` restriction still applies,
including to inherited cancels. The guard derives `subject` and `row_key`
from the same payload row. `replaces` removes the named grants in full on
this machine, and later expiry or removal of the replacement does not undo
that removal. Each remaining row and action maps to the set of grant ids
still giving it. Input order does not matter. Guard-local denials and one-time
approvals are not fleet grants or removals.

`effective` knows nothing of denies. A guard applies them separately, as follows.

## Denies in force

`denies_in_force(denies, lifts)` returns the ids of the denies that count on this
computer. A deny is in force unless a lift names exactly its id and its digest and
is not dated before it: `lift.issued_at_ms >= deny.issued_at_ms`. Input order does
not matter, and neither does which of the two records arrives first. An app that
signs a lift dates it no earlier than the denies in it, even when the clock of the
computer that issued one of them is ahead.

A deny can count before its own date (check 8), and a lift can't: it counts from five
minutes before its date. So the lift of a deny that is dated ten minutes ahead waits
for about five minutes, and one that is dated 48 hours ahead can't be lifted for almost
two days. An app that signs such a lift knows the moment from the date in it, and says
it to the person. A lift that is dated before the deny is no way around this: it's
valid, but it never ends the deny.

A lift addresses the same computers as the denies in it. Denies for different
computers are lifted by one lift each. Otherwise a computer gets a lift for a deny
that never comes, and reports `waiting` for good.

Two different records with one id are both examined. A lift ends only the one whose
digest it names, and the id is returned while one of them is still in force. The
guard then applies every record it holds with that id.

The function checks neither signatures nor addresses. Pass it only records that
`verify` accepted for this computer and this fleet, with the signer rules above. An
unverified lift would end a deny. A lift from a removed device is accepted or
refused by the known time of the removal, so two computers agree only when they
verified the same records with the same removals. So when a guard learns that a
device was removed, it verifies its stored lifts of that device again and drops
the ones that are refused now. Their denies count again.

A deny in force wins over every allow: fleet grants, also those issued later, at
the same time or with a greater id, and the guard's local allows and one-time
approvals. The guard compares a deny with the request, never with an allow. If any
target of a request is denied, the guard refuses the whole request. What a payload
covers is defined by its own schema; when that can't be decided, the request counts
as denied.

A deny leaves the grants untouched. After its lift they count again, unless they
were revoked, replaced or expired meanwhile. Nothing brings a lifted deny back: to
forbid the same thing again, issue a new deny with a new id. Keep denies and lifts
for good, so that a computer that was away for long reaches the same result.

## Current setting

To mint a setting, read the current setting for the subject and write with
compare-and-set. If another setting landed first, the write fails and the
person reviews again. A receiver chooses the highest verified generation for
the subject even if it missed earlier generations. At equal generations the
greater id wins. At equal generations and ids, the greater SHA-256 of the
canonical setting bytes wins. All distinct records in a conflicting
generation are reported, even when they share an id. Report the losing
setting as `superseded` with reason `generation_conflict`. A byte-identical
replay is not a generation conflict.
