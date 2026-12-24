# Fleet records v1 vectors

These fixtures pin the exact bytes for the fleet records verifier and the
pure grant and setting evaluators. All key material and identities are
synthetic. Only public keys are included. Signatures were made independently
with Python `cryptography` and its OpenSSL backend.

`vectors.json` holds the cases for signatures over one record and for the
evaluators; it hasn't changed since crate 0.2.0. `list-vectors.json` holds the
cases for one signature over several digests, which crate 0.2.2 added.
`deny-vectors.json` holds the cases for denies and their lifts, which crate 0.2.3
added. The three files are independent, and each brings its own keys.

`vectors.json` contains three case lists:

- `wire`: `container` is the complete JSON **text**. Feed those bytes directly
  to the verifier, not through an outer JSON re-encoder. Each case names its
  expected kind and verdict (`verified` or a refusal code). Successful cases
  include the exact canonical record, signing input and bucket key, and where
  applicable the signer and detached JSON text. The four noncanonical cases
  also give the corrected record bytes.
- `effective`: each case has applied `grants`, `removals` and `now_ms` and
  expects a map from row keys to action ids to supporting grant-id sets.
- `settings`: each case has parsed, valid `settings`, a requested `subject`,
  a winning id and canonical digest, and a map of conflicting generations
  to sorted `(id, canonical digest)` pairs.

For wire cases use the fleet, receiver machine, current time, registration
time and public key bindings supplied at the document root. Keys are unpadded
base64url. Computer keys are ordered arrays of trusted versions; lookup of
any unlisted fingerprint or machine id returns no key.
`context` overrides the supplied time, expected kind or registration time
where specified. `removed_after` supplies the latest removal timestamp for
the device key, and `hide_device_keys` makes device lookup return no key.
`first_apply` defaults to true. Use the result verifier for
results. When `common_verifier` is true, send the result to the common
`verify` function instead, which must refuse the kind. Bind results to the
record id, record digest, and issuer in `result_binding`, and to the top-level
`machine_id`, except for explicit context overrides.

The wire cases cover each record kind, all three signing algorithms, each
refusal code, refusal order with competing failures, timing, integer and JSON
nesting boundaries, and noncanonical inputs. The same grant is signed by two
different devices, and wrong envelope members and a swapped container signer
are rejected. Device-history cases cover every cell of the verification
table and the exact removal boundary. Computer signatures include a key
that is not the first listed version. New P-256 signatures use low S, with one high-S case covering
acceptance of that form. The RSA negative cases include PSS and a
valid signature from a key with exponent 65539; the P-256 negatives include
raw ECDSA, a compressed key, and a trailing byte on an otherwise valid DER
signature. The setting value includes ECMAScript number spellings and
property names whose RFC 8785 UTF-16 order differs from UTF-8 order.

## One signature over a list of digests

A device can sign 2 to 32 digests at once. Each grant still has a container of
its own, with the whole list in the member `digests`. `list-vectors.json` has
the same document root as `vectors.json` (`fleet_id`, `machine_id`, `now_ms`,
`registered_at_ms`, `keys`, `result_binding`) and three lists of cases. Names end in `_p256` or
`_rsa` for the device key that signed.

- `lists`: valid signed lists: two grants, 32 grants, and one grant beside a
  document that isn't a fleet record. `signing_input` is the exact signed
  text, `digests` the ascending list in it, and `signature` the one signature.
  Each entry of `grants` has its own `container`, which must verify without
  the others and yield `canonical_record`, `canonical_payload` and `bucket_key`.
  `digest` is the SHA-256 of `canonical_record`. An entry of `documents` has a
  `canonical_document` and its `digest`; no container exists for it here.
- `wire`: containers with the same members and context overrides as `wire` in
  `vectors.json`. For a case with `pad_to_bytes`, append ASCII spaces to
  `container` until it has that many bytes, then pass it to the verifier. This
  tests the size limit of 107,350 bytes and one byte more. The verified cases
  include `digests`.
- `verify_list`: inputs for the check of a document that isn't a fleet
  record: is `digest` in `digests`, does `public_key` have the signer's
  fingerprint, and did it make `signature` over the list's text? The device's
  registration and removal aren't part of this check.

What the refused cases ask of a verifier:

| Case name starts with | Refusal | What to check |
|---|---|---|
| `list_null`, `list_empty`, `list_one_digest`, `list_33_digests` | `record_invalid` | The member is a list of 2 to 32 entries whenever it is present. Don't treat `null` or an empty list as an absent member. |
| `list_not_ascending`, `list_digest_twice` | `record_invalid` | Each entry is greater than the one before it, compared as bytes. Don't sort a received list. |
| `list_uppercase_digest`, `list_short_digest`, `list_digest_not_hex` | `record_invalid` | Each entry is exactly 64 lowercase hex characters. |
| `list_on_revoke`, `list_on_setting`, `list_on_result` | `record_invalid` | Only a grant can have a list. Use the result verifier for the result. |
| `list_beside_computer_signer` | `record_invalid` | Only a device signs a list. |
| `container_one_byte_too_large` | `record_invalid` | The size limit, checked before parsing. |
| `list_without_own_digest`, `document_not_in_list` | `signature_invalid` | The digest that you computed yourself is in the list. The signature over the list is valid. |
| `signature_over_another_list` | `signature_invalid` | The signed text is built from the list in the container. |
| `list_signature_without_list`, `single_signature_with_list` | `signature_invalid` | With `digests`, only the text of kind `signature-list/v1` counts; without it, only `fleet-signature/v1`. |
| `key_of_another_device` | `signature_invalid` | The key's SHA-256 is the signer's fingerprint. |

The signatures in the refused shape cases are valid, so that no other check hides
a missing rule. A list with a wrong length, order or entry is signed exactly
as it stands and holds the record's own digest. Beside `null` and an empty list
stands a valid signature over the single record. A verifier that misses one of
these rules therefore accepts the case. Names with `_precedes_` break two rules,
and the first one named decides the refusal.

## Denies and lifts

`deny-vectors.json` has the same document root as `vectors.json` (`fleet_id`,
`machine_id`, `now_ms`, `registered_at_ms`, `keys`, `result_binding`) and two
lists of cases.

- `wire`: containers with the same members and context overrides as `wire` in
  `vectors.json`. `result_binding` names the lift of `lift_p256`; the results that
  answer a deny override it.
- `in_force`: verified `denies` and `lifts`, and the ids of the denies that
  count as `expected`. The result is the same for every order of the two lists.

The signatures in the refused cases are valid unless the case is about the
signature, so that no other check hides a missing rule. What these cases ask of a
verifier:

| Case name | Expected | What to check |
|---|---|---|
| `lift_computer_signer`, `lift_fleet_scope_computer_signer`, `lift_signer_form_precedes_lookup` | `signer_form_refused` | Only a device lifts a deny, whether or not the computer's key is known. |
| `deny_with_*`, `lift_with_*`, `lift_entry_with_row_key` | `record_invalid` | No member beyond the kind's own: no expiry, no `replaces`, no `decision`. |
| `revoke_names_a_deny*`, `lift_names_a_grant*` | `record_invalid` | `cancels` has no `deny_id`, and `lifts` has no `grant_id`. |
| `lift_no_entries`, `lift_65_entries`, `lift_64_entries` | `record_invalid`, the last `verified` | A lift names 1 to 64 denies. |
| `lift_entries_not_ascending`, `lift_entry_twice`, `lift_deny_id_twice_with_two_digests` | `record_invalid` | Each `deny_id` is greater than the one before it. Don't sort a received list. |
| `payload_on_lift`, `deny_payload_missing` | `record_invalid`, `payload_missing` | A deny needs its payload, a lift has none. |
| `*_with_digests`, `*_list_signature_without_list` | `record_invalid`, `signature_invalid` | A signature over a list of digests counts for grants alone. |
| `*_first_delivered_a_year_later` | `verified` | Neither kind has a delivery deadline. |
| `deny_device_*` | `verified` for every known device | A deny goes on like a revoke. |
| `lift_device_*` | `signer_unknown` for an unpaired device at or after its removal | A lift signed before the removal goes on, and so does one from a device that was paired again. |
| `result_lift_waiting` | `verified` | `waiting` allows the reason `deny_unknown`. |

In `in_force`, the names say what is special about a lift: its date (`lift_at_*`,
`lift_dated_*`, `early_lift_*`), or its id and digest (`lift_of_another_*`). In
`two_records_with_one_id_*`, two different denies share an id. The id stays in
force until both of them are lifted.

## Reference files

`rfc8785/input/` and `rfc8785/output/` contain six byte-for-byte reference
pairs from [cyberphone/json-canonicalization at 19d51d7][reference]. The
upstream copyright notice and Apache 2.0 license are in `rfc8785/`. These
pairs are used to verify `serde_jcs` 0.2.0 with `serde_json`'s
`float_roundtrip` feature for the detached JSON parser.

SHA256SUMS pins the bytes of this guide, the three case files, and the reference files.

[reference]: https://github.com/cyberphone/json-canonicalization/tree/19d51d7fe467d4706a3ff08adf8a748f29fc21e0/testdata
