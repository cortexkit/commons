//! Shared hub names and permissions for the cross-computer message plane.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use crate::{
    validate_token, DenyEntry, DiscardPolicy, NamingError, Operation, StreamKind, StreamSpec,
    TokenKind, GIB, HOUR, MIB,
};

pub const HUB_DOMAIN: &str = "hub";
pub const HUB_API_PREFIX: &str = "$JS.hub.API";
pub const FEDERATED_FAMILIES: [&str; 4] = ["room", "wake", "peer", "sync"];
pub const HUB_IDLOG_STREAM: &str = "HUB_IDLOG";
pub const HUB_ROOMS_STREAM: &str = "HUB_ROOMS";
pub const HUB_ROOMS_SUBJECT: &str = "ck.fleet.room.>";
pub const HUB_MEMORY_STREAM: &str = "HUB_MEMORY";
pub const HUB_MEMORY_SUBJECT: &str = "ck.fleet.memory.*.*";
/// Changes of shared memories on their way to the other computers. Takes the place of
/// [`HUB_MEMORY_STREAM`], see [`hub_memory_box_streams`].
pub const HUB_MEMORY_BOX_STREAM: &str = "HUB_MEMORY_BOX";
/// One subject for each computer, see [`hub_memory_box_subject`].
pub const HUB_MEMORY_BOX_SUBJECT: &str = "ck.fleet.membox.*";
/// The packed, encrypted set of all shared memories, in numbered parts.
pub const HUB_MEMORY_FILE_STREAM: &str = "HUB_MEMORY_FILE";
pub const HUB_MEMORY_FILE_SUBJECT: &str = "ck.fleet.memfile.>";
/// Names the newest file. A writer replaces it with NATS' condition on the subject's last number.
pub const HUB_MEMORY_FILE_HEAD_SUBJECT: &str = "ck.fleet.memfile.head";
pub const MEMORY_KIND_PROJECT: &str = "project";
pub const MEMORY_KIND_WORKSPACE: &str = "workspace";
pub const MEMORY_KIND_GLOBAL: &str = "global";
pub const MEMORY_KIND_OBSERVATION: &str = "observation";
pub const MEMORY_KIND_PRIMER: &str = "primer";
/// Memories one agent owns itself, keyed by its durable agent ID, shared
/// between the person's computers like the other kinds.
pub const MEMORY_KIND_AGENT: &str = "agent";
pub const MEMORY_KINDS: [&str; 6] = [
    MEMORY_KIND_PROJECT,
    MEMORY_KIND_WORKSPACE,
    MEMORY_KIND_GLOBAL,
    MEMORY_KIND_OBSERVATION,
    MEMORY_KIND_PRIMER,
    MEMORY_KIND_AGENT,
];
/// ck-bus's one durable on the box account's FEDSEND stream: it reads each
/// outgoing hand-off frame once, seals it and stores it in FEDOUT.
pub const FEDSEND_DURABLE: &str = "c_ckbus_fedsend";
pub const FEDOUT_STREAM: &str = "FEDOUT";
pub const FEDOUT_SUBJECT: &str = "fedout.>";
pub const IDLOG_SUBJECT: &str = "ck.fleet.idlog";
pub const RESIDENCE_BUCKET: &str = "residence";
pub const RESIDENCE_STREAM: &str = "KV_residence";
pub const VAULT_SHARED_LOGINS_BUCKET: &str = "vault-shared-logins";
pub const VAULT_SHARED_LOGINS_STREAM: &str = "KV_vault-shared-logins";
pub const VAULT_MANIFEST_ACTIVE_BUCKET: &str = "vault-manifest-active";
pub const VAULT_MANIFEST_ACTIVE_STREAM: &str = "KV_vault-manifest-active";
pub const VAULT_RECOVERY_KEY_BUCKET: &str = "vault-recovery-key";
pub const VAULT_RECOVERY_KEY_STREAM: &str = "KV_vault-recovery-key";
pub const VAULT_SYNCED_ITEMS_BUCKET: &str = "vault-synced-items";
pub const VAULT_SYNCED_ITEMS_STREAM: &str = "KV_vault-synced-items";
pub const SPEND_TOTALS_BUCKET: &str = "astrocyte-spend-totals";
pub const SPEND_TOTALS_STREAM: &str = "KV_astrocyte-spend-totals";
pub const FLEET_RECORDS_BUCKET: &str = "fleet-records";
pub const FLEET_RECORDS_STREAM: &str = "KV_fleet-records";
pub const FLEET_RECORD_RESULTS_BUCKET: &str = "fleet-record-results";
pub const FLEET_RECORD_RESULTS_STREAM: &str = "KV_fleet-record-results";
/// Service Connections' watch list and cursors: one record per watch, shared
/// by every computer so the next watcher resumes where the last one stopped.
pub const PLEXUS_WATCHES_BUCKET: &str = "plexus-watches";
pub const PLEXUS_WATCHES_STREAM: &str = "KV_plexus-watches";
pub const ENGRAM_DELETIONS_BUCKET: &str = "engram-deletions";
pub const ENGRAM_DELETIONS_STREAM: &str = "KV_engram-deletions";
/// Events Service Connections receives from outside services such as GitHub.
/// The token after `events` names the source, for example
/// `ck.fleet.plexus.events.github.<kind>`.
pub const HUB_PLEXUS_EVENTS_STREAM: &str = "HUB_PLEXUS_EVENTS";
pub const HUB_PLEXUS_EVENTS_SUBJECT: &str = "ck.fleet.plexus.events.>";
pub const CUTS_BUCKET: &str = "cuts";
pub const CUTS_STREAM: &str = "OBJ_cuts";
/// The hub's message bus answers release requests here, see [`HubFile::release_subject`].
const CUTS_RELEASE_PREFIX: &str = "hubcuts.release";
/// The subscription for every release request.
pub const CUTS_RELEASE_SUBJECT: &str = "hubcuts.release.*.*.*.*";

const VAULT_SHARED_LOGINS_MAX_MESSAGE_SIZE: i32 = 256 * 1024;
const VAULT_SYNCED_ITEMS_MAX_MESSAGE_SIZE: i32 = 256 * 1024;
const VAULT_SYNCED_ITEMS_MAX_BYTES: u64 = 64 * MIB;
// A watcher hand-over may republish events from the last day; the same
// `Nats-Msg-Id` within this window is acknowledged but not stored again.
const HUB_PLEXUS_EVENTS_DUPLICATE_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);
const HUB_PLEXUS_EVENTS_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const HUB_PLEXUS_EVENTS_MAX_MESSAGE_SIZE: i32 = 1024 * 1024;
// Bounds the hub's disk use (and a hosted hub's storage quota): thirty days of
// events at up to 1 MiB each would otherwise have no total limit.
const HUB_PLEXUS_EVENTS_MAX_BYTES: u64 = GIB;
// Service Connections has no use for an event older than seven days, and a hosted
// hub pays for the space of every person.
const HOSTED_PLEXUS_EVENTS_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const HOSTED_PLEXUS_EVENTS_MAX_BYTES: u64 = 256 * MIB;

// Bound consumers per hub stream without crowding out readers from multiple
// computers, including overlapping consumers when those readers reconnect.
const HUB_MAX_CONSUMERS: i32 = 256;

const HUB_MEMORY_BOX_MAX_BYTES: u64 = 8 * MIB;
// The newest file, two older ones and one that is being written.
const HUB_MEMORY_FILE_MAX_BYTES: u64 = 128 * MIB;
const HUB_MEMORY_BOX_MAX_MESSAGE_SIZE: i32 = 192 * 1024;
const HUB_MEMORY_FILE_MAX_MESSAGE_SIZE: i32 = 512 * 1024;

const HUB_MEMORY_MODULE: &str = "magic-context";
const HUB_ROOMS_MODULE: &str = "prefrontal";
const HUB_IDLOG_MODULE: &str = "entorhinal";
const HUB_CUTS_MODULE: &str = "engram";
const HUB_VAULT_MODULE: &str = "claustrum";
// Service Connections: reads vault manifests and owns its hub event stream
// and watch bucket.
const HUB_MANIFEST_READER_MODULE: &str = "plexus";
const HUB_SPEND_MODULE: &str = "astrocyte";
const HUB_FLEET_CARRIER_MODULE: &str = "callosum";
const HUB_FLEET_OUTBOX_MODULE: &str = "cingulate";

/// Module IDs with direct hub access.
/// The vault module uses [`VAULT_SHARED_LOGINS_STREAM`], [`VAULT_MANIFEST_ACTIVE_STREAM`],
/// [`VAULT_RECOVERY_KEY_STREAM`], and [`VAULT_SYNCED_ITEMS_STREAM`]; the manifest
/// reader (Service Connections) reads only [`VAULT_MANIFEST_ACTIVE_STREAM`] among the
/// vault buckets, and is the only module that uses [`HUB_PLEXUS_EVENTS_STREAM`] and
/// [`PLEXUS_WATCHES_STREAM`];
/// the spending tracker uses only [`SPEND_TOTALS_STREAM`]. The fleet carrier
/// and outbox use [`FLEET_RECORDS_STREAM`] and [`FLEET_RECORD_RESULTS_STREAM`].
/// Backup and Restore uses [`CUTS_STREAM`] and [`ENGRAM_DELETIONS_STREAM`].
pub const HUB_MODULES: [&str; 9] = [
    HUB_MEMORY_MODULE,
    HUB_ROOMS_MODULE,
    HUB_IDLOG_MODULE,
    HUB_CUTS_MODULE,
    HUB_VAULT_MODULE,
    HUB_MANIFEST_READER_MODULE,
    HUB_SPEND_MODULE,
    HUB_FLEET_CARRIER_MODULE,
    HUB_FLEET_OUTBOX_MODULE,
];

/// Whether the caller's module ID is eligible for a hub credential.
pub fn is_hub_module(module_id: &str) -> bool {
    HUB_MODULES.contains(&module_id)
}

/// A machine id in its canonical, unprefixed 32-character lowercase hexadecimal form.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BoxId(String);

/// The supplied machine id was not exactly 32 lowercase hexadecimal characters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidBoxId;

impl fmt::Display for InvalidBoxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("box id must be exactly 32 lowercase hexadecimal characters")
    }
}

impl std::error::Error for InvalidBoxId {}

impl BoxId {
    /// Refuses alternate spellings because the id is embedded in stream permissions.
    pub fn parse(value: &str) -> Result<Self, InvalidBoxId> {
        if !is_lowercase_hex(value, 32) {
            return Err(InvalidBoxId);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for BoxId {
    type Err = InvalidBoxId;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl fmt::Display for BoxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The first 16 lowercase hex characters of the SHA-256 pin of a hub's
/// Subject Public Key Info (SPKI).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HubName(String);

/// The supplied hub name or key pin had the wrong length or was not lowercase hexadecimal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidHubName;

impl fmt::Display for InvalidHubName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "expected a 16-character hub name or 64-character key pin in lowercase hexadecimal",
        )
    }
}

impl std::error::Error for InvalidHubName {}

impl HubName {
    /// Validates the entire key pin before taking its first 16 characters.
    pub fn from_key_pin(value: &str) -> Result<Self, InvalidHubName> {
        if !is_lowercase_hex(value, 64) {
            return Err(InvalidHubName);
        }
        Ok(Self(value[..16].to_owned()))
    }

    /// Parses the canonical short form used in stream names and permissions.
    pub fn parse(value: &str) -> Result<Self, InvalidHubName> {
        if !is_lowercase_hex(value, 16) {
            return Err(InvalidHubName);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for HubName {
    type Err = InvalidHubName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl fmt::Display for HubName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One file in the hub's object store [`CUTS_BUCKET`]. Its subjects begin with the
/// computer that writes it, because each computer may write only below its own id.
///
/// A file is written once: a sender that starts again takes a new id.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct HubFile {
    sender: BoxId,
    receiver: BoxId,
    id: String,
}

/// The file id or the release subject has the wrong form, or the releasing
/// computer is neither the file's sender nor its receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidHubFile(&'static str);

impl fmt::Display for InvalidHubFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidHubFile {}

impl HubFile {
    /// `id` has 16 to 64 characters of `[A-Za-z0-9_-]` and must be hard to guess.
    pub fn new(sender: BoxId, receiver: BoxId, id: &str) -> Result<Self, InvalidHubFile> {
        let valid = (16..=64).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !valid {
            return Err(InvalidHubFile(
                "a file id has 16 to 64 letters, digits, hyphens or underscores",
            ));
        }
        Ok(Self {
            sender,
            receiver,
            id: id.to_owned(),
        })
    }

    pub fn sender(&self) -> &BoxId {
        &self.sender
    }

    pub fn receiver(&self) -> &BoxId {
        &self.receiver
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn content_subject(&self) -> String {
        format!("$O.{CUTS_BUCKET}.C.{}", self.tail())
    }

    pub fn description_subject(&self) -> String {
        format!("$O.{CUTS_BUCKET}.M.{}", self.tail())
    }

    /// Where `releaser` asks the hub to delete the file: a request with an empty
    /// body. Only the sender and the receiver may ask.
    pub fn release_subject(&self, releaser: &BoxId) -> Result<String, InvalidHubFile> {
        self.check_releaser(releaser)?;
        Ok(format!("{CUTS_RELEASE_PREFIX}.{releaser}.{}", self.tail()))
    }

    /// The file that a release request names, and the computer that asks.
    pub fn parse_release(subject: &str) -> Result<(Self, BoxId), InvalidHubFile> {
        const FORM: InvalidHubFile = InvalidHubFile(
            "a release subject is hubcuts.release.<releaser>.<sender>.<receiver>.<id>",
        );
        let tokens: Vec<_> = subject
            .strip_prefix(CUTS_RELEASE_PREFIX)
            .and_then(|rest| rest.strip_prefix('.'))
            .ok_or(FORM)?
            .split('.')
            .collect();
        let [releaser, sender, receiver, id] = tokens[..] else {
            return Err(FORM);
        };
        let computer = |token| BoxId::parse(token).map_err(|_| FORM);
        let file = Self::new(computer(sender)?, computer(receiver)?, id)?;
        let releaser = computer(releaser)?;
        file.check_releaser(&releaser)?;
        Ok((file, releaser))
    }

    fn check_releaser(&self, releaser: &BoxId) -> Result<(), InvalidHubFile> {
        if releaser == &self.sender || releaser == &self.receiver {
            Ok(())
        } else {
            Err(InvalidHubFile(
                "only a file's sender or receiver may release it",
            ))
        }
    }

    fn tail(&self) -> String {
        format!("{}.{}.{}", self.sender, self.receiver, self.id)
    }
}

/// What one computer may publish for the hub's files.
fn hub_file_subjects(box_id: &BoxId) -> [String; 3] {
    [
        format!("$O.{CUTS_BUCKET}.C.{box_id}.>"),
        format!("$O.{CUTS_BUCKET}.M.{box_id}.>"),
        format!("{CUTS_RELEASE_PREFIX}.{box_id}.>"),
    ]
}

fn is_lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Names the per-machine inbox separately on each hub so purge subjects are hub-specific.
pub fn hub_inbox_stream_name(box_id: &BoxId, hub_name: &HubName) -> String {
    format!("HUB_INBOX_{box_id}_{hub_name}")
}

pub fn inbox_stream_name(box_id: &BoxId) -> String {
    format!("INBOX_{box_id}")
}

pub fn hub_room_subject(room_id: &str) -> Result<String, NamingError> {
    validate_token(TokenKind::RoomId, room_id)?;
    Ok(format!("ck.fleet.room.{room_id}"))
}

/// Name a computer's regular consumer on `HUB_ROOMS`.
pub fn hub_rooms_consumer_name(box_id: &BoxId) -> String {
    format!("rooms_{box_id}")
}

/// Name a computer's repair consumer on `HUB_ROOMS`.
pub fn hub_rooms_repair_consumer_name(box_id: &BoxId) -> String {
    format!("{}_repair", hub_rooms_consumer_name(box_id))
}

/// Name a computer's consumer of repository events on `HUB_PLEXUS_EVENTS`.
pub fn hub_plexus_events_consumer_name(box_id: &BoxId) -> String {
    format!("plexus-github-{box_id}")
}

/// Name a computer's reader of the memory mailbox on `HUB_MEMORY_BOX`.
pub fn hub_memory_box_consumer_name(box_id: &BoxId) -> String {
    format!("magic-context-memory-{box_id}")
}

/// The subject on which this computer puts its memory changes into the mailbox.
pub fn hub_memory_box_subject(box_id: &BoxId) -> String {
    format!("ck.fleet.membox.{box_id}")
}

/// The subject of one part of a packed file. `file` is the writer's random ID for it.
pub fn hub_memory_file_part_subject(file: &str, part: u32) -> Result<String, NamingError> {
    validate_token(TokenKind::MemoryOwner, file)?;
    Ok(format!("ck.fleet.memfile.part.{file}.{part}"))
}

/// All parts of one packed file, for a purge after a newer file took its place.
pub fn hub_memory_file_parts_filter(file: &str) -> Result<String, NamingError> {
    validate_token(TokenKind::MemoryOwner, file)?;
    Ok(format!("ck.fleet.memfile.part.{file}.*"))
}

/// What a computer may do on the two streams beside reading them: send into the mailbox
/// under its own name, write files, delete what a stored file already contains, and take
/// its own reader away. A purge can't be narrowed to a number or a subject by a
/// permission. So every computer of the fleet may purge both.
fn hub_memory_box_grants(box_id: &BoxId) -> Vec<String> {
    vec![
        hub_memory_box_subject(box_id),
        HUB_MEMORY_FILE_SUBJECT.to_owned(),
        format!("{HUB_API_PREFIX}.STREAM.PURGE.{HUB_MEMORY_BOX_STREAM}"),
        format!("{HUB_API_PREFIX}.STREAM.PURGE.{HUB_MEMORY_FILE_STREAM}"),
        format!(
            "{HUB_API_PREFIX}.CONSUMER.DELETE.{HUB_MEMORY_BOX_STREAM}.{}",
            hub_memory_box_consumer_name(box_id)
        ),
    ]
}

/// The fixed names that this computer uses on a shared hub stream. Each one
/// carries the computer's own ID.
fn hub_consumer_names(box_id: &BoxId, stream: &str) -> Vec<String> {
    match stream {
        HUB_ROOMS_STREAM => vec![
            hub_rooms_consumer_name(box_id),
            hub_rooms_repair_consumer_name(box_id),
        ],
        HUB_PLEXUS_EVENTS_STREAM => vec![hub_plexus_events_consumer_name(box_id)],
        HUB_MEMORY_BOX_STREAM => vec![hub_memory_box_consumer_name(box_id)],
        _ => Vec::new(),
    }
}

/// Let a computer make and look at readers of a shared hub stream, but never
/// under another computer's name: the same request that makes a reader changes
/// one that exists, for example so that it ends or pauses.
///
/// The bare subject makes a reader whose name the hub picks. Nobody else can
/// learn that name. A named one is made on a subject with its name and, if it
/// has one, its filter behind that.
fn hub_consumer_grants(box_id: &BoxId, stream: &str) -> Vec<String> {
    let mut subjects = vec![
        format!("{HUB_API_PREFIX}.CONSUMER.CREATE.{stream}"),
        format!("{HUB_API_PREFIX}.CONSUMER.INFO.{stream}.>"),
    ];
    subjects.extend(
        hub_consumer_names(box_id, stream)
            .into_iter()
            .flat_map(|name| {
                let subject = format!("{HUB_API_PREFIX}.CONSUMER.CREATE.{stream}.{name}");
                [format!("{subject}.>"), subject]
            }),
    );
    subjects
}

/// Let a computer confirm messages of its own readers on a shared hub stream.
/// Whoever confirms in another reader's name makes it miss them. On a stream
/// without fixed names, a reader's name is known only to the one who made it.
///
/// This is NATS' first form of these subjects, which every other grant here
/// uses, too. Its second one (`js_ack_fc_v2`, off by default) begins with the domain and
/// the account. Don't add it with `*` in their place: such a grant would also
/// cover a confirmation of the first form for any reader.
fn hub_ack_grants(box_id: &BoxId, stream: &str) -> Vec<String> {
    match hub_consumer_names(box_id, stream) {
        names if names.is_empty() => vec![format!("$JS.ACK.{stream}.>")],
        names => names
            .iter()
            .map(|name| format!("$JS.ACK.{stream}.{name}.>"))
            .collect(),
    }
}

fn hub_rooms_consumer_delete_grants(box_id: &BoxId) -> [String; 2] {
    [
        hub_rooms_consumer_name(box_id),
        hub_rooms_repair_consumer_name(box_id),
    ]
    .map(|name| format!("{HUB_API_PREFIX}.CONSUMER.DELETE.{HUB_ROOMS_STREAM}.{name}"))
}

/// Address a shared memory on the hub rather than on an individual computer.
/// Project memories and primers use a project ID, workspace memories use a
/// workspace ID, agent memories use the owning agent's durable ID, and global
/// memories and observations use `all`.
pub fn hub_memory_subject(kind: &str, owner: &str) -> Result<String, NamingError> {
    validate_token(TokenKind::MemoryKind, kind)?;
    validate_token(TokenKind::MemoryOwner, owner)?;
    if matches!(kind, MEMORY_KIND_GLOBAL | MEMORY_KIND_OBSERVATION) && owner != "all" {
        return Err(NamingError::new(
            TokenKind::MemoryOwner,
            owner,
            "global and observation memories require owner all",
        ));
    }
    Ok(format!("ck.fleet.memory.{kind}.{owner}"))
}

/// Sealed outbound frames live in the federation account, never the box account.
pub fn fedout_stream() -> StreamSpec {
    crate::limits::handoff_stream(
        StreamKind::Fedout,
        FEDOUT_STREAM.to_owned(),
        FEDOUT_SUBJECT.to_owned(),
    )
}

pub fn deliver_prefix(box_id: &BoxId) -> String {
    format!("ckdel.{box_id}")
}

/// Each module's inbox stays inside its own deliver-subject export.
pub fn module_deliver_prefix(box_id: &BoxId, module: &str) -> Result<String, NamingError> {
    validate_token(TokenKind::ModuleId, module)?;
    Ok(format!("{}.{module}", deliver_prefix(box_id)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum HubKind {
    SelfHosted,
    Hosted,
}

/// A hub-only stream, with the settings absent from the local stream model.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct HubStreamSpec {
    pub stream: StreamSpec,
    /// `None` leaves replication to the server default.
    pub replicas: Option<usize>,
    pub allow_rollup_hdrs: bool,
    pub allow_direct: bool,
    pub deny_delete: bool,
    /// Refuse a message for a subject that has reached `max_msgs_per_subject`,
    /// instead of replacing the older one. With one message per subject, a key
    /// can be written once and then never changed, not even by a delete marker.
    pub discard_new_per_subject: bool,
}

impl HubStreamSpec {
    pub fn new(mut stream: StreamSpec) -> Self {
        stream.max_consumers = Some(HUB_MAX_CONSUMERS);
        Self {
            stream,
            replicas: None,
            allow_rollup_hdrs: false,
            allow_direct: false,
            deny_delete: false,
            discard_new_per_subject: false,
        }
    }
}

/// The KV configuration and its backing stream describe the same bounds.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct KvBucketSpec {
    pub bucket: String,
    pub history: i64,
    pub backing_stream: HubStreamSpec,
}

impl KvBucketSpec {
    pub fn new(bucket: String, history: i64, backing_stream: HubStreamSpec) -> Self {
        Self {
            bucket,
            history,
            backing_stream,
        }
    }
}

pub fn hub_inbox_stream(box_id: &BoxId, hub_name: &HubName) -> HubStreamSpec {
    let subjects = FEDERATED_FAMILIES
        .iter()
        .map(|family| format!("ck.{box_id}.{family}.>"))
        .collect();
    let mut stream = StreamSpec::new(
        StreamKind::HubInbox,
        hub_inbox_stream_name(box_id, hub_name),
        subjects,
    );
    stream.max_age = HOUR * 24 * 7;
    stream.discard = DiscardPolicy::New;
    HubStreamSpec::new(stream)
}

pub fn hub_idlog_stream() -> HubStreamSpec {
    // A reader may resume from sequence 1, so neither age nor size may evict the log.
    // Discard new: when the account's storage quota is full, refuse the append and
    // keep every stored entry, rather than dropping the oldest one.
    let mut stream = StreamSpec::new(
        StreamKind::HubIdlog,
        HUB_IDLOG_STREAM.to_owned(),
        vec![IDLOG_SUBJECT.to_owned()],
    );
    stream.discard = DiscardPolicy::New;
    let mut spec = HubStreamSpec::new(stream);
    spec.allow_direct = true;
    spec
}

pub fn hub_rooms_stream() -> HubStreamSpec {
    let mut stream = StreamSpec::new(
        StreamKind::HubRooms,
        HUB_ROOMS_STREAM.to_owned(),
        vec![HUB_ROOMS_SUBJECT.to_owned()],
    );
    stream.max_msgs_per_subject = Some(100_000);
    stream.max_message_size = Some(256 * 1024);
    let mut spec = HubStreamSpec::new(stream);
    spec.allow_direct = true;
    spec
}

pub fn hub_memory_stream() -> HubStreamSpec {
    let mut stream = StreamSpec::new(
        StreamKind::HubMemory,
        HUB_MEMORY_STREAM.to_owned(),
        vec![HUB_MEMORY_SUBJECT.to_owned()],
    );
    // New computers replay from the start, so refuse new writes rather than evict history.
    stream.discard = DiscardPolicy::New;
    stream.max_bytes = GIB;
    stream.max_message_size = Some(64 * 1024);
    let mut spec = HubStreamSpec::new(stream);
    spec.allow_direct = true;
    spec
}

/// The small stores for shared memories, which take the place of [`hub_memory_stream`].
///
/// They aren't in [`hub_streams`], because their presence is a signal: a computer that
/// sees the mailbox stops using `HUB_MEMORY`. A new hub makes them instead of
/// `HUB_MEMORY`. An existing hub makes them in one step with sealing `HUB_MEMORY`.
///
/// The mailbox keeps a change until a packed file contains it, and then a computer purges
/// it. Both refuse a message when they're full: a computer then waits or
/// packs, and nothing is dropped that somebody hasn't read.
pub fn hub_memory_box_streams() -> [HubStreamSpec; 2] {
    let mut mailbox = StreamSpec::new(
        StreamKind::HubMemoryBox,
        HUB_MEMORY_BOX_STREAM.to_owned(),
        vec![HUB_MEMORY_BOX_SUBJECT.to_owned()],
    );
    mailbox.max_bytes = HUB_MEMORY_BOX_MAX_BYTES;
    mailbox.max_message_size = Some(HUB_MEMORY_BOX_MAX_MESSAGE_SIZE);
    let mut file = StreamSpec::new(
        StreamKind::HubMemoryFile,
        HUB_MEMORY_FILE_STREAM.to_owned(),
        vec![HUB_MEMORY_FILE_SUBJECT.to_owned()],
    );
    file.max_bytes = HUB_MEMORY_FILE_MAX_BYTES;
    file.max_message_size = Some(HUB_MEMORY_FILE_MAX_MESSAGE_SIZE);
    // A new head takes the old one's place, also in a full stream if it isn't larger.
    file.max_msgs_per_subject = Some(1);
    [mailbox, file].map(|mut stream| {
        stream.discard = DiscardPolicy::New;
        let mut spec = HubStreamSpec::new(stream);
        spec.allow_direct = true;
        spec
    })
}

/// A feed of outside-service events for Service Connections on every computer.
/// Publishers set `Nats-Msg-Id` to a key derived from the source's own ids, so
/// a repeat inside the duplicate window is acknowledged without being stored.
/// Old events expire, and the oldest are dropped once the stream reaches
/// 1 GiB: new computers do not replay it from the start. This is the stream of a
/// person's own hub; [`hosted_plexus_events_stream`] is a hosted hub's.
pub fn hub_plexus_events_stream() -> HubStreamSpec {
    let mut stream = StreamSpec::new(
        StreamKind::HubPlexusEvents,
        HUB_PLEXUS_EVENTS_STREAM.to_owned(),
        vec![HUB_PLEXUS_EVENTS_SUBJECT.to_owned()],
    );
    stream.duplicate_window = Some(HUB_PLEXUS_EVENTS_DUPLICATE_WINDOW);
    stream.max_age = HUB_PLEXUS_EVENTS_MAX_AGE;
    stream.max_message_size = Some(HUB_PLEXUS_EVENTS_MAX_MESSAGE_SIZE);
    stream.max_bytes = HUB_PLEXUS_EVENTS_MAX_BYTES;
    stream.discard = DiscardPolicy::Old;
    HubStreamSpec::new(stream)
}

/// [`hub_plexus_events_stream`] on a hosted hub: seven days and 256 MiB. A computer
/// that was off for longer misses the events before that.
pub fn hosted_plexus_events_stream() -> HubStreamSpec {
    let mut spec = hub_plexus_events_stream();
    spec.stream.max_age = HOSTED_PLEXUS_EVENTS_MAX_AGE;
    spec.stream.max_bytes = HOSTED_PLEXUS_EVENTS_MAX_BYTES;
    spec
}

pub fn residence_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvResidence,
        RESIDENCE_BUCKET,
        RESIDENCE_STREAM,
        16 * 1024,
        64 * MIB,
    )
}

/// Stores sealed shared logins under `{home}.{member}`, both canonical [`BoxId`]s.
pub fn vault_shared_logins_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvVaultSharedLogins,
        VAULT_SHARED_LOGINS_BUCKET,
        VAULT_SHARED_LOGINS_STREAM,
        VAULT_SHARED_LOGINS_MAX_MESSAGE_SIZE,
        64 * MIB,
    )
}

/// Stores each computer's active vault manifest under its canonical [`BoxId`].
pub fn vault_manifest_active_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvVaultManifestActive,
        VAULT_MANIFEST_ACTIVE_BUCKET,
        VAULT_MANIFEST_ACTIVE_STREAM,
        16 * 1024,
        16 * MIB,
    )
}

/// Stores the latest public ID of each computer's vault recovery key under its canonical [`BoxId`].
pub fn vault_recovery_key_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvVaultRecoveryKey,
        VAULT_RECOVERY_KEY_BUCKET,
        VAULT_RECOVERY_KEY_STREAM,
        4 * 1024,
        MIB,
    )
}

/// Stores vault secrets-sync items under `{box}.key` or `{box}.{recipient}`.
/// Both `box` and `recipient` are canonical [`BoxId`]s.
pub fn vault_synced_items_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvVaultSyncedItems,
        VAULT_SYNCED_ITEMS_BUCKET,
        VAULT_SYNCED_ITEMS_STREAM,
        VAULT_SYNCED_ITEMS_MAX_MESSAGE_SIZE,
        VAULT_SYNCED_ITEMS_MAX_BYTES,
    )
}

/// Stores each computer's latest spending totals under its canonical [`BoxId`],
/// so every computer can count the others' spend against shared limits.
pub fn spend_totals_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvSpendTotals,
        SPEND_TOTALS_BUCKET,
        SPEND_TOTALS_STREAM,
        64 * 1024,
        MIB,
    )
}

/// Stores signed fleet grants, revokes, and the current value of each setting.
pub fn fleet_records_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvFleetRecords,
        FLEET_RECORDS_BUCKET,
        FLEET_RECORDS_STREAM,
        128 * 1024,
        256 * MIB,
    )
}

/// Stores each computer's latest signed result under `<record id>.<box id>`.
pub fn fleet_record_results_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvFleetRecordResults,
        FLEET_RECORD_RESULTS_BUCKET,
        FLEET_RECORD_RESULTS_STREAM,
        8 * 1024,
        64 * MIB,
    )
}

/// Stores Service Connections' watch list and cursors, one record per watch.
/// Any computer's Service Connections may read and write every record.
pub fn plexus_watches_bucket(hub: HubKind) -> KvBucketSpec {
    hub_kv_bucket(
        hub,
        StreamKind::KvPlexusWatches,
        PLEXUS_WATCHES_BUCKET,
        PLEXUS_WATCHES_STREAM,
        64 * 1024,
        64 * MIB,
    )
}

fn hub_kv_bucket(
    hub: HubKind,
    kind: StreamKind,
    bucket: &str,
    stream: &str,
    max_message_size: i32,
    max_bytes: u64,
) -> KvBucketSpec {
    let mut stream = StreamSpec::new(kind, stream.to_owned(), vec![format!("$KV.{bucket}.>")]);
    stream.max_msgs_per_subject = Some(1);
    stream.max_message_size = Some(max_message_size);
    stream.max_bytes = max_bytes;
    stream.discard = DiscardPolicy::New;
    let mut backing_stream = HubStreamSpec::new(stream);
    // Leave rollup off by default: a stream-wide rollup would let a writer
    // remove records outside its own key prefix.
    backing_stream.allow_direct = true;
    backing_stream.deny_delete = true;
    backing_stream.replicas = Some(match hub {
        HubKind::SelfHosted => 1,
        HubKind::Hosted => 3,
    });
    KvBucketSpec::new(bucket.to_owned(), 1, backing_stream)
}

/// Remembers for good which chats were deleted, so that a computer that wasn't
/// reachable then can't bring one back later. It has two kinds of keys, both
/// with an empty value:
///
/// - `d.<id>`: this chat was deleted. Any computer may write it.
/// - `s.<box id>`: that computer has put every deletion it knows into this hub.
///   Only the computer itself may write it.
///
/// The server refuses a second message for a key, also a delete marker. A new
/// hub starts empty and each computer fills it from its own store, so a missing
/// `d.` key means something only once every computer's `s.` key is there.
pub fn engram_deletions_bucket(hub: HubKind) -> KvBucketSpec {
    let mut bucket = hub_kv_bucket(
        hub,
        StreamKind::KvEngramDeletions,
        ENGRAM_DELETIONS_BUCKET,
        ENGRAM_DELETIONS_STREAM,
        1024,
        64 * MIB,
    );
    bucket.backing_stream.discard_new_per_subject = true;
    bucket
}

/// The keys of [`engram_deletions_bucket`] that one computer may write.
fn engram_deletion_subjects(box_id: &BoxId) -> [String; 2] {
    [
        format!("{HUB_API_PREFIX}.$KV.{ENGRAM_DELETIONS_BUCKET}.d.*"),
        format!("{HUB_API_PREFIX}.$KV.{ENGRAM_DELETIONS_BUCKET}.s.{box_id}"),
    ]
}

pub fn cuts_object_store() -> HubStreamSpec {
    let mut stream = StreamSpec::new(
        StreamKind::ObjCuts,
        CUTS_STREAM.to_owned(),
        vec![
            format!("$O.{CUTS_BUCKET}.C.>"),
            format!("$O.{CUTS_BUCKET}.M.>"),
        ],
    );
    stream.max_bytes = 4 * GIB;
    stream.max_age = HOUR * 24 * 7;
    stream.discard = DiscardPolicy::New;
    let mut spec = HubStreamSpec::new(stream);
    // Rollup stays off, as for the buckets: each file is written once.
    spec.allow_direct = true;
    spec
}

/// Provision these only on a hub, never on the machine's local server.
pub fn hub_streams(box_id: &BoxId, hub_name: &HubName, hub: HubKind) -> Vec<HubStreamSpec> {
    vec![
        hub_inbox_stream(box_id, hub_name),
        hub_idlog_stream(),
        hub_rooms_stream(),
        hub_memory_stream(),
        residence_bucket(hub).backing_stream,
        cuts_object_store(),
        vault_shared_logins_bucket(hub).backing_stream,
        vault_manifest_active_bucket(hub).backing_stream,
        vault_recovery_key_bucket(hub).backing_stream,
        vault_synced_items_bucket(hub).backing_stream,
        spend_totals_bucket(hub).backing_stream,
        fleet_records_bucket(hub).backing_stream,
        fleet_record_results_bucket(hub).backing_stream,
        match hub {
            HubKind::SelfHosted => hub_plexus_events_stream(),
            HubKind::Hosted => hosted_plexus_events_stream(),
        },
        plexus_watches_bucket(hub).backing_stream,
        engram_deletions_bucket(hub).backing_stream,
    ]
}

/// Allow-only subjects, in a fixed order shared by every hub issuer.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct LeafUserGrant {
    pub publish: Vec<String>,
    pub subscribe: Vec<String>,
}

impl LeafUserGrant {
    pub fn new(publish: Vec<String>, subscribe: Vec<String>) -> Self {
        Self { publish, subscribe }
    }
}

/// Grants inbox operations only on the issuing hub's per-machine stream.
pub fn leaf_user_grant(box_id: &BoxId, hub_name: &HubName) -> LeafUserGrant {
    let mut publish: Vec<String> = FEDERATED_FAMILIES
        .iter()
        .map(|family| format!("ck.*.{family}.>"))
        .collect();
    publish.extend(["$JS.FC.>", "_INBOX.>"].map(str::to_owned));
    let inbox = hub_inbox_stream_name(box_id, hub_name);
    publish.push(format!("$JS.ACK.{inbox}.>"));
    for stream in [
        HUB_MEMORY_STREAM,
        HUB_MEMORY_BOX_STREAM,
        HUB_ROOMS_STREAM,
        HUB_PLEXUS_EVENTS_STREAM,
    ] {
        publish.extend(hub_ack_grants(box_id, stream));
    }
    // Sources create an unnamed consumer on the bare subject, not its `.>` form.
    for suffix in [
        format!("CONSUMER.CREATE.{inbox}"),
        format!("CONSUMER.CREATE.{inbox}.>"),
        format!("CONSUMER.INFO.{inbox}.>"),
        format!("CONSUMER.DELETE.{inbox}.>"),
        format!("STREAM.INFO.{inbox}"),
        format!("STREAM.PURGE.{inbox}"),
    ] {
        publish.push(format!("{HUB_API_PREFIX}.{suffix}"));
    }
    publish.extend([
        format!("{HUB_API_PREFIX}.$KV.{RESIDENCE_BUCKET}.>"),
        // Vault writes must stay under the leaf's own box ID.
        format!("{HUB_API_PREFIX}.$KV.{VAULT_SHARED_LOGINS_BUCKET}.{box_id}.>"),
        format!("{HUB_API_PREFIX}.$KV.{VAULT_MANIFEST_ACTIVE_BUCKET}.{box_id}"),
        format!("{HUB_API_PREFIX}.$KV.{VAULT_RECOVERY_KEY_BUCKET}.{box_id}"),
        format!("{HUB_API_PREFIX}.$KV.{VAULT_SYNCED_ITEMS_BUCKET}.{box_id}.*"),
        format!("{HUB_API_PREFIX}.$KV.{SPEND_TOTALS_BUCKET}.{box_id}"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.grant.*"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.revoke.*"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.deny.*"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.lift.*"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.setting.*"),
        format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORD_RESULTS_BUCKET}.*.{box_id}"),
        format!("{HUB_API_PREFIX}.$KV.{PLEXUS_WATCHES_BUCKET}.>"),
        IDLOG_SUBJECT.to_owned(),
        HUB_ROOMS_SUBJECT.to_owned(),
        HUB_MEMORY_SUBJECT.to_owned(),
        HUB_PLEXUS_EVENTS_SUBJECT.to_owned(),
    ]);
    publish.extend(hub_file_subjects(box_id));
    publish.extend(engram_deletion_subjects(box_id));
    publish.extend(hub_memory_box_grants(box_id));
    for stream in [
        HUB_IDLOG_STREAM,
        HUB_ROOMS_STREAM,
        HUB_MEMORY_STREAM,
        HUB_MEMORY_BOX_STREAM,
        HUB_MEMORY_FILE_STREAM,
        RESIDENCE_STREAM,
        CUTS_STREAM,
        VAULT_SHARED_LOGINS_STREAM,
        VAULT_MANIFEST_ACTIVE_STREAM,
        VAULT_RECOVERY_KEY_STREAM,
        VAULT_SYNCED_ITEMS_STREAM,
        SPEND_TOTALS_STREAM,
        FLEET_RECORDS_STREAM,
        FLEET_RECORD_RESULTS_STREAM,
        HUB_PLEXUS_EVENTS_STREAM,
        PLEXUS_WATCHES_STREAM,
        ENGRAM_DELETIONS_STREAM,
    ] {
        publish.push(format!("{HUB_API_PREFIX}.STREAM.INFO.{stream}"));
        // These buckets use direct gets instead of STREAM.MSG.GET, and the
        // Service Connections event stream is read only through consumers.
        if !matches!(
            stream,
            VAULT_MANIFEST_ACTIVE_STREAM
                | VAULT_RECOVERY_KEY_STREAM
                | VAULT_SYNCED_ITEMS_STREAM
                | SPEND_TOTALS_STREAM
                | FLEET_RECORDS_STREAM
                | FLEET_RECORD_RESULTS_STREAM
                | HUB_PLEXUS_EVENTS_STREAM
                | PLEXUS_WATCHES_STREAM
        ) {
            publish.push(format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{stream}"));
        }
        for suffix in [
            format!("DIRECT.GET.{stream}"),
            format!("DIRECT.GET.{stream}.>"),
        ] {
            publish.push(format!("{HUB_API_PREFIX}.{suffix}"));
        }
        // The packed files are read by subject, never through a consumer.
        if stream != HUB_MEMORY_FILE_STREAM {
            publish.extend(hub_consumer_grants(box_id, stream));
        }
        // A stream-wide delete grant cannot distinguish who owns a consumer.
        // Unnamed consumers expire after they stop being read. The two fixed
        // room consumer names are the only exceptions on shared streams.
        if stream == HUB_ROOMS_STREAM {
            publish.extend(hub_rooms_consumer_delete_grants(box_id));
        }
    }
    LeafUserGrant::new(
        publish,
        vec![
            format!("ck.{box_id}.>"),
            "_INBOX.>".to_owned(),
            format!("{}.>", deliver_prefix(box_id)),
            "$JS.FC.>".to_owned(),
            "$JSC.R.>".to_owned(),
        ],
    )
}

/// Ordered permissions for a module's hub-only user in the federation account.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct HubUserGrant {
    pub publish: Vec<String>,
    pub subscribe: Vec<String>,
    /// Explicit denies to attach alongside both allow lists.
    pub denies: Vec<DenyEntry>,
}

impl HubUserGrant {
    pub fn new(publish: Vec<String>, subscribe: Vec<String>, denies: Vec<DenyEntry>) -> Self {
        Self {
            publish,
            subscribe,
            denies,
        }
    }
}

/// Limit a module to its shared hub streams and its own delivery and reply subjects.
/// Use the module ID verified by the daemon, not one supplied in a credential request.
pub fn hub_module_grant(box_id: &BoxId, module_id: &str) -> Option<HubUserGrant> {
    let (streams, extra_publish): (&[&str], _) = match module_id {
        HUB_MEMORY_MODULE => (
            &[
                HUB_MEMORY_STREAM,
                HUB_MEMORY_BOX_STREAM,
                HUB_MEMORY_FILE_STREAM,
            ],
            [
                HUB_MEMORY_SUBJECT.to_owned(),
                format!("$JS.FC.{HUB_MEMORY_STREAM}.*.*"),
                format!("$JS.FC.{HUB_MEMORY_BOX_STREAM}.*.*"),
                // Read the head from the leader before a replacement: a direct get
                // can come from a replica that lags behind.
                format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{HUB_MEMORY_BOX_STREAM}"),
                format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{HUB_MEMORY_FILE_STREAM}"),
            ]
            .into_iter()
            .chain(hub_ack_grants(box_id, HUB_MEMORY_STREAM))
            .chain(hub_ack_grants(box_id, HUB_MEMORY_BOX_STREAM))
            .chain(hub_memory_box_grants(box_id))
            .collect(),
        ),
        HUB_ROOMS_MODULE => (
            &[HUB_ROOMS_STREAM],
            [
                HUB_ROOMS_SUBJECT.to_owned(),
                format!("$JS.FC.{HUB_ROOMS_STREAM}.*.*"),
            ]
            .into_iter()
            .chain(hub_ack_grants(box_id, HUB_ROOMS_STREAM))
            .chain(hub_rooms_consumer_delete_grants(box_id))
            .collect(),
        ),
        HUB_IDLOG_MODULE => (
            &[HUB_IDLOG_STREAM, RESIDENCE_STREAM],
            vec![
                IDLOG_SUBJECT.to_owned(),
                format!("{HUB_API_PREFIX}.$KV.{RESIDENCE_BUCKET}.>"),
                // Read the residence epoch from the leader before sealed writes:
                // a direct get can return a stale epoch from a lagging replica.
                format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{RESIDENCE_STREAM}"),
                format!("$JS.FC.{HUB_IDLOG_STREAM}.*.*"),
                format!("$JS.FC.{RESIDENCE_STREAM}.*.*"),
            ],
        ),
        HUB_CUTS_MODULE => (
            &[CUTS_STREAM, ENGRAM_DELETIONS_STREAM],
            hub_file_subjects(box_id)
                .into_iter()
                .chain(engram_deletion_subjects(box_id))
                .chain([
                    format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{CUTS_STREAM}"),
                    format!("$JS.FC.{CUTS_STREAM}.*.*"),
                    // Before it hands out an old part of a chat, Backup and Restore
                    // asks whether the chat was deleted. That question goes to the
                    // leader: a direct get can come from a replica that lags behind.
                    format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{ENGRAM_DELETIONS_STREAM}"),
                    format!("$JS.FC.{ENGRAM_DELETIONS_STREAM}.*.*"),
                ])
                .collect(),
        ),
        HUB_VAULT_MODULE => (
            &[
                VAULT_SHARED_LOGINS_STREAM,
                VAULT_MANIFEST_ACTIVE_STREAM,
                VAULT_RECOVERY_KEY_STREAM,
                VAULT_SYNCED_ITEMS_STREAM,
            ],
            vec![
                format!("{HUB_API_PREFIX}.$KV.{VAULT_SHARED_LOGINS_BUCKET}.{box_id}.>"),
                format!("{HUB_API_PREFIX}.$KV.{VAULT_MANIFEST_ACTIVE_BUCKET}.{box_id}"),
                format!("{HUB_API_PREFIX}.$KV.{VAULT_RECOVERY_KEY_BUCKET}.{box_id}"),
                format!("{HUB_API_PREFIX}.$KV.{VAULT_SYNCED_ITEMS_BUCKET}.{box_id}.*"),
                format!("{HUB_API_PREFIX}.STREAM.MSG.GET.{VAULT_SHARED_LOGINS_STREAM}"),
                format!("$JS.FC.{VAULT_SHARED_LOGINS_STREAM}.*.*"),
                format!("$JS.FC.{VAULT_MANIFEST_ACTIVE_STREAM}.*.*"),
                format!("$JS.FC.{VAULT_RECOVERY_KEY_STREAM}.*.*"),
                format!("$JS.FC.{VAULT_SYNCED_ITEMS_STREAM}.*.*"),
            ],
        ),
        HUB_MANIFEST_READER_MODULE => (
            &[
                VAULT_MANIFEST_ACTIVE_STREAM,
                HUB_PLEXUS_EVENTS_STREAM,
                PLEXUS_WATCHES_STREAM,
            ],
            [
                format!("$JS.FC.{VAULT_MANIFEST_ACTIVE_STREAM}.*.*"),
                HUB_PLEXUS_EVENTS_SUBJECT.to_owned(),
                format!("$JS.FC.{HUB_PLEXUS_EVENTS_STREAM}.*.*"),
                // Put, delete and compare-and-set update all publish to the
                // key subject; the expected-revision header makes an update
                // conditional. Every computer shares every watch record.
                format!("{HUB_API_PREFIX}.$KV.{PLEXUS_WATCHES_BUCKET}.>"),
                format!("$JS.FC.{PLEXUS_WATCHES_STREAM}.*.*"),
            ]
            .into_iter()
            .chain(hub_ack_grants(box_id, HUB_PLEXUS_EVENTS_STREAM))
            .collect(),
        ),
        HUB_SPEND_MODULE => (
            &[SPEND_TOTALS_STREAM],
            vec![
                format!("{HUB_API_PREFIX}.$KV.{SPEND_TOTALS_BUCKET}.{box_id}"),
                format!("$JS.FC.{SPEND_TOTALS_STREAM}.*.*"),
            ],
        ),
        // KV create and update publish to the same $KV key subject as put;
        // expected-sequence headers (not subject grants) make them conditional.
        HUB_FLEET_CARRIER_MODULE => (
            &[FLEET_RECORDS_STREAM, FLEET_RECORD_RESULTS_STREAM],
            vec![
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.grant.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.revoke.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.deny.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.lift.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.setting.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORD_RESULTS_BUCKET}.*.{box_id}"),
                format!("$JS.FC.{FLEET_RECORDS_STREAM}.*.*"),
                format!("$JS.FC.{FLEET_RECORD_RESULTS_STREAM}.*.*"),
            ],
        ),
        HUB_FLEET_OUTBOX_MODULE => (
            &[FLEET_RECORDS_STREAM, FLEET_RECORD_RESULTS_STREAM],
            vec![
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.grant.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.lift.*"),
                format!("{HUB_API_PREFIX}.$KV.{FLEET_RECORDS_BUCKET}.setting.*"),
            ],
        ),
        _ => return None,
    };
    let mut publish = Vec::new();
    for stream in streams {
        // `>` requires a trailing token, so direct gets and consumer creation need bare forms too.
        publish.extend([
            format!("{HUB_API_PREFIX}.STREAM.INFO.{stream}"),
            format!("{HUB_API_PREFIX}.DIRECT.GET.{stream}"),
            format!("{HUB_API_PREFIX}.DIRECT.GET.{stream}.>"),
        ]);
        if module_id != HUB_FLEET_OUTBOX_MODULE && *stream != HUB_MEMORY_FILE_STREAM {
            // A stream-wide delete grant cannot distinguish who owns a consumer.
            // Unnamed consumers expire after they stop being read. Only the room
            // reader gets exact delete grants for its two fixed consumer names.
            publish.extend(hub_consumer_grants(box_id, stream));
        }
    }
    publish.extend(extra_publish);

    let inbox_prefix = module_deliver_prefix(box_id, module_id).ok()?;
    let denies = [Operation::Publish, Operation::Subscribe]
        .into_iter()
        .flat_map(|operation| {
            ["fedlocal.>", FEDOUT_SUBJECT, "fedsend.>"]
                .map(|subject| DenyEntry::new(operation, subject.to_owned()))
        })
        .collect();
    Some(HubUserGrant::new(
        publish,
        vec![format!("{inbox_prefix}.>")],
        denies,
    ))
}

#[cfg(test)]
mod tests {
    use crate::limits::{subject_filter_is_subset, subject_filters_overlap};

    use super::*;

    const SAMPLE_BOX: &str = "0123456789abcdef0123456789abcdef";
    const OTHER_BOX: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn federation_leaf_grant_covers_every_hub_module_grant() {
        let hub_name = HubName::parse("0f1e2d3c4b5a6978").unwrap();
        for id in [SAMPLE_BOX, OTHER_BOX] {
            let box_id = BoxId::parse(id).unwrap();
            let leaf = leaf_user_grant(&box_id, &hub_name);
            for module in HUB_MODULES {
                let grant = hub_module_grant(&box_id, module).unwrap();
                for (operation, module_allows, leaf_allows) in [
                    (Operation::Publish, &grant.publish, &leaf.publish),
                    (Operation::Subscribe, &grant.subscribe, &leaf.subscribe),
                ] {
                    for subject in module_allows {
                        assert!(
                            leaf_allows
                                .iter()
                                .any(|allow| subject_filter_is_subset(subject, allow).unwrap()),
                            "leaf for {box_id} does not allow {module} to {} {subject}",
                            operation.as_str(),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn federation_hub_consumer_deletion_is_limited_to_owned_consumers() {
        const ROOM_DELETES: [&str; 2] = [
            "$JS.hub.API.CONSUMER.DELETE.HUB_ROOMS.rooms_0123456789abcdef0123456789abcdef",
            "$JS.hub.API.CONSUMER.DELETE.HUB_ROOMS.rooms_0123456789abcdef0123456789abcdef_repair",
        ];
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let hub_name = HubName::parse("0f1e2d3c4b5a6978").unwrap();
        let inbox = hub_inbox_stream_name(&box_id, &hub_name);
        let leaf = leaf_user_grant(&box_id, &hub_name);
        let inbox_delete = format!("$JS.hub.API.CONSUMER.DELETE.{inbox}.*");
        assert!(
            leaf.publish
                .iter()
                .any(|allow| subject_filter_is_subset(&inbox_delete, allow).unwrap()),
            "the leaf cannot delete consumers on its own inbox {inbox}"
        );

        let grants = std::iter::once(("leaf", leaf.publish)).chain(
            HUB_MODULES
                .into_iter()
                .map(|module| (module, hub_module_grant(&box_id, module).unwrap().publish)),
        );
        let streams = hub_streams(&box_id, &hub_name, HubKind::SelfHosted);
        for (reader, publish) in grants {
            let room_deletes: &[_] = if matches!(reader, "leaf" | "prefrontal") {
                &ROOM_DELETES
            } else {
                &[]
            };
            for &subject in room_deletes {
                assert!(
                    publish.iter().any(|allow| allow.as_str() == subject),
                    "{reader}: missing {subject}"
                );
            }
            // Reject every overlapping allow except the exact room grants, so
            // neither foreign box IDs nor wildcard grants can slip through.
            for spec in streams.iter().filter(|spec| spec.stream.name != inbox) {
                let delete = format!("$JS.hub.API.CONSUMER.DELETE.{}.>", spec.stream.name);
                for allow in &publish {
                    assert!(
                        !subject_filters_overlap(allow, &delete).unwrap()
                            || room_deletes.contains(&allow.as_str()),
                        "{reader}: {allow} overlaps {delete}"
                    );
                }
            }
        }
    }

    #[test]
    fn federation_hub_module_grants_overlap_only_on_shared_subjects() {
        // The two manifest readers share read APIs and flow control, not KV writes or inboxes.
        let shared = [
            "$JS.hub.API.STREAM.INFO.KV_vault-manifest-active",
            "$JS.hub.API.DIRECT.GET.KV_vault-manifest-active",
            "$JS.hub.API.DIRECT.GET.KV_vault-manifest-active.>",
            "$JS.hub.API.CONSUMER.CREATE.KV_vault-manifest-active",
            "$JS.hub.API.CONSUMER.INFO.KV_vault-manifest-active.>",
            "$JS.FC.KV_vault-manifest-active.*.*",
        ];
        // The fleet carrier and outbox both read both buckets and write grants, lifts and settings.
        let fleet_shared = [
            "$JS.hub.API.STREAM.INFO.KV_fleet-records",
            "$JS.hub.API.DIRECT.GET.KV_fleet-records",
            "$JS.hub.API.DIRECT.GET.KV_fleet-records.>",
            "$JS.hub.API.STREAM.INFO.KV_fleet-record-results",
            "$JS.hub.API.DIRECT.GET.KV_fleet-record-results",
            "$JS.hub.API.DIRECT.GET.KV_fleet-record-results.>",
            "$JS.hub.API.$KV.fleet-records.grant.*",
            "$JS.hub.API.$KV.fleet-records.setting.*",
            "$JS.hub.API.$KV.fleet-records.lift.*",
        ];
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let grants = HUB_MODULES.map(|module| (module, hub_module_grant(&box_id, module).unwrap()));
        for (i, (module, grant)) in grants.iter().enumerate() {
            for subject in grant.publish.iter().chain(&grant.subscribe) {
                for (other, foreign) in &grants[i + 1..] {
                    for foreign_subject in foreign.publish.iter().chain(&foreign.subscribe) {
                        if subject == foreign_subject
                            && (([*module, *other]
                                == [HUB_VAULT_MODULE, HUB_MANIFEST_READER_MODULE]
                                && shared.contains(&subject.as_str()))
                                || ([*module, *other]
                                    == [HUB_FLEET_CARRIER_MODULE, HUB_FLEET_OUTBOX_MODULE]
                                    && fleet_shared.contains(&subject.as_str())))
                        {
                            continue;
                        }
                        assert!(
                            !subject_filters_overlap(subject, foreign_subject).unwrap(),
                            "{module}: {subject} overlaps {other}: {foreign_subject}"
                        );
                    }
                }
                for deny in &grant.denies {
                    assert!(
                        !subject_filters_overlap(subject, &deny.subject).unwrap(),
                        "{module}: {subject} overlaps denied subject {}",
                        deny.subject
                    );
                }
            }
        }
    }

    #[test]
    fn federation_fleet_bucket_grants_limit_writes_and_watchers() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let record = "$JS.hub.API.$KV.fleet-records";
        let result = "$JS.hub.API.$KV.fleet-record-results";
        for module in HUB_MODULES {
            let grant = hub_module_grant(&box_id, module).unwrap();
            let carrier = module == HUB_FLEET_CARRIER_MODULE;
            let outbox = module == HUB_FLEET_OUTBOX_MODULE;
            let check = |subject: &str, expected| {
                assert_eq!(
                    grant
                        .publish
                        .iter()
                        .any(|allow| subject_filters_overlap(allow, subject).unwrap()),
                    expected,
                    "{module}: {subject}"
                );
            };
            for prefix in ["grant", "revoke", "deny", "lift", "setting"] {
                check(
                    &format!("{record}.{prefix}.{OTHER_BOX}"),
                    carrier || (outbox && !matches!(prefix, "revoke" | "deny")),
                );
                check(&format!("{record}.{prefix}.{OTHER_BOX}.extra"), false);
            }
            check(&format!("{record}.unknown.{OTHER_BOX}"), false);
            check(&format!("{result}.{OTHER_BOX}.{box_id}"), carrier);
            check(&format!("{result}.{box_id}.{OTHER_BOX}"), false);
            check(&format!("{result}.{box_id}"), false);
            check(&format!("{result}.{OTHER_BOX}.{box_id}.extra"), false);
            for (bucket, key) in [
                ("fleet-records", format!("revoke.{OTHER_BOX}")),
                ("fleet-record-results", format!("{SAMPLE_BOX}.{OTHER_BOX}")),
            ] {
                let stream = format!("KV_{bucket}");
                check(
                    &format!("$JS.hub.API.STREAM.INFO.{stream}"),
                    carrier || outbox,
                );
                check(
                    &format!("$JS.hub.API.DIRECT.GET.{stream}"),
                    carrier || outbox,
                );
                check(
                    &format!("$JS.hub.API.DIRECT.GET.{stream}.$KV.{bucket}.{key}"),
                    carrier || outbox,
                );
                check(&format!("$JS.hub.API.CONSUMER.CREATE.{stream}"), carrier);
                // The hub picks the names of readers here.
                check(
                    &format!("$JS.hub.API.CONSUMER.CREATE.{stream}.watch.$KV.{bucket}.{key}"),
                    false,
                );
                check(&format!("$JS.FC.{stream}.watch.reply"), carrier);
                for api in ["STREAM.MSG.GET", "STREAM.MSG.DELETE", "STREAM.PURGE"] {
                    check(&format!("$JS.hub.API.{api}.{stream}"), false);
                }
            }
        }
    }

    #[test]
    fn federation_vault_grant_can_put_or_delete_only_its_own_box_keys() {
        for (home, foreign) in [(SAMPLE_BOX, OTHER_BOX), (OTHER_BOX, SAMPLE_BOX)] {
            let box_id = BoxId::parse(home).unwrap();
            let grant = hub_module_grant(&box_id, HUB_VAULT_MODULE).unwrap();
            let may_publish = |subject: &str| {
                grant
                    .publish
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap())
            };
            // A put and a delete marker publish to the same key subject.
            let bucket = "$JS.hub.API.$KV.vault-shared-logins";
            let own_key = format!("{bucket}.{home}.{foreign}");
            assert!(may_publish(&own_key), "missing write to {own_key}");
            for subject in [
                format!("{bucket}.{foreign}.{home}"),
                format!("{bucket}.{home}"),
                "$KV.vault-shared-logins.>".to_owned(),
            ] {
                assert!(!may_publish(&subject), "unexpected write to {subject}");
            }
            for bucket in ["vault-manifest-active", "vault-recovery-key"] {
                let prefix = format!("$JS.hub.API.$KV.{bucket}");
                let own_key = format!("{prefix}.{home}");
                assert!(may_publish(&own_key), "missing write to {own_key}");
                for subject in [
                    format!("{prefix}.{foreign}"),
                    format!("{own_key}.extra"),
                    format!("$KV.{bucket}.{home}"),
                ] {
                    assert!(!may_publish(&subject), "unexpected write to {subject}");
                }
            }
            let prefix = "$JS.hub.API.$KV.vault-synced-items";
            for subject in [
                format!("{prefix}.{home}.key"),
                format!("{prefix}.{home}.{foreign}"),
            ] {
                assert!(may_publish(&subject), "missing write to {subject}");
            }
            for subject in [
                format!("{prefix}.{foreign}.key"),
                format!("{prefix}.{foreign}.{home}"),
                format!("{prefix}.{home}"),
                format!("{prefix}.{home}.{foreign}.extra"),
                format!("$KV.vault-synced-items.{home}.key"),
            ] {
                assert!(!may_publish(&subject), "unexpected write to {subject}");
            }
            for invalid_box in [
                home[..31].to_owned(),
                format!("{home}0"),
                home.to_uppercase(),
            ] {
                assert_eq!(BoxId::parse(&invalid_box), Err(InvalidBoxId));
                let subject = format!("{prefix}.{invalid_box}.key");
                assert!(!may_publish(&subject), "unexpected write to {subject}");
            }
            assert!(!may_publish(
                "$JS.hub.API.STREAM.PURGE.KV_vault-shared-logins"
            ));
        }
    }

    #[test]
    fn federation_only_vault_modules_can_read_shared_logins() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let key = format!("$KV.vault-shared-logins.{SAMPLE_BOX}.{OTHER_BOX}");
        let read_subjects = [
            "$JS.hub.API.STREAM.MSG.GET.KV_vault-shared-logins".to_owned(),
            "$JS.hub.API.DIRECT.GET.KV_vault-shared-logins".to_owned(),
            format!("$JS.hub.API.DIRECT.GET.KV_vault-shared-logins.{key}"),
            "$JS.hub.API.CONSUMER.CREATE.KV_vault-shared-logins".to_owned(),
        ];
        for module in HUB_MODULES {
            let grant = hub_module_grant(&box_id, module).unwrap();
            for subject in &read_subjects {
                let allowed = grant
                    .publish
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap());
                assert_eq!(allowed, module == HUB_VAULT_MODULE, "{module}: {subject}");
            }
            if module != HUB_VAULT_MODULE {
                for allow in &grant.subscribe {
                    assert!(
                        !subject_filters_overlap(allow, "$KV.vault-shared-logins.>").unwrap(),
                        "{module}: unexpected shared-login subscription {allow}"
                    );
                }
            }
        }
    }

    #[test]
    fn federation_only_vault_module_can_access_recovery_key_ids() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let read_foreign = format!(
            "$JS.hub.API.DIRECT.GET.KV_vault-recovery-key.$KV.vault-recovery-key.{OTHER_BOX}"
        );
        let own_key = format!("$JS.hub.API.$KV.vault-recovery-key.{box_id}");
        for module in HUB_MODULES {
            let grant = hub_module_grant(&box_id, module).unwrap();
            let may_publish = |subject| {
                grant
                    .publish
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap())
            };
            for subject in [
                read_foreign.as_str(),
                own_key.as_str(),
                "$JS.hub.API.STREAM.INFO.KV_vault-recovery-key",
                "$JS.hub.API.CONSUMER.CREATE.KV_vault-recovery-key",
                "$JS.FC.KV_vault-recovery-key.watch.reply",
            ] {
                assert_eq!(
                    may_publish(subject),
                    module == HUB_VAULT_MODULE,
                    "{module}: {subject}"
                );
            }
            assert!(
                !may_publish("$JS.hub.API.STREAM.MSG.GET.KV_vault-recovery-key"),
                "{module}"
            );
        }
    }

    #[test]
    fn federation_only_vault_module_can_access_synced_items() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let stream = "KV_vault-synced-items";
        let key = format!("$KV.vault-synced-items.{OTHER_BOX}.{box_id}");
        let read_subjects = [
            format!("$JS.hub.API.STREAM.INFO.{stream}"),
            format!("$JS.hub.API.DIRECT.GET.{stream}"),
            format!("$JS.hub.API.DIRECT.GET.{stream}.{key}"),
            format!("$JS.hub.API.CONSUMER.CREATE.{stream}"),
            format!("$JS.hub.API.CONSUMER.INFO.{stream}.watch"),
            format!("$JS.FC.{stream}.watch.reply"),
        ];
        let delivery = format!("ckdel.{box_id}.{HUB_VAULT_MODULE}.watch");
        for module in HUB_MODULES {
            let grant = hub_module_grant(&box_id, module).unwrap();
            let vault = module == HUB_VAULT_MODULE;
            let may_publish = |subject: &str| {
                grant
                    .publish
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap())
            };
            for subject in &read_subjects {
                assert_eq!(may_publish(subject), vault, "{module}: {subject}");
            }
            assert_eq!(
                may_publish("$JS.hub.API.$KV.vault-synced-items.>"),
                vault,
                "{module}: unexpected synced-items write grant"
            );
            assert!(
                !may_publish("$JS.hub.API.STREAM.MSG.GET.KV_vault-synced-items"),
                "{module}"
            );
            assert!(
                !may_publish(&format!("$JS.hub.API.CONSUMER.CREATE.{stream}.watch.{key}")),
                "{module}"
            );
            assert!(!may_publish("$KV.vault-synced-items.>"), "{module}");

            let may_subscribe = |subject: &str| {
                grant
                    .subscribe
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap())
            };
            assert_eq!(may_subscribe(&delivery), vault, "{module}: {delivery}");
            assert!(
                !may_subscribe("$KV.vault-synced-items.>"),
                "{module}: unexpected synced-items subscription"
            );
        }
    }

    #[test]
    fn federation_only_spend_module_can_access_spend_totals() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let bucket = SPEND_TOTALS_BUCKET;
        let stream = SPEND_TOTALS_STREAM;
        let read_foreign = format!("$JS.hub.API.DIRECT.GET.{stream}.$KV.{bucket}.{OTHER_BOX}");
        let own_key = format!("$JS.hub.API.$KV.{bucket}.{box_id}");
        for module in HUB_MODULES {
            let grant = hub_module_grant(&box_id, module).unwrap();
            let may_publish = |subject: &str| {
                grant
                    .publish
                    .iter()
                    .any(|allow| subject_filters_overlap(allow, subject).unwrap())
            };
            for subject in [
                read_foreign.clone(),
                own_key.clone(),
                format!("$JS.hub.API.STREAM.INFO.{stream}"),
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}"),
                format!("$JS.FC.{stream}.watch.reply"),
            ] {
                assert_eq!(
                    may_publish(&subject),
                    module == HUB_SPEND_MODULE,
                    "{module}: {subject}"
                );
            }
            for subject in [
                format!("$JS.hub.API.STREAM.MSG.GET.{stream}"),
                format!("$JS.hub.API.$KV.{bucket}.{OTHER_BOX}"),
                format!("{own_key}.extra"),
                format!("$JS.hub.API.STREAM.PURGE.{stream}"),
            ] {
                assert!(!may_publish(&subject), "{module}: {subject}");
            }
        }
        let spec = spend_totals_bucket(HubKind::SelfHosted);
        assert_eq!(spec.backing_stream.stream.max_message_size, Some(64 * 1024));
        assert_eq!(spec.backing_stream.stream.max_bytes, MIB);
        assert_eq!(spec.backing_stream.stream.max_msgs_per_subject, Some(1));
        assert!(spec.backing_stream.deny_delete && spec.backing_stream.allow_direct);
    }

    #[test]
    fn federation_manifest_reader_grant_writes_only_its_own_bucket() {
        // Service Connections reads vault manifests but must never write a vault
        // bucket or any other module's bucket; its only KV writes are to its
        // own watch bucket.
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let grant = hub_module_grant(&box_id, HUB_MANIFEST_READER_MODULE).unwrap();
        let own = format!("{HUB_API_PREFIX}.$KV.{PLEXUS_WATCHES_BUCKET}.>");
        for allow in grant.publish {
            assert!(
                !subject_filters_overlap(&allow, "$KV.>").unwrap(),
                "unexpected raw KV write permission: {allow}"
            );
            if subject_filters_overlap(&allow, "$JS.hub.API.$KV.>").unwrap() {
                assert!(
                    subject_filter_is_subset(&allow, &own).unwrap(),
                    "unexpected KV write permission: {allow}"
                );
            }
        }
    }

    #[test]
    fn deletions_are_written_by_backup_and_restore_and_the_seeded_mark_only_by_its_computer() {
        let box_id = BoxId::parse(SAMPLE_BOX).unwrap();
        let other = "f".repeat(32);
        let prefix = format!("{HUB_API_PREFIX}.$KV.{ENGRAM_DELETIONS_BUCKET}");
        let module = hub_module_grant(&box_id, HUB_CUTS_MODULE).unwrap();
        let hub = HubName::from_key_pin(&"0f".repeat(32)).unwrap();
        let leaf = leaf_user_grant(&box_id, &hub);
        for publish in [&module.publish, &leaf.publish] {
            let may = |subject: &str| {
                publish
                    .iter()
                    .any(|allow| subject_filter_is_subset(subject, allow).unwrap())
            };
            assert!(may(&format!("{prefix}.d.{}", "ab".repeat(32))));
            assert!(may(&format!("{prefix}.s.{SAMPLE_BOX}")));
            for refused in [
                format!("{prefix}.s.{other}"),
                format!("{prefix}.d.a.b"),
                format!("{prefix}.x"),
                format!("{HUB_API_PREFIX}.STREAM.PURGE.{ENGRAM_DELETIONS_STREAM}"),
                format!("{HUB_API_PREFIX}.STREAM.MSG.DELETE.{ENGRAM_DELETIONS_STREAM}"),
                format!("{HUB_API_PREFIX}.STREAM.UPDATE.{ENGRAM_DELETIONS_STREAM}"),
            ] {
                assert!(!may(&refused), "{refused}");
            }
        }
        for id in HUB_MODULES.into_iter().filter(|id| *id != HUB_CUTS_MODULE) {
            let grant = hub_module_grant(&box_id, id).unwrap();
            assert!(
                !grant
                    .publish
                    .iter()
                    .any(|allow| allow.contains(ENGRAM_DELETIONS_BUCKET)),
                "{id}"
            );
        }
    }

    #[test]
    fn box_id_accepts_only_canonical_lowercase_hex() {
        for value in [
            SAMPLE_BOX,
            "00000000000000000000000000000000",
            "ffffffffffffffffffffffffffffffff",
        ] {
            let parsed: BoxId = value.parse().unwrap();
            assert_eq!(parsed.as_str(), value);
            assert_eq!(parsed.to_string(), value);
        }

        for value in [
            "",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789Abcdef0123456789abcdef",
            "0x0123456789abcdef0123456789abcdef",
            "box:0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcde.",
            "0123456789abcdef0123456789abcde*",
            "0123456789abcdef0123456789abcde>",
            "0123456789abcdef0123456789abcde_",
            " 0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdef\n",
            "é0123456789abcdef0123456789abcd",
            "éééééééééééééééé",
        ] {
            assert_eq!(BoxId::parse(value), Err(InvalidBoxId), "{value:?}");
        }
    }
}
