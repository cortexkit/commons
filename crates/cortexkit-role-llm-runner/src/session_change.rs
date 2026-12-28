//! The `session_change` group: an owner's mid-session changes.
//!
//! `session.refresh` fetches a new plan's items, under one deadline exactly
//! as admission does, and holds them as the session's pending change, under
//! a generation the owner chooses and a policy naming the rung
//! ([`crate::rungs`]) at which it applies. `session.refresh_policy` changes
//! the pending change's rung, and `session.flush_prefix` applies any pending
//! change's model input, and drops the frozen prefix, at the start of the
//! next run.
//!
//! Except for sender and reader admission, a change never applies inside a
//! run that is already running: the earliest it applies is the start of the
//! next run, and the `immediately`
//! rung means "from the next run". No step ever sees text or tools its run
//! did not start with.
//!
//! The latest durably accepted refresh's `senders` and `readers` govern
//! admission immediately, regardless of rung or a run in progress. Replacing
//! a pending refresh replaces both lists; an identical repeat changes nothing.
//! Already admitted sends stay admitted. Use [`admission_plan`] to select
//! admission policy independently of the model-facing effective plan.
//!
//! On a runner declaring `hooks_at_acceptance`, that refresh's step-transform
//! items and user grants decide the hooks of new messages and new runs from
//! acceptance on, too. Use [`hook_plan`] to select them. In a run that is going
//! on, what the refresh takes away counts at once and what it adds waits for
//! the next run: [`hooks_in_force`].
//!
//! After a lost reply, the owner reads `session.baseline`: its
//! `accepted_generation`, `applied_generation`, `pending` and `effective`
//! ([`crate::baseline::Baseline`]) recover the durable change state, not the
//! reply-time `run_in_progress` or `applies_from_next_run` flags.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    baseline::PendingChange,
    errors::PlanDriftDetail,
    head_selection::{self, ModelFrom},
    rungs,
};

/// The surfaces a change policy applies to, as a baseline's `rungs` names
/// them and a `rung_unsupported` refusal reports them.
/// Only model-facing tools and system text are surfaces. Changes solely to
/// sender or reader admission touch neither and cannot refuse a policy rung.
pub mod surfaces {
    /// The model-facing tool set.
    pub const TOOLS: &str = "tools";
    /// The joined system text.
    pub const SYSTEM_TEXT: &str = "system_text";
}

/// The `session.refresh` request. Strict: an unknown field is refused
/// `invalid_params` naming it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RefreshRequest {
    /// The full fetch plan, as [`crate::send::SendRequest::plan`] carries
    /// it, passed to providers verbatim except for runner-only hints such as
    /// per-item `upfront`, which is never sent to providers.
    pub plan: Map<String, Value>,
    /// One rung name from [`rungs::ALL`].
    pub policy: String,
    /// Chosen by the owner, strictly increasing per session.
    pub generation: u64,
    /// Providers in this plan whose catalogs must be fetched fresh. Send only
    /// to a runner that declares `tool_versions`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_refetch"
    )]
    pub refetch: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_model_from"
    )]
    pub model_from: Option<ModelFrom>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_model_basis"
    )]
    pub model_basis: Option<String>,
}

/// Strict `session.refresh` body for a runner declaring `refresh_relaunch`.
/// Owners must never send `required` to a runner without that group: those
/// runners continue decoding [`RefreshRequest`] and refuse unknown fields.
/// This separate type keeps the `required` field off the base request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RelaunchRefreshRequest {
    pub plan: Map<String, Value>,
    pub policy: String,
    pub generation: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_refetch"
    )]
    pub refetch: Option<Vec<String>>,
    /// Absent means false: an unsuccessful relaunch may run on the old plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// Short owner-written system-change note; requires `plan_notes` and
    /// policy `notes_until_rebuild`. Never the full replacement system text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_note: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_model_from"
    )]
    pub model_from: Option<ModelFrom>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_model_basis"
    )]
    pub model_basis: Option<String>,
}

impl RelaunchRefreshRequest {
    /// Validate the model-choice members before accepting this refresh.
    pub fn check_model_choice(&self, mid_run_model: bool) -> Result<(), &'static str> {
        check_model_choice(
            &self.plan,
            self.model_from,
            self.model_basis.as_deref(),
            mid_run_model,
        )
    }

    pub fn with_model_from(mut self, from: ModelFrom) -> Self {
        self.model_from = Some(from);
        self
    }

    pub fn with_model_basis(mut self, basis: impl Into<String>) -> Self {
        self.model_basis = Some(basis.into());
        self
    }
    /// Validate group-only sender marks before storing a refresh.
    pub fn check_call_yield<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::call_yield::check_plan(&self.plan, declared)
    }
    /// Validate sender marks, including that `yields` requires a scope owner, before
    /// fetching or storing the refresh plan.
    pub fn check_notice_yield<S: AsRef<str>>(
        &self,
        declared: &[S],
        scope_owner: Option<&str>,
    ) -> Result<(), String> {
        crate::call_yield::check_plan_for_owner(&self.plan, declared, scope_owner)
    }
    /// Validate fork callers before fetching or storing an accepted refresh.
    pub fn check_fork_callers<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        crate::fork_answer::check_plan(&self.plan, declared)
    }

    /// Validate attribution before decoding senders or storing a refresh.
    pub fn check_sender_attribution<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::attribution::check_plan(&self.plan, declared)
    }

    /// Validate sender succession before fetching or storing a refresh.
    pub fn check_sender_succession<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::sender_succession::check_plan(&self.plan, declared)
    }

    pub fn new(plan: Map<String, Value>, policy: impl Into<String>, generation: u64) -> Self {
        RefreshRequest::new(plan, policy, generation).into()
    }

    pub fn with_required(mut self, required: bool) -> Self {
        self.required = Some(required);
        self
    }

    pub fn required(&self) -> bool {
        self.required.unwrap_or(false)
    }

    /// Legacy policy check for a runner without `plan_notes`: reject its
    /// extra member as well as its policy, rather than silently ignoring it.
    pub fn check_policy(&self) -> Result<(), &'static str> {
        if self.system_note.is_some() {
            return Err("system_note");
        }
        check_policy(&self.policy)
    }

    /// Validate the policy and note for a runner declaring `plan_notes`.
    /// Compare the system text against the plan the owner last sent, not the
    /// applied plan. Call this instead of `check_policy` with `plan_notes`.
    pub fn check_plan_notes<S: AsRef<str>>(
        &self,
        groups: &[S],
        system_text_changed_since_last_sent: bool,
    ) -> Result<(), &'static str> {
        crate::plan_notes::check_refresh(
            &self.policy,
            self.system_note.as_deref(),
            system_text_changed_since_last_sent,
            groups,
        )
    }

    pub fn check_output_refs(&self, advertised: bool) -> Result<(), &'static str> {
        crate::output_refs::check_plan(&Value::Object(self.plan.clone()), advertised)
    }
}

impl From<RefreshRequest> for RelaunchRefreshRequest {
    fn from(request: RefreshRequest) -> Self {
        Self {
            plan: request.plan,
            policy: request.policy,
            generation: request.generation,
            refetch: request.refetch,
            required: None,
            system_note: None,
            model_from: request.model_from,
            model_basis: request.model_basis,
        }
    }
}

impl RefreshRequest {
    /// Validate the model-choice members before accepting this refresh.
    pub fn check_model_choice(&self, mid_run_model: bool) -> Result<(), &'static str> {
        check_model_choice(
            &self.plan,
            self.model_from,
            self.model_basis.as_deref(),
            mid_run_model,
        )
    }

    pub fn with_model_from(mut self, from: ModelFrom) -> Self {
        self.model_from = Some(from);
        self
    }

    pub fn with_model_basis(mut self, basis: impl Into<String>) -> Self {
        self.model_basis = Some(basis.into());
        self
    }
    /// Validate group-only sender marks before storing a refresh.
    pub fn check_call_yield<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::call_yield::check_plan(&self.plan, declared)
    }
    /// Validate sender marks, including that `yields` requires a scope owner, before
    /// fetching or storing the refresh plan.
    pub fn check_notice_yield<S: AsRef<str>>(
        &self,
        declared: &[S],
        scope_owner: Option<&str>,
    ) -> Result<(), String> {
        crate::call_yield::check_plan_for_owner(&self.plan, declared, scope_owner)
    }
    /// Validate fork callers before fetching or storing an accepted refresh.
    pub fn check_fork_callers<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        crate::fork_answer::check_plan(&self.plan, declared)
    }

    /// Validate attribution before decoding senders or storing a refresh.
    pub fn check_sender_attribution<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::attribution::check_plan(&self.plan, declared)
    }

    /// Validate sender succession before fetching or storing a refresh.
    pub fn check_sender_succession<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        crate::sender_succession::check_plan(&self.plan, declared)
    }

    /// Check output-reference plan members before fetching or storing a change.
    pub fn check_output_refs(&self, advertised: bool) -> Result<(), &'static str> {
        crate::output_refs::check_plan(&Value::Object(self.plan.clone()), advertised)
    }
    pub fn new(plan: Map<String, Value>, policy: impl Into<String>, generation: u64) -> Self {
        Self {
            plan,
            policy: policy.into(),
            generation,
            refetch: None,
            model_from: None,
            model_basis: None,
        }
    }

    pub fn with_refetch(mut self, providers: Vec<String>) -> Self {
        self.refetch = Some(providers);
        self
    }

    /// Refuse a policy that names no rung of [`rungs::ALL`], with the field
    /// an `invalid_params` refusal names. A known rung the session does not
    /// support is `rung_unsupported` instead, which only the runner can tell.
    pub fn check_policy(&self) -> Result<(), &'static str> {
        check_policy(&self.policy)
    }
}

/// The `session.refresh` answer. Decoded leniently.
///
/// An identical repeat gets the first answer, even if the run or its model
/// changed in the meantime.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RefreshReply {
    /// The generation the runner accepted: the request's.
    pub accepted_generation: u64,
    /// The pending change, now this generation with this policy.
    pub pending: PendingChange,
    /// Whether a run is running now, so the next run is queued behind it.
    pub run_in_progress: bool,
    /// Whether the next run uses the rest of the new plan: the `immediately`
    /// rung, or a rung whose point the session already meets. When false, the
    /// change waits for a later rebuild, and the rest of the current plan
    /// stays live until `session.baseline` shows `applied_generation` at or
    /// above it.
    /// Senders and readers are never deferred: both govern admission from
    /// durable acceptance, regardless of this flag or a run in progress.
    pub applies_from_next_run: bool,
    /// What counts, even when it differs from the requested moment. Sent
    /// only when the request included `model_from`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "head_selection::read_optional"
    )]
    pub model_from: Option<ModelFrom>,
}

impl RefreshReply {
    pub fn new(pending: PendingChange, run_in_progress: bool, applies_from_next_run: bool) -> Self {
        Self {
            accepted_generation: pending.generation,
            pending,
            run_in_progress,
            applies_from_next_run,
            model_from: None,
        }
    }

    pub fn with_model_from(mut self, from: ModelFrom) -> Self {
        self.model_from = Some(from);
        self
    }
}

pub(crate) fn decode_model_from<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<ModelFrom>, D::Error> {
    ModelFrom::deserialize(decoder)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("invalid model_from: {error}")))
}

pub(crate) fn decode_model_basis<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<String>, D::Error> {
    let basis = String::deserialize(decoder)
        .map_err(|error| serde::de::Error::custom(format!("invalid model_basis: {error}")))?;
    if !head_selection::valid_model_basis(&basis) {
        return Err(serde::de::Error::custom(
            "model_basis must contain 1 to 200 characters",
        ));
    }
    Ok(Some(basis))
}

/// Check the model-choice members; errors name the field in `invalid_params`.
/// The ordinary plan check still validates the model selection itself.
pub fn check_model_choice(
    plan: &Map<String, Value>,
    from: Option<ModelFrom>,
    basis: Option<&str>,
    mid_run_model: bool,
) -> Result<(), &'static str> {
    if from.is_some() && plan.get("model").is_none_or(Value::is_null)
        || from == Some(ModelFrom::NextStep) && !mid_run_model
    {
        return Err("model_from");
    }
    if basis.is_some_and(|basis| {
        from != Some(ModelFrom::NextStep) || !head_selection::valid_model_basis(basis)
    }) {
        return Err("model_basis");
    }
    Ok(())
}

/// The `session.refresh_policy` request: a new rung for the pending change.
/// Strict. Idempotent on `send_id`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshPolicyRequest {
    /// The generation the caller believes is pending.
    pub generation: u64,
    /// One rung name from [`rungs::ALL`].
    pub policy: String,
    pub send_id: String,
}

impl RefreshPolicyRequest {
    pub fn new(generation: u64, policy: impl Into<String>, send_id: impl Into<String>) -> Self {
        Self {
            generation,
            policy: policy.into(),
            send_id: send_id.into(),
        }
    }

    /// As [`RefreshRequest::check_policy`].
    pub fn check_policy(&self) -> Result<(), &'static str> {
        check_policy(&self.policy)
    }

    /// The first field in which this request differs from `earlier`, sent
    /// under the same `send_id`: the field a `send_id_reuse` refusal names.
    /// `None` for an identical repeat, which gets the earlier answer.
    pub fn reused_field(&self, earlier: &Self) -> Option<&'static str> {
        if self.generation != earlier.generation {
            Some("generation")
        } else if self.policy != earlier.policy {
            Some("policy")
        } else {
            None
        }
    }
}

/// The `session.refresh_policy` answer. Decoded leniently.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RefreshPolicyReply {
    pub pending: PendingChange,
}

impl RefreshPolicyReply {
    pub fn new(pending: PendingChange) -> Self {
        Self { pending }
    }
}

/// The `session.flush_prefix` request. Strict. Idempotent on `send_id`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FlushPrefixRequest {
    pub send_id: String,
}

impl FlushPrefixRequest {
    pub fn new(send_id: impl Into<String>) -> Self {
        Self {
            send_id: send_id.into(),
        }
    }
}

/// The `session.flush_prefix` answer. Decoded leniently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FlushPrefixReply {
    /// The pending change the flush applies at the start of the next run;
    /// absent when none was pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_generation: Option<u64>,
}

impl FlushPrefixReply {
    pub fn new(pending_generation: Option<u64>) -> Self {
        Self { pending_generation }
    }
}

fn check_policy(policy: &str) -> Result<(), &'static str> {
    if rungs::ALL.contains(&policy) {
        Ok(())
    } else {
        Err("policy")
    }
}

/// The detail of a `rung_unsupported` refusal: the surface and the rung the
/// session does not support on it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RungUnsupportedDetail {
    /// One of [`surfaces`].
    pub surface: String,
    pub rung: String,
}

impl RungUnsupportedDetail {
    pub fn new(surface: impl Into<String>, rung: impl Into<String>) -> Self {
        Self {
            surface: surface.into(),
            rung: rung.into(),
        }
    }
}

/// The detail of a `generation_stale` refusal: the highest generation the
/// runner has accepted.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct GenerationStaleDetail {
    pub accepted: u64,
}

impl GenerationStaleDetail {
    pub fn new(accepted: u64) -> Self {
        Self { accepted }
    }
}

/// The detail of a `pending_superseded` refusal: the generation the request
/// named, and the one pending now.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct PendingSupersededDetail {
    pub generation: u64,
    pub pending: u64,
}

impl PendingSupersededDetail {
    pub fn new(generation: u64, pending: u64) -> Self {
        Self {
            generation,
            pending,
        }
    }
}

/// The detail of an `already_applied` refusal: the generation the request
/// named, and how it was applied ([`crate::baseline::applied_by`]).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct AlreadyAppliedDetail {
    pub generation: u64,
    pub applied_by: String,
}

impl AlreadyAppliedDetail {
    pub fn new(generation: u64, applied_by: impl Into<String>) -> Self {
        Self {
            generation,
            applied_by: applied_by.into(),
        }
    }
}

/// The detail of a `tool_outside_host_set` refusal: the model-facing names
/// of the plan's tools that are not in the host's fixed set, sorted.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolOutsideHostSetDetail {
    pub names: Vec<String>,
}

impl ToolOutsideHostSetDetail {
    pub fn new(names: Vec<String>) -> Self {
        Self { names }
    }
}

/// A tool's definition as a host registers it: what decides whether a
/// plan's tool is inside a fixed host tool set.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolDefinition {
    /// The model-facing name.
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

impl ToolDefinition {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
        }
    }
}

/// The names of the `offered` tools outside the `host` set, sorted and each
/// once: a tool is inside only when the host registered a definition
/// identical in name, description and input schema. A kept name with a
/// changed description or schema is outside. Empty when every tool is
/// inside.
pub fn outside_host_set(host: &[ToolDefinition], offered: &[ToolDefinition]) -> Vec<String> {
    let mut names: Vec<String> = offered
        .iter()
        .filter(|tool| !host.contains(tool))
        .map(|tool| tool.name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// How a `session.refresh` stands against the generations the runner has
/// accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshOrder {
    /// A generation above every accepted one: a new change.
    New,
    /// An identical repeat of an accepted refresh: answer as before.
    Repeat,
    /// Any other generation at or below the accepted one: refused
    /// `generation_stale`.
    Stale,
}

/// Classify a refresh of `generation`, with `plan_identity` and `policy`.
/// `accepted` is the highest accepted generation (`0` before any) and
/// `earlier` the plan identity and policy accepted under `generation`, if
/// it was.
pub fn refresh_order(
    accepted: u64,
    generation: u64,
    plan_identity: &str,
    policy: &str,
    earlier: Option<(&str, &str)>,
) -> RefreshOrder {
    refresh_order_with_refetch(
        accepted,
        generation,
        (plan_identity, policy, None),
        earlier.map(|(plan, policy)| (plan, policy, None)),
    )
}

/// Plan identity, policy and the optional list as accepted for a generation.
pub type VersionedRefreshIdentity<'a> = (&'a str, &'a str, Option<&'a [String]>);

/// Classify a refresh including the exact `refetch` list for repeat detection.
pub fn refresh_order_with_refetch(
    accepted: u64,
    generation: u64,
    identity: VersionedRefreshIdentity<'_>,
    earlier: Option<VersionedRefreshIdentity<'_>>,
) -> RefreshOrder {
    if generation > accepted {
        RefreshOrder::New
    } else if earlier == Some(identity) {
        RefreshOrder::Repeat
    } else {
        RefreshOrder::Stale
    }
}

pub(crate) fn decode_refetch<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(decoder)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("invalid refetch: {error}")))
}

/// Refuse an explicit `refetch` without `tool_versions` as `invalid_params`,
/// naming this field. The runner also checks the ids against the request plan.
pub fn check_refetch(refetch: Option<&[String]>, tool_versions: bool) -> Result<(), &'static str> {
    if refetch.is_some() && !tool_versions {
        return Err("refetch");
    }
    Ok(())
}

/// Check an owner send's plan while a change may be pending: a plan that is
/// the effective one or the latest accepted one is not drift. Anything else
/// is `plan_drift`, whose `frozen` names the latest accepted plan (the
/// effective one when nothing was accepted since).
pub fn check_send_drift(
    effective: Option<&str>,
    accepted: Option<&str>,
    sent: &str,
) -> Result<(), PlanDriftDetail> {
    if effective == Some(sent) || accepted == Some(sent) {
        Ok(())
    } else {
        Err(PlanDriftDetail::new(
            accepted.or(effective).map(str::to_owned),
            sent,
        ))
    }
}

/// The plan whose sender and reader admission policy governs now.
///
/// `effective` is the applied plan. `pending` must be the latest durably
/// accepted refresh plan, not a fetched candidate awaiting acceptance. It
/// wins regardless of rung, rebuild status or a run in progress. When that
/// refresh applies, move its plan to `effective` and clear `pending`; when
/// replaced, pass the replacement. Identical repeats do not change either.
/// Do not use this helper to select model text, tools or other plan members:
/// those still follow the next-run rule.
pub fn admission_plan<'a>(
    effective: &'a Map<String, Value>,
    pending: Option<&'a Map<String, Value>>,
) -> &'a Map<String, Value> {
    pending.unwrap_or(effective)
}

/// Which plan decides the hooks of a new message or a new run
/// (CONTRACT §10.2, "Hooks at acceptance"). Made by [`hook_plan`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HookPlan<'a> {
    /// The latest accepted plan: the source of `step_transform_items` and of
    /// `user_grants`, and of nothing else.
    pub hooks: &'a Map<String, Value>,
    /// The plan in force: the source of everything else that a hook call
    /// needs, such as the reduction owner, the operations that a tool's catalog
    /// entry accepts on its results, the session's tools and the `plan_id`.
    pub applied: &'a Map<String, Value>,
}

impl<'a> HookPlan<'a> {
    /// The step-transform items to call, in plan order; empty when the latest
    /// accepted plan has none. The step-transform crate's `hook_order` gives
    /// the order for one hook, and its `plan_user_grants` reads the grants from
    /// [`Self::hooks`].
    pub fn step_transform_items(&self) -> &'a [Value] {
        self.hooks
            .get("step_transform_items")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    /// The session's compaction provider, which alone may rewrite what was
    /// written: that of the plan in force, not of a plan that still waits.
    pub fn reduction_owner(&self) -> Option<&'a str> {
        self.applied
            .get("compaction_item")?
            .get("provider")?
            .as_str()
    }

    /// The `plan_id` of the hook calls: the identity of the plan whose tools
    /// and system text the model sees. A module that a refresh added is asked
    /// under the id of a plan that doesn't name it yet.
    pub fn plan_id(&self) -> String {
        crate::content_digest::content_digest(&Value::Object(self.applied.clone()))
    }
}

/// The plans that decide the hooks of a message accepted now, and of a run
/// that starts now, on a runner declaring `hooks_at_acceptance`.
///
/// `effective` and `pending` are those of [`admission_plan`]: the plan in
/// force, and the latest durably accepted refresh plan while the rest of it
/// waits. Without a pending one both sources are `effective`. A runner without
/// the group calls the hooks of `effective` alone.
///
/// Ask for each accepted message, for its `pre_user` hooks, and when a run
/// starts. Keep the plan that a run got its hooks from with the run, across a
/// restart too, and ask [`hooks_in_force`] before every later hook call of the
/// run. Don't give a message whose hooks have run to them again.
pub fn hook_plan<'a>(
    effective: &'a Map<String, Value>,
    pending: Option<&'a Map<String, Value>>,
) -> HookPlan<'a> {
    HookPlan {
        hooks: pending.unwrap_or(effective),
        applied: effective,
    }
}

/// The hooks that may still be asked in a run that is going on, and the grants
/// that still count (CONTRACT §10.2). Made by [`hooks_in_force`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HooksInForce<'a> {
    run: &'a Map<String, Value>,
    accepted: &'a Map<String, Value>,
}

/// One subscription to call.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct HookInForce<'a> {
    /// The item's index in the run plan's `step_transform_items`.
    pub item_index: usize,
    /// The run plan's item, with its `provider`, `preset` and `params`.
    pub item: &'a Value,
    /// The run plan's subscription. Its order, time limit and `on_unavailable`
    /// count. Don't read `tools`, `ops` or `reads_structured` here.
    pub subscription: &'a Value,
    /// The operations that the provider may answer with: those that both plans
    /// name for this tool. An answer with any other is disallowed.
    pub ops: Vec<&'a str>,
    /// Whether the provider gets a result's structured data: only when both
    /// plans say `reads_structured` for this tool.
    pub reads_structured: bool,
}

/// What of a run's hooks is left. `run_plan` is the plan the run got its hooks
/// from when it started ([`HookPlan::hooks`] at that time), `accepted_plan` the
/// latest accepted one, which is the same plan until a refresh is accepted.
///
/// Call this right before each `post_assistant`, `pre_tool` and `post_tool`
/// call, also after a restart, and for the time limits of hooks that a runner
/// adds to the time it waits for a tool. What a person took away since the run
/// started is gone from it, and what they added is not in it: that waits for
/// the next run. A message that the runner accepts during the run gets its
/// `pre_user` hooks from [`hook_plan`].
pub fn hooks_in_force<'a>(
    run_plan: &'a Map<String, Value>,
    accepted_plan: &'a Map<String, Value>,
) -> HooksInForce<'a> {
    HooksInForce {
        run: run_plan,
        accepted: accepted_plan,
    }
}

fn members<'a>(value: Option<&'a Value>, member: &str) -> &'a [Value] {
    value
        .and_then(|value| value.get(member))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn list<'a>(plan: &'a Map<String, Value>, member: &str) -> &'a [Value] {
    plan.get(member)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Whether a planned subscription is for this hook call. An absent `tools`
/// covers every tool.
fn covers(subscription: &Value, hook: &str, phase: Option<&str>, tool: Option<&str>) -> bool {
    subscription["hook"] == hook
        && subscription.get("phase").and_then(Value::as_str) == phase
        && subscription.get("tools").is_none_or(|_| {
            members(Some(subscription), "tools")
                .iter()
                .any(|name| tool.is_some_and(|tool| name == tool))
        })
}

impl<'a> HooksInForce<'a> {
    /// The subscriptions to call for `hook`, in the run plan's order. `phase`
    /// is there on `pre_tool` alone, and `tool` on `pre_tool` and `post_tool`.
    ///
    /// The run plan's subscription is in the list only if the accepted plan
    /// subscribes the same provider to the same hook, and on `pre_tool` the same
    /// phase, with a `tools` filter that covers the tool as well. The order in
    /// which granted providers come first or last stays that of the run, too:
    /// use the run plan's grants with the step-transform crate's `hook_order`,
    /// and [`Self::grants`] to check the answers.
    pub fn asked(
        &self,
        hook: &str,
        phase: Option<&str>,
        tool: Option<&str>,
    ) -> Vec<HookInForce<'a>> {
        let mut asked = Vec::new();
        for (item_index, item) in list(self.run, "step_transform_items").iter().enumerate() {
            for subscription in members(Some(item), "subscriptions") {
                if !covers(subscription, hook, phase, tool) {
                    continue;
                }
                let accepted: Vec<&Value> = list(self.accepted, "step_transform_items")
                    .iter()
                    .filter(|other| other["provider"] == item["provider"])
                    .flat_map(|other| members(Some(other), "subscriptions"))
                    .filter(|other| covers(other, hook, phase, tool))
                    .collect();
                if accepted.is_empty() {
                    continue;
                }
                let reads = |subscription: &Value| subscription["reads_structured"] == true;
                let both_name = |op: &&Value| {
                    accepted
                        .iter()
                        .any(|other| members(Some(other), "ops").contains(op))
                };
                let ops = members(Some(subscription), "ops").iter().filter(both_name);
                asked.push(HookInForce {
                    item_index,
                    item,
                    subscription,
                    ops: ops.filter_map(Value::as_str).collect(),
                    reads_structured: reads(subscription)
                        && accepted.iter().any(|other| reads(other)),
                });
            }
        }
        asked
    }

    /// The user grants that both plans have, as a plan's `user_grants` member
    /// alone: hand it to the step-transform crate's `plan_user_grants`. A grant
    /// for `post_tool` keeps the tools that both name.
    pub fn grants(&self) -> Map<String, Value> {
        let accepted = list(self.accepted, "user_grants");
        let mut both = Vec::new();
        for grant in list(self.run, "user_grants") {
            let same = |other: &&Value| {
                other["module"] == grant["module"] && other["hook"] == grant["hook"]
            };
            if !accepted.iter().any(|other| same(&other)) {
                continue;
            }
            let mut kept = grant.clone();
            if let Some(tools) = kept.get_mut("tools").and_then(Value::as_array_mut) {
                tools.retain(|tool| {
                    accepted
                        .iter()
                        .filter(same)
                        .any(|other| members(Some(other), "tools").contains(tool))
                });
            }
            both.push(kept);
        }
        Map::from_iter([("user_grants".to_owned(), Value::Array(both))])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{baseline::BaselineReply, capabilities, errors, ops, vectors};

    #[test]
    fn the_latest_accepted_plan_decides_the_hooks_and_nothing_else() {
        let file = vectors::load("hooks-at-acceptance.json");
        for case in vectors::cases(&file, "plans") {
            let name = case["name"].as_str().unwrap();
            let effective = case["effective"].as_object().unwrap();
            let pending = case.get("pending").and_then(Value::as_object);
            let plan = hook_plan(effective, pending);
            let providers: Vec<&Value> = plan
                .step_transform_items()
                .iter()
                .map(|item| &item["provider"])
                .collect();
            assert_eq!(serde_json::json!(providers), case["providers"], "{name}");
            let grants = plan.hooks.get("user_grants").unwrap_or(&Value::Null);
            assert_eq!(*grants, case["user_grants"], "{name}");
            assert_eq!(plan.reduction_owner(), case["reduction_owner"].as_str());
            assert_eq!(plan.plan_id(), case["plan_id"].as_str().unwrap(), "{name}");
        }
    }

    #[test]
    fn a_run_going_on_keeps_only_the_hooks_that_the_accepted_plan_still_has() {
        let file = vectors::load("hooks-at-acceptance.json");
        for case in vectors::cases(&file, "in_force") {
            let name = case["name"].as_str().unwrap();
            let hooks = hooks_in_force(
                case["run_plan"].as_object().unwrap(),
                case["accepted_plan"].as_object().unwrap(),
            );
            for call in case["calls"].as_array().unwrap() {
                let asked: Vec<Value> = hooks
                    .asked(
                        call["hook"].as_str().unwrap(),
                        call.get("phase").and_then(Value::as_str),
                        call.get("tool").and_then(Value::as_str),
                    )
                    .into_iter()
                    .map(|hook| {
                        serde_json::json!({"provider": hook.item["provider"],
                            "budget_ms": hook.subscription["budget_ms"],
                            "ops": hook.ops,
                            "reads_structured": hook.reads_structured})
                    })
                    .collect();
                assert_eq!(Value::Array(asked), call["asked"], "{name}: {call}");
            }
            assert_eq!(hooks.grants()["user_grants"], case["user_grants"], "{name}");
        }
    }

    #[test]
    fn tool_versions_refetch_is_gated_and_part_of_repeat_identity() {
        let file = vectors::load("session-change.json");
        let wire = file["requests"][0]["request"].clone();
        let request: RefreshRequest = vectors::round_trip("refetch", &wire);
        let relaunch: RelaunchRefreshRequest = vectors::round_trip("relaunch refetch", &wire);
        assert_eq!(RelaunchRefreshRequest::from(request.clone()), relaunch);
        let notes: crate::plan_notes::PlanNotesRefreshRequest =
            vectors::round_trip("plan notes refetch", &wire);
        assert_eq!(
            crate::plan_notes::PlanNotesRefreshRequest::from(request.clone()),
            notes
        );
        assert_eq!(
            request.refetch.as_deref(),
            Some(["example.tools".to_owned()].as_slice())
        );
        let error = check_refetch(request.refetch.as_deref(), false).unwrap_err();
        assert_eq!(
            file["tool_versions"]["non_declaring_refusal"]["code"],
            errors::INVALID_PARAMS
        );
        assert_eq!(
            file["tool_versions"]["non_declaring_refusal"]["detail"]["field"],
            error
        );
        assert_eq!(check_refetch(request.refetch.as_deref(), true), Ok(()));
        let identity = (
            "same-plan",
            request.policy.as_str(),
            request.refetch.as_deref(),
        );
        assert_eq!(
            refresh_order_with_refetch(4, 5, identity, None),
            RefreshOrder::New
        );
        assert_eq!(
            refresh_order_with_refetch(5, 5, identity, Some(identity)),
            RefreshOrder::Repeat
        );
        assert_eq!(
            refresh_order_with_refetch(
                5,
                5,
                identity,
                Some(("same-plan", request.policy.as_str(), None))
            ),
            RefreshOrder::Stale
        );
        let mut malformed = wire;
        malformed["refetch"] = Value::Null;
        assert!(serde_json::from_value::<RefreshRequest>(malformed)
            .unwrap_err()
            .to_string()
            .contains("refetch"));
    }

    #[test]
    fn tool_versions_event_decodes_without_resetting_the_display() {
        use crate::live::{LiveEvent, ToolChanged};
        let file = vectors::load("session-change.json");
        let wire = &file["tool_versions"]["live_frame"];
        let frame: crate::subscribe::SubscribeEvent = vectors::round_trip("tool changed", wire);
        let expected = LiveEvent::ToolChanged(ToolChanged::new(
            "example.tools",
            "echo",
            wire["event"]["expected"].as_str().unwrap(),
            wire["event"]["current"].as_str().unwrap(),
        ));
        assert_eq!(frame.live_event(), Some(expected.clone()));
        assert_eq!(
            LiveEvent::decode_strict(&wire["event"]),
            Ok(expected.clone())
        );
        assert_eq!(serde_json::to_value(expected).unwrap(), wire["event"]);
        let future = serde_json::json!({"type":"unrecognized_event"});
        assert_eq!(
            serde_json::from_value::<LiveEvent>(future.clone()).unwrap(),
            LiveEvent::DisplayReset
        );
        assert!(LiveEvent::decode_strict(&future).is_err());
    }

    #[test]
    fn requests_round_trip_and_refuse_unknown_fields() {
        let file = vectors::load("session-change.json");
        for case in vectors::cases(&file, "requests") {
            let name = case["name"].as_str().unwrap();
            let op = case["op"].as_str().unwrap();
            let request = &case["request"];
            match op {
                ops::SESSION_REFRESH => {
                    let decoded: RefreshRequest = vectors::round_trip(name, request);
                    assert_eq!(decoded.check_policy(), Ok(()), "{name}");
                }
                ops::SESSION_REFRESH_POLICY => {
                    let decoded: RefreshPolicyRequest = vectors::round_trip(name, request);
                    assert_eq!(decoded.check_policy(), Ok(()), "{name}");
                }
                ops::SESSION_FLUSH_PREFIX => {
                    vectors::round_trip::<FlushPrefixRequest>(name, request);
                }
                other => panic!("{name}: {other} is not a session_change op"),
            }
        }
        for case in vectors::cases(&file, "refused_requests") {
            let name = case["name"].as_str().unwrap();
            let request = case["request"].clone();
            let field = case["field"].as_str().unwrap();
            let refused = match case["op"].as_str().unwrap() {
                ops::SESSION_REFRESH => match serde_json::from_value::<RefreshRequest>(request) {
                    Ok(decoded) => decoded.check_policy() == Err(field),
                    Err(error) => error.to_string().contains(field),
                },
                ops::SESSION_REFRESH_POLICY => {
                    match serde_json::from_value::<RefreshPolicyRequest>(request) {
                        Ok(decoded) => decoded.check_policy() == Err(field),
                        Err(error) => error.to_string().contains(field),
                    }
                }
                ops::SESSION_FLUSH_PREFIX => serde_json::from_value::<FlushPrefixRequest>(request)
                    .is_err_and(|error| error.to_string().contains(field)),
                other => panic!("{name}: {other}"),
            };
            assert!(refused, "{name}: not refused naming {field}");
        }
    }

    #[test]
    fn answers_round_trip_and_keep_their_rules() {
        let file = vectors::load("session-change.json");
        let mut shapes = Vec::new();
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let answer = &case["answer"];
            match case["op"].as_str().unwrap() {
                ops::SESSION_REFRESH => {
                    let reply: RefreshReply = vectors::round_trip(name, answer);
                    assert_eq!(
                        reply.accepted_generation, reply.pending.generation,
                        "{name}"
                    );
                    assert!(
                        rungs::ALL.contains(&reply.pending.policy.as_str()),
                        "{name}"
                    );
                    shapes.push((reply.run_in_progress, reply.applies_from_next_run));
                }
                ops::SESSION_REFRESH_POLICY => {
                    vectors::round_trip::<RefreshPolicyReply>(name, answer);
                }
                ops::SESSION_FLUSH_PREFIX => {
                    vectors::round_trip::<FlushPrefixReply>(name, answer);
                }
                other => panic!("{name}: {other}"),
            }
        }
        for shape in [(false, true), (true, true), (false, false), (true, false)] {
            assert!(shapes.contains(&shape), "no refresh answer {shape:?}");
        }
        // After a lost reply, `session.baseline` recovers durable change state,
        // not the refresh answer's reply-time flags.
        for case in vectors::cases(&file, "baselines_after_refresh") {
            let name = case["name"].as_str().unwrap();
            let reply: BaselineReply = vectors::round_trip(name, &case["answer"]);
            let baseline = reply.baseline.expect(name);
            let refreshed: RefreshReply = serde_json::from_value(case["refresh"].clone()).unwrap();
            assert_eq!(
                baseline.accepted_generation, refreshed.accepted_generation,
                "{name}"
            );
            match &baseline.pending {
                Some(pending) => assert_eq!(pending, &refreshed.pending, "{name}"),
                None => {
                    assert!(
                        baseline.applied_generation >= refreshed.accepted_generation,
                        "{name}"
                    );
                    assert_eq!(
                        baseline.effective.as_ref().map(|e| e.generation),
                        Some(baseline.applied_generation),
                        "{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn refusals_carry_their_typed_detail() {
        let file = vectors::load("session-change.json");
        let group = capabilities::group_ops(capabilities::SESSION_CHANGE).unwrap();
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            assert!(group.contains(&case["op"].as_str().unwrap()), "{name}");
            let refusal = &case["refusal"];
            let detail = &refusal["detail"];
            match refusal["code"].as_str().unwrap() {
                errors::RUNG_UNSUPPORTED => {
                    let detail: RungUnsupportedDetail = vectors::round_trip(name, detail);
                    assert!(
                        [surfaces::TOOLS, surfaces::SYSTEM_TEXT].contains(&detail.surface.as_str()),
                        "{name}"
                    );
                }
                errors::GENERATION_STALE => {
                    vectors::round_trip::<GenerationStaleDetail>(name, detail);
                }
                errors::PENDING_SUPERSEDED => {
                    let detail: PendingSupersededDetail = vectors::round_trip(name, detail);
                    assert!(detail.pending > detail.generation, "{name}");
                }
                errors::ALREADY_APPLIED => {
                    vectors::round_trip::<AlreadyAppliedDetail>(name, detail);
                }
                errors::TOOL_OUTSIDE_HOST_SET => {
                    let detail: ToolOutsideHostSetDetail = vectors::round_trip(name, detail);
                    assert!(!detail.names.is_empty(), "{name}");
                }
                errors::PLAN_DRIFT => {
                    vectors::round_trip::<PlanDriftDetail>(name, detail);
                }
                errors::FETCH_UNAVAILABLE | errors::PLAN_STALE | errors::TOOL_NAME_COLLISION => {}
                errors::SEND_ID_REUSE => {
                    assert!(errors::refused_field(errors::SEND_ID_REUSE, Some(detail)).is_some());
                }
                other => panic!("{name}: {other} is not a session_change refusal"),
            }
        }
    }

    #[test]
    fn host_set_membership_is_by_whole_definition() {
        let file = vectors::load("session-change.json");
        for case in vectors::cases(&file, "host_set") {
            let name = case["name"].as_str().unwrap();
            let host: Vec<ToolDefinition> = serde_json::from_value(case["host"].clone()).unwrap();
            let offered: Vec<ToolDefinition> =
                serde_json::from_value(case["offered"].clone()).unwrap();
            let outside: Vec<String> = serde_json::from_value(case["outside"].clone()).unwrap();
            assert_eq!(outside_host_set(&host, &offered), outside, "{name}");
        }
    }

    #[test]
    fn generations_and_drift_classify_as_recorded() {
        let file = vectors::load("session-change.json");
        for case in vectors::cases(&file, "generations") {
            let name = case["name"].as_str().unwrap();
            let earlier = case["earlier"]
                .as_object()
                .map(|e| (e["plan"].as_str().unwrap(), e["policy"].as_str().unwrap()));
            let order = refresh_order(
                case["accepted"].as_u64().unwrap(),
                case["generation"].as_u64().unwrap(),
                case["plan"].as_str().unwrap(),
                case["policy"].as_str().unwrap(),
                earlier,
            );
            let expected = match case["order"].as_str().unwrap() {
                "new" => RefreshOrder::New,
                "repeat" => RefreshOrder::Repeat,
                "stale" => RefreshOrder::Stale,
                other => panic!("{name}: {other}"),
            };
            assert_eq!(order, expected, "{name}");
        }
        for case in vectors::cases(&file, "drift") {
            let name = case["name"].as_str().unwrap();
            let result = check_send_drift(
                case["effective"].as_str(),
                case["accepted"].as_str(),
                case["sent"].as_str().unwrap(),
            );
            match case.get("refused") {
                None => assert_eq!(result, Ok(()), "{name}"),
                Some(detail) => {
                    assert_eq!(
                        result,
                        Err(serde_json::from_value(detail.clone()).unwrap()),
                        "{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn relaunch_refresh_required_is_additive_and_strict() {
        let wire: Value =
            serde_json::from_str(crate::vectors::file("refresh-relaunch-required.json").unwrap())
                .unwrap();
        let request: RelaunchRefreshRequest = serde_json::from_value(wire.clone()).unwrap();
        assert!(request.required());
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
        assert!(serde_json::from_value::<RefreshRequest>(wire.clone()).is_err());
        let plain = RefreshRequest::new(Map::new(), crate::rungs::IMMEDIATELY, 1);
        let extended = RelaunchRefreshRequest::from(plain.clone());
        assert!(!extended.required());
        assert_eq!(
            serde_json::to_value(extended).unwrap(),
            serde_json::to_value(plain).unwrap()
        );
        let built = RelaunchRefreshRequest::new(Map::new(), crate::rungs::IMMEDIATELY, 1)
            .with_required(true);
        assert!(built.required());
        let mut unknown = wire;
        unknown["unexpected"] = true.into();
        assert!(serde_json::from_value::<RelaunchRefreshRequest>(unknown).is_err());
    }
}
