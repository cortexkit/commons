use serde::{Deserialize, Serialize};

use crate::{Cursor, RequestSize, StepSource, Verdict};

/// One step in the feed. Rows carry no content: never prompt text, tool names
/// or error text.
///
/// A row's identity is `harness` plus `step_ref`. When any field of a step
/// changes, the provider sends the whole row again at a new cursor; the last
/// row for an identity wins, and a reader replaces, never appends (see
/// [`crate::LatestRows`]).
///
/// Optional members are omitted when unknown and are never zero for unknown.
/// `input`, `cache_read` and `cache_write` are disjoint. When all are known,
/// `prompt` equals their sum; summing only present components can give a partial
/// total, and absence never means zero. The usage-feed provider subtracts cache
/// counts still included in a source's prompt or input count; already-normalized
/// runner counts pass through unchanged. It counts aliases for the same writes
/// once.
/// Price the three fields separately; never subtract one from another.
/// `output` includes reasoning: `reasoning` is a breakdown of `output`, never
/// an addition to it, so `reasoning <= output` whenever both are present (see
/// [`StepRow::check_counts`]). `cache_write` is the sum of every cache
/// lifetime. Unknown members are
/// ignored when decoding; [`StepRow::check_closed`] names them for the
/// provider's own tests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StepRow {
    /// This row's feed position.
    pub cursor: Cursor,
    /// The producer: a coding harness or a runner's module id. For a step a
    /// runner announced, see [`live_row_identity`].
    pub harness: String,
    pub source: StepSource,
    /// The producer's own id for the step. For a step a runner announced, see
    /// [`live_row_identity`].
    pub step_ref: String,
    pub session: String,
    /// The host's own content-free message id: an OpenCode message id or a Pi
    /// entry id, for example. Unique only within its session; consumers join on
    /// `harness`, `session` and `message_id` together, never this id alone.
    /// Present only when the host has such an id; producers never invent one.
    /// This is not a step identity: `step_ref` remains the row's step identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Runner steps only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run's routing decision, absent when the run had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_decision_id: Option<String>,
    /// Unix milliseconds. Steps without a time are not in the feed.
    pub occurred_at_ms: u64,
    /// The step's request start, in Unix milliseconds: the step event's
    /// `started_at_ms`. Unlike `occurred_at_ms`, this specifically names the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    /// Completion time in Unix milliseconds: the step event's `finished_at_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    /// Lowercase hex SHA-256, exactly 64 characters (`[0-9a-f]`), of the UTF-8
    /// bytes `cortexkit.account_ref.v1`, NUL, routing's admitted `account_id`,
    /// NUL, routing's admitted `credential_id`, both exactly as admission
    /// returned them. Use the runner's `step_events::account_ref` helper.
    /// Absent when routing did not admit the run. Never send raw ids, because
    /// vault ids can carry account labels.
    /// Equal exactly for the same account and credential, and stable for at
    /// least 30 days for that account and credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_ref: Option<String>,
    /// The shortest lifetime among the request's cache breakpoints, in
    /// milliseconds. Absent is unknown, not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl_ms: Option<u64>,
    /// True for an implicit cache, whose lifetime cannot be proved.
    /// Absent means unknown; producers never emit false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_implicit: Option<bool>,
    /// True for a keep-warm request the runner sent itself. Runners whose
    /// warm-ups never become steps never send this member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up: Option<bool>,
    /// Applied compaction view used to render the request, with the compaction
    /// contract's `last_prompt_view` meaning: ≥1 names an applied view, 0 means
    /// no view applied. For hosts that render some requests without asking the
    /// runner, this is the last request's view that did ask, never the newest view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_version: Option<u64>,
    /// Opaque per-runner tool-list digest, 1–128 visible ASCII bytes. Equal
    /// only for byte-identical provider inputs, ignoring cache markers;
    /// compare only within the same runner and session, never across runners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_digest: Option<String>,
    /// Opaque per-runner system-text digest, with the same grammar and
    /// comparison scope as `tools_digest`, ignoring cache markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_digest: Option<String>,
    /// Stable entry id of the session's newest signed floor, sent on every
    /// step once a floor exists. Uses the step event's `message_id` grammar:
    /// 1–256 visible ASCII bytes (`0x21`–`0x7E`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_floor: Option<String>,
    /// Rewrite explanation computed once by the usage-feed provider with
    /// [`crate::cause::rewrite_cause`]. Older readers keep unknown values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<crate::Cause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Applied abstract level. Producers emit [`StepRow::SERVICE_TIER_APPLIED_LEVELS`],
    /// omit standard, and validate with [`StepRow::check_closed`]. A runner may obtain strings
    /// from `cortexkit_role_llm_runner::service_tier::ServiceTier::as_str`;
    /// usage-steps needs no runner crate at runtime. Readers keep unfamiliar strings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier_applied: Option<String>,
    /// Provider-stated served tier on a reported wire: a runner discovery entry
    /// with `served: "reported"`, permitting metadata only when that response
    /// states it (runner CONTRACT §9.3.2). Map known levels; keep others verbatim.
    /// Never copy applied into served. Prefer a provider-stated served tier;
    /// its price is unconfirmed if the tier or its rate is unrecognised. Without
    /// a served statement, applied is only an unconfirmed estimate, defaulting
    /// to standard when absent. Keep unfamiliar strings; never invent a rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier_served: Option<String>,
    /// Input tokens neither read from nor written to the prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    /// The sum of every cache lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    /// Present only when the source split cache writes by lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_5m: Option<u64>,
    /// Present only when the source split cache writes by lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<u64>,
    /// Output tokens, reasoning included. Charge it once; never add
    /// `reasoning` on top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// The part of `output` the provider reports as reasoning: a breakdown,
    /// never an addition. Absent means not reported, not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    /// Row counter names whose values were estimated for a stopped step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub estimated: Vec<String>,
    /// The producer's finish or stop reason, as a classification string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u64>,
    /// Request body length in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_len: Option<u64>,
    /// Milliseconds from sending the model request to its last content.
    /// Zero is measured; absent means unknown. The send belongs to the recorded
    /// attempt, or the last attempt when the row covers a completed step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_to_last_content_ms: Option<u64>,
    /// Milliseconds from the first to the last content of the same model call.
    /// Zero is measured; absent means unknown. When both times are present,
    /// this cannot exceed `sent_to_last_content_ms` (see [`Self::check_counts`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_to_last_content_ms: Option<u64>,
    /// Input plus cache read plus cache write.
    pub prompt: u64,
    /// This step's cache read divided by the expected cache read: a
    /// non-negative number, never rounded or clamped, so it exceeds 1 when a
    /// step reads more than expected. Absent when there was nothing to
    /// compare with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<f64>,
    pub verdict: Verdict,
    pub prompt_dropped: bool,
    /// On a prompt drop, present when both compared steps report body lengths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_size: Option<RequestSize>,
}

/// A row whose counts or timings break a contract rule. Readers still decode
/// such a row; this is for the provider's own tests.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BadCounts {
    /// `reasoning` is a breakdown of `output`, so it can never exceed it.
    ReasoningExceedsOutput {
        harness: String,
        step_ref: String,
        reasoning: u64,
        output: u64,
    },
    /// First-to-last content exceeds send-to-last content, which cannot happen
    /// within one model call: the first content comes after the request is sent.
    FirstToLastContentExceedsSentToLastContent {
        harness: String,
        step_ref: String,
        first_to_last_content_ms: u64,
        sent_to_last_content_ms: u64,
    },
}

impl std::fmt::Display for BadCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReasoningExceedsOutput {
                harness,
                step_ref,
                reasoning,
                output,
            } => write!(
                f,
                "row {harness} {step_ref}: reasoning {reasoning} exceeds output {output}"
            ),
            Self::FirstToLastContentExceedsSentToLastContent {
                harness,
                step_ref,
                first_to_last_content_ms,
                sent_to_last_content_ms,
            } => write!(
                f,
                "row {harness} {step_ref}: first_to_last_content_ms {first_to_last_content_ms} exceeds sent_to_last_content_ms {sent_to_last_content_ms}"
            ),
        }
    }
}

impl std::error::Error for BadCounts {}

/// Host names used by durable feed rows. Runner module ids are a separate vocabulary.
pub const FEED_HOSTS: &[&str] = &[
    "antigravity",
    "claude-code",
    "codex",
    "gemini",
    "kimi",
    "omp",
    "opencode",
    "pi",
];

/// Map a runner binding's harness to the host name used by durable feed rows.
///
/// This is a closed table: each [`FEED_HOSTS`] name maps to itself, and
/// `opencode2` maps to `opencode` because both OpenCode stores use that feed
/// host name. Adding a host is a patch to this table; unknown harnesses have
/// no live row, so their durable rows stand alone.
pub fn feed_host_for_harness(harness: &str) -> Option<&'static str> {
    match harness {
        "opencode2" => Some("opencode"),
        _ => FEED_HOSTS.iter().copied().find(|host| *host == harness),
    }
}

/// The identity `(harness, step_ref)` of the row the provider serves for a step
/// a runner announced on the bus (`step.finished.v1`), from that event's
/// members. Plain strings, so it needs nothing from the runner contract crate.
///
/// The live row must carry the identity of the row the provider later records
/// from a durable read, or last-row-wins could not replace it:
///
/// - With a `harness_step_ref` (the runner declares `history_key: "harness"`
///   and the host's own store is the durable source): `harness` is the
///   feed host name from [`feed_host_for_harness`] applied to the event's
///   `harness`, and `step_ref` is the host's record id. An unmapped harness
///   gets no live row; its durable row stands alone. Adding a host is a patch
///   to that closed table, not a rename of the event's binding harness.
///   `antigravity` keeps no record of its steps, so its runner's own record
///   is the durable source, and `harness_step_ref` is that record's attempt id.
/// - Without one: `harness` is the event's `runner`, the runner's module id,
///   and `step_ref` is the event's `attempt_id`, the id the runner gave that
///   provider attempt and wrote in its own durable step record. Each attempt
///   actually sent is its own row, because a billed retry is spend and its
///   cache behaviour differs. The event's `run_id`, `step_id` and `attempt`
///   are not used: that triple can repeat after a session is restored. For a
///   runner that is its own durable source (`history_key: "step_ref"`) this
///   is the identity the provider gives the attempt when it reads the
///   runner's step log. For a host-keyed runner with no host record, the row
///   stays live-only.
///
/// Returns `None` for an event with neither `harness_step_ref` nor
/// `attempt_id`. The runner contract refuses to publish such an event, so a
/// provider that receives one drops it rather than inventing an identity.
pub fn live_row_identity(
    runner: &str,
    harness: &str,
    harness_step_ref: Option<&str>,
    attempt_id: Option<&str>,
) -> Option<(String, String)> {
    match (harness_step_ref, attempt_id) {
        (Some(host_record), _) => feed_host_for_harness(harness)
            .map(|feed_host| (feed_host.to_owned(), host_record.to_owned())),
        (None, Some(attempt_id)) => Some((runner.to_owned(), attempt_id.to_owned())),
        (None, None) => None,
    }
}

/// Translate a runner step's `estimated` list into usage row counter names.
/// Pass the names from a checked step event, or an empty slice if omitted.
/// Names with no row counter are ignored.
pub fn live_row_estimated(estimated: &[String]) -> Vec<String> {
    estimated
        .iter()
        .filter_map(|name| {
            let member = match name.as_str() {
                "input_tokens" => "input",
                "cached_input_tokens" => "cache_read",
                "cache_write_tokens" => "cache_write",
                "cache_write_5m_tokens" => "cache_write_5m",
                "cache_write_1h_tokens" => "cache_write_1h",
                "output_tokens" => "output",
                "reasoning_tokens" => "reasoning",
                _ => return None,
            };
            Some(member.to_owned())
        })
        .collect()
}

/// A producer's JSON value outside a published member list or applied-tier set.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotClosed {
    /// A producer emitted an applied tier outside the published level set.
    InvalidServiceTier,
    /// The value checked is not a JSON object.
    NotAnObject { object: &'static str },
    /// The object carries a member outside its published list.
    UnknownMember {
        object: &'static str,
        member: String,
    },
}

impl std::fmt::Display for NotClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidServiceTier => write!(f, "row carries unsupported service_tier_applied"),
            Self::NotAnObject { object } => write!(f, "{object} is not a JSON object"),
            Self::UnknownMember { object, member } => {
                write!(f, "{object} carries unknown member `{member}`")
            }
        }
    }
}

impl std::error::Error for NotClosed {}

pub(crate) fn check_members(
    object: &'static str,
    value: &serde_json::Value,
    allowed: &[&str],
) -> Result<(), NotClosed> {
    let members = value.as_object().ok_or(NotClosed::NotAnObject { object })?;
    match members.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(member) => Err(NotClosed::UnknownMember {
            object,
            member: member.clone(),
        }),
        None => Ok(()),
    }
}

impl StepRow {
    /// Applied tier spellings producers may emit; standard is omitted.
    pub const SERVICE_TIER_APPLIED_LEVELS: &'static [&'static str] =
        &["fast", "ultrafast", "priority", "flex", "spot"];
    pub fn with_service_tier_applied(mut self, tier: impl Into<String>) -> Self {
        let tier = tier.into();
        self.service_tier_applied = (tier != "standard").then_some(tier);
        self
    }

    /// Set only from a provider response on a reported wire, never from applied.
    pub fn with_service_tier_served(mut self, tier: impl Into<String>) -> Self {
        self.service_tier_served = Some(tier.into());
        self
    }
    /// Members every row carries.
    pub const REQUIRED_MEMBERS: &'static [&'static str] = &[
        "cursor",
        "harness",
        "source",
        "step_ref",
        "session",
        "occurred_at_ms",
        "prompt",
        "verdict",
        "prompt_dropped",
    ];

    /// Members omitted when unknown.
    pub const OPTIONAL_MEMBERS: &'static [&'static str] = &[
        "started_at_ms",
        "finished_at_ms",
        "account_ref",
        "cache_ttl_ms",
        "cache_implicit",
        "warm_up",
        "view_version",
        "tools_digest",
        "system_digest",
        "signed_floor",
        "cause",
        "message_id",
        "run_id",
        "route_decision_id",
        "provider",
        "model",
        "service_tier_applied",
        "service_tier_served",
        "input",
        "cache_read",
        "cache_write",
        "cache_write_5m",
        "cache_write_1h",
        "output",
        "reasoning",
        "estimated",
        "finish",
        "context_limit",
        "request_body_len",
        "sent_to_last_content_ms",
        "first_to_last_content_ms",
        "retention",
        "request_size",
    ];

    /// Builds a row from its required members; optional members start absent.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cursor: impl Into<Cursor>,
        harness: impl Into<String>,
        source: StepSource,
        step_ref: impl Into<String>,
        session: impl Into<String>,
        occurred_at_ms: u64,
        prompt: u64,
        verdict: Verdict,
        prompt_dropped: bool,
    ) -> Self {
        Self {
            cursor: cursor.into(),
            harness: harness.into(),
            source,
            step_ref: step_ref.into(),
            session: session.into(),
            message_id: None,
            run_id: None,
            route_decision_id: None,
            occurred_at_ms,
            started_at_ms: None,
            finished_at_ms: None,
            account_ref: None,
            cache_ttl_ms: None,
            cache_implicit: None,
            warm_up: None,
            view_version: None,
            tools_digest: None,
            system_digest: None,
            signed_floor: None,
            cause: None,
            provider: None,
            model: None,
            service_tier_applied: None,
            service_tier_served: None,
            input: None,
            cache_read: None,
            cache_write: None,
            cache_write_5m: None,
            cache_write_1h: None,
            output: None,
            reasoning: None,
            estimated: Vec::new(),
            finish: None,
            context_limit: None,
            request_body_len: None,
            sent_to_last_content_ms: None,
            first_to_last_content_ms: None,
            prompt,
            retention: None,
            verdict,
            prompt_dropped,
            request_size: None,
        }
    }

    /// The row's identity: `(harness, step_ref)`.
    pub fn identity(&self) -> (&str, &str) {
        (&self.harness, &self.step_ref)
    }

    /// Reports a member outside the published v1 row list or an applied tier
    /// outside [`Self::SERVICE_TIER_APPLIED_LEVELS`]. For the provider's own tests:
    /// whatever it emits must stay within those lists. Readers ignore unknown
    /// members and retain unfamiliar tier strings, so decoding never calls this.
    pub fn check_closed(value: &serde_json::Value) -> Result<(), NotClosed> {
        let allowed: Vec<&str> = Self::REQUIRED_MEMBERS
            .iter()
            .chain(Self::OPTIONAL_MEMBERS)
            .copied()
            .collect();
        check_members("row", value, &allowed)?;
        if value.get("service_tier_applied").is_some_and(|tier| {
            !tier
                .as_str()
                .is_some_and(|tier| Self::SERVICE_TIER_APPLIED_LEVELS.contains(&tier))
        }) {
            return Err(NotClosed::InvalidServiceTier);
        }
        Ok(())
    }

    /// Reports a row whose reasoning or content duration exceeds its enclosing
    /// total, naming it by identity. When both members are present,
    /// `reasoning <= output` and
    /// `first_to_last_content_ms <= sent_to_last_content_ms` must hold.
    /// For the provider's own tests, like [`StepRow::check_closed`]; readers
    /// still decode such a row.
    pub fn check_counts(&self) -> Result<(), BadCounts> {
        if let (Some(reasoning), Some(output)) = (self.reasoning, self.output) {
            if reasoning > output {
                return Err(BadCounts::ReasoningExceedsOutput {
                    harness: self.harness.clone(),
                    step_ref: self.step_ref.clone(),
                    reasoning,
                    output,
                });
            }
        }
        match (self.first_to_last_content_ms, self.sent_to_last_content_ms) {
            (Some(first_to_last_content_ms), Some(sent_to_last_content_ms))
                if first_to_last_content_ms > sent_to_last_content_ms =>
            {
                Err(BadCounts::FirstToLastContentExceedsSentToLastContent {
                    harness: self.harness.clone(),
                    step_ref: self.step_ref.clone(),
                    first_to_last_content_ms,
                    sent_to_last_content_ms,
                })
            }
            _ => Ok(()),
        }
    }

    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
    }
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }
    pub fn with_input(mut self, input: u64) -> Self {
        self.input = Some(input);
        self
    }
    pub fn with_cache_read(mut self, cache_read: u64) -> Self {
        self.cache_read = Some(cache_read);
        self
    }
    pub fn with_cache_write(mut self, cache_write: u64) -> Self {
        self.cache_write = Some(cache_write);
        self
    }
    pub fn with_cache_write_5m(mut self, cache_write_5m: u64) -> Self {
        self.cache_write_5m = Some(cache_write_5m);
        self
    }
    pub fn with_cache_write_1h(mut self, cache_write_1h: u64) -> Self {
        self.cache_write_1h = Some(cache_write_1h);
        self
    }
    pub fn with_output(mut self, output: u64) -> Self {
        self.output = Some(output);
        self
    }
    pub fn with_reasoning(mut self, reasoning: u64) -> Self {
        self.reasoning = Some(reasoning);
        self
    }
    pub fn with_finish(mut self, finish: impl Into<String>) -> Self {
        self.finish = Some(finish.into());
        self
    }
    pub fn with_context_limit(mut self, context_limit: u64) -> Self {
        self.context_limit = Some(context_limit);
        self
    }
    pub fn with_request_body_len(mut self, request_body_len: u64) -> Self {
        self.request_body_len = Some(request_body_len);
        self
    }
    pub fn with_retention(mut self, retention: f64) -> Self {
        self.retention = Some(retention);
        self
    }
    pub fn with_request_size(mut self, request_size: RequestSize) -> Self {
        self.request_size = Some(request_size);
        self
    }
}
