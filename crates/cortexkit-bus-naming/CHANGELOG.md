# Changelog

## 0.5.41

- `test-vectors/federation/hub.json` lists the bucket `astrocyte-spend-totals`, for a person's own hub and for a hosted one. The bucket itself hasn't changed. A test checks that every hub stream stands in that file.
- On a hosted hub, `HUB_PLEXUS_EVENTS` keeps events for seven days and up to 256 MiB (`federation::hosted_plexus_events_stream`, also from `hub_streams`). A person's own hub keeps thirty days and up to 1 GiB, as before.

## 0.5.40

- Two small hub stores for shared memories, which will take the place of `HUB_MEMORY`: the mailbox `HUB_MEMORY_BOX` (8 MiB) and the packed files `HUB_MEMORY_FILE` (128 MiB), with their subjects, limits, reader name and permissions. `federation::hub_memory_box_streams` returns them. They aren't in `hub_streams`, because their presence tells a computer to stop using `HUB_MEMORY`.

## 0.5.39

- `basal` may hear the live hint of `cerebellum` and `plexus` that the matches of a mail rule have changed (`mail_matches_changed` v1). It gets no other subscription, no stored events and no durable consumer.

## 0.5.38

- `broca` may hear the live hint that the routing preferences have changed, so that a message that waits for a model is tried again at once. It gets no other subscription, no stored events and no durable consumer.

## 0.5.37

- A linked computer, and a module on the hub's own computer, can no longer make, change or confirm for a
  reader under another computer's name on a shared hub stream. What stays: readers whose name
  the hub picks (`CONSUMER.CREATE.<stream>`), and the fixed names with the computer's own ID on `HUB_ROOMS` and
  `HUB_PLEXUS_EVENTS`. `$JS.ACK.>` is gone from a leaf's rights.
- **For hubs:** NATS also takes a reader's name from the body of a request on the bare subject. Only
  ck-nats-engine from 0.1.11 on refuses that there, so the right alone isn't enough.
- Add `hub_plexus_events_consumer_name`.

## 0.5.36

- Add the hub bucket `engram-deletions`, in which Backup and Restore remembers for good which chats were
  deleted. A key is written once: the new `HubStreamSpec::discard_new_per_subject` makes the server refuse
  a second message for it, also a delete marker.
- `event.cingulate.card_settled.v1.cerebellum` moves from the saved reader `m_cerebellum` to a
  live subscription. Browser and Computer Use looks for answered cards at each start and
  reconnect anyway, so it needs the notice only while it is connected.
- Linked computers and modules can no longer delete another reader's consumer
  on a shared hub stream. A stream-wide delete grant cannot tell who owns a
  consumer. Only a computer's leaf and Agent Coordination (`prefrontal`) grants
  can delete its two fixed `HUB_ROOMS` consumers, `rooms_<box id>` and
  `rooms_<box id>_repair`, to rebuild them after a backup restore. Readers that
  already leave shared consumers alone need no changes. The hub refuses all
  other shared consumer deletions; stop reading an ephemeral consumer and it
  will expire after its `inactive_threshold`. A computer can still delete
  consumers on its own hub inbox, and local bus permissions are unchanged.

## 0.5.35

- Add `event.cingulate.card_settled.v1.cerebellum` to `m_cerebellum`, so that Browser and Computer
  Use hears when a person has answered one of its cards while none of its calls is running.

## 0.5.34

- Add `event.basal.flow_owner_cards.v1` to `m_prefrontal`. Automations sends it once
  after a Fonso has moved to another computer, with the automations that can't run
  there yet, so that the Fonso hears of them. It switches the event on only when the
  service in place already hands it to the reader.
- Add `event.synapse.models_changed.v1` and `event.synapse.download_state.v1` to
  `m_colliculus_events`, so that Voice and Media notices when a speech model on this
  computer is installed or removed. Until the reader has them it asks every minute.

## 0.5.33

- Add `event.thalamus-harness.turn_started.v1` and `turn_ended.v1` to
  `m_prefrontal`, so that Alfonso can show which quick session is working. Third-Party
  Harnesses sends both already, so the reader gets them from the first moment.

## 0.5.32

- The hub's `fleet-records` bucket takes the keys `deny.<id>` and `lift.<id>` for
  the two new record kinds of `cortexkit-fleet-records` 0.2.3. The module that
  carries these records between computers may write both. Approvals may write a
  lift, which a person's device has signed, but not a deny.

## 0.5.31

- Add `event.plexus.plugin_skills_changed.v1` to `m_prefrontal`. Its reader takes
  the event since 23 December 2026, before anybody sends it.

## 0.5.30

- `HubFile` names a file in the hub's object store by the computer that writes
  it, the computer it is for and its id. Each computer writes only below its own
  id, and a file is written once.
- The hub's message bus deletes a file when its sender or receiver asks with a
  request to `HubFile::release_subject`. Computers and modules no longer purge
  `OBJ_cuts` themselves.
- The hub grants follow: `$O.cuts.C.<own id>.>`, `$O.cuts.M.<own id>.>` and
  `hubcuts.release.<own id>.>` instead of `$O.cuts.>` and the stream purge.
  No hub stream accepts rollup headers any more, `residence` included: delete a
  key, don't purge it.
  A program that still writes the old names can't send files to a hub with these
  grants, so update it first.

## 0.5.29

- Add `event.fusiform.catalog_trust.v1` to `m_astrocyte_catalog` and
  `m_colliculus_events`, so both learn at once that the model list was
  withdrawn or verified again instead of at their next periodic check.

## 0.5.28

- Add `event.plexus.plugin_access_changed.v1` to the existing `m_prefrontal`
  consumer so it can receive saved plugin access changes after a restart.
  Its live subscription stays the same.

## 0.5.27

- Let `magic-context` and `prefrontal` subscribe to the live routing preferences hint. No durable consumer or event history permissions change.

## 0.5.26

- Add the `HUB_PLEXUS_EVENTS` hub stream on `ck.fleet.plexus.events.>` for
  events Service Connections (`plexus`) receives from outside services such as
  GitHub. It suppresses a repeat of the same `Nats-Msg-Id` for 24 hours, keeps
  events for 30 days, caps each message at 1 MiB, and drops the oldest events
  when it reaches 1 GiB. New `StreamKind::HubPlexusEvents`.
- Add the `plexus-watches` hub KV bucket for Service Connections' watch list and
  cursors: history 1, no expiry, 64 KiB values, 64 MiB in total. New
  `StreamKind::KvPlexusWatches`.
- Only `plexus` among the hub modules may publish to, read, consume and
  acknowledge the stream, and put, get, watch and update any key in the bucket.
  The per-machine leaf grant covers the same subjects, as it does for every
  module's hub grant.

## 0.5.25

- Add the `vault-synced-items` hub bucket for vault secrets-sync items. The
  vault is the only module that can read or watch the bucket. Its credentials
  and the per-machine leaf connections to the hub can write only two-token keys
  beginning with their own box ID.

## 0.5.24

- Add the credential vault (`claustrum`) to the durable revoke readers
  (`grant-revoke/v1`): it reads `event.cingulate.grant_revoke.v1.claustrum`
  through `m_claustrum_revokes`, and `cingulate` reads its confirmation
  `event.claustrum.grant_revoke_applied.v1.cingulate`. The existing own-event
  publish grant covers `ck.{acct}.event.claustrum.>`.

## 0.5.23

- Let Automations (`basal`) read the `entorhinal.changes` KV bucket, so it can watch the
  `catalog.install` marker instead of reading the install set only at start.

## 0.5.22

- Add the `fleet-records` and `fleet-record-results` hub KV buckets for signed
  fleet records and per-computer results. The fleet carrier can watch both
  buckets and write its own computer's results. The fleet outbox can direct-get
  from both buckets and write grants and settings, but not revokes or results.
- Add `may_fetch_event_body(module, subject)`: a module that `EVENT_CONSUMERS`
  lists as a reader of an event kind may also fetch that event's body by id, and
  nothing more. Publishers that serve body reads share this one check.
- Remove routing's live-hint row (`broca` and `thalamus-harness` step hints).
  Routing never read them, and every listed reader must be waited on when a step
  event gains a field.

## 0.5.21

- Add the durable reader `m_astrocyte_runs` for the spending tracker
  (`astrocyte`): Model Runner's `event.broca.run.started.v1` and
  `run.ended.v1`, and Third-Party Harnesses' `turn_started.v1` and
  `turn_ended.v1`. It builds the run ledger and has its own position, so the
  existing `m_astrocyte` reader is unchanged.

## 0.5.20

- Add the hub KV bucket `astrocyte-spend-totals` (backing stream
  `KV_astrocyte-spend-totals`): one record per computer, keyed by its box ID,
  history 1, 64 KiB per record, 1 MiB in total, deletes refused, read by direct
  get. The spending tracker (`astrocyte`) gets a hub credential that writes
  only its own computer's key and reads every computer's record; machine leaves
  carry the same rows. ck-bus provisions the bucket on the hub.

## 0.5.19

- `cerebellum` can read the `entorhinal` `changes` bucket, so it learns when the
  computer's install set (`catalog.install`) changes. Read only.

## 0.5.18

- Add the durable revoke readers (`grant-revoke/v1`): `cingulate` reads each
  holder's `event.{module}.grant_revoke_applied.v1.cingulate` through
  `m_cingulate_revokes`, and `aft`, `broca`, `cerebellum`, `entorhinal` and
  `plexus` each read `event.cingulate.grant_revoke.v1.{module}` through their own
  `m_{module}_revokes`. Each module already publishes its own events.

## 0.5.17

- Add the `agent` memory kind (`MEMORY_KIND_AGENT`): an agent's own memories,
  addressed as `ck.fleet.memory.agent.<durable agent id>` on the existing hub
  memory stream. `MEMORY_KINDS` now has six entries. Readers that predate the
  kind should be updated before anything writes it.

## 0.5.16

- Let `prefrontal` read the live hint `event.cerebellum.ability_access_changed.v1`,
  so it can refresh one agent's plan when the person turns an ability on or off
  for it, the same way it reads Service Connections' `plugin_access_changed`.
  Live hint only: no durable and no EVENT-stream read.

## 0.5.15

- `m_prefrontal` also reads `event.basal.flow_copy_changed.v1`. The durable's filter
  changes in place when ck-bus adopts this release.

## 0.5.14

- Add the `vault-recovery-key` hub bucket for the latest public ID of each
  computer's vault recovery key. Machine leaves and the vault module can read
  the bucket and write only the exact key for their own box ID. No other hub
  module gets access to the bucket.

## 0.5.13

- Let `prefrontal` read the live hint `event.plexus.plugin_access_changed.v1`, so it can
  refresh one Alfonso's plan when the person grants or revokes a plugin for it. Live
  hint only: no durable and no EVENT-stream read.

## 0.5.12

- Drop the `prefrontal-core` alias from event and live-hint filters, federation
  readers and publish grants, and hub credential eligibility. The retired
  `m_thalamus` EVENT reader is no longer declared. No live module used either
  retired name; both `thalamus-harness` durables are unchanged.

## 0.5.11

- `m_prefrontal` also reads `event.basal.flow_version_changed.v1`, the notice
  that an installed flow's version changed or its install was revoked. The
  durable's filter changes in place when ck-bus adopts this release.

## 0.5.10

- Remove `$JS.API.CONSUMER.CREATE.<census stream>.>` and
  `$JS.API.CONSUMER.DURABLE.CREATE.<census stream>.>` from participant grants.
  KV watches still use the bare `$JS.API.CONSUMER.CREATE.<census stream>`;
  ck-bus alone retains the named and durable grants. The narrower grants apply
  when ck-bus adopts this release.
- Declare consumer caps of 32 per module bucket, 128 on the census stream, and
  256 per hub stream so abandoned or excessive ephemeral consumers cannot exhaust
  the account. Box workload streams, their dead-letter streams, and `FEDOUT`
  get no cap. The caps take effect only after a separate ck-bus change maps
  these settings into its NATS configuration.

## 0.5.9

- Breaking API change: `hub_inbox_stream_name`, `hub_inbox_stream`, `hub_streams`,
  and `leaf_user_grant` now require the issuing hub's `HubName`, derived from its
  key pin. `HUB_INBOX_{box}_{hub}` scopes the inbox APIs, including purge, to that
  hub without changing stream subjects or retention.
- Remove raw `vault-shared-logins` publish permissions from the vault user and
  machine leaf grants. Writes still use the hub API prefix and the writer's own
  box ID.

## 0.5.8

- Include both vault KV buckets in the machine leaf grant while keeping writes
  scoped to that computer's keys. A new test ensures the leaf grant remains a
  superset of every module's hub grant.

## 0.5.7

- Add two federation hub KV buckets for sealed shared logins and active vault
  manifests. Each vault writes only its computer's records and can read both
  buckets; the connectors module can read only active manifests. Shared-login
  confidentiality comes from sealing each list to its recipient, not from the
  hub read grant.
- Let the identity-log module read the residence epoch from the stream leader
  so sealed writes use the current epoch, even when a replica is behind.

## 0.5.6

- Let the message-bus module pull and acknowledge outgoing hand-off frames on
  `FEDSEND` through its durable `c_ckbus_fedsend` (`federation::FEDSEND_DURABLE`).

## 0.5.5

- Allow the memory and rooms modules to reply to flow-control requests from
  ordered consumers on `HUB_MEMORY` and `HUB_ROOMS`, the account-wide streams
  on the federation hub that every paired computer shares.
- Declare a durable event reader for device removals in the identity-log module.

## 0.5.4

- Add per-module user grants for direct hub access from the federation account.
  Each user can publish only to its own shared streams and their required APIs,
  subscribe only to its own delivery prefix, and cannot use per-machine
  federation subjects. The room grant accepts both `prefrontal` and
  `prefrontal-core` during the rename, with a separate delivery prefix for each ID.

## 0.5.3

- `cerebellum` reads Broca's run started, paused, and ended events through
  core NATS subscriptions.

## 0.5.2

- Add account-wide `HUB_MEMORY` and typed fleet memory subjects for replicating
  agent memories. The stream retains changes without expiry, refuses new
  writes at 1 GiB, and caps messages at 64 KiB. Leaf users can publish and read
  without purge or deletion access. Unlike `HUB_ROOMS`, the stream binding and
  leaf publish grant accept exactly two routing tokens (`kind.owner`).
- Fix ROOM, WAKE and PEER streams that NATS refused to create: 0.5.1 bound
  each to its local subject plus an overlapping `fed.>` catch-all. They now
  bind exact federated subjects for room posts, wake and peer handoffs, and
  peer custody replies. Publish subjects and consumer filters are unchanged.

## 0.5.1

- Add box-account FEDSEND and bus-only FEDSEND_DEAD, federation-account FEDOUT,
  validated outbound/inbound handoff subjects, and explicit file-storage stream
  descriptors. Frames are capped at 1 MiB and retained for seven days, with new
  writes refused when full. Both `prefrontal-core` and `prefrontal` may publish
  outbound PEER and WAKE handoffs.
- Add universal box-account publish denies for `ck.{acct}.*.fed.>`: every local
  user, including bus and system users, must receive these denies alongside its
  allow list. Only the federation import writes authenticated origins.
- Reserve the room/agent id `fed` for inbound frames, so locally addressed
  messages cannot collide with the authenticated-origin namespace.
- ROOM, WAKE and PEER now discard new and retain seven days instead of discarding
  old with a one-day age. The bus module applies these settings in place on its
  next start; a full stream now refuses publishes instead of dropping the oldest.
  Their bindings also accept inbound federation subjects.
- Add separate federation-only PEER and WAKE module readers for both delivery
  authority ids, with unlimited delivery attempts so delayed naks remain possible
  throughout retention. Existing participant grants remain unchanged: handoffs on
  a computer have the same participant visibility as its local PEER/WAKE messages.
- Add account-wide HUB_ROOMS, with 100,000 messages per room, oldest-of-subject
  eviction, no age limit and a 256 KiB message cap. Extend the leaf grant with room
  publishes and the same read/consumer APIs as HUB_IDLOG, never purge or delete.
  Box-account import/export rows belong to the bus module, not this crate.
- Refresh the checksummed hub and permission fixtures, and pin the new local
  federation names, limits, reader policies and denies in a checksummed fixture.

## 0.5.0

- **Breaking:** rename the module's bus names from `prefrontal-core` to
  `prefrontal`: its EVENT reader and reader-qualified filters, delivery authority,
  INBOX / CORE_WORK / ROOM durables, and session-liveness bucket. Its reads of
  other modules' buckets also use the new identity. Limits and other bucket
  readers are unchanged.
- A reader using this release must be deployed together with the module rename.
  Do not adopt it early: the new EVENT durable would collect a separate backlog,
  and INBOX / CORE_WORK cannot admit both delivery readers. Use 0.4.8 for
  readers-first deployment; other modules retain both publisher subject spellings
  in 0.5.0 until a later cleanup release.

## 0.4.8

- Other modules' EVENT filters and derived live-hint subscriptions now accept
  both `prefrontal-core` and `prefrontal` publisher subjects, so they keep
  receiving across the module's rename. Nothing prefrontal-core itself owns
  changes yet: its own EVENT reader and the reader suffixes addressed to it,
  its INBOX / CORE_WORK / ROOM delivery durables, its role as the only module
  that publishes agent wakes, and its session-liveness KV bucket. Those move
  in 0.5.0.

## 0.4.7

- The `aft` reader's filter for the second runner's send-state notices now
  names its reader token (`...send_state.v1.aft`), like every other
  send-state row; the bare subject it named never matched a per-reader notice.
- Remove a reader row whose publisher was retired.

## 0.4.6

- HUB_IDLOG discards new messages when its storage is full: an append is refused
  and no stored entry is ever dropped, because a reader that falls behind reads
  from the first entry. Clarify the federation fixture README.

## 0.4.5

- Add hub-only federation names, strict canonical box ids, stream and bucket
  descriptors, and the ordered leaf-user grant, with a checksummed JSON fixture
  for implementations in other languages. Existing local stream rows are unchanged.
- Allow the system user to read leaf connection state for relay-bridge fallback
  when direct connections fail, and for reconnecting after credential renewal.

## 0.4.4

- Raise the `astrocyte.multiplier` bucket's value limit from 8 KiB to 64 KiB
  (8 MiB for its 128 keys). One plan's report entry carries per-model rate
  detail and already reaches 16 KiB.
- Correct the documented `views` bucket key: it is the lowercase hex encoding of
  the whole schema pin string, not the pin's digest without `sha256:`. This is
  what every writer and reader already uses; only the text was wrong.

## 0.4.3

- Remove the retired `prefrontal-routing` module id from the event-consumer and
  live-hint reader tables and the generated permission fixture.
- Rename the `m_occipital` filter to `event.cerebellum.display_record_ready.v1`.

## 0.4.2

- Add `m_occipital` with `event.thalamus-harness.send_state.v1.occipital`,
  `event.broca.send_state.v1.occipital`, `event.cerebellum.tool_display.v1`,
  `event.aft.display_record_ready.v1`, and `event.fusiform.catalog_changed.v1`.
- Extend the existing `m_broca` compaction reader with
  `event.aft.late_result_ready.v1.broca`,
  `event.cerebellum.late_result_ready.v1.broca`,
  `event.prefrontal-core.late_result_ready.v1.broca`,
  `event.basal.late_result_ready.v1.broca`, `event.fusiform.catalog_changed.v1`,
  and `event.cingulate.card_settled.v1.broca`, preserving its cursor.
- Extend `m_thalamus-harness_late_results` with
  `event.prefrontal-core.late_result_ready.v1.thalamus-harness`.
- Add `m_magic-context_runs` with `event.thalamus-harness.turn_ended.v1` and
  `event.broca.run.ended.v1`, separate from the existing compaction cursor.
- Extend `m_colliculus_events` with `event.broca.run.ended.v1`; its existing
  `event.magic-context.memory_changed.v1` filter is retained unchanged.
- Extend `m_aft_sendstate` with `event.broca.send_state.v1.aft`, retaining
  `event.thalamus-harness.send_state.v1`, and add the separate `m_aft_cards`
  durable for `event.cingulate.card_settled.v1.aft`.
- Extend `m_plexus` with `event.cingulate.card_settled.v1.plexus` and
  `m_prefrontal-core` with `event.cingulate.card_settled.v1.prefrontal-core`.
  Basal needs no table row: `m_basal` already filters `event.>`, including
  `event.cingulate.card_settled.v1.basal`. Keep `prefrontal-routing` unchanged.
- Add the separate `m_astrocyte_attribution` durable with
  `event.prefrontal-core.attribution_fact.v1`,
  `event.magic-context.attribution_fact.v1`,
  `event.entorhinal.placement_fact.v1`, and `event.basal.attribution_fact.v1`;
  existing Astrocyte cursors are unchanged.
- Declare owner-written `aft.views` and `cerebellum.views` buckets with reader
  `occipital`, 256 KiB values, history 1, no TTL, and 32 MiB each (128 schema
  pins, allowing multiple tools and schema revisions within a bounded budget).
  Keys are schema pins' lowercase hex digests without `sha256:`; values are
  exactly what `tool.views` serves for each pin.
- Clarify that `LiveHintReader` and `LIVE_HINT_READERS` name live subjects using
  relative `event.{module}.{name}.v{N}` spelling and grant subscribe only on
  `ck.{acct}.live.{module}.{name}.v{N}`, with no durable or stream read.

## 0.4.1

- Accept declared bucket owners and readers and live-hint readers as module
  principals in permission files, while continuing to reject unknown principals.

## 0.4.0

- Add optional reader-module event subjects and a shared account-scoped parser
  for both forms, including hierarchical event names.
- Declare five owner-written KV buckets, their readers and retention/size caps,
  with normalized bucket names and validation.
- Add late-result, route-fact, payer, media, catalog, send-state and agent/event
  reader rows, plus the versioned Astrocyte steps-committed live hint.
- Allow multiple reviewed EVENT durables per module, named `m_{module}` or
  `m_{module}_{suffix}`, and grant every declared durable, never another owner's.
  The bootstrap planner updates filters without resetting cursors, so extend
  `m_prefrontal-core` and `m_striatum` in place. Other existing filters are unchanged.

## 0.3.4

- Add `striatum` (the routing module's new id) with the same reads as
  `prefrontal-routing`: Insula's quota events through its own durable
  `m_striatum`, and the runners' content-free `step.finished.v1` live hints, plus
  the standard participant grants for its own id. The old id is unchanged.

## 0.3.3

- `m_prefrontal-core` also reads `event.basal.flow_instance_rescheduled.v1`.
  At bootstrap, the ck-bus service adds the subject to the existing durable's
  filter in place, so the durable keeps its position in the stream.

## 0.3.2

- Separate live-hint readers from event durables with the closed
  `LIVE_HINT_READERS` table and `live_hint_subscriptions` API. The bus module
  should derive live permissions from this function, not rewrite EVENT filters.
- Narrow `prefrontal-routing`'s durable back to exactly `event.insula.>` while
  retaining its two runner step hints as live-only subscriptions. Bootstrap
  should narrow `m_prefrontal-routing` in place.
- Remove `thalamus-pi` and its filters from the reviewed readers. Bootstrap
  should leave the now-unlisted `m_thalamus-pi` durable alone.

## 0.3.1

- Add two exact runner `step.finished.v1` reader filters for routing's model
  speed statistics, retaining its existing event-family filter. ck-bus derives
  the subscription grants for non-stored live hints from these filters; this
  crate's checked-in permission snapshot remains unchanged.

## 0.3.0

- Add validated INBOX and closed-family CORE_WORK command subjects, streams and
  core-only module durable grants, plus DELIVERY_DEAD and diagnostic consumers
  on both dead-letter streams.
- Commands use WorkQueue retention, discard-new, no age eviction, 256 MiB and
  a 16 KiB message cap. EFFECT keeps its retention and accepts an in-place age
  update; ROOM, WAKE, PEER, EVENT and EFFECT_DEAD policies are unchanged.
- Require body pins until terminal business disposition for no-age queues;
  finite retention validation now refuses those queues. Add bootstrap consumer
  policy and cross-consumer filter/ownership validation.
- Make the existing server-default dead-letter duplicate window explicit at
  120 seconds (`DEAD_LETTER_DUPLICATE_WINDOW`). `StreamSpec::duplicate_window`
  is `Some` only for EFFECT_DEAD and DELIVERY_DEAD; `None` means omit the wire
  property and use the server default, never send zero. Command relays use that
  default window and require durable command-id acceptance records checked before
  work for lifetime protection against duplicate execution.
- Breaking: `StreamKind`, `TokenKind` and `LimitError` gain variants and become
  non-exhaustive; add a wildcard arm to downstream matches.
- Breaking: `StreamNames` gains fields and becomes non-exhaustive; use
  `StreamNames::new(account)` or `AccountNames::derive(account)?.streams()`.
  `StreamNames::all()` now returns `Vec<&str>`; consume its iterator rather than
  assuming a six-element array.
- Breaking: `StreamSpec` gains `max_message_size` and `duplicate_window` and becomes non-exhaustive;
  replace struct literals with `StreamSpec::new(kind, name, subjects)` followed
  by explicit policy fields, or use `shipped_streams` for normative policies.

## 0.2.10

- Add `cerebellum` as a reader of the runners' turn events through
  `m_cerebellum`, with four exact filters: `turn_started.v1` and
  `turn_ended.v1` from `thalamus-harness` and from `thalamus-pi`. Its grant
  keeps the ordinary participant permissions and adds only the EVENT-stream
  pull, acknowledgement and consumer-info permissions for `m_cerebellum`.
  This crate adds no live-hint permissions; the bus module that issues
  credentials derives its live-hint subscriptions from these filters.

## 0.2.9

- Add `thalamus-pi` (the Pi runner) as a reader of Magic Context's compaction
  notices through `m_thalamus-pi`, and widen `magic-context`'s filter to also
  read `event.thalamus-pi.compaction.>`. Its grant keeps the ordinary
  participant permissions and adds only EVENT-stream pull, acknowledgement
  and consumer-info permissions for `m_thalamus-pi`, matching the other
  runner readers.
- Add the exact filter `event.thalamus-pi.step.finished.v1` to `astrocyte`'s
  step-history reader (`m_astrocyte`), beside its other runner step-finished
  filters.

## 0.2.8

- Additive patch: overlap validation uses the existing
  `EventConsumerError::InvalidFilters` refusal for the static reader table.
  No public enum variant or existing signature changes, and downstream
  dependency constraints stay unchanged.

- Give the step-history consumer three exact runner step-finished filters in
  addition to its existing event family, without an overlapping module wildcard.
  ck-bus updates the durable's filters in place while preserving its cursor.
- Refuse overlapping filters within one reviewed module's static filter list,
  including duplicates, before NATS can reject bootstrap. Keep disjoint filters
  on the same durable.

- Add validated `live_subject` and account-wide `live_subscription` builders
  for plain, non-stored hints on `ck.{acct}.live.<module>.<kind>`.

## 0.2.7

- Allow the bus module to publish only `event.subc.activity.v1`, so ck-bus can
  mirror the daemon's activity ledger; the daemon has no bus credential of its
  own. Keep the bus grant from publishing other modules' events.
- Let `prefrontal-core` read the four exact Basal flow-instance lifecycle events
  through its existing `m_prefrontal-core` durable, without widening its filter
  to other Basal events.

## 0.2.6

- Add `thalamus` (the Claude Code gateway) as a reader of Magic Context's
  compaction notices through `m_thalamus`, and widen `magic-context`'s filter to
  also read `event.thalamus.compaction.>`. Thalamus gets the same
  own-durable-only pull, acknowledgement and consumer-info grants as
  `thalamus-harness`.

## 0.2.5

- Add three readers to the event-consumer table for compaction between
  harness runners and Magic Context. `magic-context` reads runners' advance
  notices on `event.thalamus-harness.compaction.>` and `event.broca.compaction.>`
  through `m_magic-context`; `thalamus-harness` and `broca` each read Magic
  Context's view notices on `event.magic-context.compaction.>` through their
  own durable. As before, each reader's grant gains only pull, acknowledgement
  and consumer-info on its own durable.
- The golden's foreign-event refusals for a reader now skip that reader's own
  events, since broca, now a reader, may publish `event.broca.>` itself.

## 0.2.4

- Add `prefrontal-routing` as a third reader in the event-consumer table,
  consuming `ck.{acct}.event.insula.>` through its own durable
  `m_prefrontal-routing`, so model routing can follow Insula's quota samples
  instead of polling quota every 60 seconds. Its participant grant gains only
  pull, acknowledgement and consumer-info on that durable. ck-bus creates the
  durable at boot once it is built against this version.

## 0.2.3

- Add a closed, code-reviewed table of module-event consumers. The first reader,
  `prefrontal-core`, consumes `ck.{acct}.event.broca.>` through its own durable
  `m_prefrontal-core`. Its participant and delivery-authority grants gain only
  pull, acknowledgement, and consumer-info permissions for that event durable;
  the basal grant and grants for modules outside the table are unchanged.
- Add `astrocyte` as a second reviewed reader, consuming
  `ck.{acct}.event.insula.>` (including `quota_sampled.v1`) through `m_astrocyte`.
  Its participant grant gains only pull, acknowledgement, and consumer-info for
  that durable, never access to prefrontal-core's or basal's event durable.
- Expose `event_consumer_specs` and `flow_engine_consumer_spec` for ck-bus
  bootstrap. Both use the same `ModuleEventConsumerSpec` builder: pull, explicit
  acknowledgement, deliver-all, 30-second ack wait, and 1,000 max ack pending.
  The existing topology-only `ConsumerSpec` remains source-compatible.
- Permit hierarchical event names of one to four dot-separated tokens, each
  `[a-z0-9][a-z0-9_]{0,62}`. Empty levels, hyphens, wildcards, whitespace, and
  version-shaped levels (`v` followed by digits) are forbidden. Existing
  valid single-token names retain their subject bytes.
- **Reader migration:** readers who split event subjects by fixed position must
  now take the version as the last token, and the event name as everything
  between the module id and the version. For example,
  `event_subject("broca", "run.started", 1)` ends in
  `event.broca.run.started.v1`.
- Extend the permission golden and conformance tests with the filtered reader's
  durable allows and refusals for consumer creation/deletion, foreign durables,
  publishing Broca events, and direct stream reads.

## 0.2.2

- Raised the event stream's per-subject message cap to 100,000, extending replay history for busy event subjects while preserving the 1 GiB stream byte cap and seven-day age. Rebuild `ck-bus` to apply the updated limit to a running stream.
