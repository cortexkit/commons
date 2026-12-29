//! `compaction.setup`, served by the provider. The runner calls it when it
//! starts serving a session, after its own restart, before the next send
//! after a Setup that failed with no view applied (W1.3a), and when the
//! provider answers a notice `setup_required` or refuses a ride
//! `unknown_session` (S1). Setup only
//! announces the session; it never carries messages, and the provider reads
//! the transcript afterwards, never inside Setup.
//!
//! The session and its project come from the route, not from the request:
//! the route's bind identity names the session, and the daemon's scope stamp
//! on the route names the session's folder and project.

use serde::{Deserialize, Serialize};

use crate::media::MediaLimits;
use crate::read::Cursor;
use crate::ride::RideCause;
use crate::rules::ProviderRules;
use crate::view::AppliedView;

/// The session a fork was split off from, and the last entry both share
/// (CONTRACT.md M4). The origin is served by the same runner, so no runner is
/// named: the provider takes it from the route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ForkedFrom {
    /// The host the origin lives in.
    pub harness: String,
    /// The origin's own session id.
    pub session: String,
    /// The last shared entry, as this session names it.
    pub through: Cursor,
    /// The same entry's message id in the origin. A provider whose origin has
    /// another message at that ordinal copies nothing.
    pub origin_mid: String,
}

impl ForkedFrom {
    /// Build the value with its required fields.
    pub fn new(
        harness: impl Into<String>,
        session: impl Into<String>,
        through: Cursor,
        origin_mid: impl Into<String>,
    ) -> Self {
        Self {
            harness: harness.into(),
            session: session.into(),
            through,
            origin_mid: origin_mid.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct SetupRequest {
    /// Fresh, memory-only Setup epoch: 1 to 64 visible ASCII characters, never
    /// repeated during this session's life. Replaces the provider's held epoch.
    /// Send only to providers declaring `compaction-statement-seq/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::statement_order::optional_epoch")]
    pub statement_epoch: Option<String>,
    /// Authoritative runner-state stamp: replaces the provider's held stamp,
    /// even when lower after a restore. Encoding requires `statement_epoch`.
    /// Send only to providers declaring `compaction-statement-seq/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub statement_seq: Option<u64>,
    /// Runner-authoritative signed reasoning boundary. Send only to providers
    /// declaring `compaction-signed-floor/v1`; see [`crate::SignedFloor`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_floor: Option<crate::SignedFloor>,
    /// The session's preset, for example `head`, `worker` or `reader`. The
    /// provider decides what each preset enables.
    pub preset: String,
    /// Harness for child sessions on this runner. Absent means the session's
    /// own harness. Sent only when that host cannot create sessions; never
    /// inferred from runner or host names. A change affects the next child,
    /// not a child already running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_harness: Option<String>,
    pub model: ModelRef,
    /// Whether the session's model reads images. Set only when known; absent
    /// means unknown. A provider inserts images only when this is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepts_images: Option<bool>,
    /// Runner opt-in to checksummed `built_through` and `new_signed` view
    /// members. Send true only when verifying both and using `render::plan_view`
    /// (view library 0.1.8 or later). Changes apply to the next view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_anchor: Option<bool>,
    /// Only `true` says that the runner applies a view it accepts before this
    /// Setup is answered in the first request it renders afterwards (S7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_in_setup: Option<bool>,
    /// Runner-owned read ceilings and window budget (W5.1). The page ceiling
    /// applies to every provider; named-read and window behaviour requires
    /// `compaction-limits/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    /// The model's context window in tokens.
    #[serde(deserialize_with = "crate::integer::required")]
    pub context_window: u64,
    /// Tokens the runner keeps free for the reply. The usable window is
    /// `context_window - output_reserve`; estimates never cause a refusal (W3.4).
    #[serde(deserialize_with = "crate::integer::required")]
    pub output_reserve: u64,
    pub rules: ProviderRules,
    /// The ride causes the runner can detect. A cause it cannot detect is
    /// unknown to the provider, never "did not happen": a runner that cannot
    /// see an auth plugin's request chains leaves out `chain_reset`.
    pub detects: Vec<RideCause>,
    /// The view the runner applies now, absent when it applies none. After a
    /// runner restart this is the view it reloaded from its own store; for a
    /// session moved in, the first view the move installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_view: Option<AppliedView>,
    /// The newest transcript entry, absent for an empty transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<Cursor>,
    /// The last entry served with sealed part ids, only with sealed history.
    #[serde(default, deserialize_with = "crate::optional_sealed_through")]
    pub sealed_through: Option<crate::SealedThrough>,
    /// The newest message that the host's own summary replaces, as long as
    /// no view applies because of it (M3). Send only to providers declaring
    /// `compaction-host-compacted/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_compacted_through: Option<Cursor>,
    /// Where this session was split off from another one, until a view of its
    /// own has applied (M4). Send only to providers declaring
    /// `compaction-forks/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    /// Only `true` says that this session's host can compact by itself, so
    /// that the provider may leave it to the host (S8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_can_compact: Option<bool>,
    /// The runner's clock, in milliseconds since the Unix epoch.
    #[serde(deserialize_with = "crate::integer::required")]
    pub now: u64,
}

/// The model the session currently uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The provider's service tier (for example OpenAI's `priority`), when it
    /// is not the default. A tier change loses the prompt cache like a model
    /// change does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
}

/// Runner-owned bounds. An absent member states no bound for that dimension.
/// All integers use the JSON-safe range 0..=9007199254740991; no bound is
/// enabled by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub select_max: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowLimits>,
}

/// Read-page ceilings. A page still returns at least one matching entry,
/// including an entry larger than the byte ceiling (W5.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PageLimits {
    /// At least 1 when present, so a matching page can always make progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::positive")]
    pub max_entries: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub max_bytes: Option<u64>,
}

/// Soft budget for the session's window. Exceeding it requests a view, never
/// refuses or ends a step (W3.5).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WindowLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub entries: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub bytes: Option<u64>,
}

impl Limits {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_page(mut self, page: PageLimits) -> Self {
        self.page = Some(page);
        self
    }

    pub fn with_select_max(mut self, select_max: u64) -> Self {
        self.select_max = Some(select_max);
        self
    }

    pub fn with_window(mut self, window: WindowLimits) -> Self {
        self.window = Some(window);
        self
    }
}

impl PageLimits {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(mut self, max_entries: u64) -> Self {
        self.max_entries = Some(max_entries);
        self
    }

    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = Some(max_bytes);
        self
    }
}

impl WindowLimits {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_entries(mut self, entries: u64) -> Self {
        self.entries = Some(entries);
        self
    }

    pub fn with_bytes(mut self, bytes: u64) -> Self {
        self.bytes = Some(bytes);
        self
    }
}

open_tagged! {
/// Setup either answers `ready` or fails with a refusal naming why
/// ([`crate::wire::Refusal`], for example `unknown_preset`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupAnswer, "answer" {
    /// The provider manages the session from now on.
    Ready => "ready",
    /// The person left compaction to the host (CONTRACT.md S8). With `head`
    /// the provider still inserts messages at the start; without it, it sends
    /// no view. Answer this only to a Setup with `host_can_compact: true`.
    HostCompacts => "host_compacts" {
        head: bool
    },
}
}

impl SetupRequest {
    /// Build the value with its required fields.
    pub fn new(
        preset: impl Into<String>,
        model: ModelRef,
        context_window: u64,
        output_reserve: u64,
        rules: ProviderRules,
        detects: Vec<RideCause>,
        now: u64,
    ) -> Self {
        Self {
            statement_epoch: None,
            statement_seq: None,
            signed_floor: None,
            preset: preset.into(),
            child_harness: None,
            model,
            accepts_images: None,
            view_anchor: None,
            view_in_setup: None,
            limits: None,
            context_window,
            output_reserve,
            rules,
            detects,
            now,
            applied_view: None,
            newest: None,
            sealed_through: None,
            host_compacted_through: None,
            forked_from: None,
            host_can_compact: None,
        }
    }

    pub fn with_child_harness(mut self, child_harness: impl Into<String>) -> Self {
        self.child_harness = Some(child_harness.into());
        self
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// Advertise budget detection only to providers declaring `compaction-limits/v1`.
    pub fn with_window_over_budget_detection(mut self, detects: bool, declared: bool) -> Self {
        crate::ride::project_window_over_budget(&mut self.detects, detects, declared);
        self
    }

    /// State the model's media limits and advertise detection only to providers
    /// declaring `compaction-media-limits/v1`.
    pub fn with_media_limits(mut self, media: Option<MediaLimits>, declared: bool) -> Self {
        self.rules = self.rules.with_media_limits(media, declared);
        crate::ride::project_media_over_limit(&mut self.detects, self.rules.media.is_some());
        self
    }

    /// Project an epoch and state stamp together, only for declaring providers.
    /// The epoch must contain 1 to 64 visible ASCII characters (W3.5).
    pub fn with_statement_order(
        mut self,
        epoch: impl Into<String>,
        statement_seq: u64,
        declared: bool,
    ) -> Result<Self, String> {
        let epoch = epoch.into();
        crate::statement_order::validate_epoch(&epoch)?;
        self.statement_epoch = declared.then_some(epoch);
        self.statement_seq = declared.then_some(statement_seq);
        Ok(self)
    }

    /// Project the boundary only when the provider declares its capability.
    pub fn with_signed_floor(mut self, floor: crate::SignedFloor, declared: bool) -> Self {
        self.signed_floor = declared.then_some(floor);
        self
    }

    pub fn with_view_anchor(mut self, view_anchor: bool) -> Self {
        self.view_anchor = Some(view_anchor);
        self
    }

    pub fn with_view_in_setup(mut self, view_in_setup: bool) -> Self {
        self.view_in_setup = Some(view_in_setup);
        self
    }

    pub fn with_accepts_images(mut self, accepts_images: bool) -> Self {
        self.accepts_images = Some(accepts_images);
        self
    }

    pub fn with_applied_view(mut self, applied_view: AppliedView) -> Self {
        self.applied_view = Some(applied_view);
        self
    }

    pub fn with_newest(mut self, newest: Cursor) -> Self {
        self.newest = Some(newest);
        self
    }

    /// Name the host's own compaction only when the provider declares its
    /// capability (M3).
    pub fn with_host_compacted_through(mut self, through: Cursor, declared: bool) -> Self {
        self.host_compacted_through = declared.then_some(through);
        self
    }

    pub fn with_host_can_compact(mut self, host_can_compact: bool) -> Self {
        self.host_can_compact = Some(host_can_compact);
        self
    }

    /// Name a fork's origin only when the provider declares its capability
    /// (M4). Without it the runner doesn't enroll the fork (M2).
    pub fn with_forked_from(mut self, origin: ForkedFrom, declared: bool) -> Self {
        self.forked_from = declared.then_some(origin);
        self
    }

    pub fn with_sealed_through(mut self, through: crate::SealedThrough) -> Self {
        self.sealed_through = Some(through);
        self
    }
}

impl Serialize for SetupRequest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::statement_order::serialize_statement!(self, serializer, "SetupRequest",
            [optional statement_epoch, optional statement_seq, optional signed_floor,
                required preset, optional child_harness, required model,
                optional accepts_images, optional view_anchor,
                optional view_in_setup, optional limits,
                required context_window, required output_reserve, required rules,
                required detects, optional applied_view, optional newest,
                optional sealed_through, optional host_compacted_through,
                optional forked_from, optional host_can_compact, required now])
    }
}

impl ModelRef {
    /// Build the value with its required fields.
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            variant: None,
            service_tier: None,
        }
    }

    pub fn with_variant(mut self, variant: impl Into<String>) -> Self {
        self.variant = Some(variant.into());
        self
    }

    pub fn with_service_tier(mut self, service_tier: impl Into<String>) -> Self {
        self.service_tier = Some(service_tier.into());
        self
    }
}
