`vectors.json` is copied byte for byte from `test-vectors/fleet-keys-v1/vectors.json`
in the upstream repository that owns `docs/fleet-keys-contract.md`.
It uses public test fixtures only.
Run `shasum -a 256 -c SHA256SUMS` in this directory to verify `vectors.json`
against the upstream checksum. See “Shared examples” in the contract for the cases.
