# Changelog

## 0.5.6

- A cut may begin after the start of its stream, so that a move or a new archive holds a chat once instead of all its
  earlier snapshots (§7.12). Only what is sent gets shorter, never the live stream. Such a stream has a `format` of its
  own, and versions that read it come out one public version before the first one that writes it.
- `prepare` takes an optional `receiver_reads` (`CutRequest::receiver_reads`, `CutRequest::receiver_can_read`): the
  formats that the same module on the receiver can read. Entorhinal sends it only to a participant that lists the new
  feature `prepare_receiver_reads` (`describe::PREPARE_RECEIVER_READS`), so older participants see no change.

## 0.5.5

- Any refusal may carry `causes` in its `detail` (`cortexkit-causes`), so that an app can say in the person's language why a move ended. The typed details still refuse every other member that they don't know. Contract, §6.2: when a participant may send it.

## 0.5.4

- Contract text, §7.10: says what "the old copy is hidden" means. No code or sample changes.

## 0.5.3

- `prepare` takes an optional `others` (`CutRequest::others`,
  `CutRequest::with_others`): every ref of the same cut that isn't in the
  request. A participant can tell with `CutRequest::cut_holds` whether the
  cut is complete before it freezes anything. Entorhinal sends it only to a
  participant that lists the new feature `prepare_others`
  (`describe::PREPARE_OTHERS`), so older participants see no change.
- §4 says how a piece of an agent's data that no session runs gets a ref, for
  example a sealed part of a chat's older messages.
- §7.1: before the first `prepare`, Entorhinal compares the agent's ref kinds
  with the receiver's, so a module that is too old there stops the move
  before anything is frozen.

## 0.5.2

- Contract §7.4: before `prepare` answers, only `session.admit`'s
  `durableOffset` counts. The text asked for `session.cover`, and modules that
  waited there for a cloud copy left every move without cloud backup standing
  at `prepare`.
- Contract text only (§7.6): `diverged` answers `at_cut` for local writes
  made since the cut when `import` and `activate` leave every one of them
  unchanged by design, and `advanced` when either would replace, delete or
  reorder one.
- Contract text only (§7.6): a store declared `shared_merged` merges at
  `activate` (the union of staged and current data, in one atomic step,
  never removing local data the cut lacks) instead of forking. `diverged`
  answers `at_cut` for it, and `import`/`activate` never refuse
  `local_advanced` for it. Staging and `abort` are unchanged. The
  `carried_stream_invalid` reasons add `wrong_agent`: the stream verifies
  but holds another agent's data.
- Contract text only (§7.11): a refused or malformed `agent.waiting_for`
  answer refuses `unavailable`, never `not_waiting`; `not_waiting` needs a
  well-formed `waiting: false` or a different `cut_id`. A carried-stream
  `session.read` page shorter than `limit` advances the read; a zero-byte
  page before `end`, or inconsistent offset and length, refuses
  `unavailable`. Neither is the stream's end.

## 0.5.1

- Allow `diverged` to refuse `floor_unsupported` when comparing a trimmed
  carried stream in a format that needs whole streams. Drivers must accept
  this refusal on `diverged` and abort without retrying, as on `import`,
  before participants emit it.

## 0.5.0

- Type the streams that travel with an agent even when a computer does not
  run the module that wrote them. `diverged`, `import` and `activate` can
  name the carried streams and their trim floors, ends and digests. A
  request cannot name both `carried` and `sourceCutId`.
- Add `agent.waiting_for` request and reply types so a late import can check
  which cut is still waiting. Add five refusals for waiting data, bad or
  trimmed streams, a changed carried value, and a cut that is no longer waiting.
  Rust callers matching every `errors::Detail` variant must handle the new
  `CarriedStreamInvalid` detail.
- Readers first: upgrade entorhinal on every computer to read agent-data
  0.5.0 before participants list `features`. A participant lists
  `carried_import` only when it can accept and check carried streams.
  Existing messages keep their bytes when the new members are omitted.
  The wire stays `agent-data/v1`.

## 0.4.2

- Add optional `formats` to `describe`: each participant names what it
  writes per ref kind and what it has tested it can read. The registry
  compares format strings without interpreting them.
- Add optional `sourceCutId` to `import`, `activate` and `abort` when
  restoring from an archive file. It names the cut the file was sealed
  under; the restore's own `cutId` still keys the steps. Other ops refuse
  `sourceCutId`.
- Keep previous wire bytes when the new members are omitted. Upgrade
  registry readers before participants send `formats` and participant
  readers before drivers send `sourceCutId`. The wire stays `agent-data/v1`.

## 0.4.1

- Contract text only: a receiver reads a cut with `session.read` and the
  `cutId` (§7.7), never `cut.read`; the door answers the `cut.*` ops only for
  entorhinal. The read's end facts and its two refusals are now stated. No code
  or wire change.

## 0.4.0

- Let `release` record an archive file instead of a receiving Mac. Breaking
  Rust API: `ReleaseRequest::target` holds the new `ReleaseTarget` enum, and
  `ArchiveId` is distinct from `CutId`. Switching targets or changing the
  archive id on a repeat is `id_reused`. The holder form keeps its wire bytes.
- Add `archive: true` to `describe` for participants that accept the archive
  form. Entorhinal refuses to archive before freezing anything unless every
  participant holding the agent's data advertises support.
- Upgrade readers first: upgrade entorhinal on every computer to read
  agent-data 0.4.0. Then upgrade participants to accept archive releases and
  declare `archive: true`. Only then does entorhinal send archive releases
  to those participants. The wire version stays `agent-data/v1`.
- Let a `busy` entry carry an optional `detail` object, for example to
  show the open delegated work blocking a move. Entorhinal copies it into
  its admission refusal without interpreting it. Upgrade entorhinal on
  every computer to read 0.4.0 before participants send busy detail: strict
  0.3.x readers reject the unknown member.

## 0.3.4

- Track llm-runner `0.9`.

## 0.3.3

- Add optional `holderBox` to `release` so participants can tell their callers
  the new holder's box id. `holder` remains the required author pseudonym.
  When `holderBox` is absent, name no holder to callers. Changing `holderBox`
  on a repeat is `id_reused`.
- Upgrade participant readers before drivers send `holderBox`: strict 0.3.2
  readers refuse the whole request as `invalid_request` for the unknown
  member. The wire version stays `agent-data/v1`.

## 0.3.2

- Let a participant declare `optional: true` in its describe reply. When
  the receiver does not run that participant, the move completes with losses
  naming the participant and source computer instead of refusing the move.
  The driver skips release for that participant, leaving its source data
  available for a later move back or re-carry. Required participants and
  optional participants present on the receiver keep their usual behaviour.
- Keep existing describe replies byte-identical when the flag is absent.
  Upgrade the move orchestrator on every computer a participant moves
  between to read 0.3.2 before sending the flag: strict 0.3.1 readers reject
  it. Add an optional display participant sample and boolean round-trip tests.
  The wire version stays `agent-data/v1`.

## 0.3.1

- State the envelope every op travels in (§3): `{"method", "params"}` out and
  `{"result": <reply>}` back, with refusals as the daemon's ERROR frame. The
  vector files show the reply object itself; the README now says so. Text
  only: no type, vector or wire change for a participant that already wraps.

## 0.3.0

- Add `participant_failed` for permanent faults in a participant's own data or
  storage, with optional open `reason` detail for logs. It aborts `prepare`,
  `export`, and `import`; on `activate` it holds as a fork for the operator.
- Breaking Rust API: mark `RefusalCode` and `DriverAction` non-exhaustive and
  make `RefusalCode::KNOWN` a slice; later codes can be additive minor releases.
- A 0.2.x driver decodes the new code as `Unknown`, aborts and shows it, so
  participants may upgrade before or after the driver. On `activate`, the old
  driver aborts rather than holding: entorhinal should upgrade to 0.3.0 before
  any participant sends `participant_failed` from `activate`.
- Add per-op refusal vectors; the wire version remains `agent-data/v1`.

## 0.2.4

- Add optional per-item `dropped` counts and the validating `with_dropped`
  builder. This is a compatible patch: `ImportedItem` is already
  `#[non_exhaustive]` and built through `new`, whose signature is unchanged.
- Validate the non-empty map's 16-reason cap, 1–64 byte lowercase ASCII
  reason grammar, and positive counts up to 2^53 - 1, naming violated rules.
- Require moves with any reported drops to be shown as completed with losses,
  listing participant-defined reasons and counts without branching on them.
  Roll out coordinator readers before participants send `dropped`.
- Add drop-report validation vectors to the bundled `test-vectors` kit.
  No separate agent-data conformance or test-kit crate needs a bump. The wire
  version remains `agent-data/v1`; items without drops keep their previous bytes.

## 0.2.3

- Use the shared helper's named `SessionIdentity` fields; runner ids are bare
  attested module ids, not principal display forms. Wire fields are unchanged.
- Session refs now use the shared llm-runner 0.7.0 derivation from runner module
  id, harness and session, not the project folder. Refresh the reference/reply
  vectors and document one-time live-session re-keying; ended refs stay v1.
- Update the llm-runner dev-dependency to 0.7.0. Public wire types are unchanged.

## 0.2.2

- Dev-dependency on cortexkit-role-llm-runner 0.4.0 (was 0.3.0), for the
  `session_ref` vector test. Nothing changes for callers: no public type or
  signature names an llm-runner type, and the wire is unchanged.

## 0.2.1

- Dev-dependency on cortexkit-role-llm-runner 0.3.0 (was 0.2.1), for the `session_ref` vector test. Nothing changes for callers: the published API and the wire are unchanged.

## 0.2.0

- Breaking: `DivergedEntry` is no longer `Copy` and gains an optional,
  validated human-readable `reason` for `unknown` and `advanced` replies.
- Add diverged-reason validation vectors; the wire version remains
  `agent-data/v1` and entries without a reason keep their previous bytes.

## 0.1.3

- Contract wording only (§7.7), no code, wire or vector change: an import's
  receiver decides `incompatible_version` from the cut's authenticated bytes,
  reading only as far as it needs to decide, because `import` carries no
  `format`. It stages privately and installs nothing on that refusal.

## 0.1.2

- Allow `digest_mismatch` on `activate` and `abort` when a participant's own
  staged bytes or undo images no longer match their recorded digests.
- Add `errors::driver_action_for(op, code)`: activation holds as a fork for
  the operator without retrying or returning the claim; abort waits for undo
  repair before retrying, leaving the move stuck and the source agent frozen.
  The existing `RefusalCode::driver_action()` remains unchanged.
- Add optional `DigestMismatchDetail` with open `reason` strings and known
  reason constants, plus separate `ErrorBody` construction and decoding
  methods. The five required `Detail` variants remain source-compatible.
- Ship additive `digest-mismatch.json` refusal and per-op driver-action
  vectors. Existing vector bytes and checksum entries remain unchanged.

## 0.1.1

- Document the closed set of `sync_class` values (`agent`,
  `shared_one_writer`, `shared_merged`, `machine_local`) in CONTRACT.md §7.1,
  and add `describe::sync_class` constants for their spellings. The wire is
  unchanged: `sync_class` stays a plain string.

## 0.1.0

- First version of the `agent-data/v1` contract: CONTRACT.md, typed requests
  and replies for the ten ops, the closed refusal codes with their driver
  actions and an `Unknown` variant that is never retried, the `cutId` and
  ref checks with the 256-ref cap and duplicate refs refused, the
  per-`cutId` step machine, the one-ref-set-per-`cutId` rule
  (`step::check_ref_set`), and the whole-request idempotency comparison,
  with refs compared as a set.
- Which op may refuse with which code (`errors::allowed_refusals`); `busy`
  only on `prepare`, `import` and `activate`; `cut_not_ready` and
  `incompatible_version` on `import` and `diverged`.
- `local_advanced`: the receiver's copy gained data after `diverged`
  answered `at_cut`. Allowed on `import` and `activate`; terminal for the
  step and never retried (`DriverAction::TerminalForStep`). The `release` reply is
  `{enforced: bool}`, `enforced` required.
- Test vectors ship inside the crate under `test-vectors/agent-data-v1/`,
  pinned by `SHA256SUMS`; the `test-vectors` feature exposes them as the
  `vectors` module.
