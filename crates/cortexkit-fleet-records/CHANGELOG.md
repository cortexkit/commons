# Changelog

## 0.2.7

- **One device signature can also cover settings and lifts.** Before, a list of digests
  counted beside a grant only, so a person who confirmed several settings, or took back
  several denies, had to check once for each. One list may mix grants, settings and
  lifts. `encode_list_container` builds the containers, and `verify` reports the list in
  `Verified::digests`.
- Everything else stays: 2 to 64 digests, only a device signs a list, and a list on a
  revoke, a deny or a result is `record_invalid`. `verify_tapped` still accepts only a
  grant with a signature of its own.
- Earlier versions refuse a list on a setting or a lift as `record_invalid`. Update
  everything that verifies the kind before anything signs such a list.
- `list-vectors.json` holds the new cases. Three cases verify now and have new names:
  `list_on_setting_p256` and `list_on_setting_rsa` are `setting_in_list_p256` and
  `setting_in_list_rsa`, and `lift_with_digests` in `deny-vectors.json` is
  `lift_in_list`. All other cases are unchanged.

## 0.2.6

- **A revoke and a deny may be dated up to 48 hours ahead.** Before, it was five
  minutes, so a "no" from a phone whose clock was ten minutes ahead didn't count until
  its time came, and nobody was told. Beyond 48 hours `verify` still refuses it as
  `issued_in_future`. Grants, settings, lifts and results keep the five minutes.
- Such a revoke keeps its date and so reaches every grant that is dated before it. A
  new grant for the same thing has to be dated at or after the revoke.
- A lift has to be dated at or after its deny, as before. If the deny is dated ahead,
  the lift waits for its own time. An app that signs one should tell the person when
  it will count.
- `ahead-vectors.json` holds cases with the limit of each kind. In `deny-vectors.json`
  the case `deny_issued_in_future` is `deny_more_than_five_minutes_ahead` now and
  verifies. All other cases are unchanged.

## 0.2.5

- One device signature can cover up to 64 records instead of 32. A verifier with an
  older version refuses a list of more than 32, so update everything that verifies
  before anything signs a longer list.
- The number is public as `MAX_DIGESTS`.
- The size limit of every container rises from 107,350 to 109,910 bytes to make room
  for the longer list.

## 0.2.4

- A device can have a second key that signs after a tap, without asking for the
  person's face, finger or password. `KeyBook::tap_device` supplies these keys. Its
  default knows none, so existing key books compile and work as before.
- `verify_tapped` accepts a grant with a signature of its own by such a key. Every
  other kind, a grant signed in a list and a computer as the signer are
  `signer_form_refused`. All other checks are those of `verify`, in the same order.
- `verify_tapped` doesn't decide whether a tap is enough for a permission. The caller
  asks the payload's library and the computer's own setting.
- `verify` still accepts only the keys of `KeyBook::device` and refuses a tapped record
  as `signer_unknown`. A key that both lists hold is `signer_unknown` in both functions.
- A `waiting` result can have the reason `needs_check`: the grant was signed by a tap,
  and this computer asks for the device's first key. The reader checks that the
  result answers a grant.
- `tap-vectors.json` holds the cases. The existing kinds, signatures and vectors are
  unchanged.
- Earlier versions refuse a result with the new reason as `record_invalid`. Update every
  reader before anything writes one.

## 0.2.3

- Add two record kinds. A deny (`fleet-deny/v1`) forbids something on the
  computers it names, and any device or computer of the fleet may sign it. A lift
  (`fleet-deny-lift/v1`) ends 1 to 64 denies, and only a device may sign it:
  `verify` refuses a computer as `signer_form_refused`.
- Neither kind expires or has a delivery deadline. A lift signed before its device
  was removed still counts; one signed at or after the removal doesn't.
- `denies_in_force` returns the ids of the denies that count. A lift ends only the
  deny with exactly its id and digest, and only when it isn't dated before it.
- A `waiting` result can have the reason `deny_unknown`: the lift names a deny that
  isn't here yet. The reader checks that the result answers a lift.
- Bucket keys are `deny.<id>` and `lift.<id>`. `deny-vectors.json` holds the
  cases for both kinds. The existing kinds and vectors are unchanged.
- Earlier versions refuse both kinds as `kind_unexpected`, and a result with the
  new reason as `record_invalid`. Update every reader before anything
  writes either kind or a result with this reason.

## 0.2.2

- One device signature can cover the 2 to 32 grants of one card
  (`signature-list/v1`), so a person checks once and not once per
  permission. The container carries the list as the optional member
  `digests`; `verify` reads both forms. `list_signing_input` builds the
  text to sign and `encode_list_container` the container. The list can also hold
  the digest of another document that the same card approves;
  `verify_list` checks it for its reader. A single grant,
  revokes, settings and results are unchanged.
- The size limit of every container rises from 104,790 to 107,350 bytes to make
  room for the list. It is public as `MAX_CONTAINER_BYTES`.
- Earlier versions refuse such a container. Update every reader before anything
  signs a list.

## 0.2.1

- Verify RSA device signatures with `ring` and remove the `rsa` dependency.
  The accepted keys and signatures are unchanged.

## 0.2.0

- **Breaking:** Move the signer out of grants, revokes and settings into the
  container. Sign the canonical `fleet-signature/v1` envelope, which binds
  the record digest and signer. Computer results keep direct record signatures.
- **Breaking:** Require 32 lowercase hex digits for machine IDs. Add helpers
  for signer-independent record, setting subject and result bucket keys.
- Treat a first device registration after signing as valid. Track the latest
  device removal across re-registration; it blocks older grants and settings.
  An unpaired key cannot authorize new grants or settings, but known device
  keys can still sign revokes after removal.
- **Breaking:** `KeyBook::computer` returns trusted key versions so signatures
  made before a computer key rotation still verify. Bind result verification
  to the expected machine and the record issuer, in addition to id and digest.
- Add the `waiting` result state with required `signer_unknown` or
  `guard_unavailable` reason for retryable reports.
- Regenerate the signature and canonical record vectors for the new format.

## 0.1.0

- Add canonical fleet grants, revokes, settings, and results with ordered
  verification and typed refusals. Verify P-256, RSA, and Ed25519 signatures
  from trusted key bindings; sign computer revokes and results via callbacks.
- Add pure effective-permission and setting selection functions and a helper
  to keep the highest result revision per record and machine.
- Propagate grant-id cancels through stale replacements, use canonical
  digests to resolve setting and result ties, and require both result bindings.
- Bound signed envelopes and reject invalid delivery windows and self-supersedes.
- Ship checksum-pinned wire, signature, effective-set, and setting fixtures.
  Pin RFC 8785 reference samples and test both low- and high-S P-256 signatures.
