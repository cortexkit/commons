# Statements for approvals

A statement is what a person's device signs when the person approves something. This page says which bytes those are and when they count.

## Form

A statement is an RFC 8785 (JCS) canonical JSON object. There are exactly the members listed here. All values are strings except for the `computers` array and its row objects in an update statement. Bytes in any other form are refused, also if they mean the same: other spaces or escapes, another member order, a member that stands there twice.

A number is written in decimal digits without a leading zero, within 64 bits without a sign.

### Changed settings

| Member | Value |
| --- | --- |
| `v` | `ck-config-consent/v3` for a paired device, `ck-config-consent-local/v1` for Alfonso on the same computer |
| `computer` | The computer's static public key, 64 lowercase hex digits |
| `device_fingerprint`, `pairing_id` | Only in `ck-config-consent/v3`: the device that signs, and its pairing |
| `local_key_fingerprint` | Only in `ck-config-consent-local/v1`: the SHA-256 of the key's bytes, 64 lowercase hex digits |
| `elicitation_id`, `round` | The card, and how often it had been opened again |
| `plan_digest`, `base_revision` | The plan on the card |
| `decision` | `approved` or `declined` |
| `issued_at_ms` | When the device signed, in Unix milliseconds |

### "Verify it's you"

| Member | Value |
| --- | --- |
| `v` | `cortexkit-operator-presence-v1` for a question to one device, `cortexkit-operator-presence-any-v1` for one that every device may answer, `cortexkit-operator-presence-review-v1` for one with a full page to read |
| `answer` | `approve` or `decline` |
| `computer`, `device_fingerprint`, `pairing_id` | As above |
| `request_id`, `expires_at_ms` | From the notice of the question |
| `summary_sha256` | In the first two: `sha256:` and the SHA-256 of the exact text, 64 lowercase hex digits |
| `review_digest`, `scope` | In the third: the digest of the page, 64 lowercase hex digits, and `any` or `device` |

### Updating computers

| Member | Value |
| --- | --- |
| `v` | `ck-update-consent/v1` |
| `device_fingerprint` | The paired device that signs |
| `issued_at_ms` | When the device signed, in Unix milliseconds |
| `computers` | An array of 1 to 32 rows, in ascending lexicographic order by `computer`, with no computer repeated |

Each row has exactly these members:

| Member | Value |
| --- | --- |
| `computer` | The receiving computer's static public key, 64 lowercase hex digits |
| `pairing_id` | The signing device's pairing with this computer |
| `plan_digest` | This computer's update plan digest, 64 lowercase hex digits with no prefix |

As with settings, `device_fingerprint` and `pairing_id` are strings with no additional syntax or length restrictions in the statement. There is no decision member: declining produces no statement or signature. For example, these are the exact bytes for one row (without the line break):

```json
{"computers":[{"computer":"0101010101010101010101010101010101010101010101010101010101010101","pairing_id":"pair:1","plan_digest":"abababababababababababababababababababababababababababababababab"}],"device_fingerprint":"device:1","issued_at_ms":"1798816500000","v":"ck-update-consent/v1"}
```

## Keys and signatures

| Key | Form | Signature over the statement's bytes |
| --- | --- | --- |
| P-256 | 65-byte uncompressed SEC1 point | ECDSA with SHA-256, DER |
| RSA-2048 | 294-byte SPKI in DER: `rsaEncryption` with NULL, exponent 65537 | RSASSA-PKCS1-v1_5 with SHA-256, 256 bytes |

Statement and signature are plain bytes here. How a message encodes them is a matter of that message: the answers to cards use base64url without padding, those to "Verify it's you" standard base64.

## What the caller must do

- **Take the key from its own list,** by the signer that the statement names. A paired device's key counts only for exactly the pairing in the statement. The library can't know who is paired, or that a phone never signs with RSA.
- **Compute every digest itself,** from the text or plan that it asked about.
- **Make sure that an answer counts once.** `verify_approval` compares the card and its round if the caller gives them. A caller that doesn't know the card starts `issued_ms` at its own first request for the plan, and starts anew when that request has been answered, was cancelled, or its change could not be made. Otherwise an earlier yes to the same plan counts again.
- **Check that a "Verify it's you" question is still open.** The library compares `expires_at_ms` with the question's, not with the time.
- **Refuse a yes to a card that couldn't explain everything.** That isn't in the statement.

The checks run in the order in which the `Refusal` types list them, and the first that fails is returned.

### Checking an update approval

Each computer gets the whole statement and signature. It supplies its own static key and current plan digest, and the signing device's fingerprint, pairing ID and approval key from its own list of approvers. The library does not decide which devices are allowed to approve or whether an update is available.

| Order | Check | Refusal variant | Refusal code |
| --- | --- | --- | --- |
| 1 | The statement must be in its exact form, signed with the supplied approval key, and name the supplied device fingerprint. | `BadApproval` | `bad_approval` |
| 2 | This computer's row must be present and name the supplied pairing ID. | `WrongRow` | `bad_approval` |
| 3 | The signing time must be in `[now_ms − 630000, now_ms + 30000]`, inclusive and clamped to the unsigned 64-bit range. This allows ten minutes plus 30 seconds of clock skew on both sides of the permitted interval. | `ApprovalExpired` | `approval_expired` |
| 4 | The plan digest from this computer's row must match the supplied digest. | `PlanStale` | `plan_stale` |

Fingerprints and pairing IDs compare exactly as strings. A successful check returns this computer's approved plan digest, the signing device fingerprint and the signing time. Only after recognizing the identical, already accepted statement may a caller omit `now_ms` and supply the saved plan digest instead of the current one. This skips only the time check; the library does not remember earlier acceptances.

## Changes

A new member or another meaning gets a new `v`. A value of `v` that this version doesn't know is refused.

## Recordings

`test-vectors/` has answers recorded from Connected Devices: `settings.json` is `config-consent-vectors-v8.0`, `presence.json` is `presence-v1`, `presence-any.json` is `presence-any-v1` and `presence-review.json` is `presence-review-vectors-v1.0` of its repository, unchanged.

`test-vectors/update.json` contains synthetic answers from fixed test keys, with one and several rows for each key kind. To run it in another language, iterate `cases` and decode `answer.statement`, `answer.signature_b64url` and `registered_key.public_key_b64url` as unpadded base64url. Interpret `registered_key.form` as `p256_sec1` or `rsa2048_spki` using the key formats above. Verify the signature over the decoded statement bytes, not a reconstruction, and use `asked` for the receiving computer, pairing, plan digest, device and time (`now_ms: null` skips the time check).

For successful cases, parse and re-encode the statement and compare it byte for byte with `answer.statement` after decoding, then compare the verified fields with `approved`. Here `approved.issued_at_ms` is a JSON number for the fixture; in the statement it is decimal text. For refusals, `refusal` names the first failed check and `approval_check_failed` gives its code. Both are `null` on success; `approved` is `null` on refusal.
