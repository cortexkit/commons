//! Serde-only agent, session, fleet and context reads for the agent registry.
//!
//! No I/O, path normalization, admission checks, or cross-field validation.

#![doc = include_str!("../README.md")]

pub use cortexkit_project_identity::{
    Outcome, Presence, Refusal, RefusalCode, Request, Success, Via,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

macro_rules! open_string {
    ($(#[$attr:meta])* $name:ident { $($(#[$variant_attr:meta])* $variant:ident => $wire:literal),+ $(,)? }) => {
        $(#[$attr])*
        #[non_exhaustive]
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(from = "String", into = "String")]
        pub enum $name {
            $($(#[$variant_attr])* $variant,)+
            /// An unfamiliar spelling, preserved without interpretation.
            Other(String),
        }
        impl $name {
            /// Recognizes current spellings and preserves all other strings.
            pub fn new(value: impl Into<String>) -> Self { Self::from(value.into()) }
        }
        impl From<String> for $name {
            fn from(value: String) -> Self {
                match value.as_str() {
                    $($wire => Self::$variant,)+
                    _ => Self::Other(value),
                }
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => $wire.to_owned(),)+
                    $name::Other(value) => value,
                }
            }
        }
    };
}

macro_rules! wire_struct {
    ($(#[$doc:meta])* $name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? ; $($(#[$extra_attr:meta])* $extra:ident: $extra_ty:ty),+ $(,)? }) => {
        #[non_exhaustive]
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        $(#[$doc])*
        pub struct $name {
            $($(#[$attr])* pub $field: $ty,)*
            $($(#[$extra_attr])* pub $extra: $extra_ty,)+
        }
        impl $name {
            /// Constructs data without validating relationships between fields.
            #[allow(clippy::too_many_arguments)]
            pub fn new($($field: $ty),*) -> Self { Self { $($field,)* $($extra: Default::default(),)+ } }
        }
    };
    ($(#[$doc:meta])* $name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        // Caller attributes come after the derive so serde container
        // attributes such as `deny_unknown_fields` are accepted.
        #[non_exhaustive]
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        $(#[$doc])*
        pub struct $name { $($(#[$attr])* pub $field: $ty,)* }
        impl $name {
            /// Constructs data without checking cross-field writer invariants.
            #[allow(clippy::too_many_arguments)]
            pub fn new($($field: $ty),*) -> Self { Self { $($field,)* } }
        }
    };
}

/// Checks whether a box id is exactly 32 lowercase hexadecimal characters.
/// Reply decoding does not validate this format automatically.
pub fn is_valid_box_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

wire_struct!(
    /// Params refuse unknown members, as the agent registry does.
    #[serde(deny_unknown_fields)]
    ContextProjectParams { folder: String }
);
wire_struct!(
    /// Shared single-agent params; the wire spelling is always `agent_id`.
    /// Unknown members are refused, as the agent registry does.
    #[serde(deny_unknown_fields)]
    AgentIdParams { agent_id: String }
);
pub type ContextSessionParams = AgentIdParams;
pub type AgentResolveParams = AgentIdParams;
pub type AgentWhereParams = AgentIdParams;
wire_struct!(
    /// Unknown members are refused, as the agent registry does.
    #[serde(deny_unknown_fields)]
    AgentWhereManyParams {
        #[serde(rename = "agentIds")]
        agent_ids: Vec<String>,
    }
);

wire_struct!(
    /// One read transaction's local journal and shared-log positions.
    ContextStamp {
        incarnation: String,
        generation: i64,
        #[serde(rename = "logPosition")]
        log_position: i64,
    }
);
wire_struct!(
    /// Accepted workspace document metadata, not its charter or document text.
    ///
    /// The registry no longer has workspace documents, and new replies omit this
    /// metadata. It remains readable in replies from older registries and will be
    /// removed in a later release.
    ContextDocument {
        revision: i64,
        sha256: String,
        charter_bytes: i64,
        document_bytes: i64,
    }
);

// Serde emits fields in declaration order. Keep the optional document between
// via and members_digest, where older replies serialized it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextProjectReply {
    pub project_id: Option<String>,
    pub workspace_id: Option<String>,
    pub domain: Option<String>,
    pub via: Via,
    /// Legacy metadata from when the registry had workspace documents.
    /// New replies omit this member. It remains readable as null or an object
    /// in replies from older registries and will be removed in a later release.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    pub document: Presence<Option<ContextDocument>>,
    pub members_digest: Option<String>,
    pub stamp: ContextStamp,
    /// The project's memory pack, in the same shape as on `context.session`.
    /// Absent from replies of registries that predate the member.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    pub project_pack: Presence<ProjectPack>,
}

impl ContextProjectReply {
    /// Constructs a reply without validating relationships between fields.
    /// The document and project pack are omitted by default.
    pub fn new(
        project_id: Option<String>,
        workspace_id: Option<String>,
        domain: Option<String>,
        via: Via,
        members_digest: Option<String>,
        stamp: ContextStamp,
    ) -> Self {
        Self {
            project_id,
            workspace_id,
            domain,
            via,
            document: Presence::Missing,
            members_digest,
            stamp,
            project_pack: Presence::Missing,
        }
    }
}

open_string!(AgentStatus {
    Unknown => "unknown", Live => "live", Retired => "retired", Merged => "merged",
});
open_string!(GoneReason { Deleted => "deleted", Merged => "merged" });
wire_struct!(AgentGone {
    reason: GoneReason,
    at: i64,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    into_agent_id: Presence<String>,
});
wire_struct!(
    /// Resolve data without the standalone operation's appended incarnation.
    ///
    /// In a successful `context.session`, status is live and both `gone` and
    /// `merged_into` are null: whereabouts refuses terminal identities first.
    CoreAgentResolution {
        agent_id: String, status: AgentStatus, merged_into: Option<String>,
        gone: Option<AgentGone>, generation: i64,
    }
);
wire_struct!(
    /// Narrow resolution without names, roles, tags, placement, or supervisor.
    /// Unknown and retired identities are successful answers, not refusals.
    AgentResolveReply {
        #[serde(flatten)]
        agent: CoreAgentResolution,
        incarnation: String,
    }
);

open_string!(
    /// Session-selected states only; unknown states do not grant activation permission.
    CatalogGenerationState { Ready => "ready", Active => "active", Degraded => "degraded" }
);
wire_struct!(CatalogGeneration {
    generation_id: String,
    state: CatalogGenerationState
});
open_string!(PinKind { MemoryProfile => "memory-profile", Persona => "persona" });
open_string!(
    /// How a memory-profile pin contributes to the session's memory.
    MemoryProfileRole { Project => "project", Agent => "agent", Base => "base" }
);

/// The read projects stored JSON without revalidating its state type.
/// `blocked`, not the state spelling, is the handler's evaluated decision.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value", into = "Value")]
pub enum PinStatusState {
    Available,
    Withdrawn,
    Tombstoned,
    Revoked,
    /// An unfamiliar string state, preserved without interpretation.
    Other(String),
    /// A non-string state projected from syntactically valid stored JSON.
    Json(Value),
}

impl PinStatusState {
    pub fn new(value: Value) -> Self {
        Self::from(value)
    }
}

impl From<Value> for PinStatusState {
    fn from(value: Value) -> Self {
        match value {
            Value::String(value) => match value.as_str() {
                "available" => Self::Available,
                "withdrawn" => Self::Withdrawn,
                "tombstoned" => Self::Tombstoned,
                "revoked" => Self::Revoked,
                _ => Self::Other(value),
            },
            value => Self::Json(value),
        }
    }
}

impl From<PinStatusState> for Value {
    fn from(value: PinStatusState) -> Self {
        match value {
            PinStatusState::Available => "available".into(),
            PinStatusState::Withdrawn => "withdrawn".into(),
            PinStatusState::Tombstoned => "tombstoned".into(),
            PinStatusState::Revoked => "revoked".into(),
            PinStatusState::Other(value) => value.into(),
            PinStatusState::Json(value) => value,
        }
    }
}

/// A pin's registry status. `stale_since_ms` is present only when the registry
/// could not confirm this status recently: it is when the last confirmed status
/// went stale, in Unix milliseconds, and `state` is still that last confirmed
/// state. Absent means the status is fresh.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinStatus {
    pub state: PinStatusState,
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_since_ms: Option<i64>,
}

impl PinStatus {
    /// Constructs a fresh status without checking cross-field writer invariants.
    pub fn new(state: PinStatusState, blocked: bool) -> Self {
        Self {
            state,
            blocked,
            stale_since_ms: None,
        }
    }

    /// Marks the status as unconfirmed since `stale_since_ms`.
    pub fn with_stale_since_ms(mut self, stale_since_ms: i64) -> Self {
        self.stale_since_ms = Some(stale_since_ms);
        self
    }
}

/// A first-party marker. Its only wire value is `true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "bool", into = "bool")]
pub struct FirstParty;

impl TryFrom<bool> for FirstParty {
    type Error = &'static str;

    fn try_from(value: bool) -> Result<Self, Self::Error> {
        value.then_some(Self).ok_or("first_party must be true")
    }
}

impl From<FirstParty> for bool {
    fn from(_: FirstParty) -> Self {
        true
    }
}

wire_struct!(
    /// Publisher information accompanying a memory pack or pin.
    #[serde(deny_unknown_fields)]
    PackPublisher {
        scope: String,
        ;
        /// Omitted unless first-party status is confirmed.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        first_party: Presence<FirstParty>,
    }
);

wire_struct!(ContextPin {
    name: String, version: String, kind: PinKind, manifest_sha256: String,
    archive_sha256: String, publisher_fingerprint: String, status: Option<PinStatus>,
    ;
    /// Omitted when there is no memory-profile role.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    role: Presence<MemoryProfileRole>,
    /// Absent in older replies.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    publisher: Presence<PackPublisher>,
});

wire_struct!(
    /// The exact package recorded for the project.
    #[serde(deny_unknown_fields)]
    ProjectPackRef {
        name: String,
        version: String,
        manifest_sha256: String,
        archive_sha256: String,
        publisher_fingerprint: String,
        ;
        /// Absent in older replies.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        publisher: Presence<PackPublisher>,
    }
);
wire_struct!(
    /// A resolved dependency of a recorded project pack.
    #[serde(deny_unknown_fields)]
    ProjectPackDependency {
        name: String,
        version: String,
        manifest_sha256: String,
        archive_sha256: String,
        publisher_fingerprint: String,
        publisher: PackPublisher,
        /// Whether the dependency archive is present locally.
        local: bool,
        ;
        /// Omitted when the dependency has no memory-profile role.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        role: Presence<MemoryProfileRole>,
    }
);

open_string!(
    /// Registry status text for a recorded project pack.
    ProjectPackStatusState { Revoked => "revoked" }
);
wire_struct!(
    /// Registry status for a recorded project pack. `blocked` is the registry's decision.
    #[serde(deny_unknown_fields)]
    ProjectPackStatus {
        state: ProjectPackStatusState,
        blocked: bool,
    }
);

/// Whether the agent's project has a recorded pack. An unknown `state` is
/// refused: unlike registry status text, the tag selects the required fields.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase", deny_unknown_fields)]
// Boxing the pack in this decoded reply would change the field type for existing
// pattern matches just to shrink an infrequently used value.
#[allow(clippy::large_enum_variant)]
pub enum ProjectPack {
    #[non_exhaustive]
    Unset { project_id: String },
    #[non_exhaustive]
    Set {
        project_id: String,
        pack: ProjectPackRef,
        /// Whether the archive is present locally.
        local: bool,
        /// Required on the wire; null when there is no registry status.
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<ProjectPackStatus>,
        /// Omitted until resolved on this computer; empty if there are no dependencies.
        #[serde(
            default,
            deserialize_with = "deserialize_present",
            skip_serializing_if = "Option::is_none"
        )]
        dependencies: Option<Vec<ProjectPackDependency>>,
    },
}

// For an optional member that is not nullable, only absence defaults to None.
fn deserialize_present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    decoder: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(decoder).map(Some)
}

impl ProjectPack {
    pub fn unset(project_id: String) -> Self {
        Self::Unset { project_id }
    }

    pub fn set(
        project_id: String,
        pack: ProjectPackRef,
        local: bool,
        status: Option<ProjectPackStatus>,
    ) -> Self {
        Self::Set {
            project_id,
            pack,
            local,
            status,
            dependencies: None,
        }
    }
}

wire_struct!(ContextSessionReply {
    agent: CoreAgentResolution, catalog_generations: Vec<CatalogGeneration>,
    pins: Vec<ContextPin>,
    #[serde(rename = "where")]
    whereabouts: AgentWhere,
    stamp: ContextStamp,
    ;
    /// Omitted for agents without a project.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    project_pack: Presence<ProjectPack>
});

open_string!(WhereStatus {
    Unclaimed => "unclaimed", HeldHere => "held_here", HeldElsewhere => "held_elsewhere",
});
open_string!(MoveSide { Source => "source", Receiver => "receiver" });
open_string!(MoveStep {
    Preparing => "preparing", Exported => "exported", Sealed => "sealed", Published => "published",
    Releasing => "releasing", PickedUp => "picked_up", Imported => "imported", Staged => "staged",
    Claimed => "claimed", Activating => "activating", Activated => "activated",
});
open_string!(MoveReason { Diverged => "diverged" });
open_string!(MoveStatus {
    WaitingForTarget => "waiting_for_target", AbortStuck => "abort_stuck",
    HeldAsFork => "held_as_fork", ContractViolation => "contract_violation",
});
open_string!(MoveErrorCode { CutAcceptPending => "cut_accept_pending" });
open_string!(MoveWarningCode { ReleaseNotEnforced => "release_not_enforced" });

wire_struct!(AgentMoving {
    cut_id: String, side: MoveSide, step: MoveStep, peer: String, peer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    reason: Presence<MoveReason>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    detail: Presence<Value>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    hold: Presence<Value>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    status: Presence<MoveStatus>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    message: Presence<String>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    waiting_since_ms: Presence<i64>,
    /// Added by direct whereabouts reads only, never by `context.session`.
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    waiting_ms: Presence<i64>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    diagnostics: Presence<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    diagnostic: Presence<Value>,
});
wire_struct!(MoveError {
    cut_id: String,
    code: MoveErrorCode
});
wire_struct!(MoveWarning {
    cut_id: String,
    module_id: String,
    code: MoveWarningCode,
    message: String,
});
wire_struct!(
    /// The handler adds `cut_id`; participant-defined payload members stay open JSON.
    MoveDiagnostic {
        cut_id: String,
        #[serde(flatten)]
        payload: Map<String, Value>,
    }
);
wire_struct!(
    /// Core whereabouts, also reused by session and batch reads.
    AgentWhere {
        known: bool, status: WhereStatus, holder: Option<String>, holder_name: Option<String>,
        epoch: i64, cut_id: Option<String>, read_at_ms: Option<i64>, stale: bool,
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        moving: Presence<AgentMoving>,
        #[serde(rename = "moveErrors", default, skip_serializing_if = "Presence::is_missing")]
        move_errors: Presence<Vec<MoveError>>,
        #[serde(rename = "moveWarnings", default, skip_serializing_if = "Presence::is_missing")]
        move_warnings: Presence<Vec<MoveWarning>>,
        #[serde(rename = "moveDiagnostics", default, skip_serializing_if = "Presence::is_missing")]
        move_diagnostics: Presence<Vec<MoveDiagnostic>>,
        ;
        /// The holding computer's box id, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder_box: Option<String>
    }
);
pub type AgentWhereReply = AgentWhere;
wire_struct!(AgentWhereEntry {
    agent_id: String,
    #[serde(flatten)]
    whereabouts: AgentWhere,
});
wire_struct!(AgentWhereManyReply { agents: Vec<AgentWhereEntry> });

wire_struct!(
    /// Page params for `agent.list`. This type covers `include_gone`, `limit`,
    /// and `cursor`; other filters accepted by the registry are not modeled.
    #[serde(deny_unknown_fields)]
    AgentListParams {
        /// Include gone agents. The registry defaults to live agents only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_gone: Option<bool>,
        /// Maximum rows per page, including gone agents. The registry defaults
        /// to 50 and accepts 1 through 200.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
        /// Resume after this cursor from the previous page. Omit for the first page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    }
);

wire_struct!(
    /// Sampled fields of a live agent listed by `agent.list`.
    AgentListEntry {
        /// Generation of this agent record, not the registry journal position.
        agent_generation: i64,
        /// Stable identifier of the agent.
        agent_id: String,
        /// Creation time in Unix milliseconds.
        created_at: i64,
        /// Labels attached to the agent.
        labels: Vec<String>,
        /// Current display name.
        name: String,
        /// Version of the display name.
        name_version: i64,
        /// Registry role, with unfamiliar strings preserved.
        role: FleetAgentRole,
        /// Human-readable description of the agent's purpose.
        tag: String,
    }
);

wire_struct!(
    /// A terminal agent listed when `include_gone` is enabled.
    AgentListGoneEntry {
        /// Identifier of the deleted or merged agent.
        agent_id: String,
        /// Terminal timestamp, reason, and merge destination when present.
        gone: AgentGone,
    }
);

wire_struct!(
    /// One page of live and optionally gone agents.
    AgentListReply {
        /// Live agents on this page, possibly empty.
        agents: Vec<AgentListEntry>,
        /// Machine-local registry journal head, not an individual agent generation.
        generation: i64,
        /// Gone agents on this page. They count toward the page limit;
        /// the wire member is omitted when this list is empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        gone: Vec<AgentListGoneEntry>,
        /// Registry instance incarnation, which scopes the journal generation.
        incarnation: String,
        /// Cursor to pass to the next request. Absent on the last page, never null.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        next_cursor: Presence<String>,
    }
);

wire_struct!(
    /// Session page params. The agent registry validates cursors and limit bounds.
    #[serde(deny_unknown_fields)]
    AgentSessionsParams {
        agent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        open: Option<bool>,
    }
);

wire_struct!(
    /// Exact reference lookup; bounds are checked by the agent registry only.
    #[serde(deny_unknown_fields)]
    AgentSessionForRefParams {
        ref_kind: String,
        #[serde(rename = "ref")]
        session_ref: String,
    }
);
wire_struct!(
    /// The wire member is `session`, with no `session_id` alias.
    #[serde(deny_unknown_fields)]
    AgentSessionForRunnerParams {
        runner: String,
        session: String
    }
);
/// Operation name for a session lookup by harness and session.
pub const AGENT_SESSION_FOR_HARNESS: &str = "agent.session_for_harness";
wire_struct!(
    /// Harness lookup params; unknown members and `session_id` aliases are refused.
    #[serde(deny_unknown_fields)]
    AgentSessionForHarnessParams {
        harness: String,
        session: String
    }
);
/// Request envelope for a session lookup by harness and session.
pub type AgentSessionForHarnessRequest = Request<AgentSessionForHarnessParams>;
/// How a session relates to its agent. A session the agent itself talks in (its head
/// session) carries no role. A session opened on the agent's behalf to do delegated work,
/// such as a worker it launched, is marked `delegated`, so moving the agent to another
/// computer leaves it where it runs. Only `delegated` is represented because head rows omit
/// the member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionRole {
    Delegated,
}
wire_struct!(
    /// Reference lookup row, distinct from the runner lookup's lifecycle row.
    AgentSessionForRefReply {
        agent_id: String, ref_kind: String,
        #[serde(rename = "ref")]
        session_ref: String,
        harness: Option<String>, session_id: Option<String>, project_root: Option<String>,
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        runner: Presence<String>,
        #[serde(rename = "heldOn", default, skip_serializing_if = "Presence::is_missing")]
        held_on: Presence<String>,
        incarnation: String,
        ;
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<SessionRole>
    }
);
open_string!(SessionNetwork { Yes => "yes", No => "no", Unknown => "unknown" });
open_string!(
    /// Observed liveness of a listed session, not permission to use it.
    SessionLiveness { Active => "active", Gone => "gone", Unknown => "unknown" }
);
wire_struct!(
    /// A listed session, including bindings that have no recorded runner or local session.
    AgentSessionRecord {
        runner: Option<String>, session: Option<String>, harness: Option<String>,
        ref_kind: String,
        #[serde(rename = "ref")]
        session_ref: String,
        project_root: Option<String>, registered_at_ms: i64, ended_at_ms: Option<i64>,
        liveness: SessionLiveness, network: SessionNetwork,
        #[serde(rename = "heldOn", default, skip_serializing_if = "Presence::is_missing")]
        held_on: Presence<String>,
        ;
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<SessionRole>
    }
);
wire_struct!(
    /// One page of sessions; a null cursor means there is no next page.
    AgentSessionsReply {
        sessions: Vec<AgentSessionRecord>,
        next_cursor: Option<String>,
        incarnation: String,
    }
);
wire_struct!(SessionNetworkEntry {
    network: SessionNetwork,
    since_ms: i64
});
wire_struct!(
    /// Runner lookup row; a found row always has a non-null runner and session.
    AgentSessionForRunnerReply {
        agent_id: String, ref_kind: String,
        #[serde(rename = "ref")]
        session_ref: String,
        harness: Option<String>, session: String, project_root: Option<String>, runner: String,
        #[serde(rename = "heldOn", default, skip_serializing_if = "Presence::is_missing")]
        held_on: Presence<String>,
        ended_at_ms: Option<i64>, network: SessionNetwork,
        network_history: Vec<SessionNetworkEntry>, incarnation: String,
        ;
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<SessionRole>
    }
);
wire_struct!(
    /// Harness lookup row; `runner` is required but null when no runner is recorded.
    AgentSessionForHarnessReply {
        agent_id: String, ref_kind: String,
        #[serde(rename = "ref")]
        session_ref: String,
        harness: Option<String>, session: String, project_root: Option<String>,
        #[serde(deserialize_with = "deserialize_required_runner")]
        runner: Option<String>,
        #[serde(rename = "heldOn", default, skip_serializing_if = "Presence::is_missing")]
        held_on: Presence<String>,
        ended_at_ms: Option<i64>, network: SessionNetwork,
        network_history: Vec<SessionNetworkEntry>, incarnation: String,
        ;
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<SessionRole>
    }
);

// A custom deserializer without a field default makes omission an error while accepting null.
fn deserialize_required_runner<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

wire_struct!(
    /// Every token value is accepted; only an exact current string is a cache hit.
    #[serde(deny_unknown_fields)]
    AgentFleetIdentityParams {
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        token: Presence<Value>,
    }
);
open_string!(FleetAgentRole {
    Assistant => "assistant", WorkspaceHead => "workspace_head", Head => "head", Hiree => "hiree",
});
open_string!(FleetAvatarType { Classic => "creature.classic", Wild => "creature.wild" });
wire_struct!(
    /// Avatar summary, never the genome itself.
    FleetAvatar {
        fingerprint: String,
        #[serde(rename = "type")]
        avatar_type: FleetAvatarType,
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        version: Presence<i64>,
    }
);
wire_struct!(
    /// Fleet placement summary, not a full project record.
    FleetProject {
        id: String, name: String,
        #[serde(rename = "canonicalRoot", default, skip_serializing_if = "Presence::is_missing")]
        canonical_root: Presence<String>,
    }
);
wire_struct!(
    /// Fleet placement summary, not a full workspace record.
    FleetWorkspace {
        id: String,
        name: String
    }
);
wire_struct!(FleetAgentIdentity {
    #[serde(rename = "agentId")]
    agent_id: String,
    #[serde(rename = "displayName")]
    display_name: String,
    tag: String, labels: Vec<String>, role: FleetAgentRole,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    avatar: Presence<FleetAvatar>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    project: Presence<FleetProject>,
    #[serde(default, skip_serializing_if = "Presence::is_missing")]
    workspace: Presence<FleetWorkspace>,
});
wire_struct!(
    /// Full replies have `agents` (possibly empty); unchanged replies omit it.
    /// The reader preserves this distinction without validating the boolean invariant.
    AgentFleetIdentityReply {
        generation: i64, incarnation: String,
        #[serde(rename = "logPosition")]
        log_position: i64,
        token: String, unchanged: bool,
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        agents: Presence<Vec<FleetAgentIdentity>>,
    }
);

open_string!(
    /// Hub move state. An unfamiliar value does not establish readiness.
    HubMoveState {
        Installed => "installed", Seeding => "seeding", JoinPending => "join_pending",
        Fenced => "fenced", BackfillIncomplete => "backfill_incomplete",
    }
);

open_string!(
    /// Why this computer is `fenced`, that is, held out of its fleet's shared lists.
    HubFenceCause {
        /// This computer's list and the hub's went apart after a common start.
        ListsParted => "lists_parted",
        /// The hub's list was emptied or made anew.
        BucketReset => "bucket_reset",
        /// Entries between this computer's position and the hub's are missing.
        LogGap => "log_gap",
        /// An entry's signature, or its signer's membership, couldn't be confirmed.
        SignatureInvalid => "signature_invalid",
        /// An entry can't be read or applied.
        RecordUnreadable => "record_unreadable",
    }
);

wire_struct!(
    /// Current hub and admission-hold status returned by `hub.move_status`.
    HubMoveStatusReply {
        /// Locally recorded hub ID, or null if no hub has been recorded.
        /// Compare this ID as well as `state` when checking which hub is installed.
        #[serde(deserialize_with = "Option::deserialize")]
        installed_hub_id: Option<String>,
        /// Current hub move state. `installed` can occur without a recorded hub.
        state: HubMoveState,
        /// Whether new agent moves are currently held, independently of `state`.
        moves_held: bool,
        /// Unix millisecond deadline of an active time-limited admission hold.
        /// Absent if there is no such deadline, even when moves are held.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        hold_until_ms: Presence<i64>,
        ;
        /// Why `state` is `fenced`. Absent in every other state, and from an
        /// agent registry that doesn't tell the causes apart.
        #[serde(default, skip_serializing_if = "Presence::is_missing")]
        cause: Presence<HubFenceCause>,
    }
);
