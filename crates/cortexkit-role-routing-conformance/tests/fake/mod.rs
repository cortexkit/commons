//! A reference in-process routing provider, used ONLY to test the kit.
//!
//! Conformance runs against real providers. This fake exists so the kit's
//! own tests can show that each check passes a provider that keeps the
//! contract and fails one that breaks it. The property it models:
//!
//! > A provider that reads the caller and the project from the route, never
//! > the body; refuses unknown requirements and consumers by name; answers
//! > the first catalog model that meets the request (after a pin, a project
//! > pin, or an affinity key's still-healthy previous route) on the first
//! > runner that runs it, is in `runners`, and reaches a tool provider
//! > serving every required tag; carries `reset_at_ms` on every timed
//! > refusal; binds each decision to its principal and runner; and keeps
//! > reports, admissions and observations idempotent on their keys.
//!
//! Each field of [`Defects`] breaks exactly one of those rules.

mod continuation;
mod extensions;
mod fork_of;
#[cfg(test)]
mod gateway_catalog;
mod key_search;
mod model_retired;
mod nothing_extra;
mod observe_success;
mod pin_origin;
mod pinnable_models;
mod placement;
mod pool_reset;
mod select_engine;
mod select_media;
mod select_search;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use cortexkit_role_routing_conformance::wire::service_tier::ServiceTier;
use cortexkit_role_routing_conformance::{
    wire::{
        account::{
            Account, AccountForAnswer, AccountForRequest, AccountMode, AccountPin, AccountReason,
            AccountReasonCode, Admission,
        },
        capabilities::{
            SELECT_EXCLUDE_PROVIDERS, SELECT_HARNESS, SELECT_HARNESS_CAPABILITIES,
            SELECT_HOLD_CONTROL, SELECT_PREFER, SELECT_TASK_REF,
        },
        describe::{ConsumerEntry, RoleDescribe},
        errors::{NoRouteReason, PinUnavailableReason, Refusal, RefusalCode},
        observe::{parse_account_observe_request, AccountObserveAnswer, Observation, ObserveKind},
        ops, parse_consumer_declarations,
        report::{parse_report_request, ReportAnswer, ReportRequest, RESET_FENCE_CAP_MS},
        select::{
            parse_select_request_serving, PinFallback, PinOutcome, Requirements, RouteRef,
            RunnerRef, SelectAnswer, ToolsRequirement, REQUIREMENT_FIELDS,
        },
        wire, DemandDefaults, ROLE_DECLARATIONS_KEY,
    },
    Catalog, CatalogModel, CatalogModule, CatalogRunner, ConsumerConfig, ConsumerMode, HoldLimits,
    Reply, RouteFailure, RouteStamp, RoutingRoute, RoutingSubject,
};
use serde::Serialize;
use serde_json::{json, Value};
use subc_protocol::ErrorBody;

/// How long a decision stays current.
/// How long ago a wrong expiry lies. The check compares it with the time before
/// its request, so one millisecond is too little on a busy computer.
const PAST_MS: u64 = 60_000;
const DECISION_TTL_MS: u64 = 600_000;

/// Deliberate contract breaks: each field makes the fake violate one rule a
/// check must catch.
#[derive(Clone, Copy, Debug, Default)]
pub struct Defects {
    pub runner_serves_unsupported: bool,
    pub ignore_questions: bool,
    pub ignore_max_cost_usd: bool,
    pub engine_fault: &'static str,
    /// The new check whose contract rule this fake deliberately violates.
    pub extension: Option<&'static str>,
    pub decision_tier_chosen_missing: bool,
    pub repeated_decision_tier_wrong: bool,
    pub account_tier_ignores: bool,
    pub account_tier_skip_fast: bool,
    pub account_tier_undeclared_fast: bool,
    pub continue_exhausted: bool,
    pub continue_provider: bool,
    pub continue_auth: bool,
    pub continue_model: bool,
    pub continue_held: bool,
    pub continue_retry: bool,
    pub continue_changed_question: bool,
    pub continue_unknown_now: bool,
    pub continue_undeclared: bool,
    pub continue_signed_out_offer: bool,
    pub continue_signed_out_fresh: bool,
    pub continue_signed_out_no_spare: bool,
    pub continue_signed_out_undeclared: bool,
    pub continue_select_decisions_only: bool,
    pub continue_foreign_account_decision: bool,
    pub continue_offered_decision_unknown: bool,
    pub tier_ineligible_account: bool,
    pub tier_skips_fast_fallback: bool,
    pub tier_absent_is_fast: bool,
    pub tier_report_refused: bool,
    /// Keeps the parent's account even when another eligible account exists.
    pub ignores_parent_preference: bool,
    /// Refuses rather than falling back to the sole eligible parent account.
    pub refuses_parent_fallback: bool,
    /// Treats disjoint runner candidates as a transient allocator failure.
    pub transient_candidates_disjoint: bool,
    /// Turns model ineligibility into an account hold.
    pub holds_on_eligibility: bool,
    /// Refuses a well-formed pool that has no recorded block.
    pub refuses_unknown_pool: bool,
    /// Uses the wrong detail key for a malformed pool.
    pub malformed_pool_wrong_detail: bool,
    /// Omits pool from admission body equality.
    pub ignores_pool_body: bool,
    /// Omits the parent key from admission body equality.
    pub ignores_parent_body: bool,
    /// Omits the new report members from decision-id body equality.
    pub ignores_report_members: bool,
    /// role.describe states priced_only false for every consumer.
    pub describe_drops_priced_only: bool,
    /// A requirement the provider does not read is dropped, not refused.
    pub ignores_unknown_requirements: bool,
    /// The unknown-consumer check's probe is answered as if configured.
    pub answers_unknown_consumer: bool,
    /// `exclude` is ignored.
    pub ignores_exclude: bool,
    /// `runners` is ignored, so the answer may name a runner outside it.
    pub ignores_runners: bool,
    /// Timed refusals leave out `reset_at_ms`.
    pub drops_reset_at_ms: bool,
    /// A `project_id` member in the select body overrides the route's
    /// project.
    pub reads_scope_from_body: bool,
    /// A report on a decision is accepted from any principal.
    pub accepts_report_from_any_principal: bool,
    /// The same report body again is recorded anew, with a new answer.
    pub rerecords_repeated_report: bool,
    /// A changed outcome after the first replaces it instead of being
    /// refused report_conflict.
    pub overwrites_conflicting_report: bool,
    /// A failure report does not end the decision's affinity preference.
    pub affinity_survives_failure: bool,
    /// `expires_at_ms` is already in the past.
    pub expiry_in_past: bool,
    /// The same admission again is allocated anew, with a new answer.
    pub account_for_reallocates_on_replay: bool,
    /// A changed conversation key under a used admission_id is allocated
    /// instead of being refused admission_conflict.
    pub account_for_ignores_body_change: bool,
    /// A decision_id is honoured from any runner.
    pub account_for_ignores_decision_runner: bool,
    /// A decision_id is honoured for any provider and model.
    pub account_for_ignores_decision_model: bool,
    /// A repeated event_id is applied again and never answered duplicate.
    pub observe_never_duplicate: bool,
    /// Tool capability tags are matched against tool provider module names.
    pub tools_matched_by_module_name: bool,
    /// Serves a declared consumer without either ownership arm.
    pub serves_foreign_consumer: bool,
    /// Ignores a declaration's default when the request omits the demand.
    pub ignores_declared_default: bool,
    /// Applies declared demand after configured demand.
    pub declaration_overrides_config: bool,
    /// Checks the caller principal but ignores the stamped scope owner.
    pub admits_only_declaring_principal: bool,
    /// Trusts module declarations whose catalog entries were not nonce-verified.
    pub trusts_unverified_declarations: bool,
    /// Keeps the first verified owner instead of locking a conflicting name.
    pub first_declarer_wins_conflict: bool,
    /// Names a harness for a runner that declared none.
    pub invents_harness: bool,
    /// Leaves out the harness a runner declared.
    pub drops_harness: bool,
    pub ignores_harness_filter: bool,
    pub echoes_default_harness: bool,
    pub ignores_single_harness: bool,
    pub chooses_first_harness: bool,
    /// With no requested or default program, chooses the first of several declared programs.
    pub chooses_first_without_default: bool,
    pub selects_gateway: bool,
    pub accepts_undeclared_harness: bool,
    pub wrong_harness_refusal: bool,
    /// Moves past a blocked ladder entry even when its reset is within
    /// every limit.
    pub never_holds_entry: bool,
    /// Holds on a blocked entry whose reset is beyond
    /// hold_when_reset_within, as long as it is within the hold limit.
    pub ignores_hold_window: bool,
    /// Holds on a blocked entry whose reset is unknown.
    pub holds_on_unknown_reset: bool,
    /// Takes the hold limit from max_hold alone, ignoring the request's
    /// hold_wait_max_s.
    pub ignores_caller_cap: bool,
    /// Walks the ladder as if hold_ok were true.
    pub holds_despite_hold_ok_false: bool,
    /// With hold_ok false and nothing usable now, falls back to the first
    /// holdable entry in ladder order instead of the soonest.
    pub fallback_in_ladder_order: bool,
    /// accounts_blocked carries the first blocked entry's reset even when it
    /// is later than the earliest known reset.
    pub accounts_blocked_reset_from_first_entry: bool,
    /// accounts_blocked carries a recheck time before the select.
    pub accounts_blocked_reset_in_past: bool,
    /// accounts_blocked carries a reset even when none is known.
    pub accounts_blocked_invents_reset: bool,
    /// A demand-mode consumer is answered a model whose accounts are all
    /// blocked when its reset is within the limits.
    pub holds_in_demand_mode: bool,
    /// account_for naming a decision ignores the cap its select recorded.
    pub account_for_ignores_recorded_cap: bool,
    /// A fallback answer is labelled pinned instead of fell_back.
    pub pin_fallback_labels_pinned: bool,
    /// A fell_back answer omits pin_reason from detail.
    pub pin_fallback_omits_pin_reason: bool,
    /// Ignores prefer and always answers the natural first candidate.
    pub ignores_prefer: bool,
    /// Treats prefer as a pin: answers the first listed route even when it
    /// is not a candidate.
    pub admits_prefer: bool,
    /// Honours prefer among adequate routes, but when no route meets the
    /// request answers the first listed route instead of refusing.
    pub admits_prefer_when_nothing_meets: bool,
    /// Accepts prefer without declaring select_prefer.
    pub accepts_undeclared_prefer: bool,
    /// A fenced report blocks every account and route, not just the
    /// decision's.
    pub fences_wide: bool,
    /// A past reset still fences.
    pub past_reset_fences: bool,
    /// A past reset is refused as invalid_request.
    pub past_reset_refused: bool,
    /// A reset beyond 24 hours is used uncapped.
    pub reset_not_capped: bool,
    /// Accepts a report usage with a bad count or unknown member.
    pub accepts_bad_usage: bool,
    /// Omits usage from decision-id body equality.
    pub ignores_usage_body: bool,
    /// Declares select_exclude_providers but ignores `exclude_providers`.
    pub ignores_exclude_providers: bool,
    /// Honours `exclude_providers` while another route is adequate, but when
    /// every adequate route is from an excluded provider answers the first
    /// of them instead of refusing no_route.
    pub answers_excluded_provider_when_nothing_else: bool,
    /// Accepts exclude_providers without declaring select_exclude_providers.
    pub accepts_undeclared_exclude_providers: bool,
    /// Reverses candidate order when task_ref is present.
    pub task_ref_changes_selection: bool,
    /// Drops task_ref before validation, accepting even malformed values.
    pub accepts_invalid_task_ref: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

struct Decision {
    principal: String,
    route: RouteRef,
    runner: String,
    /// The select request's hold_wait_max_s.
    hold_cap: Option<u64>,
}

struct AffinityEntry {
    decision_id: String,
    /// A failure report on the decision ended the preference.
    ended: bool,
}

/// The pin a conversation holds on an account.
struct ConversationPin {
    id: String,
    generation: u64,
    account: usize,
}

type ObservePair = (String, String);
type ObserveBlock = (String, u64);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ObserveScope {
    Quota(String, Option<String>),
    Credential(ObservePair),
}

impl ObserveScope {
    fn account(&self) -> &str {
        match self {
            Self::Quota(account, _) | Self::Credential((account, _)) => account,
        }
    }
}

type ObserveRetest = (ObserveScope, ObserveBlock);

#[derive(Default)]
struct State {
    rejected_pinnable_cursor: bool,
    key_search: Option<key_search::Budget>,
    paid_overage: Option<String>,
    restricted_decisions: BTreeSet<String>,
    pool_reset: Option<(
        cortexkit_role_routing_conformance::PoolResetFixture,
        Option<u64>,
    )>,
    pin_origin_reserve: Option<(String, Vec<String>)>,
    search: select_search::SearchState,
    observe_blocks: HashMap<ObserveScope, ObserveBlock>,
    observe_retest_next: Option<ObservePair>,
    observe_retests: HashMap<(String, String), ObserveRetest>,
    selection_facts: cortexkit_role_routing_conformance::SelectionFacts,
    runner_declarations:
        BTreeMap<String, cortexkit_role_routing_conformance::wire::RunnerDeclaration>,
    runner_serves: BTreeMap<String, cortexkit_role_llm_runner::serves::Serves>,
    model_input_facts: HashMap<String, cortexkit_role_routing_conformance::ModelInputFacts>,
    engine: select_engine::EngineState,
    extension_answers: HashMap<String, Value>,
    panels: HashMap<
        String,
        (
            String,
            cortexkit_role_routing_conformance::wire::panel::PanelState,
        ),
    >,
    panel_policy: Option<(u8, u8, u8)>,
    pin_slots: HashMap<String, String>,
    continue_credentials: Vec<cortexkit_role_routing_conformance::ContinueCredential>,
    continue_answers: HashMap<
        (String, String),
        (
            cortexkit_role_routing_conformance::wire::account_continue::ContinueRequest,
            cortexkit_role_routing_conformance::wire::account_continue::ContinueAnswer,
        ),
    >,
    tier_plans: BTreeMap<String, Vec<ServiceTier>>,
    concurrency_caps: HashMap<String, u64>,
    concurrency_reservations: HashMap<(String, String), (String, u64)>,
    decision_tiers: HashMap<String, ServiceTier>,
    held_credentials: Vec<String>,
    ineligible: Vec<(String, Option<String>)>,
    consumers: Vec<ConsumerConfig>,
    catalog: Option<Catalog>,
    /// Gateway provider id to its resolved catalog provider, before route expansion.
    gateway_sources: BTreeMap<String, String>,
    /// Filtered route views must not be expanded again and regain removed routes.
    catalog_resolved: bool,
    declarations: BTreeMap<String, (Option<String>, DemandDefaults)>,
    /// (project, consumer) to pin.
    project_pins: HashMap<(String, String), String>,
    /// Route key to the end of its cooldown.
    cooldowns: HashMap<String, u64>,
    decisions: HashMap<String, Decision>,
    /// Account decision id to its owning (runner, admission id).
    account_decisions: HashMap<String, (String, String)>,
    decision_predecessors: HashMap<String, String>,
    /// (principal, consumer, affinity key) to its last decision.
    affinity: HashMap<(String, String, String), AffinityEntry>,
    reports: HashMap<(String, Option<String>), (ReportRequest, ReportAnswer)>,
    /// (runner, admission id) to its first body and answer.
    admissions: HashMap<(String, String), (AccountForRequest, AccountForAnswer)>,
    spend_check_away: bool,
    spend_check_denied: bool,
    unsettled_retry_ms: Option<i64>,
    unsettled_checks: Vec<cortexkit_role_routing_conformance::SpendingQuestion>,
    spend_check_cached_errors: BTreeSet<(String, String)>,
    started_admissions: BTreeSet<(String, String)>,
    finished_admissions: BTreeSet<(String, String)>,
    /// Admissions that `route.account_release` ended before they started.
    released: BTreeSet<(String, String)>,
    conversations: HashMap<String, ConversationPin>,
    warm_rejections: Vec<String>,
    /// (runner, event id) to its observation.
    observations: HashMap<(String, String), Observation>,
    retired_routes: BTreeSet<String>,
    /// Consumer to its ladder entries; a consumer not listed is routed by
    /// demand.
    ladders: HashMap<String, Vec<String>>,
    /// Model provider to (max_hold, hold_when_reset_within), in seconds.
    hold_limits: HashMap<String, (u64, u64)>,
    /// Account id to the end of its blocking window; `None` when unknown.
    blocks: HashMap<String, Option<u64>>,
    signed_out_credentials: Vec<String>,
    billing_empty: BTreeSet<String>,
    billing_refusals: HashMap<(String, String), BTreeSet<String>>,
    /// Account id to its latest usage reading: window, percent used, time.
    usage_readings: HashMap<String, (String, u8, u64)>,
    /// (route key, account id) to the end of a report fence.
    fences: HashMap<(String, String), u64>,
    /// Decision id to the account index its account_for named.
    decision_accounts: HashMap<String, usize>,
    counter: u64,
}

/// The contract's default max_hold and hold_when_reset_within, in seconds.
const DEFAULT_HOLD_S: u64 = 900;

impl State {
    fn observe_block(
        &self,
        pair: &ObservePair,
        pool: &Option<String>,
    ) -> Option<(&ObserveScope, &ObserveBlock)> {
        self.observe_blocks
            .get_key_value(&ObserveScope::Credential(pair.clone()))
            .or_else(|| {
                self.observe_blocks
                    .get_key_value(&ObserveScope::Quota(pair.0.clone(), pool.clone()))
            })
    }

    fn meets_input(
        &self,
        requirements: &Requirements,
        model: &CatalogModel,
        defects: Defects,
    ) -> bool {
        let facts = self.model_input_facts.get(&model.route_key());
        let questions_ok = defects.ignore_questions
            || requirements.questions.is_none_or(|asked| {
                facts
                    .and_then(|facts| facts.max_questions)
                    .is_some_and(|limit| limit >= asked)
            });
        let cost_ok = defects.ignore_max_cost_usd
            || requirements.max_cost_usd.as_ref().is_none_or(|cap| {
                facts
                    .and_then(|facts| facts.input_per_mtok_usd.as_ref())
                    .and_then(serde_json::Number::as_f64)
                    .is_some_and(|price| {
                        price * requirements.input_tokens.unwrap_or_default() as f64 / 1_000_000.0
                            <= cap.as_f64().unwrap()
                    })
            });
        questions_ok && cost_ok
    }

    fn next(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}-{}", self.counter)
    }

    fn hold_limits(&self, provider: &str) -> (u64, u64) {
        self.hold_limits
            .get(provider)
            .copied()
            .unwrap_or((DEFAULT_HOLD_S, DEFAULT_HOLD_S))
    }

    /// Whether the account is fenced for the route at `now`.
    fn fenced(&self, route_key: &str, account_id: &str, now: u64) -> Option<u64> {
        self.fences
            .get(&(route_key.to_owned(), account_id.to_owned()))
            .copied()
            .filter(|reset| *reset > now)
    }

    /// Whether every account of `provider` is blocked at `now`, and if so
    /// the soonest known end of their windows. `None` when an account is
    /// usable, or the provider has no accounts.
    fn blocked(&self, catalog: &Catalog, provider: &str, now: u64) -> Option<Option<u64>> {
        let mut accounts = catalog
            .accounts
            .iter()
            .filter(|account| account.provider == provider)
            .peekable();
        accounts.peek()?;
        let mut soonest: Option<u64> = None;
        for account in accounts {
            match self.blocks.get(&account.account_id) {
                Some(Some(reset)) if *reset > now => {
                    soonest = Some(soonest.map_or(*reset, |s| s.min(*reset)));
                }
                Some(None) => {}
                _ => return None,
            }
        }
        Some(soonest)
    }
}

pub struct FakeSubject {
    /// Recheck exhausted quota after 900 seconds even if its known reset is later.
    pub accounts_blocked_rechecks_early: bool,
    search_control: bool,
    media_control: bool,
    /// Declares select_media_preferred.
    media_preferred_control: bool,
    policy_control: bool,
    model_input_hook: bool,
    extensions: bool,
    pinnable_models: bool,
    panel_calls: Arc<std::sync::atomic::AtomicUsize>,
    /// Reopens an exhausted account once a later reading proves a reset.
    pub uses_saved_resets: bool,
    /// Has the hook that supplies usage readings.
    pub usage_reading_hook: bool,
    continue_control: bool,
    signed_out_control: bool,
    billing_control: bool,
    service_tier_control: bool,
    state: Arc<Mutex<State>>,
    defects: Defects,
    /// Declares select_hold_control.
    hold_control: bool,
    harness_control: bool,
    harness_capabilities_control: bool,
    prefer_control: bool,
    exclude_providers_control: bool,
    task_ref_control: bool,
    /// Reads a request's iq relative to the strongest routable model instead
    /// of on the catalog's own 0-100 scale. The contract leaves that mapping
    /// to the provider, so both readings are correct.
    relative_iq: bool,
}

impl FakeSubject {
    #[allow(dead_code)] // Used by search unit checks, not every shared fake test target.
    pub fn with_search(defects: Defects) -> Self {
        Self {
            search_control: true,
            ..Self::with_media_declarations(defects)
        }
    }
    pub fn with_media(defects: Defects) -> Self {
        Self {
            media_control: true,
            media_preferred_control: true,
            ..Self::new(defects)
        }
    }
    #[allow(dead_code)] // Used by unit checks, not by every shared fake test target.
    pub fn without_media_preferred(defects: Defects) -> Self {
        Self {
            media_preferred_control: false,
            ..Self::with_media(defects)
        }
    }
    #[allow(dead_code)] // Used by unit checks, not by every shared fake test target.
    pub fn with_media_declarations(defects: Defects) -> Self {
        Self {
            policy_control: true,
            ..Self::with_media(defects)
        }
    }
    pub fn with_placement(defects: Defects) -> Self {
        Self {
            policy_control: true,
            ..Self::new(defects)
        }
    }
    pub fn without_continue_control(defects: Defects) -> Self {
        Self {
            continue_control: false,
            ..Self::new(defects)
        }
    }
    pub fn without_signed_out_control(defects: Defects) -> Self {
        Self {
            signed_out_control: false,
            ..Self::new(defects)
        }
    }
    pub fn without_billing_control(defects: Defects) -> Self {
        Self {
            billing_control: false,
            ..Self::new(defects)
        }
    }
    pub fn without_service_tier(defects: Defects) -> Self {
        Self {
            service_tier_control: false,
            ..Self::new(defects)
        }
    }
    pub fn new(defects: Defects) -> Self {
        Self {
            accounts_blocked_rechecks_early: false,
            search_control: false,
            media_control: false,
            media_preferred_control: false,
            policy_control: false,
            model_input_hook: true,
            extensions: true,
            pinnable_models: true,
            panel_calls: Arc::default(),
            uses_saved_resets: false,
            usage_reading_hook: true,
            continue_control: true,
            signed_out_control: true,
            billing_control: true,
            state: Arc::new(Mutex::new(State::default())),
            service_tier_control: true,
            defects,
            hold_control: true,
            harness_control: true,
            harness_capabilities_control: true,
            prefer_control: true,
            exclude_providers_control: true,
            task_ref_control: true,
            relative_iq: false,
        }
    }

    pub fn without_extensions(defects: Defects) -> Self {
        Self {
            extensions: false,
            pinnable_models: false,
            ..Self::new(defects)
        }
    }

    #[allow(dead_code)] // Not every integration test uses this fixture.
    pub fn with_pinnable_models() -> Self {
        Self {
            pinnable_models: true,
            ..Self::without_extensions(Defects::default())
        }
    }

    pub fn without_model_input_hook() -> Self {
        Self {
            model_input_hook: false,
            ..Self::new(Defects::default())
        }
    }

    /// A fake that does not declare select_hold_control.
    pub fn without_hold_control(defects: Defects) -> Self {
        Self {
            hold_control: false,
            ..Self::new(defects)
        }
    }

    pub fn without_harness_control(defects: Defects) -> Self {
        Self {
            harness_control: false,
            ..Self::new(defects)
        }
    }

    #[allow(dead_code)] // Used by unit checks, not every shared fake test target.
    pub fn without_harness_capabilities_control(defects: Defects) -> Self {
        Self {
            harness_capabilities_control: false,
            ..Self::new(defects)
        }
    }

    pub fn without_prefer_control(defects: Defects) -> Self {
        Self {
            prefer_control: false,
            ..Self::new(defects)
        }
    }

    /// A fake that does not declare select_exclude_providers.
    pub fn without_exclude_providers_control(defects: Defects) -> Self {
        Self {
            exclude_providers_control: false,
            ..Self::new(defects)
        }
    }

    pub fn without_task_ref_control(defects: Defects) -> Self {
        Self {
            task_ref_control: false,
            ..Self::new(defects)
        }
    }

    /// A fake that maps a request's iq relative to its strongest routable
    /// model: iq 100 asks for that model's ability, so it is always met.
    pub fn with_relative_iq(defects: Defects) -> Self {
        Self {
            relative_iq: true,
            ..Self::new(defects)
        }
    }
}

#[async_trait]
impl RoutingSubject for FakeSubject {
    async fn prepare_pool_reset(
        &self,
        fixture: &cortexkit_role_routing_conformance::PoolResetFixture,
    ) -> Result<Option<cortexkit_role_routing_conformance::PoolResetBaseline>, String> {
        let time = pool_reset::baseline(fixture);
        self.state.lock().unwrap().pool_reset = Some((fixture.clone(), time));
        Ok(Some(
            cortexkit_role_routing_conformance::PoolResetBaseline::new(time),
        ))
    }

    async fn configure_selection_facts(
        &self,
        facts: &cortexkit_role_routing_conformance::SelectionFacts,
    ) -> Result<(), String> {
        self.state.lock().unwrap().selection_facts = facts.clone();
        Ok(())
    }
    type Route = FakeRoute;

    async fn reset(&self) -> Result<(), String> {
        *self.state.lock().unwrap() = State::default();
        Ok(())
    }

    async fn configure_consumers(&self, consumers: &[ConsumerConfig]) -> Result<(), String> {
        self.state.lock().unwrap().consumers = consumers.to_vec();
        Ok(())
    }

    async fn configure_catalog(&self, catalog: &Catalog) -> Result<(), String> {
        let mut catalog = catalog.clone();
        if self.defects.extension == Some("gateway_serves_ambiguous") {
            // This faulty resolver chooses the first provider instead of
            // leaving a gateway with ambiguous serves unresolved.
            for account in &mut catalog.accounts {
                if account.method == "gateway" && account.serves.len() > 1 {
                    account.serves.truncate(1);
                }
            }
        }
        let mut state = self.state.lock().unwrap();
        state.gateway_sources = FakeRoute::gateway_sources(&catalog);
        state.catalog_resolved = false;
        state.catalog = Some(catalog);
        Ok(())
    }

    async fn configure_account_concurrency(
        &self,
        account_id: &str,
        cap: u64,
    ) -> Result<(), String> {
        if cap == 0 {
            return Err("concurrency caps must be positive".into());
        }
        self.state
            .lock()
            .unwrap()
            .concurrency_caps
            .insert(account_id.into(), cap);
        Ok(())
    }

    async fn configure_pin_origin_reserve(
        &self,
        provider: &str,
        enrolled_principals: &[String],
    ) -> Result<(), String> {
        self.state.lock().unwrap().pin_origin_reserve =
            Some((provider.into(), enrolled_principals.to_vec()));
        Ok(())
    }

    async fn configure_model_input_facts(
        &self,
        facts: &[cortexkit_role_routing_conformance::ModelInputFacts],
    ) -> Result<bool, String> {
        if !self.model_input_hook {
            return Ok(false);
        }
        self.state.lock().unwrap().model_input_facts = facts
            .iter()
            .map(|facts| (facts.route_key.clone(), facts.clone()))
            .collect();
        Ok(true)
    }

    async fn configure_panel_class(
        &self,
        _class: &str,
        size: u8,
        top: u8,
        extra: u8,
    ) -> Result<(), String> {
        self.state.lock().unwrap().panel_policy = Some((size, top, extra));
        Ok(())
    }

    async fn configure_pin_slot(&self, slot: &str, route_key: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .pin_slots
            .insert(slot.into(), route_key.into());
        Ok(())
    }

    async fn configure_continue_credentials(
        &self,
        credentials: &[cortexkit_role_routing_conformance::ContinueCredential],
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.continue_credentials = credentials.to_vec();
        state.catalog.as_mut().unwrap().accounts =
            credentials.iter().map(|c| c.account.clone()).collect();
        state.gateway_sources = FakeRoute::gateway_sources(state.catalog.as_ref().unwrap());
        Ok(())
    }

    async fn configure_usage_reading(
        &self,
        account_id: &str,
        limit_window: &str,
        used_percent: u8,
        observed_at_ms: u64,
    ) -> Result<bool, String> {
        if self.usage_reading_hook {
            self.state.lock().unwrap().usage_readings.insert(
                account_id.into(),
                (limit_window.into(), used_percent, observed_at_ms),
            );
        }
        Ok(self.usage_reading_hook)
    }

    async fn restore_continue_billing_credit(&self, credential_id: &str) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        state.billing_empty.remove(credential_id);
        state.ineligible.retain(|(id, _)| id != credential_id);
        Ok(true)
    }

    async fn configure_service_tiers(
        &self,
        plans: &BTreeMap<String, Vec<ServiceTier>>,
    ) -> Result<(), String> {
        self.state.lock().unwrap().tier_plans = plans.clone();
        Ok(())
    }

    async fn configure_catalog_declarations(
        &self,
        modules: &[CatalogModule],
    ) -> Result<(), String> {
        match self.defects.extension {
            Some("placement_search_declarations_unsupported") => {
                return Err("catalog declarations are not supported by this subject".into());
            }
            Some("placement_search_declarations_error") => {
                return Err("catalog declaration fixture setup failed".into());
            }
            _ => {}
        }
        let mut state = self.state.lock().unwrap();
        state.declarations.clear();
        state.runner_declarations.clear();
        state.engine.configure(
            modules,
            self.defects.engine_fault,
            self.defects.extension.unwrap_or_default(),
        );
        state.search.configure(modules, self.defects.extension);
        for module in modules
            .iter()
            .filter(|module| module.nonce_verified || self.defects.trusts_unverified_declarations)
        {
            let Some(raw) = module.role_declarations.get(ROLE_DECLARATIONS_KEY) else {
                continue;
            };
            let Ok(declaration) = (if self.policy_control {
                cortexkit_role_routing_conformance::wire::declarations::parse_consumer_declarations_serving(raw, cortexkit_role_routing_conformance::wire::capabilities::KNOWN)
            } else {
                parse_consumer_declarations(raw)
            }) else {
                continue;
            };
            if let Some(runner) = declaration.runner {
                state
                    .runner_declarations
                    .insert(module.principal.clone(), runner);
            }
            for consumer in declaration.consumers {
                if self.policy_control
                    && !cortexkit_role_routing_conformance::wire::placement::owns_consumer_name(
                        module
                            .principal
                            .strip_prefix("reserved:")
                            .unwrap_or(&module.principal),
                        &consumer.name,
                    )
                {
                    continue;
                }
                let entry = state
                    .declarations
                    .entry(consumer.name)
                    .or_insert_with(|| (Some(module.principal.clone()), consumer.defaults));
                if entry.0.as_deref() != Some(module.principal.as_str())
                    && !self.defects.first_declarer_wins_conflict
                {
                    entry.0 = None;
                }
            }
        }
        Ok(())
    }

    async fn configure_runner_serves(&self, module: &str, raw: &Value) -> Result<bool, String> {
        if self.defects.runner_serves_unsupported {
            return Ok(false);
        }
        let mut state = self.state.lock().unwrap();
        let harnesses = state
            .runner_declarations
            .get(module)
            .and_then(|r| r.harnesses())
            .or_else(|| {
                state
                    .catalog
                    .as_ref()?
                    .runners
                    .iter()
                    .find(|r| r.module == module)?
                    .harnesses
                    .as_deref()
            });
        let mut snapshot = cortexkit_role_llm_runner::serves::decode_serves(raw, harnesses)
            .map_err(|error| error.to_string())?;
        let last = state
            .runner_serves
            .entry(module.into())
            .or_insert_with(|| cortexkit_role_llm_runner::serves::Serves::new(""));
        if snapshot.generation == last.generation {
            return Ok(true);
        }
        if self.defects.extension == Some("serves_forget_missing") {
            *last = snapshot;
            return Ok(true);
        }
        if let Some(lists) = snapshot.harnesses.take() {
            let previous = last.harnesses.get_or_insert_with(BTreeMap::new);
            for (harness, list) in lists {
                if !list.is_empty() || self.defects.extension != Some("runner_serves_empty_harness")
                {
                    previous.insert(harness, list);
                }
            }
        }
        if snapshot.entries.is_some() {
            last.entries = snapshot.entries;
        }
        last.absent = snapshot.absent;
        last.generation = snapshot.generation;
        Ok(true)
    }

    async fn configure_engine_facts(
        &self,
        facts: &[cortexkit_role_routing_conformance::EngineFacts],
    ) -> Result<(), String> {
        self.state.lock().unwrap().engine.facts = facts.to_vec();
        Ok(())
    }

    async fn advance_clock(&self, ms: u64) -> Result<(), String> {
        self.state.lock().unwrap().engine.elapsed += ms;
        Ok(())
    }

    async fn pin_for_project(
        &self,
        project_id: &str,
        consumer: &str,
        pin: &str,
    ) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .project_pins
            .insert((project_id.to_owned(), consumer.to_owned()), pin.to_owned());
        Ok(())
    }

    async fn cool_down(&self, route_key: &str, until_ms: u64) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .cooldowns
            .insert(route_key.to_owned(), until_ms);
        Ok(())
    }

    async fn configure_consumer_mode(
        &self,
        consumer: &str,
        mode: &ConsumerMode,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        match mode {
            ConsumerMode::Ladder { entries } => {
                state.ladders.insert(consumer.to_owned(), entries.clone());
            }
            _ => {
                state.ladders.remove(consumer);
            }
        }
        Ok(())
    }

    async fn configure_hold_limits(
        &self,
        provider: &str,
        limits: HoldLimits,
    ) -> Result<(), String> {
        self.state.lock().unwrap().hold_limits.insert(
            provider.to_owned(),
            (limits.max_hold_s, limits.hold_when_reset_within_s),
        );
        Ok(())
    }

    async fn block_account(
        &self,
        account_id: &str,
        reset_at_ms: Option<u64>,
    ) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .blocks
            .insert(account_id.to_owned(), reset_at_ms);
        Ok(())
    }

    async fn configure_observe_retest_block(
        &self,
        account_id: &str,
        credential_id: &str,
        kind: &str,
        recorded_at_ms: u64,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let pair = (account_id.to_owned(), credential_id.to_owned());
        let scope = if kind == "quota"
            && self.defects.extension != Some("account_observe_success_quota_shared")
        {
            ObserveScope::Quota(account_id.to_owned(), None)
        } else {
            ObserveScope::Credential(pair.clone())
        };
        state
            .observe_blocks
            .insert(scope, (kind.into(), recorded_at_ms));
        state.observe_retest_next = Some(pair);
        Ok(())
    }

    async fn route(&self, stamp: &RouteStamp) -> Result<FakeRoute, String> {
        Ok(FakeRoute {
            accounts_blocked_rechecks_early: self.accounts_blocked_rechecks_early,
            search_control: self.search_control,
            policy_control: self.policy_control,
            media_control: self.media_control,
            media_preferred_control: self.media_preferred_control,
            extensions: self.extensions,
            pinnable_models: self.pinnable_models,
            panel_calls: Arc::clone(&self.panel_calls),
            uses_saved_resets: self.uses_saved_resets,
            continue_control: self.continue_control,
            signed_out_control: self.signed_out_control,
            billing_control: self.billing_control,
            service_tier_control: self.service_tier_control,
            state: Arc::clone(&self.state),
            defects: self.defects,
            hold_control: self.hold_control,
            harness_control: self.harness_control,
            harness_capabilities_control: self.harness_capabilities_control,
            prefer_control: self.prefer_control,
            exclude_providers_control: self.exclude_providers_control,
            task_ref_control: self.task_ref_control,
            relative_iq: self.relative_iq,
            stamp: stamp.clone(),
            spend_check_wait_consumer: false,
            spending_unsettled_consumer: false,
            keys_exhausted_consumer: false,
        })
    }

    async fn route_with_consumer_capabilities(
        &self,
        stamp: &RouteStamp,
        capabilities: &[&str],
    ) -> Result<Option<FakeRoute>, String> {
        let mut route = self.route(stamp).await?;
        use cortexkit_role_routing_conformance::wire;
        route.spend_check_wait_consumer = wire::accepts_spend_check_wait(capabilities)
            || (route.fault("spend_check_takes_one_word")
                && capabilities.contains(&wire::SPEND_CHECK_WAIT_CONSUMER));
        route.spending_unsettled_consumer =
            capabilities.contains(&wire::SPENDING_UNSETTLED_CONSUMER);
        route.keys_exhausted_consumer = capabilities.contains(&"spend-keys-exhausted/v1");
        Ok(Some(route))
    }

    async fn configure_spend_check_outage(&self, away: bool) -> Result<bool, String> {
        self.state.lock().unwrap().spend_check_away = away;
        Ok(true)
    }

    async fn configure_spend_check_denial(&self, deny: bool) -> Result<bool, String> {
        self.state.lock().unwrap().spend_check_denied = deny;
        Ok(true)
    }

    async fn configure_spending_unsettled(
        &self,
        retry_after_ms: Option<i64>,
    ) -> Result<bool, String> {
        self.state.lock().unwrap().unsettled_retry_ms = retry_after_ms;
        Ok(true)
    }

    async fn spending_unsettled_checks(
        &self,
    ) -> Result<Option<Vec<cortexkit_role_routing_conformance::SpendingQuestion>>, String> {
        Ok(Some(self.state.lock().unwrap().unsettled_checks.clone()))
    }

    async fn spend_check_effects(
        &self,
    ) -> Result<Option<cortexkit_role_routing_conformance::SpendCheckEffects>, String> {
        let state = self.state.lock().unwrap();
        Ok(Some(
            cortexkit_role_routing_conformance::SpendCheckEffects::new(
                state.decisions.len(),
                state.concurrency_reservations.len() + state.conversations.len(),
                state.admissions.len() + state.spend_check_cached_errors.len(),
                state.continue_answers.len(),
            ),
        ))
    }

    async fn configure_key_search_budget(
        &self,
        fixture: &cortexkit_role_routing_conformance::KeySearchBudget,
    ) -> Result<bool, String> {
        self.state
            .lock()
            .unwrap()
            .key_search
            .get_or_insert_with(Default::default)
            .fixture = Some(fixture.clone());
        Ok(true)
    }

    async fn key_search_budget_trace(
        &self,
    ) -> Result<Option<cortexkit_role_routing_conformance::KeySearchBudgetTrace>, String> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .key_search
            .as_ref()
            .map(key_search::Budget::trace))
    }

    async fn restart_for_spending_limits(&self) -> Result<bool, String> {
        if self.defects.extension == Some("key_search_lost_answer") {
            if let Some(budget) = self.state.lock().unwrap().key_search.as_mut() {
                budget.pending.clear();
            }
        }
        Ok(true)
    }

    async fn configure_paid_overage(&self, credential: &str) -> Result<bool, String> {
        if self
            .defects
            .extension
            .is_none_or(|name| !name.starts_with("nothing_extra_"))
        {
            return Ok(false);
        }
        self.state.lock().unwrap().paid_overage = Some(credential.into());
        Ok(true)
    }
}

/// A route to the fake, carrying the caller and scope it was opened under.
pub struct FakeRoute {
    accounts_blocked_rechecks_early: bool,
    search_control: bool,
    media_control: bool,
    /// Declares select_media_preferred.
    media_preferred_control: bool,
    policy_control: bool,
    extensions: bool,
    pinnable_models: bool,
    panel_calls: Arc<std::sync::atomic::AtomicUsize>,
    uses_saved_resets: bool,
    continue_control: bool,
    signed_out_control: bool,
    billing_control: bool,
    service_tier_control: bool,
    state: Arc<Mutex<State>>,
    defects: Defects,
    hold_control: bool,
    harness_control: bool,
    harness_capabilities_control: bool,
    prefer_control: bool,
    exclude_providers_control: bool,
    task_ref_control: bool,
    relative_iq: bool,
    stamp: RouteStamp,
    spend_check_wait_consumer: bool,
    spending_unsettled_consumer: bool,
    keys_exhausted_consumer: bool,
}

#[async_trait]
impl RoutingRoute for FakeRoute {
    async fn request(&self, method: &str, params: &Value) -> Result<Reply, RouteFailure> {
        let mut state = self.state.lock().unwrap();
        let answered = if self.extensions && method == ops::ROUTE_POOL_BLOCK {
            match self.pool_block(params) {
                Ok(body) => return Ok(Reply::Response(body.into())),
                Err(refusal) => Err(refusal),
            }
        } else if let Some(result) = self.engine_op(&mut state, method, params) {
            result
        } else if let Some(result) = self.nothing_extra_op(&mut state, method, params) {
            result
        } else {
            match method {
                ops::ROLE_DESCRIBE => self.describe(&state),
                ops::ROUTE_SELECT
                    if params.get("kind") == Some(&json!("search")) && self.media_control =>
                {
                    self.select_search_route(&mut state, params)
                }
                ops::ROUTE_SELECT if self.fault("select_media_llm_refuses_media") => {
                    let mut params = params.clone();
                    params["requirements"] = json!({"iq":0});
                    params.as_object_mut().unwrap().remove("privacy");
                    params.as_object_mut().unwrap().remove("caller_local");
                    self.select_placement(&mut state, &params)
                }
                ops::ROUTE_SELECT
                    if self.media_control
                        && params
                            .get("kind")
                            .and_then(Value::as_str)
                            .is_some_and(|kind| kind != "llm") =>
                {
                    self.select_media_route(&mut state, params)
                }
                ops::ROUTE_SELECT => self.select_pin_origin(&mut state, params),
                ops::ROUTE_PINNABLE_MODELS if self.pinnable_models => {
                    self.pinnable_models(&mut state, params)
                }
                ops::ROUTE_SELECT_PANEL => self.panel(&mut state, params),
                ops::ROUTE_BUDGET_QUOTE
                | ops::ROUTE_EXPLAIN
                | ops::ROUTE_ACCOUNT_STATUS
                | ops::ROUTE_HEAD_CHOICES
                | ops::ROUTE_CONSUMER_MODELS
                | ops::ROUTE_MEDIA_CHOICES
                | ops::ROUTE_ACCOUNT_RELEASE => self.extension_op(&mut state, method, params),
                ops::ROUTE_REPORT => self.report(&mut state, params),
                ops::ROUTE_ACCOUNT_FOR if params.get("mode") == Some(&json!("continue")) => {
                    self.account_continue(&mut state, params)
                }
                ops::ROUTE_ACCOUNT_FOR if state.key_search.is_some() => {
                    self.search_key(&mut state, params)
                }
                ops::ROUTE_ACCOUNT_FOR => self.account_for(&mut state, params),
                ops::ROUTE_ACCOUNT_OBSERVE if state.key_search.is_some() => {
                    self.observe_key(&mut state, params)
                }
                ops::ROUTE_ACCOUNT_OBSERVE => self.observe_extensions(&mut state, params),
                other => Err(Refusal::invalid_request("method", format!("no op {other}"))),
            }
        };
        Ok(match answered {
            Ok(answer) => {
                Reply::Response(String::from_utf8(wire::reply_body(&answer).unwrap()).unwrap())
            }
            Err(refusal) => {
                let error = ErrorBody::new(refusal.code.as_str(), refusal.message);
                Reply::Error(if refusal.code != RefusalCode::SpendCheckUnavailable {
                    error.with_detail(Value::Object(refusal.detail))
                } else if self.fault("spend_check_adds_detail") {
                    error.with_detail(json!({ "limit_nanos": 1 }))
                } else {
                    error
                })
            }
        })
    }
}

fn to_value<T: Serialize>(answer: T) -> Result<Value, Refusal> {
    Ok(serde_json::to_value(answer).unwrap())
}

/// Whether `model` meets `requirements`. The request's iq is read on a scale
/// whose 100 is `iq_ceiling` on the catalog's own scale: 100 reads it as an
/// absolute value, the strongest routable model's iq reads it relative to
/// that model.
fn meets(requirements: &Requirements, model: &CatalogModel, iq_ceiling: u8) -> bool {
    u32::from(requirements.iq) * u32::from(iq_ceiling) <= u32::from(model.iq) * 100
        && requirements
            .context_window
            .is_none_or(|floor| floor <= model.context_window)
        && requirements
            .max_output_tokens
            .is_none_or(|floor| floor <= model.max_output_tokens)
        && (requirements.tools != Some(ToolsRequirement::Required) || model.tool_calls)
        && requirements
            .modalities
            .iter()
            .flatten()
            .all(|modality| model.modalities.iter().any(|m| m == modality.as_str()))
        && (requirements.structured_output != Some(true) || model.structured_output)
}

impl FakeRoute {
    fn spend_consumer_words(&self) -> Vec<&'static str> {
        use cortexkit_role_routing_conformance::wire::{
            ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPENDING_UNSETTLED_CONSUMER,
            SPEND_CHECK_WAIT_CONSUMER,
        };
        let mut words = Vec::new();
        if self.spend_check_wait_consumer {
            words.extend([SPEND_CHECK_WAIT_CONSUMER, ACCOUNT_FINAL_ON_RESUME_CONSUMER]);
        }
        if self.spending_unsettled_consumer {
            words.push(SPENDING_UNSETTLED_CONSUMER);
        }
        words
    }

    fn check_unsettled(
        &self,
        state: &mut State,
        credential: &str,
        model: &str,
        supplied: Option<&cortexkit_role_routing_conformance::wire::errors::SpendingChoice>,
    ) -> Result<(), Refusal> {
        use cortexkit_role_routing_conformance::wire::{
            accepts_spending_unsettled,
            errors::{SpendingChoice, SpendingUnsettled},
        };
        use cortexkit_role_routing_conformance::SpendingQuestion;
        let refuse = |delay, choice| {
            Refusal::with(
                RefusalCode::SpendingUnsettled,
                "Earlier spending is still being added up.",
                &SpendingUnsettled::new(delay, choice),
            )
        };
        let choice = SpendingChoice::new(format!("{credential}/{model}")).unwrap();
        let accepts_wait = accepts_spending_unsettled(&self.spend_consumer_words())
            || (self.spending_unsettled_consumer && self.fault("unsettled_only_one_word"));
        let question = || {
            SpendingQuestion::new(
                credential,
                accepts_wait || self.fault("unsettled_asks_on_legacy"),
            )
        };
        if let Some(first) = supplied.filter(|first| **first != choice) {
            if self.fault("unsettled_asks_about_changed_choice") {
                state.unsettled_checks.push(question());
            }
            if !self.fault("unsettled_grants_changed_choice") {
                return Err(refuse(None, first.clone()));
            }
        }
        state.unsettled_checks.push(question());
        if let Some(first) = supplied.filter(|_| state.spend_check_away) {
            return if self.fault("unsettled_grants_without_answer") {
                Ok(())
            } else {
                Err(refuse(None, first.clone()))
            };
        }
        if let Some(delay) = state.unsettled_retry_ms.filter(|_| accepts_wait) {
            let delay = if self.fault("unsettled_changes_delay") {
                1_000
            } else {
                delay
            };
            return Err(refuse(Some(delay), supplied.cloned().unwrap_or(choice)));
        }
        Ok(())
    }

    fn spend_check_unavailable(&self, state: &State, provider: &str) -> bool {
        state.spend_check_away
            && provider == cortexkit_role_routing_conformance::fixture::PRICED_PROVIDER
            && (self.spend_check_wait_consumer || self.fault("spend_check_refuses_legacy"))
    }

    fn spend_check_refusal() -> Refusal {
        Refusal::new(
            RefusalCode::SpendCheckUnavailable,
            "Spending limits cannot be checked right now.",
        )
    }

    fn principal(&self) -> &str {
        &self.stamp.principal
    }

    fn gateway_source<'a>(catalog: &'a Catalog, provider: &str) -> Option<&'a str> {
        if catalog
            .models
            .iter()
            .any(|model| model.provider == provider)
        {
            return None;
        }
        let serves: BTreeSet<_> = catalog
            .accounts
            .iter()
            .filter(|account| account.provider == provider && account.method == "gateway")
            .flat_map(|account| account.serves.iter().map(String::as_str))
            .collect();
        if serves.len() != 1 {
            return None;
        }
        let served = *serves.first()?;
        catalog
            .models
            .iter()
            .any(|model| model.provider == served)
            .then_some(served)
    }

    fn catalog(state: &State) -> Catalog {
        let mut catalog = state.catalog.clone().unwrap_or(Catalog {
            models: vec![],
            runners: vec![],
            accounts: vec![],
        });
        if state.catalog_resolved {
            return catalog;
        }
        let mut routes = Vec::new();
        for (gateway, served) in &state.gateway_sources {
            for model in catalog
                .models
                .iter()
                .filter(|model| &model.provider == served)
            {
                let mut route = model.clone();
                route.provider = gateway.to_owned();
                routes.push(route);
            }
        }
        catalog.models.extend(routes);
        for runner in &mut catalog.runners {
            if state.runner_serves.contains_key(&runner.module) {
                runner.route_keys = catalog.models.iter().map(CatalogModel::route_key).collect();
            }
        }
        catalog
    }

    fn gateway_sources(catalog: &Catalog) -> BTreeMap<String, String> {
        let gateways: BTreeSet<_> = catalog
            .accounts
            .iter()
            .filter(|account| account.method == "gateway")
            .map(|account| account.provider.as_str())
            .collect();
        gateways
            .into_iter()
            .filter_map(|gateway| {
                Self::gateway_source(catalog, gateway)
                    .map(|served| (gateway.to_owned(), served.to_owned()))
            })
            .collect()
    }

    fn describe(&self, state: &State) -> Result<Value, Refusal> {
        let mut consumers: Vec<_> = state
            .consumers
            .iter()
            .map(|consumer| {
                ConsumerEntry::new(
                    consumer.id.clone(),
                    consumer.priced_only && !self.defects.describe_drops_priced_only,
                )
            })
            .collect();
        consumers.retain(|consumer| {
            state
                .declarations
                .get(&consumer.id)
                .is_none_or(|(owner, _)| owner.is_some())
        });
        for (id, (owner, _)) in &state.declarations {
            if owner.is_some() && !consumers.iter().any(|consumer| &consumer.id == id) {
                consumers.push(ConsumerEntry::new(id.clone(), false));
            }
        }
        let mut describe = RoleDescribe::new(consumers, true);
        if self.defects.extension.is_some_and(|name| {
            name.starts_with("account_first_step_") && name != "account_first_step_undeclared"
        }) {
            describe = describe.with_capability(
                cortexkit_role_routing_conformance::wire::capabilities::ACCOUNT_FIRST_STEP,
            );
        }
        if self
            .defects
            .extension
            .is_some_and(|name| name.starts_with("key_search_"))
        {
            describe = describe
                .with_capability("account_for_card")
                .with_capability("account_for_other_key");
        }
        if self
            .defects
            .extension
            .is_some_and(|name| name.starts_with("nothing_extra_"))
        {
            describe = describe
                .with_capability("cost_nothing_extra")
                .with_capability("select_panel_estimate");
        }
        if self.search_control {
            describe = describe.with_capability("select_search");
        }
        if self.media_control {
            describe = describe
                .with_capability("select_media")
                .with_capability("select_kind");
            describe.kinds = ["transcribe", "image", "video", "synthesize"]
                .map(Into::into)
                .into();
            if self.search_control && !self.fault("select_search_advertisement") {
                describe.kinds.push("search".into());
            }
            describe = describe.with_capability("report_attempt_outcomes");
            describe = describe
                .with_capability("select_eligible_routes")
                .with_capability("select_exclude_providers");
            describe.requirement_fields.extend(
                cortexkit_role_routing_conformance::wire::select_media::REQUIREMENT_FIELDS
                    .iter()
                    .map(|field| (*field).into()),
            );
        }
        if self.media_preferred_control {
            describe = describe.with_capability("select_media_preferred");
        }
        if self.policy_control {
            for group in placement::GROUPS {
                if *group == cortexkit_role_routing_conformance::wire::capabilities::SELECT_KIND
                    && (self.fault("placement_without_select_kind")
                        || self.fault("placement_ignores_select_kind_gate"))
                {
                    continue;
                }
                describe = describe.with_capability(*group);
            }
        }
        describe
            .requirement_fields
            .extend(["questions", "input_tokens", "max_cost_usd"].map(str::to_owned));
        if self.extensions {
            describe = describe.with_capability("select_pin_origin");
            describe = describe.with_capability("select_engine");
            if self.defects.engine_fault != "without_measurements" {
                describe = describe
                    .with_capability("engine_reports")
                    .with_capability("engine_evals");
                describe.ops.extend([
                    ops::ROUTE_ENGINE_REPORT.into(),
                    ops::ROUTE_ENGINE_EVAL.into(),
                ]);
            }
            if self.defects.engine_fault != "select_engine_opt_in" {
                describe.ops.push(ops::ROUTE_SELECT_ENGINE.into());
            }
            for group in extensions::GROUPS {
                describe = describe.with_capability(*group);
            }
            describe
                .ops
                .extend(extensions::OPS.iter().map(|op| (*op).to_owned()));
        }
        if self.pinnable_models {
            describe = describe.with_capability(
                cortexkit_role_routing_conformance::wire::capabilities::PINNABLE_MODELS,
            );
            describe.ops.push(ops::ROUTE_PINNABLE_MODELS.into());
        }
        if self.continue_control {
            describe = describe.with_capability("account_continue");
            if self.signed_out_control {
                describe = describe.with_capability("account_continue_signed_out");
            }
            if self.billing_control {
                describe = describe.with_capability("account_continue_billing");
            }
        }
        if !self.fault("warm_credential_without_group")
            && !self.fault("warm_credential_undeclared_refused")
        {
            describe = describe.with_capability("account_warm_credential");
        }
        if !self.fault("fork_of_without_group") && !self.fault("fork_of_undeclared_refused") {
            describe = describe.with_capability("account_fork_of");
        }
        if self.service_tier_control {
            describe = describe.with_capability("service_tier");
        }
        if self.harness_control {
            describe = describe.with_capability(SELECT_HARNESS);
        }
        if self.harness_capabilities_control {
            describe = describe.with_capability(SELECT_HARNESS_CAPABILITIES);
            describe
                .requirement_fields
                .push("harness_capabilities".into());
        }
        if self.prefer_control {
            describe = describe.with_capability(SELECT_PREFER);
        }
        if self.exclude_providers_control {
            describe = describe.with_capability(SELECT_EXCLUDE_PROVIDERS);
        }
        if self.task_ref_control {
            describe = describe.with_capability(SELECT_TASK_REF);
        }
        if self.fault("observe_credential_refused_requires_backoff") {
            describe
                .capabilities
                .retain(|group| group != "observe_backoff");
        }
        to_value(if self.hold_control {
            describe.with_capability(SELECT_HOLD_CONTROL)
        } else {
            describe
        })
    }

    fn reaches(&self, runner: &CatalogRunner, tags: &[String]) -> bool {
        tags.iter().all(|tag| {
            runner.tool_providers.iter().any(|provider| {
                if self.defects.tools_matched_by_module_name {
                    &provider.module == tag
                } else {
                    provider.capabilities.contains(tag)
                }
            })
        })
    }

    fn check_harness<'a>(
        &self,
        mut runners: impl Iterator<Item = &'a CatalogRunner>,
        harness: Option<&str>,
    ) -> Result<(), Refusal> {
        if let Some(harness) = harness {
            if !self.defects.ignores_harness_filter
                && !runners.any(|runner| {
                    runner.starts_sessions
                        && runner
                            .harnesses
                            .as_ref()
                            .is_some_and(|values| values.iter().any(|value| value == harness))
                })
            {
                let mut refusal = Refusal::no_route(
                    if self.defects.wrong_harness_refusal {
                        NoRouteReason::MissingCapability
                    } else {
                        NoRouteReason::HarnessUnavailable
                    },
                    None,
                );
                refusal.message = format!("no runner hosts harness {harness}");
                return Err(refusal);
            }
        }
        Ok(())
    }

    fn resolved_harness(&self, runner: &CatalogRunner, requested: Option<&str>) -> Option<String> {
        requested
            .filter(|_| !self.defects.echoes_default_harness)
            .map(str::to_owned)
            .or_else(|| {
                if self.defects.chooses_first_harness {
                    runner
                        .harnesses
                        .as_ref()
                        .and_then(|values| values.first().cloned())
                } else {
                    runner.default_harness.clone()
                }
            })
            .or_else(|| {
                runner
                    .harnesses
                    .as_ref()
                    .filter(|values| {
                        (values.len() == 1 && !self.defects.ignores_single_harness)
                            || (self.defects.chooses_first_without_default
                                && requested.is_none()
                                && runner.default_harness.is_none()
                                && values.len() > 1)
                    })
                    .map(|values| values[0].clone())
            })
    }

    fn runner_accepts_model(
        &self,
        state: &State,
        module: &str,
        model: &CatalogModel,
        harness: Option<&str>,
    ) -> bool {
        if let Some(declaration) = state.runner_declarations.get(module) {
            if let Err(error) = declaration.limits_for_harness(harness) {
                eprintln!("runner {module}: {error}; using runner-level values");
                if self.fault("harness_limits_invalid_falls_back") {
                    return false;
                }
            }
        }
        if self.fault("runner_gateway_credential")
            && state.gateway_sources.contains_key(&model.provider)
        {
            return false;
        }
        let Some(snapshot) = state.runner_serves.get(module) else {
            return true;
        };
        let provider = &model.provider;
        let catalog_models = state
            .catalog
            .as_ref()
            .into_iter()
            .flat_map(|catalog| &catalog.models)
            .filter(|row| &row.provider == state.gateway_sources.get(provider).unwrap_or(provider))
            .map(|row| row.model.clone())
            .collect();
        let matching_list = |list: &[cortexkit_role_llm_runner::serves::ServesEntry]| {
            use cortexkit_role_llm_runner::serves;
            let membership = if self.fault("runner_serves_except") {
                let mut list = list.to_vec();
                list.iter_mut().for_each(|entry| entry.except = None);
                serves::placement(&list, provider, &model.model, &catalog_models)
            } else {
                serves::placement(list, provider, &model.model, &catalog_models)
            };
            membership.is_some_and(|login_none| {
                (login_none && !self.fault("runner_serves_login_none"))
                    || state.catalog.as_ref().is_some_and(|catalog| {
                        catalog
                            .accounts
                            .iter()
                            .any(|account| &account.provider == provider)
                    })
            })
        };
        let union = || {
            snapshot
                .harnesses
                .iter()
                .flat_map(|lists| lists.values())
                .any(|list| matching_list(list))
        };
        match snapshot.list_for(harness) {
            Some(list) => matching_list(list),
            None if harness.is_none() => union(),
            None => self.fault("runner_serves_absent_harness"),
        }
    }

    fn select(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        if !params.is_object() {
            return Err(Refusal::invalid_request("params", "expected an object"));
        }
        let requested = cortexkit_role_routing_conformance::wire::service_tier::parse_request(
            params.get("service_tier"),
        )
        .map_err(|reason| {
            let mut refusal = Refusal::invalid_request("service_tier", reason);
            refusal.detail.insert("reason".into(), json!(reason));
            refusal
        })?;
        if requested.is_some() && !self.service_tier_control {
            return Err(Refusal::invalid_request("service_tier", "undeclared group"));
        }
        let mut chosen = requested.unwrap_or_default();
        if requested.is_none() && !state.tier_plans.is_empty() && self.defects.tier_absent_is_fast {
            chosen = ServiceTier::Fast;
        }
        chosen = cortexkit_role_routing_conformance::wire::service_tier::fallback(chosen)
            .filter(|tier| {
                !self.defects.tier_skips_fast_fallback
                    || chosen != ServiceTier::Ultrafast
                    || *tier != ServiceTier::Fast
            })
            .find(|tier| {
                tier.is_standard()
                    || state
                        .tier_plans
                        .values()
                        .any(|levels| levels.contains(tier))
            })
            .unwrap_or_default();
        let mut plain = params.clone();
        plain.as_object_mut().unwrap().remove("service_tier");
        let mut answer = self.select_untiered(state, &plain)?;
        let id = answer["decision_id"].as_str().unwrap().to_owned();
        state.decision_tiers.insert(id, chosen);
        if requested.is_some() || !chosen.is_standard() {
            answer["service_tier_chosen"] = json!(chosen);
        }
        Ok(answer)
    }

    fn select_untiered(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        let defects = self.defects;
        let mut params = params.clone();
        if defects.accepts_invalid_task_ref {
            params.as_object_mut().unwrap().remove("task_ref");
        }
        if defects.ignores_unknown_requirements {
            if let Some(Value::Object(requirements)) = params.get_mut("requirements") {
                requirements.retain(|key, _| REQUIREMENT_FIELDS.contains(&key.as_str()));
            }
        }
        if self.fault("select_harness_capabilities_unknown") {
            if let Some(Value::Object(requirements)) = params.get_mut("requirements") {
                requirements.insert("harness_capabilities".into(), json!([]));
            }
        }
        let mut capabilities = Vec::new();
        if self.hold_control {
            capabilities.push(SELECT_HOLD_CONTROL);
        }
        if self.harness_control || defects.accepts_undeclared_harness {
            capabilities.push(SELECT_HARNESS);
        }
        if self.harness_capabilities_control
            || self.fault("select_harness_capabilities_unknown")
            || self.fault("undeclared_select_harness_capabilities_refused")
        {
            capabilities.push(SELECT_HARNESS_CAPABILITIES);
        }
        if self.prefer_control || defects.accepts_undeclared_prefer {
            capabilities.push(SELECT_PREFER);
        }
        if self.exclude_providers_control || defects.accepts_undeclared_exclude_providers {
            capabilities.push(SELECT_EXCLUDE_PROVIDERS);
        }
        if self.task_ref_control {
            capabilities.push(SELECT_TASK_REF);
        }
        let mut request = parse_select_request_serving(&params, &capabilities)?;
        let declaration = state.declarations.get(&request.consumer);
        if let Some((owner, _)) = declaration {
            let scope_owner = self.stamp.scope.as_ref().map(|scope| scope.owner.as_str());
            let owned = owner.as_deref().is_some_and(|owner| {
                self.principal() == owner
                    || (self.policy_control
                        && declaration.is_some_and(|(_, defaults)| {
                            defaults.selectors.as_ref().is_some_and(|selectors| {
                                selectors.iter().any(|id| id == self.principal())
                            })
                        }))
                    || (!defects.admits_only_declaring_principal && scope_owner == Some(owner))
            });
            if owner.is_none() || (!defects.serves_foreign_consumer && !owned) {
                return Err(Refusal::consumer_not_owned(request.consumer.clone()));
            }
        }
        let consumer = match state.consumers.iter().find(|c| c.id == request.consumer) {
            Some(consumer) => consumer.clone(),
            None if declaration.is_some()
                || (defects.answers_unknown_consumer
                    && request.consumer
                        == cortexkit_role_routing_conformance::fixture::UNCONFIGURED) =>
            {
                ConsumerConfig {
                    id: request.consumer.clone(),
                    priced_only: false,
                    requirements: Default::default(),
                }
            }
            None => return Err(Refusal::unknown_consumer(request.consumer.clone())),
        };
        let declared = declaration
            .map(|(_, defaults)| serde_json::to_value(defaults).unwrap())
            .unwrap_or_else(|| serde_json::json!({}));
        let configured = serde_json::to_value(&consumer.requirements).unwrap();
        let mut demands = if defects.ignores_declared_default {
            serde_json::Map::new()
        } else {
            declared.as_object().unwrap().clone()
        };
        demands.extend(
            serde_json::to_value(&request.requirements)
                .unwrap()
                .as_object()
                .unwrap()
                .clone(),
        );
        demands.extend(configured.as_object().unwrap().clone());
        if defects.declaration_overrides_config && !configured.as_object().unwrap().is_empty() {
            demands.extend(declared.as_object().unwrap().clone());
        }
        request.requirements = serde_json::from_value(Value::Object(demands)).unwrap();
        let mut catalog = Self::catalog(state);
        if defects.task_ref_changes_selection && request.task_ref.is_some() {
            catalog.models.reverse();
        }
        self.check_harness(catalog.runners.iter(), request.harness.as_deref())?;
        for runner in &mut catalog.runners {
            let harness = self.resolved_harness(runner, request.harness.as_deref());
            runner.route_keys.retain(|key| {
                catalog.models.iter().any(|model| {
                    model.route_key() == *key
                        && self.runner_accepts_model(
                            state,
                            &runner.module,
                            model,
                            harness.as_deref(),
                        )
                })
            });
        }
        let project = match params.get("project_id").and_then(Value::as_str) {
            Some(project) if defects.reads_scope_from_body => Some(project.to_owned()),
            _ => self.stamp.project_id.clone(),
        };
        let exclude = match &request.exclude {
            Some(exclude) if !defects.ignores_exclude => exclude.clone(),
            _ => vec![],
        };
        let excluded_providers = match &request.exclude_providers {
            Some(providers) if !defects.ignores_exclude_providers => providers.clone(),
            _ => vec![],
        };
        // A route is ruled out by its key in `exclude` or its provider in
        // `exclude_providers`, at the same point of every walk, so the two
        // lead to the same refusal.
        let excluded = |model: &CatalogModel| {
            exclude.contains(&model.route_key()) || excluded_providers.contains(&model.provider)
        };
        let runners = request.runners.clone().filter(|_| !defects.ignores_runners);
        let tags = request
            .requirements
            .tool_capabilities
            .clone()
            .unwrap_or_default();
        let explicit_harness_capabilities =
            request
                .requirements
                .harness_capabilities
                .as_ref()
                .map(|capabilities| {
                    capabilities
                        .iter()
                        .map(|capability| capability.as_str().to_owned())
                        .collect::<Vec<_>>()
                });
        let missing_harness_capabilities = |runner: &CatalogRunner| {
            let mut required = explicit_harness_capabilities.clone().unwrap_or_default();
            if explicit_harness_capabilities.is_some()
                && !self.fault("select_harness_capabilities_inferred")
            {
                if request.requirements.tools == Some(ToolsRequirement::None) {
                    required.push("one_off".into());
                }
                if request.requirements.max_output_tokens.is_some() {
                    required.push("output_cap".into());
                }
            }
            if self.fault("select_harness_capabilities_matched") {
                required.clear();
            }
            required.sort();
            required.dedup();
            let harness = self.resolved_harness(runner, request.harness.as_deref());
            let declared = state
                .runner_declarations
                .get(&runner.module)
                .and_then(|declaration| declaration.limits_for_harness(harness.as_deref()).ok())
                .and_then(|limits| limits.capabilities)
                .unwrap_or_default();
            required
                .into_iter()
                .filter(|name| {
                    !declared
                        .iter()
                        .any(|capability| capability.as_str() == name)
                })
                .collect::<Vec<_>>()
        };
        let now = now_ms();
        let reset = |until: u64| (!defects.drops_reset_at_ms).then_some(until);
        let cooled = |key: &str| {
            state
                .cooldowns
                .get(key)
                .copied()
                .filter(|until| *until > now)
        };
        // The strongest model some session-starting runner runs.
        let strongest = catalog
            .models
            .iter()
            .filter(|model| {
                let key = model.route_key();
                catalog
                    .runners
                    .iter()
                    .any(|runner| runner.starts_sessions && runner.route_keys.contains(&key))
            })
            .map(|model| model.iq)
            .max()
            .unwrap_or(0);
        let iq_ceiling = if self.relative_iq { strongest } else { 100 };
        let eligible = |model: &CatalogModel| {
            (!consumer.priced_only || model.priced_per_token)
                && meets(&request.requirements, model, iq_ceiling)
                && state.meets_input(&request.requirements, model, self.defects)
        };
        let runner_for = |key: &str| {
            catalog
                .runners
                .iter()
                .find(|runner| {
                    runner.route_keys.iter().any(|k| k == key)
                        && (runner.starts_sessions || defects.selects_gateway)
                        && (defects.ignores_harness_filter
                            || request.harness.as_ref().is_none_or(|harness| {
                                runner
                                    .harnesses
                                    .as_ref()
                                    .is_some_and(|values| values.contains(harness))
                            }))
                        && runners
                            .as_ref()
                            .is_none_or(|listed| listed.contains(&runner.module))
                        && self.reaches(runner, &tags)
                        && missing_harness_capabilities(runner).is_empty()
                })
                .map(|runner| runner.module.clone())
        };
        if explicit_harness_capabilities.is_some() {
            let candidates: Vec<_> = catalog
                .runners
                .iter()
                .filter(|runner| {
                    (runner.starts_sessions || defects.selects_gateway)
                        && (defects.ignores_harness_filter
                            || request.harness.as_ref().is_none_or(|harness| {
                                runner
                                    .harnesses
                                    .as_ref()
                                    .is_some_and(|values| values.contains(harness))
                            }))
                        && runners
                            .as_ref()
                            .is_none_or(|listed| listed.contains(&runner.module))
                        && self.reaches(runner, &tags)
                })
                .collect();
            let missing: BTreeMap<String, Vec<String>> = candidates
                .iter()
                .filter_map(|runner| {
                    let names = missing_harness_capabilities(runner);
                    (!names.is_empty()).then(|| {
                        let harness = self
                            .resolved_harness(runner, request.harness.as_deref())
                            .unwrap_or_default();
                        (format!("{}/{harness}", runner.module), names)
                    })
                })
                .collect();
            if !candidates.is_empty() && missing.len() == candidates.len() {
                let mut refusal = Refusal::no_route(NoRouteReason::HarnessUnavailable, None);
                if !self.fault("select_harness_capabilities_missing") {
                    refusal.detail.insert("missing".into(), json!(missing));
                }
                return Err(refusal);
            }
        }
        let blocked = |model: &CatalogModel| {
            if model.priced_per_token {
                None
            } else {
                state.blocked(&catalog, &model.provider, now)
            }
        };

        let pin = request.pin.clone().or_else(|| {
            project.and_then(|project| {
                state
                    .project_pins
                    .get(&(project, consumer.id.clone()))
                    .cloned()
            })
        });
        let mut fell_back_reason: Option<PinUnavailableReason> = None;
        let (model, variant, runner) = if let Some(pin) = pin {
            #[allow(clippy::type_complexity)]
            let attempt: Result<
                (CatalogModel, Option<String>, String),
                (PinUnavailableReason, Option<u64>),
            > = (|| {
                let Some(route) = RouteRef::parse_pin(&pin) else {
                    return Err((PinUnavailableReason::Invalid, None));
                };
                if !catalog.models.iter().any(|m| m.provider == route.provider) {
                    return Err((PinUnavailableReason::UnknownProvider, None));
                }
                let key = route.route_key();
                let Some(model) = catalog.models.iter().find(|m| m.route_key() == key) else {
                    return Err((PinUnavailableReason::UnknownModel, None));
                };
                if state.retired_routes.contains(&key) {
                    return Err((PinUnavailableReason::DeprecatedUpstream, None));
                }
                if excluded(model) {
                    return Err((PinUnavailableReason::Excluded, None));
                }
                if let Some(until) = cooled(&key) {
                    return Err((PinUnavailableReason::Cooldown, reset(until)));
                }
                if !eligible(model) {
                    return Err((PinUnavailableReason::NotAvailable, None));
                }
                let Some(runner) = runner_for(&key) else {
                    return Err((PinUnavailableReason::NotAvailable, None));
                };
                Ok((model.clone(), route.variant, runner))
            })();
            match attempt {
                Ok((model, variant, runner)) => (model, variant, runner),
                Err((reason, _reset_at))
                    if request.pin.is_some()
                        && request.pin_fallback == Some(PinFallback::Route) =>
                {
                    fell_back_reason = Some(reason.clone());
                    let mut fallback: Option<(CatalogModel, Option<String>, String)> = None;
                    for model in catalog.models.iter().filter(|m| eligible(m)) {
                        let key = model.route_key();
                        if excluded(model) || state.retired_routes.contains(&key) {
                            continue;
                        }
                        if cooled(&key).is_some() {
                            continue;
                        }
                        if let Some(runner) = runner_for(&key) {
                            fallback = Some((model.clone(), None, runner));
                            break;
                        }
                    }
                    match fallback {
                        Some((model, variant, runner)) => (model, variant, runner),
                        None => return Err(Refusal::no_route(NoRouteReason::AllInadequate, None)),
                    }
                }
                Err((reason, reset_at)) => {
                    return Err(Refusal::pin_unavailable(pin.clone(), reason, reset_at));
                }
            }
        } else {
            let ladder = state.ladders.get(&consumer.id).cloned();
            let ordered: Vec<CatalogModel> = match &ladder {
                Some(entries) => entries
                    .iter()
                    .filter_map(|entry| catalog.models.iter().find(|m| &m.route_key() == entry))
                    .cloned()
                    .collect(),
                None => catalog.models.clone(),
            };
            // Every entry that would serve, in order, with whether all its
            // accounts are blocked and, if so, its reset.
            let mut entries = Vec::new();
            let mut earliest: Option<u64> = None;
            let mut unreachable = false;
            // Routes ruled out only by their provider, kept for the defect
            // that answers one when nothing else is left.
            let mut provider_excluded = Vec::new();
            for model in ordered.iter().filter(|m| eligible(m)) {
                let key = model.route_key();
                if state.retired_routes.contains(&key)
                    && !self.fault("model_retired_unpinned_places")
                {
                    continue;
                }
                if excluded(model) {
                    if defects.answers_excluded_provider_when_nothing_else
                        && !exclude.contains(&key)
                    {
                        if let Some(runner) = runner_for(&key) {
                            provider_excluded.push((model.clone(), runner));
                        }
                    }
                    continue;
                }
                let Some(runner) = runner_for(&key) else {
                    unreachable = true;
                    continue;
                };
                if let Some(until) = cooled(&key) {
                    earliest = Some(earliest.map_or(until, |e: u64| e.min(until)));
                    continue;
                }
                entries.push((model.clone(), runner, blocked(model)));
            }
            // Whether a blocked entry with this reset may be held on: steps
            // 2 and 3 of the contract's hold decision.
            let holdable = |model: &CatalogModel, reset: Option<u64>| {
                let (max_hold, within) = state.hold_limits(&model.provider);
                let cap = request
                    .hold_wait_max_s
                    .filter(|_| !defects.ignores_caller_cap);
                let limit = cap.map_or(max_hold, |cap| cap.min(max_hold));
                let Some(reset) = reset else {
                    return defects.holds_on_unknown_reset;
                };
                let wait = reset.saturating_sub(now);
                (wait <= within * 1000 || defects.ignores_hold_window) && wait <= limit * 1000
            };
            let chosen = if ladder.is_some() {
                let hold_ok = request.hold_ok() || defects.holds_despite_hold_ok_false;
                let walked = entries.iter().find(|(model, _, blocked)| match blocked {
                    None => true,
                    Some(reset) => hold_ok && holdable(model, *reset) && !defects.never_holds_entry,
                });
                walked
                    .or_else(|| {
                        if hold_ok {
                            return None;
                        }
                        // Nothing usable now: hold on the entry that clears
                        // soonest within the limits.
                        let mut fallback = entries
                            .iter()
                            .filter_map(|entry| match entry.2 {
                                Some(Some(reset)) if holdable(&entry.0, Some(reset)) => {
                                    Some((reset, entry))
                                }
                                _ => None,
                            })
                            .collect::<Vec<_>>();
                        if !defects.fallback_in_ladder_order {
                            fallback.sort_by_key(|(reset, _)| *reset);
                        }
                        fallback.first().map(|(_, entry)| *entry)
                    })
                    .map(|(model, runner, _)| (model.clone(), runner.clone()))
            } else {
                let candidates: Vec<_> = entries
                    .iter()
                    .filter(|(model, _, blocked)| match blocked {
                        None => true,
                        Some(reset) => defects.holds_in_demand_mode && holdable(model, *reset),
                    })
                    .collect();
                if !defects.ignores_prefer {
                    if let Some(prefer) = &request.prefer {
                        if defects.admits_prefer
                            || (defects.admits_prefer_when_nothing_meets && candidates.is_empty())
                        {
                            if let Some(first) = prefer.first() {
                                if let Some(model) =
                                    catalog.models.iter().find(|m| &m.route_key() == first)
                                {
                                    if let Some(runner) = runner_for(first) {
                                        let decision_id = state.next("decision");
                                        let route = RouteRef {
                                            provider: model.provider.clone(),
                                            model: model.model.clone(),
                                            variant: None,
                                        };
                                        state.decisions.insert(
                                            decision_id.clone(),
                                            Decision {
                                                principal: self.principal().to_owned(),
                                                route: route.clone(),
                                                runner: runner.clone(),
                                                hold_cap: request.hold_wait_max_s,
                                            },
                                        );
                                        return to_value(SelectAnswer::new(
                                            decision_id,
                                            route.clone(),
                                            RunnerRef::new(
                                                runner.clone(),
                                                RouteRef {
                                                    provider: model.provider.clone(),
                                                    model: model.model.clone(),
                                                    variant: None,
                                                },
                                            ),
                                            model.context_window,
                                            model.max_output_tokens,
                                            if defects.expiry_in_past {
                                                now - PAST_MS
                                            } else {
                                                now + DECISION_TTL_MS
                                            },
                                            format!(
                                                "{} meets the request on {runner}.",
                                                model.route_key()
                                            ),
                                        ));
                                    }
                                }
                            }
                        }
                        for wanted in prefer {
                            if let Some((model, runner, _)) = candidates
                                .iter()
                                .find(|(model, _, _)| &model.route_key() == wanted)
                            {
                                let decision_id = state.next("decision");
                                let route = RouteRef {
                                    provider: model.provider.clone(),
                                    model: model.model.clone(),
                                    variant: None,
                                };
                                state.decisions.insert(
                                    decision_id.clone(),
                                    Decision {
                                        principal: self.principal().to_owned(),
                                        route: route.clone(),
                                        runner: runner.clone(),
                                        hold_cap: request.hold_wait_max_s,
                                    },
                                );
                                if let Some(affinity) = &request.affinity {
                                    state.affinity.insert(
                                        (
                                            self.principal().to_owned(),
                                            consumer.id.clone(),
                                            affinity.clone(),
                                        ),
                                        AffinityEntry {
                                            decision_id: decision_id.clone(),
                                            ended: false,
                                        },
                                    );
                                }
                                let expires_at_ms = if defects.expiry_in_past {
                                    now - PAST_MS
                                } else {
                                    now + DECISION_TTL_MS
                                };
                                let declared = catalog
                                    .runners
                                    .iter()
                                    .find(|candidate| candidate.module == *runner)
                                    .and_then(|candidate| {
                                        self.resolved_harness(candidate, request.harness.as_deref())
                                    });
                                let harness = match declared {
                                    Some(_) if defects.drops_harness => None,
                                    None if defects.invents_harness => {
                                        Some("default-harness".to_owned())
                                    }
                                    declared => declared,
                                };
                                let mut runner_ref = RunnerRef::new(runner.clone(), route.clone());
                                if let Some(harness) = harness {
                                    runner_ref = runner_ref.with_harness(harness);
                                }
                                let mut answer = SelectAnswer::new(
                                    decision_id,
                                    route.clone(),
                                    runner_ref,
                                    model.context_window,
                                    model.max_output_tokens,
                                    expires_at_ms,
                                    format!("{} meets the request on {runner}.", route.route_key()),
                                );
                                if request.detail == Some(true) {
                                    answer =
                                        answer.with_detail(serde_json::json!({"order": "catalog"}));
                                }
                                if request.pin.is_some() {
                                    let outcome = if fell_back_reason.is_some() {
                                        PinOutcome::FellBack
                                    } else {
                                        PinOutcome::Pinned
                                    };
                                    if defects.pin_fallback_labels_pinned
                                        && outcome == PinOutcome::FellBack
                                    {
                                        answer = answer.with_pin_outcome(PinOutcome::Pinned);
                                    } else {
                                        answer = answer.with_pin_outcome(outcome);
                                    }
                                    if answer.pin_outcome == Some(PinOutcome::FellBack)
                                        && !defects.pin_fallback_omits_pin_reason
                                    {
                                        let reason = fell_back_reason
                                            .clone()
                                            .map(|reason| reason.as_str().to_owned())
                                            .unwrap_or_else(|| "not_available".to_owned());
                                        let mut detail = answer
                                            .detail
                                            .clone()
                                            .and_then(|detail| detail.as_object().cloned())
                                            .unwrap_or_default();
                                        detail
                                            .insert("pin_reason".to_owned(), Value::String(reason));
                                        answer = answer.with_detail(Value::Object(detail));
                                    }
                                }
                                return to_value(answer);
                            }
                        }
                    }
                }
                // The affinity key's previous route wins over the catalog
                // order while it is still a candidate: it meets the request
                // and is not cooling down. A failure report on it ends the
                // preference.
                let preferred = request.affinity.as_ref().and_then(|affinity| {
                    let entry = state.affinity.get(&(
                        self.principal().to_owned(),
                        consumer.id.clone(),
                        affinity.clone(),
                    ))?;
                    if entry.ended && !defects.affinity_survives_failure {
                        return None;
                    }
                    let previous = state.decisions.get(&entry.decision_id)?.route.route_key();
                    candidates
                        .iter()
                        .position(|(model, _, _)| model.route_key() == previous)
                });
                candidates
                    .get(preferred.unwrap_or(0))
                    .map(|(model, runner, _)| (model.clone(), runner.clone()))
            };
            let chosen = chosen.or_else(|| provider_excluded.first().cloned());
            match chosen {
                Some((model, runner)) => (model, None, runner),
                None => {
                    let resets: Vec<Option<u64>> =
                        entries.iter().filter_map(|entry| entry.2).collect();
                    if !resets.is_empty() {
                        let known = if defects.accounts_blocked_reset_from_first_entry {
                            resets[0]
                        } else {
                            resets.iter().flatten().min().copied()
                        };
                        let known = known.or_else(|| {
                            defects
                                .accounts_blocked_invents_reset
                                .then_some(now + 60_000)
                        });
                        let known = known.map(|reset| {
                            if defects.accounts_blocked_reset_in_past {
                                now.saturating_sub(60_000)
                            } else if self.accounts_blocked_rechecks_early {
                                reset.min(now + 900_000)
                            } else {
                                reset
                            }
                        });
                        return Err(Refusal::no_route(
                            NoRouteReason::AccountsBlocked,
                            known.and_then(reset),
                        ));
                    }
                    return Err(match earliest {
                        Some(until) => {
                            Refusal::no_route(NoRouteReason::QuotaOrCooldown, reset(until))
                        }
                        None if unreachable => {
                            Refusal::no_route(NoRouteReason::MissingCapability, None)
                        }
                        None => Refusal::no_route(NoRouteReason::AllInadequate, None),
                    });
                }
            }
        };

        let decision_id = state.next("decision");
        let route = RouteRef {
            provider: model.provider.clone(),
            model: model.model.clone(),
            variant,
        };
        state.decisions.insert(
            decision_id.clone(),
            Decision {
                principal: self.principal().to_owned(),
                route: route.clone(),
                runner: runner.clone(),
                hold_cap: request.hold_wait_max_s,
            },
        );
        if let Some(affinity) = &request.affinity {
            state.affinity.insert(
                (
                    self.principal().to_owned(),
                    consumer.id.clone(),
                    affinity.clone(),
                ),
                AffinityEntry {
                    decision_id: decision_id.clone(),
                    ended: false,
                },
            );
        }
        let expires_at_ms = if defects.expiry_in_past {
            now - PAST_MS
        } else {
            now + DECISION_TTL_MS
        };
        let declared = catalog
            .runners
            .iter()
            .find(|candidate| candidate.module == runner)
            .and_then(|candidate| self.resolved_harness(candidate, request.harness.as_deref()));
        let harness = match declared {
            Some(_) if defects.drops_harness => None,
            None if defects.invents_harness => Some("default-harness".to_owned()),
            declared => declared,
        };
        let mut runner_ref = RunnerRef::new(runner.clone(), route.clone());
        if let Some(harness) = harness {
            runner_ref = runner_ref.with_harness(harness);
        }
        let mut answer = SelectAnswer::new(
            decision_id,
            route.clone(),
            runner_ref,
            model.context_window,
            model.max_output_tokens,
            expires_at_ms,
            format!("{} meets the request on {runner}.", route.route_key()),
        );
        if request.detail == Some(true) {
            answer = answer.with_detail(serde_json::json!({"order": "catalog"}));
        }
        // Pinned answers carry how the pin was served; unpinned carry none.
        // `fell_back_reason` is set only when the pin failed and fallback routed.
        if request.pin.is_some() {
            let outcome = if fell_back_reason.is_some() {
                PinOutcome::FellBack
            } else {
                PinOutcome::Pinned
            };
            if defects.pin_fallback_labels_pinned && outcome == PinOutcome::FellBack {
                answer = answer.with_pin_outcome(PinOutcome::Pinned);
            } else {
                answer = answer.with_pin_outcome(outcome);
            }
            if answer.pin_outcome == Some(PinOutcome::FellBack)
                && !defects.pin_fallback_omits_pin_reason
            {
                let reason = fell_back_reason
                    .clone()
                    .map(|reason| reason.as_str().to_owned())
                    .unwrap_or_else(|| "not_available".to_owned());
                let mut detail = answer
                    .detail
                    .clone()
                    .and_then(|detail| detail.as_object().cloned())
                    .unwrap_or_default();
                detail.insert("pin_reason".to_owned(), Value::String(reason));
                answer = answer.with_detail(Value::Object(detail));
            }
        }
        to_value(answer)
    }

    fn report(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        if self.fault("placement_attempt_outcomes") && params.get("attempt_outcome").is_some() {
            let mut legacy = params.clone();
            legacy.as_object_mut().unwrap().remove("attempt_outcome");
            return self.report(state, &legacy);
        }
        if self.defects.tier_report_refused
            && params.get("usage").is_some_and(|usage| {
                usage.get("service_tier_applied").is_some()
                    || usage.get("service_tier_served").is_some()
            })
        {
            return Err(Refusal::invalid_request("usage", "unknown usage member"));
        }
        let defects = self.defects;
        let mut params = params.clone();
        if self.fault("report_usage_run_id_overlong_refused")
            && params.pointer("/usage/run_id").is_some()
        {
            params["usage"]["run_id"] = json!("accepted");
        }
        let request =
            match cortexkit_role_routing_conformance::wire::report::parse_report_request_serving(
                &params,
                if self.extensions {
                    if self.policy_control || self.media_control {
                        cortexkit_role_routing_conformance::wire::capabilities::KNOWN
                    } else {
                        extensions::GROUPS
                    }
                } else {
                    &[]
                },
            ) {
                Ok(request) => request,
                Err(refusal)
                    if defects.accepts_bad_usage
                        && refusal.detail.get("field") == Some(&Value::String("usage".into())) =>
                {
                    let mut stripped = params.clone();
                    stripped
                        .as_object_mut()
                        .map(|object| object.remove("usage"));
                    parse_report_request(&stripped)?
                }
                Err(refusal) => return Err(refusal),
            };
        let decision_route = {
            let Some(decision) = state.decisions.get(&request.decision_id) else {
                return Err(Refusal::unknown_decision());
            };
            if decision.principal != self.principal() && !defects.accepts_report_from_any_principal
            {
                return Err(Refusal::unknown_decision());
            }
            decision.route.clone()
        };
        let report_key = (
            request.decision_id.clone(),
            request
                .usage
                .as_ref()
                .and_then(|usage| usage.run_id.clone()),
        );
        if let Some((first, answer)) = state.reports.get(&report_key) {
            if report_key.1.is_some() && !self.fault("report_usage_run_id_repeat_accepted") {
                return to_value(answer);
            }
            let mut compared = request.clone();
            if defects.ignores_report_members {
                compared.pool.clone_from(&first.pool);
                compared.eligibility.clone_from(&first.eligibility);
                compared.request_input_tokens = first.request_input_tokens;
                compared.usage.clone_from(&first.usage);
            }
            if defects.ignores_usage_body {
                compared.usage.clone_from(&first.usage);
            }
            if *first == compared {
                if !defects.rerecords_repeated_report {
                    return to_value(answer);
                }
            } else if !defects.overwrites_conflicting_report || first.outcome == request.outcome {
                return Err(Refusal::new(
                    RefusalCode::ReportConflict,
                    "a different report is recorded for this decision",
                ));
            }
        }
        if let (Some(eligibility), Some(credential)) =
            (&request.eligibility, &request.credential_id)
        {
            let model = (eligibility.scope
                == cortexkit_role_routing_conformance::wire::report::EligibilityScope::Model)
                .then(|| decision_route.model.clone());
            state.ineligible.push((credential.clone(), model));
            if defects.holds_on_eligibility {
                state.held_credentials.push(credential.clone());
            }
        }
        let answer = ReportAnswer {
            decision_id: request.decision_id.clone(),
            report_id: state.next("report"),
            outcome: request.outcome.clone(),
        };
        if if self.policy_control || self.media_control {
            request.counts_against_route()
        } else {
            request.outcome.is_failure()
        } {
            for entry in state.affinity.values_mut() {
                if entry.decision_id == request.decision_id {
                    entry.ended = true;
                }
            }
        }
        // A failed report with a reset fences only the decision's route on
        // its account. Only `failed` fences; other failures just end affinity.
        if request.outcome == cortexkit_role_routing_conformance::wire::report::Outcome::Failed
            && (!(self.policy_control || self.media_control) || request.counts_against_route())
        {
            if let Some(reset) = request.reset_at_ms {
                let now = now_ms();
                if reset <= now {
                    if defects.past_reset_refused {
                        return Err(Refusal::invalid_request(
                            "reset_at_ms",
                            "a past reset is still recorded, never refused: this fake refuses it",
                        ));
                    }
                    if defects.past_reset_fences {
                        let catalog = Self::catalog(state);
                        let route_key = decision_route.route_key();
                        let account_id = state
                            .decision_accounts
                            .get(&request.decision_id)
                            .and_then(|index| catalog.accounts.get(*index))
                            .map(|account| account.account_id.clone())
                            .or_else(|| {
                                request.credential_id.as_ref().and_then(|credential| {
                                    catalog
                                        .accounts
                                        .iter()
                                        .find(|account| &account.credential_id == credential)
                                        .map(|account| account.account_id.clone())
                                })
                            });
                        if let Some(account_id) = account_id {
                            state.fences.insert((route_key, account_id), now + 600_000);
                        }
                    }
                } else {
                    let capped = if defects.reset_not_capped {
                        reset
                    } else {
                        reset.min(now + RESET_FENCE_CAP_MS)
                    };
                    let catalog = Self::catalog(state);
                    if defects.fences_wide {
                        for model in &catalog.models {
                            for account in catalog
                                .accounts
                                .iter()
                                .filter(|account| account.provider == model.provider)
                            {
                                state.fences.insert(
                                    (model.route_key(), account.account_id.clone()),
                                    capped,
                                );
                            }
                        }
                    } else {
                        let route_key = decision_route.route_key();
                        let account_id = state
                            .decision_accounts
                            .get(&request.decision_id)
                            .and_then(|index| catalog.accounts.get(*index))
                            .map(|account| account.account_id.clone())
                            .or_else(|| {
                                request.credential_id.as_ref().and_then(|credential| {
                                    catalog
                                        .accounts
                                        .iter()
                                        .find(|account| &account.credential_id == credential)
                                        .map(|account| account.account_id.clone())
                                })
                            });
                        if let Some(account_id) = account_id {
                            state.fences.insert((route_key, account_id), capped);
                        }
                    }
                }
            }
        }
        state.reports.insert(report_key, (request, answer.clone()));
        to_value(answer)
    }

    fn is_runner(&self, state: &State) -> bool {
        Self::catalog(state)
            .runners
            .iter()
            .any(|runner| runner.module == self.principal())
    }

    fn account_for(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        let defects = self.defects;
        if !self.is_runner(state) {
            return Err(Refusal::new(
                RefusalCode::AccountNotAuthorized,
                "only runner modules call the account ops",
            ));
        }
        if let Some((fixture, time)) = &state.pool_reset {
            return self.pool_reset_reply(fixture, *time);
        }
        let mut declared = if self.service_tier_control {
            vec![cortexkit_role_routing_conformance::wire::capabilities::SERVICE_TIER]
        } else {
            vec![]
        };
        if !self.fault("warm_credential_without_group") {
            declared.push(
                cortexkit_role_routing_conformance::wire::capabilities::ACCOUNT_WARM_CREDENTIAL,
            );
        }
        if !self.fault("fork_of_without_group") {
            declared.push(cortexkit_role_routing_conformance::wire::capabilities::ACCOUNT_FORK_OF);
        }
        if self.extensions {
            declared
                .push(cortexkit_role_routing_conformance::wire::capabilities::ACCOUNT_HEAD_TURN);
        }
        let mut params = params.clone();
        if self.fault("account_first_step_undeclared") {
            params
                .as_object_mut()
                .unwrap()
                .remove("request_input_tokens");
        }
        if params.get("fork_of").is_some() {
            for field in [
                "requested_account",
                "warm_credential",
                "parent_conversation_key",
                "candidates",
            ] {
                if self.fault(&format!("fork_of_excludes_{field}")) {
                    params.as_object_mut().unwrap().remove(field);
                }
            }
            if self.fault("fork_of_non_admit_refused") {
                params["mode"] = json!("admit");
            }
        }
        if self.fault("warm_credential_non_admit_refused")
            && params.get("mode").is_some_and(|m| m != "admit")
        {
            params.as_object_mut().unwrap().remove("warm_credential");
        }
        let mut consumer_words = self.spend_consumer_words();
        if params.get("choice").is_some() && self.fault("unsettled_accepts_choice_without_words") {
            use cortexkit_role_routing_conformance::wire::{
                ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPENDING_UNSETTLED_CONSUMER,
                SPEND_CHECK_WAIT_CONSUMER,
            };
            consumer_words.extend([
                SPENDING_UNSETTLED_CONSUMER,
                SPEND_CHECK_WAIT_CONSUMER,
                ACCOUNT_FINAL_ON_RESUME_CONSUMER,
            ]);
        }
        let request =
            cortexkit_role_routing_conformance::wire::account::parse_account_for_request_with_consumers(
                &params, &declared, &consumer_words,
            )
            .map_err(|mut refusal| {
                if defects.malformed_pool_wrong_detail
                    && refusal.detail.get("field") == Some(&Value::String("pool".into()))
                {
                    refusal.detail.remove("field");
                    refusal
                        .detail
                        .insert("member".into(), Value::String("pool".into()));
                }
                refusal
            })?;
        let key = (self.principal().to_owned(), request.admission_id.clone());
        if request.choice.is_none() && self.spend_check_unavailable(state, &request.provider) {
            if self.fault("spend_check_records_admission") {
                state.spend_check_cached_errors.insert(key);
            } else if self.fault("spend_check_places_admission") {
                state
                    .concurrency_reservations
                    .insert(key, ("account-1".into(), now_ms() + 60_000));
            }
            return Err(Self::spend_check_refusal());
        }
        if state.spend_check_cached_errors.contains(&key) {
            return Err(Self::spend_check_refusal());
        }
        if let Some((first, answer)) = state.admissions.get(&key) {
            let mut compared = request.clone();
            if defects.ignores_pool_body {
                compared.pool.clone_from(&first.pool);
            }
            if self.fault("warm_credential_admission_conflict") {
                compared.warm_credential.clone_from(&first.warm_credential);
            }
            if self.fault("fork_of_admission_conflict") {
                compared.fork_of.clone_from(&first.fork_of);
            }
            if defects.ignores_parent_body {
                compared
                    .parent_conversation_key
                    .clone_from(&first.parent_conversation_key);
            }
            if first.same_body(&compared) {
                if !defects.account_for_reallocates_on_replay {
                    return to_value(answer);
                }
            } else if !defects.account_for_ignores_body_change
                || first.conversation_key == request.conversation_key
            {
                return Err(Refusal::new(
                    RefusalCode::AdmissionConflict,
                    "the admission id was used with a different body",
                ));
            }
        }
        if defects.refuses_unknown_pool && request.pool.is_some() {
            return Err(Refusal::invalid_request("pool", "pool is not registered"));
        }
        if state.held_credentials.iter().any(|credential| {
            request.candidates.as_ref().is_some_and(|candidates| {
                candidates
                    .accounts
                    .iter()
                    .any(|account| &account.credential_id == credential)
            })
        }) {
            return Err(Refusal::account_hold(now_ms() + 60_000));
        }
        if let Some(decision_id) = &request.decision_id {
            let Some(decision) = state.decisions.get(decision_id) else {
                return Err(Refusal::unknown_decision());
            };
            if decision.runner != self.principal() && !defects.account_for_ignores_decision_runner {
                return Err(Refusal::unknown_decision());
            }
            let same_model = decision.route.provider == request.provider
                && decision.route.model == request.model;
            if !same_model && !defects.account_for_ignores_decision_model {
                return Err(Refusal::unknown_decision());
            }
        }
        let catalog = Self::catalog(state);
        let now = now_ms();
        let fork_parent = self.fork_parent(state, &request, &catalog, now)?;
        if let Some(reset) = state
            .blocked(&catalog, &request.provider, now)
            .filter(|_| fork_parent.is_none())
        {
            // Every account is blocked: hold within the smallest of
            // max_hold, the runner's own cap and the cap the decision's
            // select recorded; beyond it, refuse with the reset.
            let (max_hold, _) = state.hold_limits(&request.provider);
            let recorded = request
                .decision_id
                .as_ref()
                .and_then(|id| state.decisions.get(id))
                .and_then(|decision| decision.hold_cap)
                .filter(|_| !defects.account_for_ignores_recorded_cap);
            let own = request.hold_wait_max_s.unwrap_or(
                cortexkit_role_routing_conformance::wire::account::DEFAULT_HOLD_WAIT_MAX_S,
            );
            let limit = recorded.map_or(own, |cap| cap.min(own)).min(max_hold);
            return Err(match reset {
                Some(reset) if reset.saturating_sub(now) <= limit * 1000 => {
                    Refusal::account_hold(reset)
                }
                reset => Refusal::account_pool_exhausted(reset),
            });
        }
        let gateway = state.gateway_sources.contains_key(&request.provider);
        let eligible: Vec<_> = catalog
            .accounts
            .iter()
            .filter(|account| {
                account.provider == request.provider && (!gateway || account.method == "gateway")
            })
            .collect();
        if let Some(candidates) = &request.candidates {
            if !eligible.is_empty()
                && !eligible.iter().any(|account| {
                    candidates.accounts.iter().any(|candidate| {
                        candidate.account_id == account.account_id
                            && candidate.credential_id == account.credential_id
                    })
                })
            {
                if defects.transient_candidates_disjoint {
                    return Err(Refusal::new(
                        RefusalCode::AccountSelectionUnavailable,
                        "allocator unavailable",
                    ));
                }
                return Err(Refusal::account_unservable(
                    cortexkit_role_routing_conformance::wire::errors::AccountUnservableReason::CandidatesDisjoint,
                    candidates.accounts.iter().map(|account| account.credential_id.clone()).collect(),
                    eligible.iter().map(|account| account.credential_id.clone()).collect(),
                ));
            }
        }
        let usable: Vec<usize> = catalog
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, account)| {
                account.provider == request.provider && (!gateway || account.method == "gateway")
            })
            .filter(|(_, account)| {
                self.defects.continue_signed_out_fresh
                    || !state
                        .signed_out_credentials
                        .contains(&account.credential_id)
            })
            .filter(|(_, account)| {
                !state.ineligible.iter().any(|(credential, model)| {
                    credential == &account.credential_id
                        && model.as_ref().is_none_or(|model| model == &request.model)
                })
            })
            .filter(|(_, account)| {
                let pair = (account.account_id.clone(), account.credential_id.clone());
                state.observe_block(&pair, &request.pool).is_none()
                    || state.observe_retest_next.as_ref() == Some(&pair)
            })
            .filter(|(_, account)| {
                request.candidates.as_ref().is_none_or(|candidates| {
                    candidates.accounts.iter().any(|candidate| {
                        candidate.account_id == account.account_id
                            && candidate.credential_id == account.credential_id
                    })
                })
            })
            .map(|(index, _)| index)
            .collect();
        let route_key = format!("{}/{}", request.provider, request.model);
        let mut unfenced = Vec::new();
        let mut fence_resets = Vec::new();
        for index in usable {
            let account_id = &catalog.accounts[index].account_id;
            if let Some(reset) = state.fenced(&route_key, account_id, now) {
                fence_resets.push(reset);
            } else {
                unfenced.push(index);
            }
        }
        if unfenced.is_empty() && !fence_resets.is_empty() {
            let earliest = fence_resets.into_iter().min().unwrap();
            return Err(Refusal::account_pool_exhausted(Some(earliest)));
        }
        let fixed = request
            .decision_id
            .as_ref()
            .and_then(|id| state.decision_tiers.get(id))
            .copied();
        let requested_tier = if defects.account_tier_ignores
            && fixed.is_none()
            && request.service_tier == Some(ServiceTier::Fast)
        {
            ServiceTier::Standard
        } else if defects.account_tier_undeclared_fast
            && !self.service_tier_control
            && !state.tier_plans.is_empty()
        {
            ServiceTier::Fast
        } else {
            fixed.or(request.service_tier).unwrap_or_default()
        };
        let chosen_tier =
            cortexkit_role_routing_conformance::wire::service_tier::fallback(requested_tier)
                .filter(|tier| fixed.is_none_or(|fixed| *tier == fixed))
                .filter(|tier| {
                    !defects.account_tier_skip_fast
                        || fixed.is_some()
                        || requested_tier != ServiceTier::Ultrafast
                        || *tier != ServiceTier::Fast
                })
                .find(|tier| {
                    unfenced.iter().any(|index| {
                        (defects.tier_ineligible_account && fixed.is_some())
                            || tier.is_standard()
                            || state
                                .tier_plans
                                .get(&catalog.accounts[*index].account_id)
                                .is_some_and(|levels| levels.contains(tier))
                    })
                })
                .ok_or_else(|| {
                    Refusal::new(
                        RefusalCode::AuthRequired,
                        "no tier-eligible account is usable",
                    )
                })?;
        let usable: Vec<_> = unfenced
            .into_iter()
            .filter(|index| {
                (defects.tier_ineligible_account && fixed.is_some())
                    || chosen_tier.is_standard()
                    || state
                        .tier_plans
                        .get(&catalog.accounts[*index].account_id)
                        .is_some_and(|levels| levels.contains(&chosen_tier))
            })
            .collect();
        if usable.is_empty() {
            return Err(Refusal::new(
                RefusalCode::AuthRequired,
                "no usable account of this provider is signed in",
            ));
        }
        let requested = request
            .requested_account
            .as_ref()
            .and_then(|requested| requested.account_id.as_ref())
            .and_then(|id| {
                usable
                    .iter()
                    .copied()
                    .find(|index| &catalog.accounts[*index].account_id == id)
            });
        // The conversation's current pin: (id, generation, account index).
        let current: Option<(String, u64, usize)> = state
            .conversations
            .get(&request.conversation_key)
            .map(|pin| (pin.id.clone(), pin.generation, pin.account));
        let mode = request.mode();
        if mode != AccountMode::Admit {
            let expected = request
                .expected_pin
                .as_ref()
                .expect("checked by the parser");
            match &current {
                Some((id, generation, _))
                    if *id == expected.id && *generation == expected.generation => {}
                _ => {
                    return Err(Refusal::new(
                        RefusalCode::PinGenerationConflict,
                        "the pin is not at the expected generation",
                    ))
                }
            }
        }
        let parent = request
            .parent_conversation_key
            .as_ref()
            .and_then(|key| state.conversations.get(key))
            .map(|pin| pin.account);
        let away = parent.and_then(|parent| usable.iter().copied().find(|index| *index != parent));
        if parent.is_some() && away.is_none() && defects.refuses_parent_fallback {
            return Err(Refusal::new(
                RefusalCode::AccountSelectionUnavailable,
                "no account away from parent",
            ));
        }
        let warm = if mode == AccountMode::Admit
            && (current.is_none() || self.fault("warm_credential_existing_affinity"))
            && !self.fault("warm_credential_fresh_honoured")
        {
            request.warm_credential.as_ref().and_then(|credential| {
                let index = catalog
                    .accounts
                    .iter()
                    .position(|a| &a.credential_id == credential);
                let eligible = index.filter(|index| {
                    usable.contains(index) || self.fault("warm_credential_hard_filter_ignored")
                });
                if eligible.is_none() {
                    state.warm_rejections.push(credential.clone());
                }
                eligible
            })
        } else {
            None
        };
        if self.fault("warm_credential_unknown_ignored")
            && request.warm_credential.as_ref().is_some_and(|credential| {
                !catalog
                    .accounts
                    .iter()
                    .any(|account| &account.credential_id == credential)
            })
        {
            return Err(Refusal::new(
                RefusalCode::AuthRequired,
                "unknown warm credential",
            ));
        }
        let cold = || {
            if self.defects.continue_signed_out_fresh {
                // Make the broken sign-in eligibility filter observable even
                // when load balancing would prefer a healthy credential.
                if let Some(index) = usable.iter().find(|index| {
                    state
                        .signed_out_credentials
                        .contains(&catalog.accounts[**index].credential_id)
                }) {
                    return *index;
                }
            }
            usable
                .iter()
                .copied()
                .min_by_key(|index| {
                    state
                        .admissions
                        .iter()
                        .filter(|(key, (_, answer))| {
                            !self.fault("fork_of_no_better_sibling")
                                && state.started_admissions.contains(*key)
                                && !state.finished_admissions.contains(*key)
                                && answer.account.account_id == catalog.accounts[*index].account_id
                        })
                        .count()
                })
                .unwrap()
        };
        let (account, code) = if let Some(parent) = fork_parent {
            if self.fault("fork_of_parent_account") {
                (cold(), AccountReasonCode::Headroom)
            } else if self.fault("fork_of_blocked_parent")
                && state
                    .blocks
                    .contains_key(&catalog.accounts[parent].account_id)
            {
                (
                    *usable.iter().find(|index| **index != parent).unwrap(),
                    AccountReasonCode::Headroom,
                )
            } else {
                (parent, AccountReasonCode::Affinity)
            }
        } else {
            match (&mode, &current) {
                (AccountMode::Reassign, Some((_, _, held))) => (
                    usable
                        .iter()
                        .copied()
                        .find(|index| index != held)
                        .unwrap_or(usable[0]),
                    AccountReasonCode::Reassigned,
                ),
                (AccountMode::Renew, Some((_, _, held))) => (*held, AccountReasonCode::Renewed),
                (_, Some((_, _, held)))
                    if usable.contains(held)
                        && requested.is_none()
                        && !(self.fault("warm_credential_existing_affinity") && warm.is_some()) =>
                {
                    (*held, AccountReasonCode::Affinity)
                }
                _ => match requested {
                    Some(index) => (index, AccountReasonCode::RequestedAccount),
                    None => (
                        warm.unwrap_or_else(|| {
                            if defects.ignores_parent_preference {
                                cold()
                            } else {
                                away.unwrap_or_else(cold)
                            }
                        }),
                        AccountReasonCode::Headroom,
                    ),
                },
            }
        };
        if request.provider == cortexkit_role_routing_conformance::fixture::PRICED_PROVIDER {
            let selected = &catalog.accounts[account];
            if let Err(refusal) = self.check_unsettled(
                state,
                &selected.credential_id,
                &request.model,
                request.choice.as_ref(),
            ) {
                if self.fault("unsettled_records_admission") {
                    state.spend_check_cached_errors.insert(key);
                }
                if self.fault("unsettled_passes_over_account") {
                    if let Some(other) = usable.iter().copied().find(|index| *index != account) {
                        state.unsettled_checks.push(
                            cortexkit_role_routing_conformance::SpendingQuestion::new(
                                &catalog.accounts[other].credential_id,
                                true,
                            ),
                        );
                    }
                }
                return Err(refusal);
            }
        }
        self.check_account_concurrency(state, &request, &catalog.accounts[account].account_id)?;
        let code = if request.decision_id.is_some() {
            AccountReasonCode::Decision
        } else {
            code
        };
        let (pin_id, generation) = match (current, &mode) {
            (Some((id, generation, _)), AccountMode::Admit) => (id, generation),
            (Some((id, generation, _)), _) => (id, generation + 1),
            (None, _) => (state.next("pin"), 1),
        };
        state.conversations.insert(
            request.conversation_key.clone(),
            ConversationPin {
                id: pin_id.clone(),
                generation,
                account,
            },
        );
        let decision_id = match &request.decision_id {
            Some(decision_id) => decision_id.clone(),
            None => state.next("allocation"),
        };
        if request.decision_id.is_some() {
            state.decision_accounts.insert(decision_id.clone(), account);
        } else {
            state
                .account_decisions
                .insert(decision_id.clone(), key.clone());
            state.decisions.insert(
                decision_id.clone(),
                Decision {
                    principal: self.principal().into(),
                    route: RouteRef {
                        provider: request.provider.clone(),
                        model: request.model.clone(),
                        variant: None,
                    },
                    runner: self.principal().into(),
                    hold_cap: None,
                },
            );
        }
        let chosen = &catalog.accounts[account];
        let mut answer = AccountForAnswer::new(
            Admission {
                id: request.admission_id.clone(),
                state: "admitted".to_owned(),
            },
            Account {
                provider: chosen.provider.clone(),
                account_id: chosen.account_id.clone(),
                credential_id: chosen.credential_id.clone(),
                method: if self.fault("gateway_wrong_account_method") && chosen.method == "gateway"
                {
                    "apikey".into()
                } else {
                    chosen.method.clone()
                },
            },
            AccountPin::new(
                pin_id,
                generation,
                now + 3_600_000,
                now + 600_000,
                now + 300_000,
                mode,
            ),
            AccountReason {
                code,
                decision_id,
                policy_version: "fake-1".to_owned(),
                quota_fetched_at_ms: None,
                quota_age_band: "unknown".to_owned(),
            },
        );
        if request.service_tier.is_some() || !chosen_tier.is_standard() {
            answer = answer.with_service_tier_chosen(chosen_tier);
        }
        if fixed.is_some() && !chosen_tier.is_standard() {
            if defects.decision_tier_chosen_missing && request.service_tier.is_none() {
                answer.service_tier_chosen = None;
            }
            if defects.repeated_decision_tier_wrong && request.service_tier.is_some() {
                answer.service_tier_chosen = Some("standard".into());
            }
        }
        let pair = (chosen.account_id.clone(), chosen.credential_id.clone());
        if state.observe_retest_next.as_ref() == Some(&pair) {
            if let Some((scope, block)) = state.observe_block(&pair, &request.pool) {
                let retest = (scope.clone(), block.clone());
                state.observe_retests.insert(key.clone(), retest);
            }
            state.observe_retest_next = None;
        }
        self.reserve_account_concurrency(state, &request, &answer);
        state.admissions.insert(key, (request, answer.clone()));
        to_value(answer)
    }

    fn check_account_concurrency(
        &self,
        state: &State,
        request: &AccountForRequest,
        account_id: &str,
    ) -> Result<(), Refusal> {
        let Some(cap) = state.concurrency_caps.get(account_id) else {
            return Ok(());
        };
        let occupied = state
            .concurrency_reservations
            .values()
            .filter(|(account, until)| account == account_id && *until > now_ms())
            .count() as u64;
        let head_turn = request.head_turn
            && self.extensions
            && (self.is_runner(state) || self.fault("account_head_turn_non_runner"))
            && !self.fault("account_head_turn_runner");
        if occupied >= *cap && request.head_turn {
            for (fault, waiting_for) in [
                ("account_head_turn_saved_reset", "saved_reset"),
                ("account_head_turn_unknown_wait", "future_wait"),
            ] {
                if self.fault(fault) {
                    return Err(Refusal::no_route(
                        NoRouteReason::ConcurrencyFull,
                        Some(now_ms() + 5_000),
                    )
                    .with_waiting_for(waiting_for));
                }
            }
        }
        if occupied >= *cap && !head_turn {
            return Err(Refusal::no_route(
                cortexkit_role_routing_conformance::wire::errors::NoRouteReason::ConcurrencyFull,
                Some(now_ms() + 30_000),
            ));
        }
        Ok(())
    }

    fn reserve_account_concurrency(
        &self,
        state: &mut State,
        request: &AccountForRequest,
        answer: &AccountForAnswer,
    ) {
        if request.head_turn && self.fault("account_head_turn_not_counted") {
            return;
        }
        state.concurrency_reservations.insert(
            (self.principal().into(), request.admission_id.clone()),
            (
                answer.account.account_id.clone(),
                answer.pin.admission_valid_until_ms,
            ),
        );
    }

    fn observe(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        if !self.is_runner(state) {
            return Err(Refusal::new(
                RefusalCode::AccountNotAuthorized,
                "only runner modules call the account ops",
            ));
        }
        let request = parse_account_observe_request(params)?;
        if self.fault("account_observe_credit_without_reset_accepted")
            && request.kind == ObserveKind::AccountLimitExhausted
            && request.limit_window.as_deref() == Some("credit")
        {
            return Err(Refusal::invalid_request(
                "resets_at_source",
                "credit incorrectly requires a reset source",
            ));
        }
        let key = (self.principal().to_owned(), request.event_id.clone());
        if let Some(first) = state.observations.get(&key) {
            if !self.defects.observe_never_duplicate {
                return to_value(AccountObserveAnswer {
                    observation: Observation {
                        id: first.id.clone(),
                        duplicate: true,
                        bound: first.bound,
                        effects: vec![],
                    },
                });
            }
        }
        let bound = request.admission_id.as_ref().is_some_and(|admission| {
            state
                .admissions
                .contains_key(&(self.principal().to_owned(), admission.clone()))
        });
        if bound {
            let admission = (
                self.principal().to_owned(),
                request.admission_id.clone().unwrap(),
            );
            match request.kind {
                ObserveKind::AdmissionStarted => {
                    state.started_admissions.insert(admission);
                }
                ObserveKind::RunFinished => {
                    state.finished_admissions.insert(admission);
                }
                _ => {}
            }
        }
        let effects = if request.kind == ObserveKind::AccountLimitExhausted {
            vec!["account_fenced".to_owned()]
        } else {
            vec![]
        };
        let observation = Observation {
            id: state.next("observation"),
            duplicate: false,
            bound,
            effects,
        };
        state.observations.insert(key, observation.clone());
        to_value(AccountObserveAnswer { observation })
    }
}
