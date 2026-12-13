# Fleet records v1 vectors

These fixtures pin the exact bytes for the fleet records verifier and the
pure grant and setting evaluators. All key material and identities are
synthetic. Only public keys are included. Signatures were made independently
with Python `cryptography` and its OpenSSL backend.

`vectors.json` contains three case lists:

- `wire`: `container` is the complete JSON **text**. Feed those bytes directly
  to the verifier, not through an outer JSON re-encoder. Each case names its
  expected kind and verdict (`verified` or a refusal code). Successful cases
  include the exact canonical record and, where applicable, detached JSON
  text. The four noncanonical cases also give the corrected record bytes.
- `effective`: each case has applied `grants`, `removals` and `now_ms` and
  expects a map from row keys to action ids to supporting grant-id sets.
- `settings`: each case has parsed, valid `settings`, a requested `subject`,
  a winning id and canonical digest, and a map of conflicting generations
  to sorted `(id, canonical digest)` pairs.

For wire cases use the fleet, receiver machine, current time, registration
time and public key bindings supplied at the document root. Keys are unpadded
base64url. Lookup of any unlisted fingerprint or machine id returns no key.
`context` overrides the supplied time, expected kind or registration time
where specified. `first_apply` defaults to true. Use the result verifier for
results. When `common_verifier` is true, send the result to the common
`verify` function instead, which must refuse the kind. Both record bindings
are required by the result verifier; use the top-level `result_binding`
except for explicit context overrides.

The wire cases cover each record kind, all three signing algorithms, each
refusal code, refusal order with competing failures, timing, integer and JSON
nesting boundaries, and noncanonical inputs. Both P-256 S forms are accepted.
The RSA negative cases include PSS and a
valid signature from a key with exponent 65539; the P-256 negatives include
raw ECDSA, a compressed key, and a trailing byte on an otherwise valid DER
signature. The setting value includes ECMAScript number spellings and
property names whose RFC 8785 UTF-16 order differs from UTF-8 order.

`rfc8785/input/` and `rfc8785/output/` contain six byte-for-byte reference
pairs from [cyberphone/json-canonicalization at 19d51d7][reference]. The
upstream copyright notice and Apache 2.0 license are in `rfc8785/`. These
pairs are used to verify `serde_jcs` 0.2.0 with `serde_json`'s
`float_roundtrip` feature for the detached JSON parser.

SHA256SUMS pins the bytes of this guide, the cases, and the reference files.

[reference]: https://github.com/cyberphone/json-canonicalization/tree/19d51d7fe467d4706a3ff08adf8a748f29fc21e0/testdata
