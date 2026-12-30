# cortexkit-bus-naming

> [!WARNING]
> **Alpha.** cortexkit-bus-naming is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Validation of message-plane subject, stream, bucket, consumer, and grant names, along with topology limits.

Add to `Cargo.toml`:

```toml
[dependencies]
cortexkit-bus-naming = "0.4"
```

See the [crate source](src/lib.rs) for `validate_token`, `TokenKind`, and topology validators.

## Event durables and live hints

`EVENT_CONSUMERS` is the closed, reviewed durable-reader table.
`LIVE_HINT_READERS` separately grants exact live-hint subscriptions without an
EVENT durable, EVENT-stream read, or consumer create/info permission. Who may
observe another module's events or hints is a security decision reviewed in
code; runtime configuration cannot extend either table.

The bus module should derive live permissions from
`live_hint_subscriptions(&account, module_id)`, which returns the sorted,
deduplicated union of both tables under `ck.{account}.live.`. Do not derive live
permissions by rewriting only `EVENT_CONSUMERS` filters.

Bootstrap should leave removed, now-unlisted durables alone. The retired
`m_thalamus` reader is no longer declared; `m_thalamus-harness` and
`m_thalamus-harness_late_results` remain listed. `thalamus-pi` no longer appears
in either reader table or the generated permission fixture.

EVENT readers may own several durables. Each name is `m_{module}` or
`m_{module}_{suffix}`, with suffix `[a-z0-9_]+`. Grants include all of a module's
declared durables, and no other module's. Bootstrap must use each row's explicit
name, not synthesize one name per module. Mutable filter updates preserve each
durable's cursor.

Use `prefrontal` as the module's bus identity. Its EVENT durable and delivery
durables are `m_prefrontal`, reader-qualified filters end in `.v1.prefrontal`,
and its bucket is `prefrontal.session-liveness`. Event readers and live-hint
subscriptions use only the current publisher name.

`AccountNames::event_subject_with_reader` appends the intended reader module
after the version. `AccountNames::parse_event_subject` parses both forms for
the account and returns the publisher, event path, version and optional reader.
Readers must not assume the version is the last token.

`may_fetch_event_body(module, subject)` is the one rule for fetching a stored
event's body by id: a module that `EVENT_CONSUMERS` lists as a reader of that
event kind may also fetch that event's body, and nothing more. Publishers that
serve body reads call it with the daemon-stamped caller module and the
account-relative subject the event was published on.

### Routing preference changes

After applying a change to effective routing preferences, `striatum` publishes
`ck.{account}.live.striatum.preferences_changed.v1`. The entire payload is a
UTF-8 JSON object, for example `{"revision":"0123456789abcdef0123456789abcdef"}`.
The revision is the hint ID: 16 fresh random bytes as 32 lowercase hex digits,
not an ordered counter. There is no separate event envelope or ID header.
Do not include settings, project names or account data. Coalesce bursts. Do not
publish on startup or after a rejected or unchanged reload.

Only `magic-context`, `broca` and `prefrontal` receive the subscription. Each may
recheck a still-open model selection wait once per revision through its normal
scheduler. Never start a second concurrent attempt, extend a deadline, displace
an admitted model or bypass a hold. Keep the existing timers: the hint has no
replay, and losing it must not prevent a later retry.

## Declared module KV buckets

`MODULE_BUCKETS` declares owner-only writers, explicit readers, value caps,
history, optional TTL in seconds, and total byte caps. Derive each name with
`AccountNames::module_bucket_name`: `CK_{ACCT}_{OWNER}_{NAME}`, uppercased with
hyphens and dots changed to underscores. `validate_module_buckets` checks the
declarations, including normalized-name collisions.

The caps budget maximum-sized values for 1,024 AFT status keys (2 MiB), 128
Astrocyte multipliers (1 MiB), 65,536 read marks (16 MiB), 65,536 Entorhinal
changes (32 MiB), and 16,384 session-liveness keys (16 MiB). All have history 1;
only status expires, after 10 seconds. The bus service must provision the
buckets and derive writer/read permissions from these declarations; this crate
does not provision them or add KV grants by itself.

`aft.views` and `cerebellum.views` are owner-written and readable by `occipital`.
Each key is the lowercase hex encoding of the whole schema pin string's UTF-8
bytes; the value is exactly what `tool.views` serves for that pin. Each bucket has a
256 KiB value cap, history 1, no TTL, and a 32 MiB total byte cap. This budgets
128 maximum-sized schema pins per owner, allowing multiple tools and schema
revisions without unbounded storage. The byte cap is a budget, not a key-count
limit.

## Cross-computer handoffs, rooms, and memories

`federation` describes hub-only streams, the federation account's `FEDOUT`,
canonical `BoxId`s and the per-computer leaf grant. Local streams use the account
token (`box_{box}`); remote destinations and authenticated origins use bare box
ids. `AccountNames::fedsend` and `AccountNames::inbound_federated` validate a
family from `room`, `wake`, `peer`, `sync` and a nonempty list of destination
tokens. Stream descriptors require file storage.

Each hub provisions `HUB_INBOX_{box}_{hub}` for a computer. Use
`HubName::from_key_pin` with the full lowercase hexadecimal SHA-256 pin of the
hub's Subject Public Key Info (SPKI) to construct the 16-character hub name.
Pass the same hub name when building its streams and leaf grant so inbox
operations, including purge and consumer deletion, name the issuing hub's stream.

Linked computers and modules cannot delete consumers on shared hub streams,
except for a computer's two fixed `HUB_ROOMS` consumers: `rooms_<box id>` and
`rooms_<box id>_repair`. Only that computer's leaf and Agent Coordination
(`prefrontal`) grants allow those two deletions, so Agent Coordination can
rebuild them after restoring its store from backup. A stream-wide delete grant
cannot tell who owns a consumer. The hub refuses all other shared consumer
deletions; ephemeral consumers expire after their `inactive_threshold`. The
hub restriction does not apply to local bus grants for modules' own named
consumers.

Every box-account user must receive `box_account_denies(&account)` alongside its
allow list, including bus and system users. These explicit denies protect the
`ck.{acct}.*.fed.>` namespace from forged origins even if an allow list is broad.
The older permission text fixture remains allow-only; the universal deny is
pinned separately in the local federation fixture. FEDSEND_DEAD may be published
only by the bus user.
Room and agent ids cannot be `fed`, because their local address position is
reserved for frames delivered from other computers. Session and destination
tokens do not occupy that position and retain their existing lexicon.

`federation_consumer_specs` supplies federation-only PEER and WAKE module readers
for `prefrontal` without changing agent durables. These readers route handoffs
and custody replies to agents. They have unlimited delivery attempts so
delayed naks can defer a frame throughout the seven-day retention.

`HUB_ROOMS` stores `ck.fleet.room.{room_id}` with a per-room history cap, not a
box-scoped subject (`fleet` cannot be a canonical box id). Apart from the two
consumer deletions, its leaf APIs match `HUB_IDLOG`'s read and consumer APIs and
permit neither stream purge nor stream deletion.

`HUB_MEMORY` stores memory changes on `ck.fleet.memory.{kind}.{owner}`. Publishers
encrypt each change before sending it so the hub cannot read its contents.
Use `federation::hub_memory_subject` to validate the kind and owner. `project` and
`primer` use a project ID, `workspace` uses a workspace ID, `agent` uses the owning
agent's durable ID, and `global` and `observation` use `all`. The owner is one
token and cannot be `fed`. The hub
binding and leaf publish grant accept exactly those two token positions.

Each computer reads changes in stream order with its own durable consumer.
To let new computers replay from the beginning, the stream has no expiry and
refuses new writes once it reaches 1 GiB. It caps each message at 64 KiB. Leaf
users have the same read and consumer APIs as for `HUB_IDLOG`, not purge or
deletion access to stored changes.

`HUB_MEMORY_BOX` and `HUB_MEMORY_FILE` take the place of `HUB_MEMORY` on a hub where the
message bus made them. Each computer sends its changes to the mailbox on
`ck.fleet.membox.{box_id}` and reads it with one named consumer. The full set lies in the
other stream as numbered, encrypted parts, and `ck.fleet.memfile.head` names the newest one.
Both refuse new messages when they're full. A computer purges changes from the mailbox
once a stored file contains them.

`HUB_PLEXUS_EVENTS` carries events that Service Connections (`plexus`)
receives from outside services, on `ck.fleet.plexus.events.{source}.>`, for
example `ck.fleet.plexus.events.github.{kind}`. Only `plexus` among the hub
modules may publish to it, read it, consume it and acknowledge its messages.
One computer at a time publishes each event with `Nats-Msg-Id` set to a key
built from the source's own ids. The stream's duplicate window is 24 hours: a
repeat of the same `Nats-Msg-Id` within 24 hours is acknowledged but not
stored, so a hand-over between two watchers does not store an event twice;
after 24 hours the same id is stored again. Events expire after 30 days, each
message is capped at 1 MiB, and the oldest events are dropped when the stream
reaches 1 GiB. It is a feed, so new computers do not replay it from the start.

The `plexus-watches` KV bucket holds Service Connections' watch list and its
cursors, one record per watch, so the next watcher resumes where the last one
stopped. Only `plexus` among the hub modules may put, get, watch and update it
(including compare-and-set on a record's revision), and any computer's
`plexus` may read and write every record. It keeps one revision per key, never
expires records, and caps values at 64 KiB and the bucket at 64 MiB.

The `engram-deletions` KV bucket remembers for good which chats were deleted, so
that a computer that was off then can't bring one back later. Only `engram`
among the hub modules may use it. Keys are `d.<id>`, which any computer's
`engram` may write, and `s.<box id>`, which only that computer writes, once it
has put every deletion it knows into this hub. Values are empty. The server
refuses a second message for a key, also a delete marker, and nothing expires.
Nothing is copied between hubs: each computer fills a new hub from its own
store, so a missing `d.` key means something only once the `s.` key of every
computer is there. The bucket is capped at 64 MiB; a full one refuses new keys.

The vault module can read and watch all of `vault-shared-logins`, but can write
only lists whose key starts with its own box ID, through the `$JS.hub.API`
prefix. Shared-login confidentiality comes from sealing each list to its
recipient, not from the hub read grant.
Both vault buckets disable rollup headers: a stream-wide rollup from any
writer could otherwise remove records outside its own keys.

Files that wait for another computer lie in the `cuts` object store. `HubFile`
builds their subjects, `$O.cuts.C.<sender>.<receiver>.<id>` for the content and
`$O.cuts.M.<sender>.<receiver>.<id>` for the description. A computer writes only
below its own id and writes each file once. To delete a file, its sender or its
receiver sends an empty request to
`hubcuts.release.<own id>.<sender>.<receiver>.<id>`. The hub's message bus
answers `{"released":true}`, also when the file is already gone, or
`{"error":{"code":"invalid_release"|"release_failed","message":"…"}}`. Without an
answer, ask again later. Files that nobody releases are dropped after 7 days.

The bus module owns the box-account import/export rows; they are not described
by this crate.
