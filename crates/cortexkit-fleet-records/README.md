# cortexkit-fleet-records

Verifies signed fleet grants, revokes, settings, and computer results. It also
computes remaining permissions and selects the current setting from verified
inputs. See [CONTRACT.md](CONTRACT.md) for wire formats, refusal ordering, and
the checks callers still have to perform.

Implement `KeyBook` from trusted local device registrations and computer key
bindings, then pass the signed container bytes and the receiver's `Context` to
`verify`. A successful verification does not mean a guard should apply a
grant: the guard still interprets the detached payload, checks it against the
record and its own vocabulary, and decides what it can enforce. Use
`result::verify` for reports from computers, not `verify`.

For computer-signed revokes and results, pass an Ed25519 signer callback to
`Revoke::sign_with` or `result::sign`. The signing key stays in the vault.

The `test-vectors` feature embeds the published
[vectors](test-vectors/fleet-records-v1/README.md) for downstream tests.
