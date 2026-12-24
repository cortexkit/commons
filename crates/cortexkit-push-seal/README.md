# cortexkit-push-seal

HPKE sealing of push-notification payloads so only the recipient device can read them.

This crate is not published on crates.io. With a checkout at `../commons`, add:

```toml
[dependencies]
cortexkit-push-seal = { path = "../commons/crates/cortexkit-push-seal" }
```

## Envelope versions

| version | seal / open | HPKE mode | bytes |
|---|---|---|---|
| 1 | `seal` / `open` | Base: the sender is not verified | `0x01 \|\| enc (32) \|\| ciphertext` |
| 2 | `seal_auth` / `open_auth` | Auth: the sender's key is verified | `0x02 \|\| key_id (8) \|\| enc (32) \|\| ciphertext` |
| 3 | `seal_auth_psk` / `open_auth_psk` | AuthPSK: the sender's key and a preshared secret | `0x03 \|\| key_id (8) \|\| enc (32) \|\| ciphertext` |

All three use DHKEM(X25519, HKDF-SHA256), HKDF-SHA256 and ChaCha20Poly1305, and
accept at most 2,048 bytes of text. `ciphertext` is the text's length plus a
16-byte tag. An open call refuses another version's envelope as a mode mismatch.
`envelope_header` reads the version and `key_id` without opening the envelope;
nothing it returns is verified.

## Version 3, byte by byte

In the tables and formulas, `||` joins bytes, and text in quotes is ASCII
without a terminator.

| offset | length | field |
|---|---|---|
| 0 | 1 | version, `0x03` |
| 1 | 8 | `key_id`: the first 8 bytes of SHA-256 over the sender's 32-byte public key |
| 9 | 32 | `enc`: HPKE's encapsulated key |
| 41 | text length + 16 | `ciphertext`, ending in the tag |

These go into HPKE (RFC 9180, mode `0x03`) and, except for `aad`, are not in the
envelope:

| input | value |
|---|---|
| `aad` | the envelope's first 9 bytes: `0x03 \|\| key_id` |
| `info` | `"cortexkit-push-seal/v3/auth-psk"` |
| `psk` | the 32-byte secret |
| `psk_id` | the 8 raw bytes derived from `psk` below |
| sender key | the public key the reader has pinned, looked up by `key_id` |

The secret and its id:

```text
psk    = HKDF-SHA256(salt = empty, ikm = root, info = "ck-push-psk-v1" || fingerprint, 32 bytes)
psk_id = first 8 bytes of SHA-256("ck-push-psk-id-v1" || psk)
```

`root` is 32 random bytes that never leave the computer's key store.
`fingerprint` is the phone's 16 raw bytes. The phone is given `psk`, never
`root`.

Use a new HPKE context for every envelope; each one is the first and only
message of its context.

Whoever holds the phone's private key and the secret can open and forge
envelopes, and an envelope proves nothing to a third party. The
[crate documentation](src/lib.rs) explains these limits.

## Test vectors

- [`push-sealed-payload.json`](../../test-vectors/push-sealed-payload.json)
  covers versions 1 and 2.
- [`push-sealed-payload-v3.json`](../../test-vectors/push-sealed-payload-v3.json)
  covers version 3. Use it to check a reader in another language. Its keys
  and secrets are fixed test values; never use them outside tests.

In the version 3 file, names ending in `_hex` are lowercase hex:

- `keys` and `secrets` hold the key pairs, roots, fingerprints, `psk` and
  `psk_id`.
- Each entry in `opens` must open to `text_utf8`. It lists `info`, `aad`, `enc`
  and `ciphertext` beside the whole envelope.
- Each entry in `must_not_open` must be refused. `open_as` names the call:
  `auth-psk` is version 3 and `auth` is version 2. `error` is this crate's
  `OpenError` variant, `observed` the value it carries, and `wire_code` the
  string from `OpenError::wire_code`.

HPKE draws fresh randomness for each seal, so running the generator replaces the
recorded envelopes. To write the version 3 file again, from the repository root:

```sh
cargo run -p cortexkit-push-seal --example gen-vectors -- v3 > test-vectors/push-sealed-payload-v3.json
(cd test-vectors && shasum -a 256 push-sealed-payload*.json > SHA256SUMS)
```
