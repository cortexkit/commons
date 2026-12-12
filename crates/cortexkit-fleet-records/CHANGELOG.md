# Changelog

## 0.1.0

- Add canonical fleet grants, revokes, settings, and results with ordered
  verification and typed refusals. Verify P-256, RSA, and Ed25519 signatures
  from trusted key bindings; sign computer revokes and results via callbacks.
- Add pure effective-permission and setting selection functions and a helper
  to keep the highest result revision per record and machine.
- Ship checksum-pinned wire, signature, effective-set, and setting fixtures.
