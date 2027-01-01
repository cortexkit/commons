//! `session.baseline`: what the session froze, and what has changed since.
//!
//! Required of every runner and answered only to the session's owner (any
//! other caller is refused `scope_owner_mismatch`). The admission reply
//! carries the same facts as a hint; after a lost reply, or after a prefix
//! rebuild applied a change, the owner reads `session.baseline` instead of
//! guessing. A runner that has not yet seen the session's first request
//! answers `not_yet`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The `session.baseline` request. It takes no fields, and refuses any.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineRequest {}

/// Answer states. A decoder keeps any other value as a plain string
/// rather than failing.
pub mod states {
    /// The runner has not yet seen the session's first request, so it has
    /// no baseline. The owner skips its change checks until it has one.
    pub const NOT_YET: &str = "not_yet";
    /// `baseline` carries the session's baseline.
    pub const READY: &str = "ready";
}

/// The `session.baseline` answer. Decoded leniently.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BaselineReply {
    /// One of [`states`]; any other value decodes as a plain string.
    pub state: String,
    /// Present exactly when `state` is `ready`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Baseline>,
}

impl BaselineReply {
    pub fn not_yet() -> Self {
        Self {
            state: states::NOT_YET.into(),
            baseline: None,
        }
    }

    pub fn ready(baseline: Baseline) -> Self {
        Self {
            state: states::READY.into(),
            baseline: Some(baseline),
        }
    }

    pub fn is_not_yet(&self) -> bool {
        self.state == states::NOT_YET
    }
}

/// A session's baseline: the same facts in the admission reply and in
/// `session.baseline`.
///
/// Non-exhaustive so later optional members are additive: use
/// [`Baseline::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Baseline {
    /// Each fetched plan item's frozen digest and preflight digest.
    pub items: Vec<BaselineItem>,
    /// Optional plan items recorded as absent at admission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent_items: Vec<AbsentItem>,
    /// The composition digest of the latest prefix rebuild, or of the start
    /// record before any: with `tool_names`, the frozen-prefix digest. Absent
    /// on a session admitted without a fetch plan, which has no composition;
    /// present whenever the session was admitted with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition_digest: Option<String>,
    /// The model-facing tool names of the latest prefix rebuild, or of the
    /// start record.
    pub tool_names: Vec<String>,
    /// The latest applied change, absent while none has applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<EffectiveBaseline>,
    /// The highest change generation the runner accepted. `0` before any.
    #[serde(default)]
    pub accepted_generation: u64,
    /// The highest change generation a prefix rebuild or an append applied.
    /// `0` before any.
    #[serde(default)]
    pub applied_generation: u64,
    /// The pending change and its policy, when one is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingChange>,
    /// Most recent failed relaunch of `pending`; cleared on apply or supersession.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_failure: Option<RelaunchFailure>,
    /// The change-policy rungs this session supports, per surface. Absent
    /// when the runner declares none yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rungs: Option<Rungs>,
    /// Session-level capabilities, keyed by name
    /// ([`crate::capabilities::session`]), each declared with `true`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub session_capabilities: Map<String, Value>,
    /// Frozen commands and their declaring providers, never model tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_commands: Vec<crate::user_commands::FrozenUserCommand>,
}

impl Baseline {
    pub fn with_user_commands(
        mut self,
        commands: Vec<crate::user_commands::FrozenUserCommand>,
    ) -> Self {
        self.user_commands = commands;
        self
    }
    /// The baseline of a session admitted with a fetch plan.
    pub fn new(
        items: Vec<BaselineItem>,
        composition_digest: impl Into<String>,
        tool_names: Vec<String>,
    ) -> Self {
        Self {
            items,
            composition_digest: Some(composition_digest.into()),
            tool_names,
            ..Self::default()
        }
    }

    /// The baseline of a session admitted without a fetch plan: no items, no
    /// absent items and no composition digest, only the tool names it runs
    /// with.
    pub fn plan_less(tool_names: Vec<String>) -> Self {
        Self {
            tool_names,
            ..Self::default()
        }
    }

    /// Whether the plan-shaped members agree with each other. A baseline
    /// without a composition digest belongs to a session admitted without a
    /// fetch plan, so it can have neither fetched items nor absent ones; a
    /// baseline with either must carry the digest its plan produced.
    pub fn plan_consistent(&self) -> bool {
        self.composition_digest.is_some() || (self.items.is_empty() && self.absent_items.is_empty())
    }

    pub fn with_absent_items(mut self, absent_items: Vec<AbsentItem>) -> Self {
        self.absent_items = absent_items;
        self
    }

    pub fn with_effective(mut self, effective: EffectiveBaseline) -> Self {
        self.effective = Some(effective);
        self
    }

    /// Optional items absent from the plan in force, which may have changed since the prefix.
    pub fn absent_items_in_force(&self) -> &[AbsentItem] {
        self.effective
            .as_ref()
            .map_or(self.absent_items.as_slice(), |effective| {
                &effective.absent_items
            })
    }

    pub fn with_generations(mut self, accepted: u64, applied: u64) -> Self {
        self.accepted_generation = accepted;
        self.applied_generation = applied;
        self
    }

    pub fn with_pending(mut self, pending: PendingChange) -> Self {
        self.pending = Some(pending);
        self
    }

    pub fn with_pending_failure(mut self, failure: RelaunchFailure) -> Self {
        self.pending_failure = Some(failure);
        self
    }

    pub fn with_rungs(mut self, rungs: Rungs) -> Self {
        self.rungs = Some(rungs);
        self
    }

    pub fn with_session_capabilities(mut self, session_capabilities: Map<String, Value>) -> Self {
        self.session_capabilities = session_capabilities;
        self
    }

    /// Whether the session-level capability `name` is declared.
    pub fn declares(&self, name: &str) -> bool {
        self.session_capabilities.get(name) == Some(&Value::Bool(true))
    }
}

/// One fetched plan item's frozen digests.
///
/// Non-exhaustive so later optional members are additive: use
/// [`BaselineItem::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct BaselineItem {
    /// The provider's module id.
    pub provider: String,
    /// Which of the provider's plan items this is, where a provider has more
    /// than one (a tool item and a system-text item, say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// The digest the fetch answered for the item.
    pub item_digest: String,
    /// The provider's preflight digest for the item, which the owner
    /// compares at a turn boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight_digest: Option<String>,
}

impl BaselineItem {
    pub fn new(provider: impl Into<String>, item_digest: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            item: None,
            item_digest: item_digest.into(),
            preflight_digest: None,
        }
    }

    pub fn with_item(mut self, item: impl Into<String>) -> Self {
        self.item = Some(item.into());
        self
    }

    pub fn with_preflight_digest(mut self, preflight_digest: impl Into<String>) -> Self {
        self.preflight_digest = Some(preflight_digest.into());
        self
    }
}

/// An optional plan item that was not fetched, and why.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "AbsentItemWire", into = "AbsentItemWire")]
pub struct AbsentItem {
    pub provider: String,
    /// Open item kind; `system_text` is the only kind currently defined.
    pub kind: String,
    /// Why the item was not fetched, for example `timeout`, `refused` or
    /// `unknown_module`. Any other value decodes as a plain string.
    pub reason: String,
    /// Present exactly when `reason` is `refused`.
    pub provider_code: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct AbsentItemWire {
    provider: String,
    kind: String,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_code: Option<String>,
}

impl TryFrom<AbsentItemWire> for AbsentItem {
    type Error = &'static str;

    fn try_from(wire: AbsentItemWire) -> Result<Self, Self::Error> {
        let item = Self {
            provider: wire.provider,
            kind: wire.kind,
            reason: wire.reason,
            provider_code: wire.provider_code,
        };
        item.check()?;
        Ok(item)
    }
}

impl From<AbsentItem> for AbsentItemWire {
    fn from(item: AbsentItem) -> Self {
        Self {
            provider: item.provider,
            kind: item.kind,
            reason: item.reason,
            provider_code: item.provider_code,
        }
    }
}

impl AbsentItem {
    /// Refuse a missing refusal code or a code attached to a non-refusal.
    /// Runners constructing an item directly must check it before sending.
    pub fn check(&self) -> Result<(), &'static str> {
        if (self.reason == "refused") != self.provider_code.is_some() {
            return Err("provider_code must be present exactly when reason is refused");
        }
        Ok(())
    }
}

/// How the latest applied change was applied.
pub mod applied_by {
    /// The prefix was rebuilt from the new manifest.
    pub const FOLD: &str = "fold";
    /// The change was appended mid-conversation, leaving the prefix intact.
    pub const APPEND: &str = "append";
}

/// The latest applied change.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct EffectiveBaseline {
    pub generation: u64,
    /// One of [`applied_by`]; any other value decodes as a plain string.
    pub applied_by: String,
    pub manifest_digest: String,
    /// Optional items absent from this applied generation, including after an append.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent_items: Vec<AbsentItem>,
}

impl EffectiveBaseline {
    pub fn new(
        generation: u64,
        applied_by: impl Into<String>,
        manifest_digest: impl Into<String>,
    ) -> Self {
        Self {
            generation,
            applied_by: applied_by.into(),
            manifest_digest: manifest_digest.into(),
            absent_items: Vec::new(),
        }
    }

    pub fn with_absent_items(mut self, absent_items: Vec<AbsentItem>) -> Self {
        self.absent_items = absent_items;
        self
    }
}

/// A pending change: the highest generation accepted and not yet applied,
/// with its latest policy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PendingChange {
    pub generation: u64,
    /// A rung name ([`crate::rungs`]); any other value decodes as a plain
    /// string.
    pub policy: String,
}

/// A failed attempt to relaunch the pending generation, not an applied change.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RelaunchFailure {
    pub generation: u64,
    pub reason: String,
    pub attempts: u64,
    /// Unix epoch milliseconds of the most recent attempt.
    pub last_attempt_ms: u64,
}

impl RelaunchFailure {
    pub fn new(
        generation: u64,
        reason: impl Into<String>,
        attempts: u64,
        last_attempt_ms: u64,
    ) -> Self {
        Self {
            generation,
            reason: reason.into(),
            attempts,
            last_attempt_ms,
        }
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn reason(&self) -> &str {
        &self.reason
    }
    pub fn attempts(&self) -> u64 {
        self.attempts
    }
    pub fn last_attempt_ms(&self) -> u64 {
        self.last_attempt_ms
    }
}

/// The rungs a session supports, per surface ([`crate::rungs`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Rungs {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub system_text: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capabilities, errors, rungs, vectors};

    #[test]
    fn baseline_vectors_decode_and_round_trip() {
        let file = vectors::load("baseline.json");
        for case in vectors::cases(&file, "requests") {
            vectors::round_trip::<BaselineRequest>(
                case["name"].as_str().unwrap(),
                &case["request"],
            );
        }
        for case in vectors::cases(&file, "refused_requests") {
            assert!(
                serde_json::from_value::<BaselineRequest>(case["request"].clone()).is_err(),
                "{}",
                case["name"]
            );
        }
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let reply: BaselineReply = vectors::round_trip(name, &case["answer"]);
            assert_eq!(reply.is_not_yet(), reply.baseline.is_none(), "{name}");
            if let Some(baseline) = &reply.baseline {
                assert!(baseline.plan_consistent(), "{name}");
                assert!(
                    baseline.applied_generation <= baseline.accepted_generation,
                    "{name}"
                );
                for rung in baseline.rungs.iter().flat_map(|r| r.tools.iter()) {
                    assert!(rungs::ALL.contains(&rung.as_str()), "{name}: {rung}");
                }
            }
        }
        for case in vectors::cases(&file, "refusals") {
            assert_eq!(case["refusal"]["code"], errors::SCOPE_OWNER_MISMATCH);
        }
    }

    /// A plan-less baseline carries no composition digest and no items, and
    /// one that lacks the digest while holding items is inconsistent.
    #[test]
    fn a_plan_less_baseline_has_no_composition_and_no_items() {
        let file = vectors::load("baseline.json");
        let case = vectors::cases(&file, "answers")
            .iter()
            .find(|case| case["name"] == "admitted without a fetch plan")
            .unwrap();
        let reply: BaselineReply = vectors::round_trip("plan-less", &case["answer"]);
        let baseline = reply.baseline.unwrap();
        assert_eq!(baseline, Baseline::plan_less(baseline.tool_names.clone()));
        assert!(baseline.composition_digest.is_none());
        assert!(baseline.plan_consistent());

        let mut itemised = Baseline::plan_less(vec!["read".into()]);
        itemised.items = vec![BaselineItem::new("aft", "d1")];
        assert!(!itemised.plan_consistent());
        let mut absent = Baseline::plan_less(vec!["read".into()]);
        absent.absent_items = vec![AbsentItem {
            provider: "aft".into(),
            kind: "system_text".into(),
            reason: "timeout".into(),
            provider_code: None,
        }];
        assert!(!absent.plan_consistent());
    }

    #[test]
    fn upstream_absent_item_bytes_round_trip() {
        for name in [
            "admit-optional-text-refused.json",
            "admit-optional-text-timeout.json",
            "admit-optional-text-unknown-provider.json",
        ] {
            let item: AbsentItem =
                vectors::exact_object_round_trip(name, "\"absent_items\": [\n      ", 6);
            assert_eq!(item.kind, "system_text");
            assert!(item.check().is_ok());
        }
    }

    #[test]
    fn the_effective_absences_supersede_the_prefix_in_wire_order() {
        let prefix: Vec<AbsentItem> = serde_json::from_value(serde_json::json!([
            {"provider":"prefix","kind":"tool","reason":"timeout"}
        ]))
        .unwrap();
        let baseline = Baseline::new(Vec::new(), "prefix", Vec::new()).with_absent_items(prefix);
        assert_eq!(baseline.absent_items_in_force()[0].provider, "prefix");

        let wire = serde_json::json!({
            "generation": 2, "applied_by": "append", "manifest_digest": "whole-manifest",
            "composition_digest": "applied-composition",
            "absent_items": [
                {"provider":"optional","kind":"tool","reason":"refused","provider_code":"store_damaged"},
                {"provider":"optional","kind":"system_text","reason":"refused","provider_code":"store_damaged"}
            ]
        });
        let applied: EffectiveBaseline = serde_json::from_value(wire.clone()).unwrap();
        let baseline = baseline.with_effective(applied.clone());
        assert_eq!(baseline.absent_items_in_force().len(), 2);
        assert_eq!(baseline.absent_items_in_force()[0].kind, "tool");
        assert_eq!(baseline.absent_items_in_force()[1].kind, "system_text");
        assert_eq!(
            serde_json::to_value(applied).unwrap()["absent_items"],
            wire["absent_items"]
        );
    }

    #[test]
    fn an_older_effective_answer_without_absences_does_not_read_the_prefix() {
        let old = r#"{"generation":1,"applied_by":"fold","manifest_digest":"manifest"}"#;
        let applied: EffectiveBaseline = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&applied).unwrap(), old);
        let prefix = serde_json::from_value(serde_json::json!([
            {"provider":"prefix","kind":"tool","reason":"timeout"}
        ]))
        .unwrap();
        let baseline = Baseline::new(Vec::new(), "prefix", Vec::new())
            .with_absent_items(prefix)
            .with_effective(applied);
        assert!(baseline.absent_items_in_force().is_empty());
    }

    #[test]
    fn absent_item_requires_provider_code_exactly_for_refused() {
        let file = vectors::load("admit-optional-text-refused.json");
        let mut item = file["expected"]["absent_items"][0].clone();
        item.as_object_mut().unwrap().remove("provider_code");
        assert!(serde_json::from_value::<AbsentItem>(item).is_err());

        for reason in ["timeout", "unknown_module", "future_reason"] {
            let mut item = file["expected"]["absent_items"][0].clone();
            item["reason"] = reason.into();
            assert!(
                serde_json::from_value::<AbsentItem>(item).is_err(),
                "{reason}"
            );
        }

        let mut item = file["expected"]["absent_items"][0].clone();
        item["kind"] = "future_kind".into();
        assert!(serde_json::from_value::<AbsentItem>(item).is_ok());
    }

    #[test]
    fn only_true_declares_a_session_capability() {
        let mut caps = Map::new();
        caps.insert(
            capabilities::session::MID_SESSION_APPENDS.into(),
            Value::Bool(true),
        );
        caps.insert(
            capabilities::session::ORDERED_HOOK_PHASES.into(),
            Value::String("true".into()),
        );
        let baseline = Baseline::new(
            vec![BaselineItem::new("aft", "d1").with_preflight_digest("p1")],
            "c1",
            vec!["read".into()],
        )
        .with_session_capabilities(caps);
        assert!(baseline.declares(capabilities::session::MID_SESSION_APPENDS));
        assert!(!baseline.declares(capabilities::session::ORDERED_HOOK_PHASES));
        let reply = BaselineReply::ready(baseline);
        let encoded = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            serde_json::from_value::<BaselineReply>(encoded).unwrap(),
            reply
        );
    }

    #[test]
    fn pending_failure_is_an_optional_lenient_baseline_extension() {
        let failure = RelaunchFailure::new(3, "host_start_failed", 2, 1700000000000);
        let mut wire = serde_json::to_value(
            Baseline::plan_less(vec![])
                .with_pending(PendingChange {
                    generation: 3,
                    policy: "immediately".into(),
                })
                .with_pending_failure(failure.clone()),
        )
        .unwrap();
        wire["future"] = true.into();
        wire["pending"]["future"] = true.into();
        let baseline: Baseline = serde_json::from_value(wire).unwrap();
        assert_eq!(baseline.pending_failure, Some(failure.clone()));
        assert_eq!(
            (
                failure.generation(),
                failure.reason(),
                failure.attempts(),
                failure.last_attempt_ms()
            ),
            (3, "host_start_failed", 2, 1700000000000)
        );
        assert!(serde_json::to_value(Baseline::default())
            .unwrap()
            .get("pending_failure")
            .is_none());
    }

    #[test]
    fn pending_failure_is_ignored_by_the_0_7_19_baseline_shape() {
        // A rollback may read a session record written by a newer runner.
        // Keep the old fields here rather than using Baseline, whose shape
        // would otherwise grow with the producer and hide a compatibility bug.
        #[derive(Deserialize, Serialize)]
        struct OldBaseline {
            items: Vec<BaselineItem>,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            absent_items: Vec<AbsentItem>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            composition_digest: Option<String>,
            tool_names: Vec<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            effective: Option<EffectiveBaseline>,
            #[serde(default)]
            accepted_generation: u64,
            #[serde(default)]
            applied_generation: u64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pending: Option<PendingChange>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            rungs: Option<Rungs>,
            #[serde(default, skip_serializing_if = "Map::is_empty")]
            session_capabilities: Map<String, Value>,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            user_commands: Vec<crate::user_commands::FrozenUserCommand>,
        }
        let baseline = Baseline::plan_less(vec!["old_tool".into()])
            .with_generations(3, 0)
            .with_pending(PendingChange {
                generation: 3,
                policy: "immediately".into(),
            });
        let expected = serde_json::to_value(&baseline).unwrap();
        let wire = serde_json::to_value(baseline.with_pending_failure(RelaunchFailure::new(
            3,
            "host_start_failed",
            1,
            1700000000000,
        )))
        .unwrap();
        assert!(wire.get("pending_failure").is_some());
        let old: OldBaseline = serde_json::from_value(wire).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), expected);
    }
}
