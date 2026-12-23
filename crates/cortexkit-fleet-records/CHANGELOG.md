# Changelog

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
