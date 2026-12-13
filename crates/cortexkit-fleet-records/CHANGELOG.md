# Changelog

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
