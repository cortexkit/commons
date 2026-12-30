# Federation fixtures

`hub.json` pins the names, hub stream descriptors, and permissions a machine
uses to connect to the hub as a leaf. The sample box is
`0123456789abcdef0123456789abcdef`. The synthetic hub key pin is
`0f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a6978`,
so the hub inbox name ends in `_0f1e2d3c4b5a6978`. The leaf grant names that
inbox regardless of whether the hub is self-hosted or hosted. The fixture
lists each KV bucket twice: with one replica on a self-hosted hub and three on
a hosted hub. The example module name only shows how a deliver prefix is formed
(`ckdel.<box id>.<module>`); it names no real module.
These hub streams must not be provisioned on a machine's local server.

The leaf grant allows consumer deletion on the computer's own hub inbox. On
shared hub streams, the only `CONSUMER.DELETE` grants are for that computer's
`rooms_<box id>` and `rooms_<box id>_repair` consumers on `HUB_ROOMS`, in its leaf
and Agent Coordination (`prefrontal`) grants. These two consumers can be rebuilt
after a backup restore. Wildcard consumer deletes would let one reader remove
another's consumer. The hub refuses all other shared consumer deletions;
ephemeral consumers expire after their `inactive_threshold`. These
restrictions apply only to the hub.

| Hub KV bucket | Backing stream | Records | History | Max message | Max bucket size |
| --- | --- | --- | ---: | ---: | ---: |
| `residence` | `KV_residence` | Agent residence | 1 | 16 KiB | 64 MiB |
| `vault-shared-logins` | `KV_vault-shared-logins` | Sealed shared logins, keyed by `{home}.{member}` | 1 | 256 KiB | 64 MiB |
| `vault-manifest-active` | `KV_vault-manifest-active` | Active vault manifests, keyed by `{computer}` | 1 | 16 KiB | 16 MiB |
| `vault-recovery-key` | `KV_vault-recovery-key` | Vault recovery key public IDs, keyed by `{computer}` | 1 | 4 KiB | 1 MiB |
| `vault-synced-items` | `KV_vault-synced-items` | Vault secrets-sync items, keyed by `{writer}.key` or `{writer}.{recipient}` | 1 | 256 KiB | 64 MiB |
| `astrocyte-spend-totals` | `KV_astrocyte-spend-totals` | Each computer's latest spending totals, keyed by `{computer}` | 1 | 64 KiB | 1 MiB |
| `fleet-records` | `KV_fleet-records` | Signed records keyed by `grant.<id>`, `revoke.<id>`, `deny.<id>`, `lift.<id>`, or `setting.<subject_key>` | 1 | 128 KiB | 256 MiB |
| `fleet-record-results` | `KV_fleet-record-results` | Signed results keyed by `<id>.<computer>` | 1 | 8 KiB | 64 MiB |
| `plexus-watches` | `KV_plexus-watches` | Service Connections watches and cursors, one record per watch | 1 | 64 KiB | 64 MiB |
| `engram-deletions` | `KV_engram-deletions` | Deleted chats, each key written once | 1 | 1 KiB | 64 MiB |

Each box ID in a vault or spending key is a canonical 32-character lowercase hexadecimal box ID.

`HUB_ROOMS` is account-wide: `ck.fleet.room.<room_id>` keeps 100,000 messages
per room, evicting that room's oldest message first, with no age limit and a
256 KiB message-size cap. Apart from the two consumer deletions, its leaf read
and consumer API permissions match `HUB_IDLOG`, with no stream purge or deletion
authority. `fleet` is not a canonical box id.

`HUB_MEMORY` is also account-wide. Its binding and leaf publish grant both use
`ck.fleet.memory.*.*`, with positions for the memory kind and owner. It has no
age or per-subject message limit, caps messages at 64 KiB, and refuses new
publishes when it reaches 1 GiB. Its leaf read and consumer APIs match `HUB_IDLOG`.

`HUB_PLEXUS_EVENTS` is account-wide too, on `ck.fleet.plexus.events.>`. Its
duplicate window is 86,400 seconds (24 hours): a repeat of the same
`Nats-Msg-Id` within it is acknowledged but not stored. Events expire after 30
days, messages are capped at 1 MiB, and the oldest events are dropped when the
stream reaches 1 GiB. On a hosted hub (`hub_plexus_events_hosted`) those two bounds are
7 days and 256 MiB. Leaves and `plexus` read it only through consumers: no
`STREAM.MSG.GET`, and direct gets are off.

`hub-module-grants.json` pins the nine modules' federation-account
hub user grants for the same sample box. Each entry has publish and subscribe
allow lists and explicit denies keyed by operation and subject.
The vault module reads and watches all four vault buckets and can put or delete only
records where its own box ID is the `home`, `computer`, or `writer`. Each shared-login list
is sealed to its recipient even though every vault can read the ciphertext.
The manifest reader can read only `vault-manifest-active` among the vault
buckets and cannot write to any vault bucket. For `vault-recovery-key`, machine leaves and the vault module
can write only their exact box ID key and read any box's record by direct get
or consumer, not `STREAM.MSG.GET`. For `vault-synced-items`, they get the same
read permissions, but may write only two-token keys beginning with their own
box ID. No other module gets access to the bucket. The spending tracker
(`astrocyte`) gets the same shape as `vault-recovery-key` for
`astrocyte-spend-totals` and nothing else: it writes only its own box ID key and
reads every computer's record by direct get or consumer.
Service Connections (`plexus`) is the only module that can publish, consume and
acknowledge `HUB_PLEXUS_EVENTS`, and read, watch and write any key in
`plexus-watches`; machine leaves get the same subjects.
Backup and Restore (`engram`) is the only module that can read and watch
`engram-deletions`. It writes any `d.*` key and only its own box ID under `s.`;
machine leaves get the same subjects. The bucket's `discard_new_per_subject`
keeps the first message of a key for good.
The fleet carrier can watch and direct-get both fleet buckets. It can write any
grant, revoke, deny, lift, or setting key and only results ending in its own
box ID. The fleet outbox can direct-get both buckets and write grant, lift and
setting keys, but cannot watch either bucket. Neither the modules nor machine leaves have stream
delete or purge grants for these buckets. Rollups are disabled. NATS subject
grants cannot distinguish a KV delete marker from a put on the same key; the
carrier can republish a record whose latest entry is a marker.

`local.json` pins the box-account handoff streams, inbound/outbound subjects,
universal publish deny, the delivery authority's outbound grants and module
readers, and the federation account's separate `FEDOUT` stream. Box-account names
use `box_<box id>` while destination and origin tokens are bare box ids. Every
box-account user must receive the explicit deny in addition to its allow list.
Box-account import/export descriptors are owned by the bus module, not this kit.

The JSON is UTF-8, pretty-printed with two spaces, sorted object keys, and one
trailing newline. Array order is significant: publish and subscribe subjects are
fixed-order lists with no duplicates. A consumer in another language can compare
its output byte-for-byte with this fixture, using the same serialization rules.

All stream descriptors require file storage. Stream ages and duplicate windows
are seconds; byte limits are bytes. A zero age
means no TTL, and a zero byte limit means no size cap. `null` means no explicit
limit or replication override: omit that server property, rather than setting
it to zero. `history` and the backing stream's per-subject cap must agree.
KV and object-store backing streams must be provisioned with the settings in
the fixture. All of them disable rollup headers so a writer cannot use a
stream-wide rollup to remove records outside its own keys.

Run `cargo test -p cortexkit-bus-naming --all-features --test federation golden_matches_bytes`
to check the fixtures against the Rust builders. To regenerate them, run
`UPDATE_FEDERATION_GOLDENS=1 cargo test -p cortexkit-bus-naming --all-features --test federation golden_matches_bytes`.
Intentional policy changes update the fixtures and their `SHA256SUMS` in the same
commit. Verify the checksums from this
directory with `sha256sum -c SHA256SUMS` (or `shasum -a 256 -c SHA256SUMS`).
