# cortexkit-fleet-records

Verifies signed fleet grants, revokes, settings, denies and their lifts, and
computer results. It also computes remaining permissions and the denies in force,
and selects the current setting, from verified inputs. See [CONTRACT.md](CONTRACT.md) for wire formats, refusal ordering, and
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

When a person approves several grants, settings or lifts at once, the device can sign
them once. Take each record's digest with `Record::canonical_digest`, sort the 2 to 64
digests, sign the text from `list_signing_input(&digests, &signer)`, and package
every record by itself with `encode_list_container`. `verify` accepts both forms
and reports the list in `Verified::digests`. A list may also hold the digest of
another document that the same card approves; its reader checks it with
`verify_list`, and checks itself that the device may still approve.
`MAX_CONTAINER_BYTES` is the size limit for any container.

A deny forbids something until a device signs its lift. Sign both with
`signing_input` and package them with `encode_container`, or sign several lifts at once
as above; a computer may sign a deny but never a lift, and `verify` enforces that. Pass
the verified denies and lifts to `denies_in_force`. A deny in force wins over every grant and over the
guard's local allows, so check it before `effective`.

A device can have a second key that signs after a tap, without asking for the
person's face, finger or password. Return such keys from `KeyBook::tap_device`, never
from `KeyBook::device`; a book without such keys keeps the default, which knows none.
`verify` refuses their signatures as `signer_unknown`. Only then call `verify_tapped`,
which accepts a grant with a signature of its own and nothing else. It doesn't decide whether a tap is
enough for that permission: ask the library that defines the payload whether the
permission is an everyday one, and this computer's own setting whether it accepts a
tap. If it asks for more, report `waiting` with the reason `needs_check`.

`bucket_key` and `result_key` construct storage keys. Two verified containers
for the same record can differ just in which device signed it or in the
signature bytes (for example, the two P-256 S forms). For a create-only grant,
revoke, deny or lift key, keep the first verified container: either verifies for the same
record. Settings still use compare-and-set. A result can report `waiting`
when the signer is unknown, the guard is unavailable, a lift's deny isn't here
yet, or a tapped grant needs a signature with the device's first key; retry the record
when the prerequisite changes. Readers keep the latest verified revision.

The `test-vectors` feature embeds the published
[vectors](test-vectors/fleet-records-v1/README.md) for downstream tests.
