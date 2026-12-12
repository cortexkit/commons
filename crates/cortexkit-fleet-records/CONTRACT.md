# Fleet records v1

Fleet records carry signed permission decisions and settings across machines.
Computer-signed results report what a guard did with a record. This contract
does not govern transport, local admission or storage, the grant payload schema,
or how a person approves or revokes a permission.

## Encoding and signed container

The container is a JSON object `{record, signature, payload?}`. `record` is
the record object, not a quoted string. Its UTF-8 bytes must be RFC 8785 JSON
Canonicalization Scheme (JCS) and at most 16 KiB. The consumer re-encodes the
parsed record and refuses differing bytes. JCS applies to the record, not the
outer container. `signature` and, when present, `payload` are unpadded
base64url. There is no payload on a revoke or result.

A grant's payload or setting's value is a detached, JCS-encoded JSON value
of at most 64 KiB after base64url decoding. Records and detached values allow
at most 127 nested JSON objects or arrays, counting the root object or array
as depth one. Exceeding the limit is `record_invalid` for a record and
`payload_not_canonical` for a detached value. The detached value's digest is
lowercase SHA-256 hex of its exact bytes. The verifier checks canonical form without
interpreting the schema. Unknown members are refused at every level of the
container and record; the detached payload's own schema is not checked here.

Record ids and references to them are exactly 32 lowercase hex characters
(128 random bits for a new id). Digests and key fingerprints are exactly 64
lowercase hex characters. All signed integers must be in `0..=2^53−1`
inclusive so they round-trip losslessly in RFC 8785. Times are unsigned
milliseconds since the Unix epoch. A machine id is an opaque string of 1–128
visible ASCII bytes (`0x21`–`0x7e`), compared byte for byte. A `computers` list
contains 1–64 machine ids, sorted bytewise and unique.

## Record members

The record's `kind` is signed. A verifier refuses a kind it wasn't asked for.
All members in the following tables are required unless marked optional.

| Kind | Members in addition to `kind` |
| --- | --- |
| `fleet-grant/v1` | `id`, `fleet_id`, `issuer`, `computers`, `payload_digest`, `issued_at_ms`, `deliver_until_ms`, `signer` |
| `fleet-revoke/v1` | `id`, `fleet_id`, `issuer`, `computers`, `cancels`, `issued_at_ms`, `signer` |
| `fleet-setting/v1` | `id`, `fleet_id`, `issuer`, `subject`, `value_digest`, `supersedes`, `generation`, `issued_at_ms`, `signer` |
| `fleet-record-result/v1` | `fleet_id`, `record_id`, `record_digest`, `machine_id`, `guard`, `state`, `reason?`, `superseded_by?`, `revision`, `at_ms` |

A grant or setting uses `signer: {key: "device", fingerprint}`. A revoke
may also use `{key: "computer", box_id}`. `fleet_id` identifies the fleet;
`issuer` identifies the guard that minted the permission record and enforces
it. A grant must list machines. A revoke may use either a list or the literal
string `"fleet"`. A setting applies to the entire fleet and has no
`computers` member. Its `subject` is `{guard, key}`. The first generation is
`1` with `supersedes: null`; a successor names the preceding setting id and
uses the preceding generation plus one.

A revoke's `cancels` list contains 1–64 objects. Each contains either
`grant_id` or `subject` (a `<kind>:<id>` string), and may narrow that cancel
with `row_key`, `action_id`, or both. The grant doesn't carry `row_key`.
The guard derives it from the payload row as
`<holder>|<subject.kind>:<subject.id>|<resource.key or *>`.

A result's `record_digest` is the SHA-256 digest of the reported record's
canonical bytes. `guard` names the reporter. Allowed states are `applied`,
`applied_overridden`, `refused`, `expired`, `removed`, and `superseded`.
`reason` may be a refusal code or guard code with `refused`, or
`generation_conflict` with `superseded`; other states omit it.
`superseded_by`, when present with `superseded`, names the winning setting.
`at_ms` is the report timestamp. Delivery and pairing states are not signed
results. A result has no `signer` member: its signing key is bound to the
`machine_id` in the result.

## Keys and signatures

Sign exactly the canonical record bytes, without a prefix. A JSON record starts
with `{`; verifiers check its signed `kind` before looking up or using a key.
Select the device algorithm from the registered key's length:

- **65 bytes**: uncompressed P-256 SEC1 point starting `04`; ASN.1 DER ECDSA
  signature over SHA-256.
- **294 bytes**: exact RSA SubjectPublicKeyInfo DER with a 2048-bit modulus
  (top modulus bit set) and exponent 65537; 256-byte RSASSA-PKCS1-v1_5
  signature over SHA-256.

The device fingerprint is lowercase SHA-256 hex of the exact key bytes.
Computer keys are Ed25519: a 32-byte public key bound to the computer and a
64-byte signature. `KeyBook` supplies device registrations trusted on this
computer and the trusted bindings for computer keys. Do not trust a key
provided by a record or add a device key based on another computer's claim.

## Verification order

`verify` checks grants, revokes, and settings. The first failed check wins:

| # | Check | Refusals |
|---|---|---|
| 1 | Decode and validate the shape and sizes; require canonical record bytes and an expected kind. Results are not accepted here. | `record_invalid`, `record_not_canonical`, `kind_unexpected` |
| 2 | The fleet matches. | `fleet_mismatch` |
| 3 | The record addresses this machine. A grant scoped to `"fleet"` is always refused. | `not_addressed`, `fleet_scope_refused` |
| 4 | The signer form is allowed for the kind. | `signer_form_refused` |
| 5 | The signing key is known. | `signer_unknown` |
| 6 | A device's active registration began at or before `issued_at_ms`. | `signer_removed` |
| 7 | The signature verifies against the registered key. | `signature_invalid` |
| 8 | `issued_at_ms` is no more than five minutes ahead of the receiver's current time. | `issued_in_future` |
| 9 | A grant's delivery deadline is at most seven days after `issued_at_ms`. When the caller says this is the first apply, refuse if the current time is strictly after the deadline. | `window_too_long`, `expired` |
| 10 | For a grant or setting, the detached value is present, JCS-canonical, and matches its signed digest, in that order. | `payload_missing`, `payload_not_canonical`, `payload_digest_mismatch` |

A reconnect keeps a device registration's original timestamp. Unpairing
invalidates records from that registration that had not been applied. The
guard checks the decoded payload's identity, issuer, and machines against the
record, validates payload data such as `replaces`, and derives labels and
effects from its own vocabulary; the wire verifier does not do those checks.

`result::verify` checks the result shape, canonical bytes, and kind; fleet
match; key lookup by `machine_id`; Ed25519 signature; `at_ms` no more than
five minutes ahead; and each optional record id or digest binding the caller
supplied. An incorrect record binding gives `result_mismatch`. The guard
answers the same state on redelivery of the same record id and digest. Its
revision rises by one when the answer changes. Readers keep the highest
verified revision per `(record_id, machine_id)`.

## Effective grants and settings

Feed `effective` the accumulated grants and removals applied on this machine,
including expired or revoked grants that replaced others. A grant stops giving
permissions at its payload's `expires_at_ms`; absent expiry means until
revoked. Each cancel removes only matching row/actions from the matching
grant. A grant-id cancel matches that exact grant; a subject cancel matches
that subject only on grants issued **strictly before** the removal. A
`row_key` or `action_id` restriction must also match if supplied. `replaces`
removes the named grants in full on this machine, and later expiry or removal
of the replacement does not undo that removal. Each remaining row and action
maps to the set of grant ids still giving it. Input order does not matter.

To mint a setting, read the current setting for the subject and write with
compare-and-set. If another setting landed first, the write fails and the
person reviews again. A receiver chooses the highest verified generation for
the subject even if it missed earlier generations. At equal generations the
greater id wins; report the losing setting as `superseded` with reason
`generation_conflict`. A replay of the same id is not a generation conflict.
