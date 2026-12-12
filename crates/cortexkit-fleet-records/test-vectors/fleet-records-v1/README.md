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
  a winning id and a map of conflicting generations to sorted id sets.

For wire cases use the fleet, receiver machine, current time, registration
time and public key bindings supplied at the document root. Keys are unpadded
base64url. Lookup of any unlisted fingerprint or machine id returns no key.
`context` overrides the supplied time, expected kind or registration time
where specified. `first_apply` defaults to true. Use the result verifier for
results unless `common_verifier` is true; `record_id` and `record_digest`, when
provided there, are the caller's expected record bindings.

The wire cases cover each record kind, all three signing algorithms, each
refusal code, refusal order with competing failures, timing, integer and JSON
nesting boundaries, and noncanonical inputs. The RSA negative cases include PSS and a
valid signature from a key with exponent 65539; the P-256 negatives include
raw ECDSA, a compressed key, and a trailing byte on an otherwise valid DER
signature. The setting value includes ECMAScript number spellings and
property names whose RFC 8785 UTF-16 order differs from UTF-8 order.

SHA256SUMS pins the bytes of this guide and the cases.
