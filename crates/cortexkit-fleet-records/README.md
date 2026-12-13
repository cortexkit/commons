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

In 0.2.0, grants, revokes and settings have a signer-independent `record` and
an outer `signer`. Sign the `fleet-signature/v1` envelope returned by
`signing_input(&record, &signer)`, then package the signature with
`encode_container`. For computer revokes, pass the signer identity and an
Ed25519 callback to `Revoke::sign_with`. Results still sign the canonical
result directly via `result::sign`. The signing key stays in the vault.

`bucket_key` and `result_key` construct storage keys. Two verified containers
for the same record can differ just in which device signed it or in the
signature bytes (for example, the two P-256 S forms). For a create-only grant
or revoke key, keep the first verified container: either verifies for the same
record. Settings still use compare-and-set. A result can report `waiting`
when the signer is unknown or the guard is unavailable; retry the record
when the prerequisite changes. Readers keep the latest verified revision.

The `test-vectors` feature embeds the published
[vectors](test-vectors/fleet-records-v1/README.md) for downstream tests.
