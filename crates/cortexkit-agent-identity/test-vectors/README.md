# Bundled read vectors

The JSON files in `memory-context-v1/`, `agent-sessions-v1/`,
`agent-identity-reads-v1/`, and `hub-move-v1/` are unchanged published captures from the
agent registry's handler. Each directory's `SHA256SUMS` lists its JSON files;
the checksum test verifies the manifests against the embedded bytes.

Typed coverage includes context project/session, agent resolve/list/where/batch,
session listing and lookup, fleet identity, and hub move status. Session writes and watch streams
are not part of this crate's typed coverage.
Context replies embed document metadata, not a full workspace document, so the
separate `workspace-document.json` operation is not copied. `agent-resolve.json`
includes seven direct resolve records: live head, live hire, retired, unknown, and three
invalid-request refusals. `agent-resolve-merged.json` holds two records captured
through a real merge: the merged agent and the live agent it merged into.

`session-for-ref.json` (five records), `session-for-runner.json` (four),
`fleet-identity.json` (three), and `session-lookup-cases.json` (nineteen) are
byte-identical copies from the owner's published export. The last file covers
remote finished-session holders, rootless/runnerless rows, both lookup misses,
strict params refusals, a populated fleet, unchanged and stale tokens, and
numeric/malformed-string token cache misses. Fleet log positions are all zero;
see the crate README for every remaining untested case. All existing JSON
captures remain unchanged.

`session-for-harness.json` contains five unchanged handler records: a session with
a runner, an OpenCode head with a null runner, a remote ended session, a `not_found`
refusal, and an `invalid_request` refusal for an extra `session_id` param. Its
SHA-256 is `32ec4b73a8571b8d534b76c4858d4d0190063c8343fe5aea5f2630e50a2c9544`.

The seven `sessions-*.json` files are copied byte for byte from the agent
registry's `agent-sessions-v1.16` tag. Counting from 1, the typed `agent.sessions`
round-trip test covers:

- `sessions-delegated.json`: record 1 (delegated role); the other three records
  are checked with their corresponding session lookup types.
- `sessions-head-runners.json`: records 1 and 3 (head rows with and without a
  runner); record 2 is a registration and is skipped.
- `sessions-held-on.json`: record 1 (a remote holder and an ended session);
  record 2 is a registration refusal and is skipped.
- `sessions-open.json`: both records (open-only pagination).
- `sessions-open-roles.json`: record 1 (a delegated row and a head row).
- `sessions-watch.json` and `sessions-watch-roles.json` contain watch frames,
  not `agent.sessions` records, and are covered only by the checksum test.

`where-holder-box.json`, `where-box-unknown.json`, and `where-many-holder-box.json`
are copied byte for byte from the agent registry's `agent-sessions-v1.11` tag.
The tag's `node-self-box.json` is not bundled because this crate has no typed
`node.self` reply.

`agent-identity-reads-v1/agent-list-include-gone.json` is copied from
`agent-identity-reads-v1.4` and `hub-move-v1/move-status.json` from
`hub-move-v1.1`. Both tags resolve to commit `750217858c1be57e767dd504171754b0908aa1ca`.
The tests cover all eight records in each file: live and gone pagination, invalid
list params, the five hub move states, time-limited holds, an unrecorded hub,
and the hub status refusal for an unexpected param.

Record metadata is not part of a reply. Typed requests and the session list
replies are compared as JSON values. The other typed reply tests serialize
through a sorted-key JSON value to compare with the exact embedded compact bytes.
Synthetic compatibility tests live separately in `tests/decoding.rs`.
