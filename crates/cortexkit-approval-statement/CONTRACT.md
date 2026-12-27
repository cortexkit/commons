# Statements for approvals

A statement is what a person's device signs when the person approves something. This page says which bytes those are and when they count.

## Form

A statement is an RFC 8785 (JCS) canonical JSON object. Every member is a string, and there are exactly the members listed here. Bytes in any other form are refused, also if they mean the same: other spaces or escapes, another order, a member that stands there twice.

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

## Changes

A new member or another meaning gets a new `v`. A value of `v` that this version doesn't know is refused.

## Recordings

`test-vectors/` has answers recorded from Connected Devices: `settings.json` is `config-consent-vectors-v8.0`, `presence.json` is `presence-v1`, `presence-any.json` is `presence-any-v1` and `presence-review.json` is `presence-review-vectors-v1.0` of its repository, unchanged.
