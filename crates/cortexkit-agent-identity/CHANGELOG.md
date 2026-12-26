# Changelog

## 0.2.1

- `HubMoveStatusReply` has an optional `cause` (`HubFenceCause`): why a computer is `fenced`, that is,
  held out of its fleet's shared lists. The words are an open set, `lists_parted` among them. An agent
  registry that doesn't tell the causes apart leaves the member out.
  `HubMoveStatusReply::new` keeps its signature.

## 0.2.0

- Preserve an absent `document` member in `context.project` replies without
  changing replies that still send null or document metadata.
- **Breaking:** `ContextProjectReply::document` is now
  `Presence<Option<ContextDocument>>`. `ContextProjectReply::new` no longer
  takes a document argument and omits the member by default.

## 0.1.9

- Add `project_pack` to `context.project` replies, in the same shape as on
  `context.session`. `ContextProjectReply::new` keeps its signature and leaves
  the member omitted.
- Bundle and round-trip byte-identical `memory-context-v1.1` captures of
  `context.project` with an unset pack, a certified pack and a third-party pack.

## 0.1.8

- Preserve publisher metadata on `context.session` pins and project packs.
  The `first_party` marker is either `true` or omitted.
- Preserve resolved project pack dependencies, distinguishing an unresolved pack
  (member omitted) from a pack with no dependencies (empty array). Existing
  constructors keep their signatures and omit the new members by default.
- Bundle and round-trip byte-identical `memory-pack-v1.4` captures and refreshed
  session captures.

## 0.1.7

- Add typed `agent.list` pages with optional gone agents and typed
  `hub.move_status` replies with the recorded hub ID, move state, and hold status.
- Bundle byte-identical captures from `agent-identity-reads-v1.4` and
  `hub-move-v1.1` and round-trip their replies, including refusals.

## 0.1.6

- Add typed `agent.sessions` params, paginated replies, and session records.
- Bundle byte-identical session list and watch captures from `agent-sessions-v1.16`
  and round-trip the list requests and replies through the new types.

## 0.1.5

- Decode optional memory-profile roles and project pack records in `context.session`
  replies. Unfamiliar role strings round-trip, while an unrecognized project pack
  state is refused because the state selects the required fields.
- Preserve the existing `ContextPin::new` and `ContextSessionReply::new` signatures;
  they omit the new members by default.
- Bundle six byte-identical memory pack captures with round-trip and checksum tests.

## 0.1.4

- Preserve the holding computer's optional box id in whereabouts replies, and
  provide a helper to check its lowercase hexadecimal format.
- Preserve the optional delegated role in session lookup replies: `delegated` marks a session
  opened on the agent's behalf for delegated work, such as a worker. The session the agent
  itself talks in still omits the role.

## 0.1.3

- Add optional `stale_since_ms` to `PinStatus`: present only when the registry
  could not confirm the pin's status recently, with `state` still the last
  confirmed state; omitted on write when absent, so fresh statuses encode as
  before. `PinStatus::new` keeps its signature; `with_stale_since_ms` sets it.

## 0.1.2

- Add strict `agent.session_for_harness` params, a typed request alias and operation
  constant, and a separate reply with a required nullable `runner`. Runner lookups
  retain their non-null runner contract.
- Bundle five byte-identical handler captures covering runner-backed sessions,
  runnerless heads, remote ended sessions, and existing refusal types, with
  per-record round-trip tests, a checksum manifest, and missing-runner coverage.

## 0.1.1

- Add strict params and separate reply types for `agent.session_for_ref` and
  `agent.session_for_runner`, retaining their different session wire names,
  runner presence, lifecycle fields, and camelCase `heldOn`.
- Add `agent.fleet_identity` params accepting arbitrary JSON tokens and a reply
  for full/unchanged fleets, with typed live-agent, avatar and placement summaries.
  Missing arrays/objects stay distinct from present-empty values; string
  vocabularies preserve future spellings and replies remain open to new members.
- Reuse project-identity 0.1.4 envelopes and its named `RefusalCode::NotFound`.
  Existing 0.1.0 public types are retained unchanged.
- Bundle 31 byte-identical handler captures for the three new reads, including nineteen
  session lookup cases, with per-record exact-byte tests and checksum manifests.
  Document remaining untested cases, including nonzero fleet `logPosition`.

## 0.1.0

- Add serde-only context project/session, agent resolution and whereabouts reads
  for the agent registry, shared envelopes, and exact-byte handler captures.
