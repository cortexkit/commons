# `agent-data/v1` — capability contract

Stability: **alpha**, first version. This document is the contract; the Rust
types in this crate are its wire shapes, and `test-vectors/agent-data-v1/`
inside this crate holds its vectors. The vectors ship in the crate's package,
and the `test-vectors` feature exposes their bytes as the `vectors` module, so
a participant that depends on this crate by version tests against the same
bytes. There is no conformance crate yet.

Every item below is **pinned**: a participant must do it, and entorhinal may
rely on it. Nothing in this revision is open.

An agent's data lives in several modules. When entorhinal moves an agent
from one Mac to another, it asks each of those modules to stop the agent's
data at a cut, ship it through engram's session door, and bring it up on the
other side. This contract is what entorhinal calls. The move protocol itself
(the move record and its states) is entorhinal's. The door ops (`cut.*`,
`session.*`) are engram's.

## Terms

The crate's source files use these words as defined here.

- **entorhinal**: the CortexKit project registry module. It knows which
  agents exist and on which Mac each one lives, and it is the only caller
  of this contract.
- **engram**: the CortexKit module that stores session data and carries it
  between Macs.
- **Participant**: a module that holds part of an agent's data (for
  example Magic Context, broca, the OpenCode and Pi harnesses, thalamus)
  and serves this contract.
- **Move**: one transfer of an agent's data from one Mac to another,
  decided and recorded by entorhinal in its move record. Each move has one
  `cutId`.
- **Move record**: entorhinal's durable record of one move and the state
  it has reached (for example `published` once the cut is sealed,
  `activating` while receivers make it live, `activated` when they have).
  The move protocol and its states are entorhinal's; this contract names
  the states only where an op depends on them.
- **Archive**: an agent saved to a file and held by no Mac. Entorhinal runs
  it as the source half of a move. Engram writes the file, and entorhinal
  records the agent's location as `archive:<archive id>` before it calls
  `release`. A **restore** brings the agent back from the file (§9).
- **Claim**: being the Mac an agent lives on, as the move record says. The
  source holds it until the driver starts activating the receiver; from
  then on the receiver holds it, which is why a move cannot be aborted
  after `activate`.
- **Cut**: the point where an agent's data ends for one move. For each
  stream of data it is a byte length (`endOffset`) and the SHA-256 of the
  bytes up to it (`digest`). Bytes written after the cut do not move.
- **The door**: engram's `session-door` service, the only path data bytes
  take between Macs. Its ops this contract names are `session.admit` (the
  source hands bytes to engram; its answer's `durableOffset` says how far they
  are safe on this computer), `cut.seal` (entorhinal fixes the cut's streams,
  lengths and digests), `cut.accept` (a Mac takes its containers back on a
  move back), `cut.read` (the driver reads a cut's record) and
  `session.read` (the receiver reads the cut's bytes). The door answers the
  `cut.*` ops only for entorhinal; participants read a cut only through
  `session.read`.
- **Driver**: entorhinal in its role of running a move: it calls the ops
  below in order, retries or aborts after a refusal, and shows the operator
  what needs a human.
- **Source** and **receiver**: the Mac the agent moves from, and the Mac it
  moves to. "Source side" and "receiver side" mean the participant on that
  Mac. A participant is the source of one move and may be the receiver of
  the next. **This Mac** is the Mac of the participant answering.
- **Step**: how far one `cutId` has got on one participant: `none`,
  `prepared`, `exported`, `imported`, `activated`, `aborted` or `released`
  (§8).
- **Freeze**: what `prepare` sets on the source: local writes to the refs
  stop (where the participant can stop them, `frozen: true`), so nothing
  lands past the cut. `abort` lifts it; `release` turns it into a
  tombstone.
- **Tombstone**: what `release` leaves on the source: a durable marker that
  these refs no longer live on this Mac. It names the new holder, or the
  archive file they went into. The old copy is hidden, and local writes are
  refused when the reply says `enforced`.
- **Fork**: two copies of the same refs, each holding data the other lacks:
  two Macs, or a Mac and an archive file. For example, writes on the source
  after an unfrozen cut or an unenforced release, or on the receiver after
  `diverged`. Entorhinal never resolves a fork by itself. It offers the
  operator the fork choice: which copy to keep.
- **`at_cut`**: a `diverged` answer meaning this Mac has nothing for these
  refs that the cut doesn't contain, so importing the cut loses nothing
  (§7.6).
- **External data**: part of an agent's data that is a file another program
  owns and copies itself, so it never goes through the door; the
  participant only reports it and checks it on arrival. Today the only
  external data is the Claude Code transcripts behind THALAMUS's harness
  (§7.1).
- **AGENT_SYNC**: the CortexKit agent sync design, owned by the fleet's
  agent-sync work. It defines per-agent sync classes and the data-ownership
  questions this contract leaves out (§10). It defines the four
  `sync_class` values listed in §7.1.

## 1. Identity and addressing

- A participant lists `agent-data/v1` in its manifest's
  `capabilities.provides` (`PROVIDES`). Entorhinal finds participants
  through the daemon catalog.
- Every participant that declares the agent's ref kind takes part in the
  move. Participants are required unless their `describe` reply declares
  `optional: true` (§7.1). A required participant missing on the receiver
  still causes the move to be refused.
- If an optional participant is missing on the receiver, the receiver skips
  that participant's items. The move orchestrator records its stream as
  `dropped` and reports the finished move as **completed with losses**, not
  clean success, using the same presentation as import drops (§7.7). The
  loss names the participant and the source computer.
- The driver does not call `release` on an optional participant whose items
  the receiver skipped. Its data stays on the source untouched, available
  to a later move back or a re-carry.
- If the receiver runs an optional participant, that participant follows
  the same protocol as a required one, including `busy`, `prepare`,
  `export`, `import`, `activate` and `release`. Optional does not mean
  empty: a participant with no data exports `items: []`, whether required
  or optional.
- A participant answers all ten ops (`REQUIRED_OPS`), since any participant
  can be a source or a receiver. Each op is a request whose method is the
  op's name (`ops`):

  | Op | Method | Changes state |
  | --- | --- | --- |
  | describe | `agent_data.describe` | no |
  | busy | `agent_data.busy` | no |
  | status | `agent_data.status` | no |
  | prepare | `agent_data.prepare` | yes |
  | export | `agent_data.export` | yes |
  | diverged | `agent_data.diverged` | no |
  | import | `agent_data.import` | yes |
  | activate | `agent_data.activate` | yes |
  | abort | `agent_data.abort` | yes |
  | release | `agent_data.release` | yes |

- The ops are served on an internal service, `agent-data` (`SERVICE_ID`),
  never on a module's tool or management surface. Entorhinal opens a route
  with target `InternalService { module_id: <participant>, service_id:
  "agent-data" }`. The participant declares a matching role in its
  manifest's `provides`:
  `{"role": "internal_service", "service_id": "agent-data", "transport":
  "bulk", "agent_facing": false, "operations": [<the ten method names>]}`.
  The daemon refuses a route to a service the module didn't declare, so the
  capability in `capabilities.provides` is for discovery and this role is
  what makes the route openable. Both are required.
- Callosum never re-exports `agent-data/v1`. A move never reaches another
  Mac through the router, only through engram's door.

## 2. Admission

- The caller is the principal the daemon stamps on the route bind, never
  anything in the request body.
- Every op, the reads included, is accepted only from `reserved:entorhinal`
  (`ADMITTED_CALLER`, `caller_admitted`). Any other caller (sessions, flows,
  `direct`, other modules) is refused `caller_forbidden`. No op is open to
  `direct`.
- Admission is decided before anything else: a refused caller learns
  nothing about the request or the participant's state.

## 3. Strictness and size

- Every op travels in the same envelope as other module-to-module routes.
  The request body is `{"method": <op name>, "params": <request>}`. A
  successful reply body is `{"result": <reply>}`, where `<reply>` is the
  op's reply object as `replies.json` shows it. A refusal is the daemon's
  ERROR frame carrying its code (§6.2), never a `result`. A bare reply
  object without `result` is malformed, and entorhinal refuses the move
  `participant_unavailable`.
- Requests and replies are JSON objects. Top-level fields, and every
  sub-object this contract types, are strict: an unknown field is
  `invalid_request`. A request that does not decode for any reason (an
  unknown or missing field, a mistyped value, more than 256 refs, a ref
  listed twice, a malformed `cutId` or `sourceCutId`) is refused
  `invalid_request` before any state is read (`errors::decode_request`,
  `request::Request::decode`).
- The values a participant passes through opaquely are tolerant, so a newer
  participant can add to them without breaking an older entorhinal:
  `describe.detail` (any JSON value), `busy.refs[].detail` (any JSON
  object), `prepare.items[].format` (any text) and `prepare.external[].check`
  (any JSON value).
- The refusal body (§6.2) is the daemon's ERROR body and is decoded
  leniently, like the other roles' ERROR bodies; the `detail` objects this
  contract types are strict.
- A request carries at most 256 refs (`MAX_REFS`). Each ref yields at most
  one item and one external entry, so the largest reply, `prepare`'s, has at
  most 512 entries; it stays under the 3 MiB working frame (the daemon cuts
  a connection at 4 MiB) while each entry encodes to under 6 KiB. Data
  bytes never travel in these messages: they go through the door.
  `describe` lists are bounded by the participant's own ref kinds and
  stores.

## 4. Refs and `sessionRef`

- A **ref** is `{ref_kind, ref}` (`refs::Ref`): an opaque handle for one
  piece of an agent's data, the same pair the orchestrator or host
  registered with `agent.register_session`. Both members are non-empty
  strings (`refs::check_ref`); an empty one is `invalid_request`.
- A request's `refs` list each ref at most once (`refs::check_refs`): a
  list naming the same ref twice is `invalid_request` in every op that
  carries refs, since a duplicate in `prepare` would give `cut.seal` two
  items for one stream. An empty list is allowed.
- A request's `refs` keep their order. Replies that answer per ref (`busy`,
  `diverged`) answer in request order, one entry per ref. Order never makes
  two lists different elsewhere: idempotency (§5) and the per-cut ref-set
  rule (§8.1) compare refs as a set (`refs::Refs::same_set`).
- Entorhinal sends each ref only to the participant whose `describe`
  declares its `ref_kind`.
- **On the source**, a participant refuses a ref it doesn't hold with
  `unknown_ref`, for the whole request, naming the first such ref in
  request order (`detail: {ref_kind, ref}`). The source-side ops are
  `busy`, `prepare`, `export` and `release`.
- **On the receiver**, `diverged` and `import` accept refs the participant
  doesn't hold yet: that is a first-time import. For such a ref `diverged`
  answers `at_cut`.
- `status` and `abort` never refuse `unknown_ref`: either can reach a
  receiver for a `cutId` whose `import` never ran there.
- **`sessionRef`** is exactly the value
  `cortexkit_role_llm_runner::session_ref(&SessionIdentity { runner, harness, session })`
  returns (`cortexkit-role-llm-runner` 0.7.0): the first 16
  bytes of a SHA-256, as 32 lowercase hex characters, the handle
  participants already share. Nobody derives their own
  (`refs::is_session_ref` checks the spelling only). `runner` is the module
  id recorded in `session_binding.runner`, never the principal's
  `reserved:<id>` display form; all three fields are used exactly
  as given, never normalised. Folder aliases do not change this identity.
  A module migrating stored v1 refs re-keys live sessions once; ended rows
  keep their v1 refs.
- **A ref that names no session** (added in 0.5.3). A piece of an agent's data
  can have a ref although no session runs it, for example one sealed part of a
  chat's older messages (runner contract §9.31.7). It has a ref kind of its
  own, so that nobody counts it as a chat, and goes through every op as any
  other ref. Its participant answers `busy` with `idle` while nothing writes
  the piece. For `sessionRef` it puts the kind's own name in the place of the
  harness and the ref in the place of the session, as the contract that
  defines the kind says. No session has that identity.

## 5. `cutId`, idempotency and lost replies

- **`cutId`**: 16 random bytes in lowercase hex, 32 characters, minted by
  entorhinal per move (`refs::CutId`, `refs::check_cut_id`). Uppercase hex
  or any other length is `invalid_request`. Every op except `describe` and
  `busy` carries one.
- **`sourceCutId`**: the cut an archive was sealed under, also 32 lowercase
  hex characters. It is not the restore's `cutId` or the archive id. Only
  `import`, `activate` and `abort` during a restore from a file carry it (§9).
- **Idempotency**: every op that changes state (`prepare`, `export`,
  `import`, `activate`, `abort`, `release`) is keyed by `(cutId, op)`, and
  the whole request is compared (`idempotency::compare`):
  - a repeat that is the same request returns the first reply. `refs`
    compare as a set: a driver that rebuilds its list after a crash may
    reorder it, and a reordered list is the same request, never
    `id_reused`, which would stop the move for good;
  - a repeat with any field different (another ref set, a different `holder`
    or `holderBox`, another release target or `archive` id on `release`,
    anything else) is refused `id_reused`. Adding or omitting `holderBox`
    or `sourceCutId` on a repeat counts as a difference.
  - The comparison is on the decoded request: member order and whitespace
    on the wire never make two requests differ.
  - The reads `describe`, `busy`, `status` and `diverged` are exempt: they
    are answered afresh every time.
- What is recorded for a key is a reply. A refusal records nothing, so after
  a refusal the same `(cutId, op)` is decided afresh; that is what lets the
  driver retry `busy`, `cut_not_ready`, `external_not_present` and
  `unavailable` with the same request.
- A repeat is decided before the step machine (§8): a repeat of the same
  request gets the first reply even though the step has since moved on.
- **Lost replies**: a transport failure, timeout or connection drop means
  the outcome is unknown, never "not done". The driver resolves it with
  `status`, or by sending the same op again, which idempotency makes safe. A
  participant makes every op safe to repeat after a crash between doing it
  and replying.
- **Durability**: the freeze `prepare` makes and the tombstone `release`
  makes are durable before those ops reply, so a participant restart can't
  let a write land past the cut.

## 6. Refusal codes

The closed set (`errors::RefusalCode`). The driver column is what entorhinal
does next (`errors::DriverAction`, selected by `errors::driver_action_for(op,
code)`). The code-only `RefusalCode::driver_action()` remains unchanged for
existing callers; it returns Abort for `digest_mismatch` and `participant_failed`.

| Code | Meaning | Driver |
| --- | --- | --- |
| `caller_forbidden` | Not `reserved:entorhinal`. | Abort |
| `invalid_request` | Malformed request, unknown typed field, or a ref listed twice. | Abort |
| `unknown_ref` | Source side: this participant doesn't hold that ref. `detail` names it. | Abort |
| `id_reused` | Same `(cutId, op)` with a different request. | Abort |
| `invalid_state` | Op out of order for this `cutId`, or naming another ref set than the `cutId` started with (§8.1). `detail.step` names the current step; `detail.refs` names the expected refs in the second case. | Abort |
| `cut_unknown` | No state for this `cutId` here (for example, `export` before `prepare`). | Abort |
| `cut_not_ready` | The cut isn't readable through the door yet. | Retry within the step |
| `busy` | The data is in use: on `prepare` it can't be cut now; on `import` a run started on the receiver since `diverged`; on `activate` the staged data can't go live now. `detail.refs` lists the refs with a reason each. | Retry later |
| `not_exportable` | This data must never leave this Mac (for example, broca sessions with caller-chosen retention). | Abort; the move is refused |
| `incompatible_version` | This participant's store can't accept this cut. `detail.found` and `detail.required` give both versions. | Abort; upgrade that Mac first |
| `digest_mismatch` | Bytes this participant receives or holds don't hash to their recorded digest: on `import` the incoming cut; on `activate` and `abort` this participant's own staged bytes or undo images. Optional `detail.reason` identifies the failed bytes (§6.2). | Abort on `import`, never retry the same import; Terminal for the step on `activate`, never retry or return the claim, hold as a fork for the operator (§7.8); Retry after the operator repairs the participant's undo state on `abort`, holding the move stuck, not aborted (§7.9) |
| `participant_failed` | This participant hit a permanent fault in its own data or storage that retrying the same request cannot overcome. `message` describes it for the operator; optional `detail.reason` names the cause for logs (§6.2). | Abort on `prepare`, `export`, and `import`; Terminal for the step on `activate`, never retry or return the claim, hold as a fork for the operator (§7.8) |
| `local_advanced` | Receiver side: this Mac's copy of these refs gained data after `diverged` answered `at_cut`. | Terminal for the step, never retried. After `import` the driver aborts the move and offers the fork choice; after `activate` the move holds as a fork for the operator (§7.7, §7.8) |
| `external_not_present` | The host's own data for a ref isn't on this Mac yet, or doesn't match the cut's check. `detail.note` repeats the `note` of that ref's `prepare.external` entry. | Retry after the operator copies it |
| `agent_data_waiting` | On the source: this participant was asked to `prepare` or `export` data for the agent that it only carries (§7.11). | Abort |
| `carried_stream_invalid` | A carried stream (§7.11) is missing, shorter than `end`, below its trim floor, or doesn't hash to its `digest`. `detail` names the stream and why. Missing never means "no data". | Abort, never retry the same request |
| `floor_unsupported` | A carried stream has `floor > 0` and this participant's format needs whole streams. | Abort |
| `carried_changed` | An `activate` whose `carried` differs from the one `import` used for the same `cutId`, or that omits it after a carried import. Nothing changed. | Terminal for the step, held as a fork for the operator like `local_advanced` (§7.8) |
| `not_waiting` | A late import (`carried.kind: "late"`) whose `cutId` isn't the one Agents and Projects records as waiting for this agent (§7.11). Nothing changed. | Abort |
| `unavailable` | Temporary failure. | Retry |

"Retry" always means the same request again; idempotency (§5) makes that
safe.

### 6.1 Unknown codes

- A participant cannot invent codes. A code outside this set still decodes,
  as `RefusalCode::Unknown`, kept as received, so one unfamiliar code never
  makes the refusal undecodable.
- A code outside the set is never retried. The driver aborts the move and
  shows the code.
- A 0.2.x driver decodes `participant_failed` as `Unknown`, aborts and shows
  the code, so participants may adopt 0.3.0 before or after the driver. On
  `activate`, however, the old driver aborts instead of holding as a fork:
  entorhinal should adopt 0.3.0 before any participant sends this code from
  `activate`.

### 6.2 The refusal body

- A refusal is the daemon's ERROR body, `{code, message, detail?}`
  (`errors::ErrorBody`). `message` is short operator text and is never
  parsed.
- Six codes carry a typed `detail` (`errors::Detail`), and it is required
  for them:

  | Code | `detail` |
  | --- | --- |
  | `unknown_ref` | `{ref_kind, ref}`: the first ref of the request the participant doesn't hold. |
  | `invalid_state` | `{step, refs?}`: the participant's current step for the `cutId` (§8). `refs` is present only for a ref-set mismatch (§8.1): the refs the `cutId` started with, in the order its first op named them. |
  | `busy` | `{refs: [{ref_kind, ref, reason_code?, reason}]}`: the refs that are in use, each with operator text and optionally a `reason_code` from the same set the `busy` op's reply uses (§7.2). |
  | `incompatible_version` | `{found, required}`: the version the cut carries and the one this store needs, both opaque text. |
  | `external_not_present` | `{note}`: the operator note `prepare` gave for the host's data. |
  | `carried_stream_invalid` | `{sessionRef, reason}`: the carried stream and why, one of `digest_mismatch`, `digest_unindexed`, `below_floor`, `offset_out_of_range` (the door's answer for a missing stream or a read past its end), or `wrong_agent` (the stream verifies but holds another agent's data). |

- `digest_mismatch` may optionally carry `{reason?}`
  (`errors::DigestMismatchDetail`). `reason` is an open string; known values
  are `staging_digest_mismatch` and `undo_digest_mismatch`
  (`errors::digest_mismatch_reason`). Use
  `ErrorBody::digest_mismatch_detail()` to decode it; `typed_detail()` keeps
  its existing five-code behavior.
- `participant_failed` may optionally carry `{reason?}`
  (`errors::ParticipantFailedDetail`). `reason` is an open string naming the
  underlying cause for logs, never parsed for behavior. Use
  `ErrorBody::participant_failed_detail()` to decode it; `typed_detail()`
  still handles only the five required-detail codes. The remaining codes
  define no detail of their own.
- [pinned] The `detail` of any code may also hold `causes`, a list as
  `cortexkit-causes` defines it, so that an app can say what went wrong in the
  person's language. A code without a detail of its own then has
  `detail: {causes}`. `causes` never changes what the driver does next, and a
  damaged list is ignored, not the refusal. Readers built with a version
  before 0.5.5 drop the whole detail of the eight codes above when it holds
  `causes`. So a participant adds it to those only on a route whose opener
  declares `causes/v1` in its `consumer_capabilities`.

### 6.3 Which op may refuse with which code

Each op refuses only with the codes in its row (`errors::allowed_refusals`,
`errors::may_refuse`). A code outside an op's row is a participant bug; a
code outside the closed set is in no row.

| Op | Codes |
| --- | --- |
| describe | `caller_forbidden`, `invalid_request`, `unavailable` |
| busy | `caller_forbidden`, `invalid_request`, `unavailable`, `unknown_ref` |
| status | `caller_forbidden`, `invalid_request`, `unavailable` |
| prepare | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `unknown_ref`, `invalid_state`, `busy`, `not_exportable`, `participant_failed`, `agent_data_waiting` |
| export | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `unknown_ref`, `invalid_state`, `cut_unknown`, `participant_failed`, `agent_data_waiting` |
| diverged | `caller_forbidden`, `invalid_request`, `unavailable`, `external_not_present`, `cut_not_ready`, `incompatible_version`, `carried_stream_invalid`, `floor_unsupported` |
| import | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `invalid_state`, `cut_not_ready`, `incompatible_version`, `digest_mismatch`, `busy`, `local_advanced`, `participant_failed`, `carried_stream_invalid`, `floor_unsupported`, `not_waiting` |
| activate | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `invalid_state`, `cut_unknown`, `external_not_present`, `busy`, `local_advanced`, `digest_mismatch`, `participant_failed`, `carried_changed`, `not_waiting` |
| abort | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `invalid_state`, `digest_mismatch` |
| release | `caller_forbidden`, `invalid_request`, `unavailable`, `id_reused`, `unknown_ref`, `invalid_state`, `cut_unknown` |

## 7. Ops

### 7.1 `agent_data.describe {}`

- Request: `{}` (`describe::DescribeRequest`). Any member is
  `invalid_request`.
- Reply: `{ref_kinds: [string], stores: [{name, sync_class}], external:
  bool, optional?: bool, archive?: bool, detail?, formats?}`
  (`describe::DescribeReply`).
  - `ref_kinds`: the ref kinds this participant holds.
  - `stores`: its per-agent stores, each with the `sync_class` AGENT_SYNC
    assigns it (Terms). The set is closed; a store declares exactly one of:

    | `sync_class` | AGENT_SYNC class |
    |---|---|
    | `agent` | 1, owned by one agent |
    | `shared_one_writer` | 2, shared, with one writer |
    | `shared_merged` | 3, shared and merged |
    | `machine_local` | 4, local to this Mac |

    On the wire it is a plain string, and the crate's `sync_class`
    constants give the spellings. What each class means for a move is
    AGENT_SYNC's to define.
  - `external`: true when part of an agent's data is a file another program
    owns and ships itself. Today that is only the Claude Code transcripts
    behind THALAMUS's harness. A participant whose data a door item can
    carry ships it through the door as items and declares `external:
    false`: the OpenCode and Pi harnesses do.
  - `optional`: a boolean that permits skipping this participant's items
    when the receiver does not run it (§1). Send only `true`; omit the
    member for a required participant. Absent or false means required,
    preserving existing replies byte for byte. A display module may use
    `optional: true` for data whose absence should not block a move; data
    whose loss would be harmful stays required.
    **Readers first:** upgrade the move orchestrator on every computer the
    participant moves between to read agent-data 0.3.2 before the
    participant sends `optional`. A strict 0.3.1 decoder rejects this
    unknown member; it does not ignore it or treat the participant as
    required. Drivers must honour the flag before participants set it.
  - `archive`: a boolean that says this participant accepts `release` to an
    archive file (§7.10). Send only `true`, and omit it otherwise. Entorhinal
    archives an agent only when every participant holding that agent's data
    declares it. It refuses before `prepare`, so nothing is frozen.
    **Readers first:** upgrade entorhinal on every computer to read
    agent-data 0.4.0 before a participant sends `archive`. A strict 0.3.x
    decoder rejects the unknown member. A participant declares it only once
    its own `release` decodes the archive form.
  - `detail`: optional and opaque. It accepts any JSON value, and entorhinal
    passes it on without reading it, so a newer participant can add to it
    without breaking an older entorhinal.
  - `formats`: optional. It has `writes`, a map from ref kind to the
    format the participant currently writes for that kind, and `reads`,
    a list of formats the participant has tested it can read. Include its
    current write formats in `reads`. The participant decides the format
    strings. They are opaque to the registry: it only checks whether a
    value in `writes` appears in the other computer's `reads` list. Omit
    `formats` when not declaring it; do not send `null`.
    **Readers first:** upgrade entorhinal on every computer to read
    agent-data 0.4.2 before participants send `formats`. Older strict
    readers reject the unknown member.
  - `features`: optional, a list of feature names this participant
    supports, unique, each matching `[a-z][a-z0-9_]{0,63}`. The defined
    names are `carried_import` (§7.11), `prepare_others` and
    `prepare_receiver_reads` (both §7.4). Unknown
    names are kept and ignored.
    Omit the member when listing none; do not send `null` or `[]`.
    **Readers first:** upgrade entorhinal on every computer to read
    agent-data 0.5.0 before a participant sends `features`. Older strict
    readers reject the unknown member.
- **The kinds are compared first** (added in 0.5.3). Before the first
  `prepare` of a move, Entorhinal compares the agent's ref kinds with the
  `ref_kinds` of the same module on the receiver. A kind that a required
  participant there doesn't declare refuses the move, and nothing is frozen.
  Left to `import`, an older module on the receiver would stop the move only
  after the source froze and sent everything.
- A read. No step change.

### 7.2 `agent_data.busy {refs}`

- Request: `{refs}` (`busy::BusyRequest`). No `cutId`.
- Reply: `{refs: [{state, reason_code?, reason?, detail?}]}`, in request order
  (`busy::BusyReply`). `state` is `idle`, `busy` or `unknown`.
  - `busy` covers anything that would change the data during a move: a turn
    or run in flight, a queued send, an open approval card, a background
    job.
  - `unknown` counts as busy.
  - `reason_code` is a short code the phone can show without parsing text,
    for example `turn_in_flight`, `run_active`, `send_queued`,
    `approval_open`, `historian_running`, `dreamer_running`
    (`busy::reason_codes`). The set is open. `reason` is short operator
    text.
  - `detail`: an optional JSON object that explains the busy state, for
    example the open work that keeps the agent busy. Entorhinal doesn't
    read it: it copies it unchanged into its own admission refusal, so the
    apps can show it. Each participant defines its own shape. **Readers
    first:** upgrade entorhinal on every computer to read agent-data 0.4.0
    before a participant sends `detail`. A strict 0.3.x decoder rejects the
    unknown member. `detail` counts toward the reply's frame size (§3), so
    keep it small: a participant that lists items caps the list and gives
    a total. A present `detail` that is not an object, including `null`,
    is `invalid_request` (§3), with `detail` named in the error message.
- Refusals: `unknown_ref` (source side, §4).
- A read. No step change.

### 7.3 `agent_data.status {refs, cutId}`

- Request: `{refs, cutId}` (`request::CutRequest`).
- Reply: `{step}` (`status::StatusReply`), one of `none`, `prepared`,
  `exported`, `imported`, `activated`, `aborted`, `released`. A `cutId` this
  participant never saw answers `none`.
- A read, used by the driver to learn whether an op whose reply was lost
  took effect (§5). No step change.

### 7.4 `agent_data.prepare {refs, cutId, others?}`

On the source: decide where the data ends, and freeze it where possible.

- Request: `{refs, cutId, others?}`.
- **`others`** (added in 0.5.3, `CutRequest::others`): every ref of the same
  cut that isn't in `refs`, each as `{ref_kind, ref}`, whichever participant
  holds it, this one included. It lets a participant see whether the cut is
  complete for data that needs a piece which it was not asked for in this
  request, or which another module holds.
  - Entorhinal sends it to every participant whose `describe` lists the
    feature `prepare_others`, always, also as `[]`, for a move and for an
    archive. It never sends it to another participant or on another op.
    **Readers first:** a participant lists the feature only once its
    `prepare` decodes the member; older strict readers refuse it.
  - A participant that lists the feature and gets no `others` is talking to
    an older Entorhinal. The rest of the cut is unknown then and counts as
    missing (`CutRequest::cut_holds`).
  - A participant whose data in `refs` needs a piece that neither list names
    refuses `participant_failed` before it freezes anything, with a
    `detail.reason` from the contract that defines the piece.
  - A ref that is in both lists, or twice in one, is `invalid_request`.
    `others` compares as a set for idempotency (§5), as `refs` does. It isn't
    part of the ref set of the cut (§8.1): the later ops name `refs` alone.
  - The participant answers for `refs` only, and learns nothing from `others`
    about whether another participant agreed.
- **`receiver_reads`** (added in 0.5.6, `CutRequest::receiver_reads`): the
  `formats.reads` (§7.1) of the same module on the receiver, unchanged. It
  tells the source what the other side has proven that it can read, so that
  the source may write something newer than before (§7.12).
  - Entorhinal sends it to every participant whose `describe` lists the
    feature `prepare_receiver_reads`, when it has that list. It leaves the
    member out when the receiver lacks the module or doesn't declare
    `formats`, and when it couldn't ask. For an archive it sends the list that
    this module declares on this computer. An empty list is sent as
    `[]`. **Readers first:** a participant lists the feature only once its
    `prepare` decodes the member; older strict readers refuse it.
  - Missing means unknown, never "it will do". It isn't part of the ref set
    of the cut (§8.1), nor of what makes two requests the same (§5): the
    receiver may be updated between a request and its repeat, and the first
    answer stands.
  - An item twice, an empty string or `null` is `invalid_request`.
- Reply (`prepare::PrepareReply`):

  ```
  {items: [{ref_kind, ref, sessionRef, stream, endOffset, digest, format, frozen}],
   external: [{ref_kind, ref, note, check}]}
  ```

- **Fields that feed the seal:** `sessionRef`, `stream`, `endOffset` and
  `digest` go into `cut.seal` unchanged.
  - `sessionRef` is computed with `cortexkit_role_llm_runner::session_ref`
    (§4).
  - `stream` is this participant's principal (`reserved:<module_id>`).
  - `endOffset` is a length in bytes of that stream, an unsigned 64-bit
    integer.
  - `digest` is SHA-256 over the stream's bytes `[0, endOffset)`, lowercase
    hex, matching the door.
- **`format`:** opaque text naming the data's store version. The receiver's
  `import` checks it before reading, and refuses `incompatible_version` if
  it can't accept it.
- **`frozen`:** `false` means the participant can't stop writes. Anything
  written after `endOffset` stays on this Mac and becomes a fork if the
  agent is used here again.
- **`external`:** data the host program ships itself; only the Claude Code
  transcripts behind THALAMUS's harness (§7.1).
  - `note` is the operator text (for example, "Claude Code session
    transcript: copy it with the project").
  - `check` is opaque to entorhinal and required: whatever the receiving
    participant needs to recognise the right host data (for THALAMUS, the
    host's native session id, the last host row id, and a digest of the
    transcript up to it).
- **Before replying:** the participant checks that the `durableOffset` which
  `session.admit` answered is at or past every item's `endOffset`, and makes
  the freeze durable. It never calls `session.cover` and never waits for
  `cloudOffset`, here or in `export`: a move goes through the message bus hub
  and needs no cloud backup. Without one `cloudOffset` stays 0, and a
  participant that waits for it stops the move for good. The bytes reach the
  hub only after `cut.seal`, which checks length and digest again.
- **Refusals:** `busy` (checked again here, atomically with the freeze),
  `not_exportable`, `unknown_ref`.
- **Step:** `none` → `prepared`.

### 7.5 `agent_data.export {refs, cutId}`

On the source: make sure every item's bytes up to `endOffset` are admitted
through the door (`session.admit` on engram's `session-door` service).

- Request: `{refs, cutId}`.
- Reply: `{items: [{sessionRef, endOffset}]}` (`export::ExportReply`), once
  all are admitted. Entorhinal then calls `cut.seal`.
- Refusals: `cut_unknown` (no `prepare` for this `cutId`), `unknown_ref`,
  `invalid_state` (another ref set than `prepare`'s, §8.1).
- **Step:** `prepared` → `exported`.

### 7.6 `agent_data.diverged {refs, cutId}`

On the receiver, before import: compare this Mac's copy with the cut.

- Request: `{refs, cutId, carried?}`. `carried` only as §7.11 says: when
  this participant's data in the move is carried, so it compares its local
  state with the exact carried streams.
- Reply: `{refs: [{state, reason?}]}`, in request order (`diverged::DivergedReply`).
  - `at_cut`: this Mac has nothing for these refs that the cut doesn't
    contain. For an append-only stream that is the byte-prefix rule: this
    Mac's bytes are a prefix of the cut's. For a row store, its newest rows
    match the last cut it exported or imported. A ref this participant
    doesn't hold yet answers `at_cut`. Local writes made since the cut also
    answer `at_cut` when `import` and `activate` leave every one of them
    unchanged by design. If either would replace, delete or reorder one, the
    answer is `advanced`.
  - `advanced`: this Mac has data for these refs that the cut doesn't
    contain. That includes host data past an external `check`.
  - `unknown`: the participant cannot tell whether this Mac's copy is at
    or past the cut (for example, it could not read its copy).
- Each entry may carry `reason`, a human-readable explanation for move
  status. Programs never match on this text. It is allowed only with
  `unknown` or `advanced`, must be non-empty, at most 256 UTF-8 bytes, and
  contain no control characters (Unicode category Cc). A reply that breaks
  any of these rules is a contract violation; the driver stops the step as
  for an unknown refusal code. A participant sends `reason` only after the
  driver (Entorhinal) has announced that it decodes agent-data 0.2.
- `advanced` anywhere stops the move and shows the operator the fork
  choice. `unknown` blocks too, and is never read as `at_cut`.
- **Merged stores:** data in a store declared `sync_class:
  "shared_merged"` (§7.1) is never divergence, because the move merges
  it instead of choosing a side. For such a store `diverged` answers
  `at_cut` unless it can't read its copy (`unknown`); it need not read the
  incoming cut. `import` and `activate` never refuse `local_advanced` for
  it. `import` still verifies every carried or cut stream in full, stages
  privately, and `abort` drops the staging, so nothing from the cut is live
  before `activate`. `activate` makes the union of the staged data and this
  computer's current data live in one atomic step, including local data
  gained after `import`, and never removes local data because the cut lacks
  it. A late import (§7.11), which has no `diverged`, merges the same way.
  Local retention still applies after the merge: local data keeps its own
  expiry, and the merge never makes it permanent. A participant declares
  `shared_merged` only for a store whose merge loses nothing, such as a set
  that only grows: Browser and Computer Use's privacy labels, where keeping
  both computers' labels can only make answers more private.
- May refuse `external_not_present`, and `cut_not_ready` (retried within
  the step, as on `import`). The receiver runs `diverged` as soon as the
  move record reaches `published`, and on a Mac that didn't seal the cut,
  reading it through the door can lag. A participant whose `diverged` reads
  the incoming cut answers `cut_not_ready` while it can't yet read it,
  never `unknown`.
- May refuse `incompatible_version`, terminal and never retried, with the
  same meaning as on `import`: this Mac can't read the cut's `format`, so
  the receiving Mac must be upgraded first. A participant whose `diverged`
  reads the incoming cut answers `incompatible_version` instead of
  `unknown` when it can't parse the cut's items.
- A participant whose `diverged` must compare a carried stream with
  `floor > 0` and whose format needs whole streams refuses
  `floor_unsupported`; the refusal is terminal and never retried, and the
  driver aborts as on `import`.
- A read. No step change.

### 7.7 `agent_data.import {refs, cutId, sourceCutId?}`

On the receiver: read each stream of the cut through the door with
`session.read {sessionRef, fromOffset, limit, cutId}`, which needs no lease,
into staging, and check every digest. The read stops at the cut's end and
returns the verified `streamEnd` and `digest`, plus `floor` and `midstate`
once the stream has been trimmed. A cut that isn't published answers
`cut_not_published`, and an item missing from it `cut_item_missing`.
Participants do not call `cut.read`: the door answers `cut.*` only for the
driver.

- Request: `{refs, cutId, sourceCutId?, carried?}`. Include `sourceCutId`
  only on a restore from an archive file (§9), and `carried` only as §7.11
  says; never both. Refs this participant doesn't hold yet are accepted (a
  first-time import).
- Reply: `{items: [{sessionRef, endOffset, digest, dropped?}]}`
  (`import::ImportReply`).
- Each item may carry `dropped`, a map from participant-defined reasons to
  counts of entries dropped during import, for example
  `{"root_missing": 12, "content_mismatch": 3}`. Omit it when nothing was
  dropped; items without drops retain their previous wire bytes. As with
  other optional reply fields, `null` decodes as absent.
  - The map must be non-empty and contain at most 16 reasons. Each reason
    must match `[a-z][a-z0-9_]{0,63}`: 1–64 ASCII bytes starting with a
    lowercase letter. Counts must be positive integers at most
    9007199254740991 (2^53 - 1). A reply that breaks any of these rules is a
    contract violation; the driver stops the step as for an unknown refusal
    code. The crate's validation names the violated rule.
  - A move in which any item reports drops must never be shown or reported
    as a clean success. The consumer shows it as **completed with losses**,
    listing each reason and count. Reasons are participant-defined: a
    consumer shows them as given and never branches on a particular reason.
  - **Readers first:** older readers reject unknown item members. A
    participant sends `dropped` only after the driver (Entorhinal) has
    announced that it runs a release that decodes agent-data 0.2.4 or later. Upgrade
    the coordinator's reader before participants send the field, in the
    same order as the `reason` field on `diverged` (§7.6).
- **A released copy here:** if this Mac holds a released (tombstoned) copy
  of the same refs, which happens on a move back, the import replaces it.
  That's the expected case.
- **Compatibility:** the receiver decides compatibility from the cut's
  authenticated bytes, reading only as far as it needs to decide (typically
  the first frame). It stages privately, and on `incompatible_version` it
  discards the staging and installs nothing; nothing becomes visible before
  the decision.
- **Refusals:** `incompatible_version` (decided as above), `cut_not_ready` (the cut isn't
  readable through the door yet; the driver retries it within the step),
  `digest_mismatch`, `busy` and `local_advanced`.
  - `busy`: the receiving Mac isn't frozen, so a run can start on the same
    session between `diverged` and `import`. Retryable; the participant
    stays at its current step and the driver retries later.
  - `local_advanced`: the participant re-checks divergence atomically with
    staging, and answers `local_advanced` instead of overwriting when this
    Mac's copy gained data after `diverged` answered `at_cut`. Terminal for
    the step, never retried; what follows is the driver's. The receiver
    hasn't taken the claim yet, so the driver aborts the move and offers
    the operator the same fork choice as `diverged` answering `advanced`.
    Refusing leaves the participant's local copy untouched, so whichever
    side the operator picks can still be applied.
- **Step:** `none` → `imported`.

### 7.8 `agent_data.activate {refs, cutId, sourceCutId?}`

On the receiver: make the staged data live.

- Request: `{refs, cutId, sourceCutId?, carried?}`. Include `sourceCutId`
  only on a restore from an archive file (§9), and `carried` only as §7.11
  says: after a carried import, `activate` carries the same value.
- Reply: `{}` (`EmptyReply`).
- Refuses `external_not_present` until the host data matches its `check`,
  and `busy` while the participant's own data for these refs is in use and
  can't go live yet (retryable; the driver retries later). In both cases
  the participant stays at `imported`. Also `cut_unknown` (no `import` for
  this `cutId`) and `invalid_state` (another ref set than the one `import`
  staged, §8.1).
- `local_advanced`: the participant re-checks divergence atomically with
  swapping the staged data in, and answers `local_advanced` instead of
  overwriting when this Mac's copy gained data after `diverged` answered
  `at_cut`. Terminal for the step, never retried; what follows is the
  driver's. The driver cannot abort here: the receiver already holds the
  claim, other participants may already be live, and `abort` after
  `activate` is refused. The move holds at `activating` as a fork waiting
  for the operator, never retried or aborted automatically, and fork
  resolution settles it. Refusing leaves the participant's staged import
  intact and its local copy untouched (it stays at `imported`), so
  whichever side the operator picks can still be applied.
- `digest_mismatch`: before a destructive replace, the participant checks its
  own staged bytes and undo images against their recorded digests. A mismatch
  refuses activation without replacing data; the participant stays at
  `imported`. Like `local_advanced` here, it is terminal for the step: the
  move holds as a fork for the operator, never retried and never returning the
  claim, because other participants may already be live.
- **Step:** `imported` → `activated`.

### 7.9 `agent_data.abort {refs, cutId, sourceCutId?}`

On either side, only before the move record reads `activated`. The source
unfreezes and removes its durable freeze; the receiver drops its staging.

- Request: `{refs, cutId, sourceCutId?}`. Include `sourceCutId` only on a
  restore from an archive file (§9).
- Reply: `{}`.
- Aborting a `cutId` this participant never saw succeeds and touches no
  data. Its step reads `aborted` afterwards, so a delayed `prepare` or
  `import` for that `cutId` is refused `invalid_state` instead of starting
  a move the driver has given up on.
- Refused `invalid_state` after `activated` (receiver) or `released`
  (source), and for another ref set than the `cutId` started with
  (`prepare`'s on the source, `import`'s on the receiver; §8.1). An abort of
  a `cutId` never seen has no such set and is never refused for its refs.
- `digest_mismatch`: the participant's own staged bytes or undo images no
  longer match their recorded digests. The abort holds until the operator
  repairs that participant's undo state, then the driver retries the same
  abort. While it holds, the move is stuck, not aborted, and the participant
  stays at its earlier step. On the source Mac the agent stays frozen because
  the freeze could not be lifted. Never retry automatically before repair.
- **Step:** any earlier step (`none`, `prepared`, `exported`, `imported`),
  or `aborted` itself, → `aborted`.

### 7.10 `agent_data.release {refs, cutId, holder, holderBox?}` or `{refs, cutId, archive}`

On the source, once the move record reads `activated`, or, for an archive,
once entorhinal has recorded the agent's location as the archive file. The
freeze becomes a durable tombstone naming where the data went, and the old
copy is hidden. Hidden means that no operation answers from it, for anybody.
Only a move back, a restore or the owner's deletion uses it again. (Where the
release isn't enforced, a late write can still reach it, see below.)

- Request (`release::ReleaseRequest`) has one of two targets (`release::ReleaseTarget`):
  - **Another Mac:** `{refs, cutId, holder, holderBox?}`. `holder` is the new
    holder's author pseudonym. `holderBox` is its permanent box id, exactly
    32 lowercase hex characters (`^[0-9a-f]{32}$`).
  - **An archive file:** `{refs, cutId, archive}`. `archive` is the archive id,
    32 lowercase hex characters, under which entorhinal recorded the agent's
    location. No Mac holds the data. A later restore names the cut the
    file was sealed under as `sourceCutId`, not `archive` (§9).
  - Both `holder` and `archive`, neither, `holderBox` beside `archive`, or a
    malformed `holderBox` or `archive` is refused `invalid_request` (§3), with
    the member named in the error message.
- Naming where the data went to its own callers: for another Mac, a
  participant uses `holderBox` and never the `holder` pseudonym. If `holderBox`
  is omitted, it names no holder rather than guessing. For an archive, it
  says the agent is archived and names the archive id.
- Upgrade participant readers before drivers send new members. Readers through
  0.3.2 reject `holderBox`, and readers through 0.3.4 reject `archive`. Either
  way they refuse the whole request. Entorhinal sends `archive` only to a
  participant whose `describe` declares `archive: true` (§7.1).
- Reply: `{enforced: bool}` (`release::ReleaseReply`). `enforced` is required.
  - `true`: the participant refuses later writes for these refs from its local
    callers, using its own error codes (§10). It names the holder only if
    `holderBox` was supplied, or names the archive.
  - `false`: the tombstone is recorded and the old copy hidden, but writes
    aren't blocked. Anything written afterwards becomes a fork, which
    `diverged` reports (`advanced`) on a move back or a restore.
- Refusals: `cut_unknown` (no `prepare` for this `cutId`), `unknown_ref`,
  `invalid_state` (another ref set than `prepare`'s, §8.1).
- **Step:** `exported` → `released`, for both targets.

### 7.11 Carried streams: data for a module the computer didn't run

When an agent moves to a computer that lacks one of its modules, that
module's data travels anyway and waits on the destination until the module
is installed (Agents and Projects records the module as waiting). `carried`
is how a participant later reads that waiting data: in a late import once
the module arrives, or in a carried import when the agent moves on before
the module was installed.

- **Shape** (`request::Carried`, optional on `diverged`, `import` and
  `activate`):

  ```
  "carried": { "kind": "late" | "move", "agent_id": "<agent id>",
               "streams": [ { "sessionRef": "<exact stream name>", "floor": <u64>,
                              "end": <u64>, "digest": "<64 lowercase hex>" } ] }
  ```

  `kind` and `agent_id` are required. `kind: "late"` is the late import
  after the module arrives; `kind: "move"` is a carried import inside a
  move. `floor <= end`, both safe integers (at most 2^53 - 1). An unknown
  `kind` or member is `invalid_request`.
- **Who gets it.** The driver sends `carried` only to a participant whose own
  streams are carried in this move and whose `describe` lists
  `carried_import` (§7.1). Until the destination's participant lists it,
  the move shows that data as unreadable there and sends nothing. Modules
  that never wait (Model Runner, Third-Party Harnesses, Magic Context) never
  get `carried` and need not accept it; their streams travel by normal
  export, and a destination without them refuses the move before it starts.
- **When it is sent.** (a) Late import: the destination recorded the module
  as waiting, the module is now installed, the move that left the data
  there is `activated` and its cut released. (b) Carried import: a later
  move or archive restore carries data that was still waiting at its source.
  On an archive restore, a carried participant gets `carried` *instead of*
  `sourceCutId`: its streams are named exactly, so the sealed cut's id
  isn't needed to find them. If the destination runs the module, its normal
  `import` and `activate` get `carried` instead of the module exporting
  anything. Both use the rules below.
- **At the source**, a participant whose data for the agent is still
  waiting there is not asked to `prepare` or `export`; the plan names it
  only as a carried participant. Asked anyway (a driver bug), it refuses
  `agent_data_waiting`.
- **Exact stream names.** `streams` names every stream of that participant
  in the moved set, with the exact `sessionRef` it was written under. A
  participant given `carried` never derives stream names from `cutId`: after
  several moves the names still come from the cut that first exported them.
- **One descriptor per expected stream.** No duplicates and no extras. A ref
  with no descriptor means the participant exported nothing for it, not
  that something is missing. `streams: []` is valid: nothing to read, and
  `activate` still runs so the participant records the cut.
- **Reading and checking.** `digest` is SHA-256 of the stream's bytes over
  `[0, end)`, as the cut manifest records it. The participant gets the hash
  midstate at `floor` from `session.digest {sessionRef, end: floor}` (or
  calls it with `end` and compares directly), reads `session.read` from
  `floor` to `end` on its own stream by plain session read (no `cutId`),
  resumes the hash and compares. A door may answer a page with fewer bytes
  than `limit` (the current door doesn't): a positive short page advances
  the read to its verified end offset inside the requested span. A
  zero-byte page before `end` while `streamEnd` covers it, or offset and
  length that don't agree, is a broken reply: the participant refuses
  `unavailable` and changes nothing. A mismatch, `digest_unindexed`,
  `below_floor`, or `offset_out_of_range` from the door refuses
  `carried_stream_invalid` with `detail: {sessionRef, reason}`. A format that
  needs whole streams refuses `floor_unsupported` on `import` or `diverged`
  when it must read or compare a carried stream with `floor > 0`.
- **After reading**, the participant's normal import path applies unchanged:
  the same checks, staging, approvals and per-computer rules.
- **Activate** carries the same `carried` value as the `import` for that
  `cutId`. An `activate` whose `carried` differs from the import's for the
  same `cutId`, or an `activate` without `carried` after a carried import,
  refuses `carried_changed` and changes nothing. A repeated `import` with
  a different `carried` is `id_reused` (§5). An exact repeat returns the
  saved outcome.
- **Late import check.** Cut ids are opaque and unordered; participants
  never compare them. For `kind: "late"` only, before `import` and again
  before `activate`, the participant reads
  `agent.waiting_for {agent_id}` from Agents and Projects and proceeds only
  if it answers `waiting: true` with `cut_id` equal to the request's
  `cutId`. A well-formed answer of `waiting: false`, or of `waiting: true`
  with a different `cut_id`, refuses `not_waiting` and changes nothing. A
  refused read, a malformed answer, or `waiting: true` without `cut_id` is
  no answer: the participant refuses `unavailable` (retryable) and changes
  nothing, never `not_waiting`. That read
  is authoritative: Agents and Projects holds the agent's move slot for the
  whole late import, and a later move, archive or retire removes or moves
  the waiting row before it starts. `kind: "move"` needs no extra check; it
  is a normal move import.
- `carried` and `sourceCutId` never appear together; a request with both is
  `invalid_request`.
- **`agent.waiting_for {agent_id}`** is served by Agents and Projects, not
  by participants. It is admitted only for the asking participant's own
  module and answers from the committed table:
  `{agent_id, waiting: bool, since_ms?, cut_id?}`, with `cut_id` present
  whenever `waiting` is true. A participant treats a refused read as
  waiting.
- **While waiting.** A participant running on the destination before its
  late import completes treats the agent as not here yet in its own
  operations for its local callers, and refuses the move-related ones on
  its own wire (§10) with a not-yet-here answer, never as moved away. It
  need not refuse ordinary reads that don't depend on the waiting data.
  Within this contract, `agent_data_waiting` is used only by `prepare` and
  `export`, as §6.3 lists.
- **Readers first.** Upgrade entorhinal on every computer to agent-data
  0.5.0 before any participant lists `features`. A participant lists
  `carried_import` only once its `diverged`, `import` and `activate` decode
  `carried` and enforce the rules above.

### 7.12 A cut that begins after 0: one whole copy instead of the history

Some participants write a complete snapshot of a chat into its stream again
and again. A cut that begins at the last snapshot holds the chat once instead
of many times. Only what is sent gets shorter: the live stream on the source
keeps all its bytes, for its undo, its backup and every other reader.

- **The start** is a byte offset `start` of the stream, `0 < start <
  endOffset`, at which a complete snapshot begins. The participant checks the
  bytes `[start, endOffset)` by reading them as its own `import` would: they
  give the whole chat without anything from before. A snapshot that it only
  believes to be complete doesn't count.
- **It is agreed with the door before the seal**, with
  `session.transfer_start {cutId, sessionRef, start, end, digest}` on
  `session-door`. `end` is the item's `endOffset`, `digest` the one of
  `[0, endOffset)`, both as in the `prepare` reply, which don't change: offsets
  keep counting from the beginning of the stream, and so does the digest.
  The door checks all members at once against the caller's own stream, and
  changes nothing when one doesn't fit; `start` and `end` are ends of records
  that it holds. A cut has one start for each stream. Asked again with the same
  members it answers the same; with others for that stream it refuses. There is
  no cut before `cut.seal`, so the seal compares the start once more with the
  item's length and digest and ignores one that doesn't fit. After `cut.seal`
  the call refuses: a sealed cut never changes. The reply is `{"registered":
  true}`. Until the seal it is advice only: a restart of the door or a time limit
  may forget it, as if the call had been lost. After the seal the cut's stored
  floor counts.
- **The answer isn't the proof.** The source may lose it, and an older door
  doesn't know the call. Then the cut is sealed whole, or shortened if the call
  arrived; both are right. The receiver never asks the source. It reads what the
  door gives for this `cutId`: the `floor`, the `midstate` there and the end
  (§7.7), and checks the digest from them as always.
- **Its own format.** An item whose cut may begin after 0 carries a `format` of
  its own, another string than that of a whole stream. A participant lists it
  in `formats.reads` only when it has tested to import such a stream, to go on
  writing to it, and to send it on in a later move. Whoever reads this format
  reads whole streams in it, too, with a start of 0. It is never in
  `formats.writes`: that map says what is written when nothing is known about
  the reader.
- **When a source may shorten:** only if `receiver_reads` (§7.4) names that
  format. Otherwise, also when the member is missing, it sends the whole stream
  in the format from before. An archive goes by the same rule: its reader is a
  later run of the same module, so there `receiver_reads` is the module's own
  `formats.reads` on this computer.
- **Readers first, by one public version:** a version that reads such a stream
  comes out before the first one that shortens, for the participant and for
  Engram on its own. Otherwise `ck upgrade --undo` brings back a program that
  can't read what arrived in the meantime. The version before the reading one
  can't read it either: in the same transaction as its first import of such a
  stream, a participant gives its store a number that older versions refuse.
  Then an undo treats it as any store that a newer version changed.
- **A stream that arrived shortened stays so.** On the receiver it begins after
  0 from then on, also in its backups. If the agent moves on, or into an
  archive, its item carries the format of a shortened stream whatever the
  reader is. If `receiver_reads` is missing or doesn't name it, because the
  module there is older or isn't installed, `prepare` refuses `not_exportable`
  before it freezes anything. Nothing is lost then: the agent stays where it is,
  and an update of that module on the other computer is what helps.
- **One format per ref kind in an archive.** The plan that an archive carries
  for its restore names one format for each `(module, ref_kind)`. If one item of
  a ref kind begins after 0, the participant gives all its items of that kind in
  this cut the format of a shortened stream; the whole ones stay whole.
  Entorhinal accepts an item format that the participant lists in its own
  `formats.reads`, not only the one in `formats.writes`, refuses two formats for
  one ref kind, and takes the plan's format from the prepared items. So it
  writes its own part of the cut after the other participants have answered
  `prepare`.
- **Nothing old is shortened.** An archive that exists isn't rewritten, and no
  step of this section waits for a cloud copy.

## 8. The step machine

A participant keeps per-`cutId` state, the step (`step::Step`), and refuses
an op that skips a step with `invalid_state`, naming its current step in
`detail.step`. An op that needs earlier state the participant doesn't have
is `cut_unknown`. `step::advance` is this table; it decides a first request
for `(cutId, op)` only, since a repeat is decided by idempotency first (§5).

| Op | From | To | From `none` | From any other step |
| --- | --- | --- | --- | --- |
| prepare | `none` | `prepared` | (allowed) | `invalid_state` |
| export | `prepared` | `exported` | `cut_unknown` | `invalid_state` |
| import | `none` | `imported` | (allowed) | `invalid_state` |
| activate | `imported` | `activated` | `cut_unknown` | `invalid_state` |
| abort | `none`, `prepared`, `exported`, `imported`, `aborted` | `aborted` | (allowed) | `invalid_state` from `activated` or `released` |
| release | `exported` | `released` | `cut_unknown` | `invalid_state` |

The reads (`describe`, `busy`, `status`, `diverged`) never change the step
and are never refused by it. `steps.json` lists every (op, step) pair with
its outcome.

The source walks `none` → `prepared` → `exported` → `released`; the
receiver walks `none` → `imported` → `activated`. Either may end at
`aborted` before its last step.

### 8.1 One ref set per `cutId`

- Every op after the first one for a `cutId` carries exactly the ref set
  that `cutId` started with, compared as a set (order doesn't matter)
  (`step::check_ref_set`).
  - On the source the set is `prepare`'s, and the rule applies to
    `export`, `release` and the source's `abort`.
  - On the receiver the set is `import`'s, and the rule applies to
    `activate` and the receiver's `abort`.
- A different set (a ref left out or added) is refused `invalid_state`,
  with the current step in `detail.step` and the expected refs in
  `detail.refs`, in the order the first op named them. The mismatch is
  against stored per-cut state, not a malformed request. Refs left out
  would otherwise stay frozen or staged with no op left to clear them.
- The check comes after the step check (§8) and after idempotency (§5):
  an op the step machine refuses gets that refusal, and a repeat gets its
  first reply or `id_reused`.
- An `abort` of a `cutId` the participant never saw has no stored set, so
  it still succeeds and records `aborted`, whatever its refs.

## 9. A move back

The original Mac is just another receiver: `diverged`, then `import` and
`activate` on the incoming cut, after entorhinal calls `cut.accept` so the
participant can write to its door containers again. The incoming cut has
its own `cutId`, so the participant's step for it starts at `none`. There is
no separate resume op. `diverged` answers `at_cut` only when this Mac has
nothing for these refs that the incoming cut doesn't contain (§7.6): a
participant whose data is an append-only log (broca's WAL) accepts the
incoming cut only if it extends the local copy byte for byte, and a row
store only if its newest rows match the last cut it exported or imported;
otherwise `diverged` answers `advanced`.

A restore from an archive file is a move back whose cut comes from the file
instead of a source Mac. The participant sees the same `diverged`, `import`
and `activate`, and a restore never sends `release`, because the file stays
where it is. A restore uses its own `cutId`, never the archive's: on the Mac
that wrote the archive, the archive's `cutId` is `released`, so an `import`
under it would be refused `invalid_state`.

On a restore from a file, `import`, `activate` and `abort` carry
`sourceCutId` alongside `cutId`. A participant whose data in the archive
is carried (§7.11) gets `carried` instead on `import` and `activate`, never
both. The participant uses `sourceCutId` to find its own data in the
restored file. The step and idempotency key still use
the restore's `cutId`. Omit `sourceCutId` on every other restore, and never
send `null`. No other op, including `diverged`, accepts `sourceCutId`.
**Readers first:** upgrade the participants to read agent-data 0.4.2
before the driver sends `sourceCutId`. Older strict readers refuse the
whole request as `invalid_request`.

## 10. Settled elsewhere, not in this contract

- Project memories are shared by every agent in a project rather than owned
  by one. Whether and how they move is a data-ownership question for
  AGENT_SYNC, the CortexKit agent sync design (Terms).
- A participant's own refusals to its local callers while frozen or
  released (for example broca's `session_moving`) belong on that
  participant's own wire.

## 11. Test vectors

`test-vectors/agent-data-v1/` in this crate; its `README.md` lists the original
files' cases. The additive `digest-mismatch.json` covers the 0.1.2 refusal
and driver-action amendments, including additions to the original op rows.
`SHA256SUMS` pins every file's bytes. Every canonical
vector round-trips through the types to the same canonical (RFC 8785) bytes.
Changing a vector changes the contract: bump this crate's version and say
why in the commit.
