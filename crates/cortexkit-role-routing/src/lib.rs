//! Wire contract of the `routing/v1` role.
//!
//! A routing provider decides which model a piece of model work runs on, and
//! on which runner. A consumer states requirements in `route.select`; the
//! answer is exactly what runs: the consumer sends to the named runner with
//! the named model, and never selects a second time or substitutes. Runners
//! ask the provider which account to use for a call (`route.account_for`)
//! and tell it what they saw on an account (`route.account_observe`).
//!
//! `CONTRACT.md`, next to this crate's `Cargo.toml`, is the role document:
//! every rule in it is marked pinned. The types here are its wire shapes:
//!
//! - [`describe`]: the `role.describe` answer, and [`capabilities`] for the
//!   optional groups it declares;
//! - [`select`]: the `route.select` request, its validator, and its answer;
//! - [`select_engine`]: media selection requests, matching, ranking and answers;
//! - [`engine_declarations`]: atomic media-provider catalog-slot validation;
//! - [`report`]: the `route.report` request, its validator, and its answer;
//! - [`account`]: the `route.account_for` request, validator and answer;
//! - [`observe`]: the `route.account_observe` request, validator and answer;
//! - [`panel`], [`budget`], [`explain`], [`account_status`], [`account_release`],
//!   [`head_choices`], [`consumer_models`], [`media_choices`] and [`pinnable_models`]:
//!   optional placement, account and choice operations, each with its request, validator and answer;
//! - [`declarations`]: consumer defaults and runner matching inputs from the catalog;
//! - [`errors`]: refusal codes, the refusal body and each code's detail;
//! - [`refusals`]: the shared pure retry classification for answered refusals;
//! - [`wire`]: the `{"result": <answer>}` reply envelope;
//! - `vectors` (with the `test-vectors` feature): the role's vector files,
//!   compiled in, so a module's tests can use the same bytes.
//!
//! String enumerations a reader decodes (refusal codes, report outcomes,
//! `pin_unavailable` and `no_route` reasons, observation kinds, account
//! reason codes) is an open set: an unknown value decodes and is kept as the
//! string it was sent as. Optional members are omitted when absent, and a
//! member sent as `null` decodes the same as one left out.
//! Continuation answers are instead a closed tagged union of three outcomes;
//! [`billing::Billing`], [`media_choices::MediaBilling`] and [`select::PinOrigin`]
//! are also closed.

#![forbid(unsafe_code)]

#[macro_use]
mod open;
mod capability_names;
mod members;

pub mod account;
pub mod account_continue;
pub mod account_release;
pub mod account_status;
pub mod attempt;
pub mod billing;
pub mod budget;
pub mod consumer_models;
pub mod cost;
pub mod declarations;
pub mod describe;
pub mod engine_declarations;
pub mod engine_measurements;
pub mod errors;
pub mod explain;
pub mod head_choices;
pub mod limits;
pub mod media_choices;
pub mod observe;
pub mod panel;
pub mod pinnable_models;
pub mod placement;
pub mod pool_block;
pub mod pool_reset;
pub mod price;
pub mod refusals;
pub mod report;
pub mod route_spec;
pub mod select;
pub mod select_engine;
pub mod select_media;
pub mod select_search;
pub mod service_tier;
pub mod sign_in;
pub mod spellings;
#[cfg(any(test, feature = "test-vectors"))]
pub mod vectors;
pub mod wire;

pub use declarations::{
    parse_consumer_declarations, parse_consumer_declarations_serving, ConsumerDeclaration,
    ConsumerDeclarations, DeclarationError, DemandDefaults, HarnessLimits, HarnessLimitsError,
    RunnerDeclaration,
};
pub use engine_declarations::{
    parse_engine_declarations, EngineDeclarationError, EngineDeclarations,
};
pub use select_search::{parse_search_declarations, SearchDeclarations, SearchDeclarationsError};

/// The role name, as `role.describe` states it.
pub const ROLE: &str = "routing";

/// The only major this crate defines, as a path segment.
pub const VERSION: &str = "v1";

/// The only major this crate defines, as `role.describe`'s `version` number.
pub const VERSION_NUMBER: u32 = 1;

/// The capability identifier a routing provider lists in its manifest's
/// `capabilities.provides`.
pub const PROVIDES: &str = "routing/v1";

/// The daemon catalog's `role_declarations` key for consumer and runner declarations.
pub const ROLE_DECLARATIONS_KEY: &str = "routing/v1";

/// Names of the ops a routing provider serves.
pub mod ops {
    /// The provider's consumers, the requirement fields it reads, and its
    /// ops.
    pub const ROLE_DESCRIBE: &str = "role.describe";
    /// Choose a model and a runner for one piece of work.
    pub const ROUTE_SELECT: &str = "route.select";
    /// Choose a media engine for one piece of work.
    pub const ROUTE_SELECT_ENGINE: &str = "route.select_engine";
    /// Report a completed media job's speed measurements.
    pub const ROUTE_ENGINE_REPORT: &str = "route.engine_report";
    /// Report an engine's accuracy on a reference set.
    pub const ROUTE_ENGINE_EVAL: &str = "route.engine_eval";
    /// Choose a multi-model panel or replace one of its seats.
    pub const ROUTE_SELECT_PANEL: &str = "route.select_panel";
    /// Quote package and output limits from retained decision capacities.
    pub const ROUTE_BUDGET_QUOTE: &str = "route.budget_quote";
    /// Explain a retained selection owned by the caller.
    pub const ROUTE_EXPLAIN: &str = "route.explain";
    /// Read an account's public limit state.
    pub const ROUTE_ACCOUNT_STATUS: &str = "route.account_status";
    /// Read whether existing quota evidence proves every selectable path is blocked.
    pub const ROUTE_POOL_BLOCK: &str = "route.pool_block";
    /// List the router's admitted model choices for a runner.
    pub const ROUTE_HEAD_CHOICES: &str = "route.head_choices";
    /// Read the router's stored judgments for a consumer's models.
    pub const ROUTE_CONSUMER_MODELS: &str = "route.consumer_models";
    /// List the available media engines for a consumer and catalog kind.
    pub const ROUTE_MEDIA_CHOICES: &str = "route.media_choices";
    /// List models a caller can pin for a consumer, or learn why a match is blocked.
    pub const ROUTE_PINNABLE_MODELS: &str = "route.pinnable_models";
    /// Tell the provider how running on a decision went.
    pub const ROUTE_REPORT: &str = "route.report";
    /// A runner asks which account to use for a model call.
    pub const ROUTE_ACCOUNT_FOR: &str = "route.account_for";
    /// A runner tells the provider what it saw on an account.
    pub const ROUTE_ACCOUNT_OBSERVE: &str = "route.account_observe";
    /// A runner takes back an account question whose run ends without having started.
    pub const ROUTE_ACCOUNT_RELEASE: &str = "route.account_release";
}

/// Ops every `routing/v1` provider serves.
pub const REQUIRED_OPS: &[&str] = &[
    ops::ROLE_DESCRIBE,
    ops::ROUTE_SELECT,
    ops::ROUTE_REPORT,
    ops::ROUTE_ACCOUNT_FOR,
    ops::ROUTE_ACCOUNT_OBSERVE,
];

/// The account ops used by attested runner and media-provider modules.
/// A consumer that only selects never depends on them.
pub const RUNNER_OPS: &[&str] = &[ops::ROUTE_ACCOUNT_FOR, ops::ROUTE_ACCOUNT_OBSERVE];

/// Optional groups a provider declares in `role.describe`'s `capabilities`.
/// A caller sends a group's request members only to a provider that declares
/// it; other providers refuse them. Consumer manifest declarations follow
/// their own rules (CONTRACT §16.1). The route fact stream group describes the
/// router's bus reader.
/// A runner names this in `route.open` when it can retry an unanswered spending check. It counts
/// only together with [`ACCOUNT_FINAL_ON_RESUME_CONSUMER`]; see [`accepts_spend_check_wait`].
pub const SPEND_CHECK_WAIT_CONSUMER: &str = "spend-check-wait/v1";
/// A caller that ends its work on `spending_placement_changed`, also after a pause.
pub const ACCOUNT_FINAL_ON_RESUME_CONSUMER: &str = "account-final-on-resume/v1";
/// A caller that can wait for earlier spending to be added up.
pub const SPENDING_UNSETTLED_CONSUMER: &str = "spending-unsettled/v1";

/// Whether a route may be refused `spend_check_unavailable`. After a wait the account or its price
/// may have changed, so the caller also has to know that answer.
pub fn accepts_spend_check_wait(consumer_capabilities: &[&str]) -> bool {
    consumer_capabilities.contains(&SPEND_CHECK_WAIT_CONSUMER)
        && consumer_capabilities.contains(&ACCOUNT_FINAL_ON_RESUME_CONSUMER)
}

/// Whether a route may receive `spending_unsettled` and repeat its `choice`.
pub fn accepts_spending_unsettled(consumer_capabilities: &[&str]) -> bool {
    consumer_capabilities.contains(&SPENDING_UNSETTLED_CONSUMER)
        && accepts_spend_check_wait(consumer_capabilities)
}

pub mod capabilities {
    /// Consumer demand, ladder, placement, selectors and kind declarations.
    pub const CONSUMER_DECLARATIONS: &str = "consumer_declarations";
    /// Consumer scheduling priority, independent of demand defaults.
    pub const CONSUMER_PRIORITY: &str = "consumer_priority";
    /// Human-readable consumer titles, independent of the other declaration groups.
    pub const CONSUMER_TITLES: &str = "consumer_titles";
    /// One-line consumer descriptions, independent of the other declaration groups.
    pub const CONSUMER_DESCRIPTIONS: &str = "consumer_descriptions";
    /// Per-harness session starts and capabilities.
    pub const RUNNER_HARNESS_FACTS: &str = "runner_harness_facts";
    /// Decisions bind the chosen runner module and harness.
    pub const DECISION_HARNESS: &str = "decision_harness";
    /// Workload kind on selection requests.
    pub const SELECT_KIND: &str = "select_kind";
    /// Non-llm engines selected through `route.select`. Requires `SELECT_KIND`.
    pub const SELECT_MEDIA: &str = "select_media";
    /// Media engines that a provider lists as `preferred` come first, an engine on this
    /// computer is unpriced, and it may take `bias` that it drops. Requires `SELECT_MEDIA`.
    pub const SELECT_MEDIA_PREFERRED: &str = "select_media_preferred";
    /// Search selection and free allowance. Requires `SELECT_KIND` and `SELECT_MEDIA`.
    pub const SELECT_SEARCH: &str = "select_search";
    /// Caller-computed route eligibility, including an empty subset.
    pub const SELECT_ELIGIBLE_ROUTES: &str = "select_eligible_routes";
    /// Estimated value rates on selection answers.
    pub const SELECT_PRICE: &str = "select_price";
    /// Provider attempt statuses, authoritative over legacy report outcomes.
    pub const REPORT_ATTEMPT_OUTCOMES: &str = "report_attempt_outcomes";
    /// Successful attempts reported on admissions without a select decision.
    pub const ACCOUNT_OBSERVE_SUCCESS: &str = "account_observe_success";
    /// Attested runners identify head turns for concurrency admission only.
    pub const ACCOUNT_HEAD_TURN: &str = "account_head_turn";
    /// Media engine selection through `route.select_engine`.
    pub const SELECT_ENGINE: &str = "select_engine";
    /// Per-job engine speed reports. Requires `SELECT_ENGINE`.
    pub const ENGINE_REPORTS: &str = "engine_reports";
    /// Reference-set engine accuracy evaluations. Requires `SELECT_ENGINE`.
    pub const ENGINE_EVALS: &str = "engine_evals";
    /// Switch a durably paused run to a compatible account via `route.account_for`.
    pub const ACCOUNT_CONTINUE: &str = "account_continue";
    /// Continue a run paused for sign-in. Requires `ACCOUNT_CONTINUE`.
    pub const ACCOUNT_CONTINUE_SIGNED_OUT: &str = "account_continue_signed_out";
    /// Continue a run whose pay-per-use key has no credit left. Requires `ACCOUNT_CONTINUE`.
    pub const ACCOUNT_CONTINUE_BILLING: &str = "account_continue_billing";
    /// Preserve a fresh conversation's last-used credential on admission.
    pub const ACCOUNT_WARM_CREDENTIAL: &str = "account_warm_credential";
    /// `route.account_for` can price the first model step at placement.
    pub const ACCOUNT_FIRST_STEP: &str = "account_first_step";

    /// Fork admission on an earlier admission's exact account and credential.
    pub const ACCOUNT_FORK_OF: &str = "account_fork_of";
    /// `route.account_for` reads `card`, which keeps a spending limit from filing a card.
    pub const ACCOUNT_FOR_CARD: &str = "account_for_card";
    /// `route.account_for` searches for a replacement key for the current step.
    pub const ACCOUNT_FOR_OTHER_KEY: &str = "account_for_other_key";
    /// `route.account_for` reads `other_key` for a media job that hasn't started (§9.1.5).
    pub const MEDIA_OTHER_KEY: &str = "media_other_key";
    /// Selection, panels and account admission read `cost`.
    pub const COST_NOTHING_EXTRA: &str = "cost_nothing_extra";
    /// Taking back an account question whose run never started.
    pub const ACCOUNT_RELEASE: &str = "account_release";
    /// Tier-aware selection and tier metadata in report usage. A caller must
    /// check this group before sending any of those members to a router.
    pub const SERVICE_TIER: &str = "service_tier";
    /// `route.select` reads the caller's `hold_ok` and `hold_wait_max_s`.
    pub const SELECT_HOLD_CONTROL: &str = "select_hold_control";

    /// `route.select` reads the caller's requested session program, `harness`.
    pub const SELECT_HARNESS: &str = "select_harness";

    /// `route.select` reads the caller's ordered route preference, `prefer`.
    pub const SELECT_PREFER: &str = "select_prefer";

    /// `route.select` reads the caller's `exclude_providers`: provider ids
    /// none of whose routes may be answered.
    pub const SELECT_EXCLUDE_PROVIDERS: &str = "select_exclude_providers";

    /// `route.select` reads `task_ref` for attribution, never selection.
    pub const SELECT_TASK_REF: &str = "select_task_ref";

    /// Enrolled callers mark a person's pin for the subscription reserve exemption.
    pub const SELECT_PIN_ORIGIN: &str = "select_pin_origin";

    /// Routing reads workload in consumer declarations and `route.select` requirements.
    pub const SELECT_WORKLOAD: &str = "select_workload";

    /// `route.select` and panel seats match per-harness capability requirements.
    pub const SELECT_HARNESS_CAPABILITIES: &str = "select_harness_capabilities";

    /// Multi-model panels and seat replacements.
    pub const SELECT_PANEL: &str = "select_panel";
    /// Read-only panel sizing without decisions or reservations.
    pub const SELECT_PANEL_ESTIMATE: &str = "select_panel_estimate";
    /// Package and output-limit quotes for retained selections.
    pub const BUDGET_QUOTE: &str = "budget_quote";
    /// Explanations of retained selections.
    pub const EXPLAIN: &str = "explain";
    /// Public account limit state.
    pub const ACCOUNT_STATUS: &str = "account_status";
    /// Read-only proof of a quota block across all selectable paths.
    pub const POOL_BLOCK: &str = "pool_block";
    /// `route.pool_block` answers verified runners too, with the reset where it's known.
    pub const POOL_BLOCK_RUNNER: &str = "pool_block_runner";
    /// Admitted model choices for a runner.
    pub const HEAD_CHOICES: &str = "head_choices";
    /// Stored scores and exclusions for a consumer's models.
    pub const CONSUMER_MODELS: &str = "consumer_models";
    /// Available media engines for a consumer and catalog kind.
    pub const MEDIA_CHOICES: &str = "media_choices";
    /// Select admission for a caller's model pins.
    pub const PINNABLE_MODELS: &str = "pinnable_models";
    /// Operator-policy slot pins in selection.
    pub const SELECT_PIN_SLOT: &str = "select_pin_slot";
    /// Selection restricted to caller-reachable routes.
    pub const SELECT_AVAILABLE_ROUTES: &str = "select_available_routes";
    /// Prompt-cache preference among adequate routes.
    pub const SELECT_PREFER_PROMPT_CACHE: &str = "select_prefer_prompt_cache";
    /// Project and service-tier settings lookup in selection.
    pub const SELECT_SETTINGS: &str = "select_settings";
    /// Resolved context and output limits on select and account admission answers.
    pub const RESOLVED_LIMITS: &str = "resolved_limits";
    /// Account-local backoff observations and decision-owner authorization.
    pub const OBSERVE_BACKOFF: &str = "observe_backoff";
    /// Credential-wide refusal observations. Requires `OBSERVE_BACKOFF`.
    pub const OBSERVE_CREDENTIAL_REFUSED: &str = "observe_credential_refused";
    /// Provider-reported model retirement observations. Requires `OBSERVE_BACKOFF`.
    pub const OBSERVE_MODEL_RETIRED: &str = "observe_model_retired";
    /// Report outcomes that distinguish failures before a provider send.
    pub const REPORT_OUTCOMES: &str = "report_outcomes";
    /// Attribute report usage to individual runs of a decision.
    pub const REPORT_USAGE_RUN_ID: &str = "report_usage_run_id";
    /// The router's bus reader covers every `route_fact.v1` subject.
    pub const ROUTE_FACT_STREAM: &str = "route_fact_stream";

    /// Optional operations and their groups. Each pair must be declared together.
    pub const OP_GROUPS: &[(&str, &str)] = &[
        (super::ops::ROUTE_SELECT_ENGINE, SELECT_ENGINE),
        (super::ops::ROUTE_ENGINE_REPORT, ENGINE_REPORTS),
        (super::ops::ROUTE_ENGINE_EVAL, ENGINE_EVALS),
        (super::ops::ROUTE_SELECT_PANEL, SELECT_PANEL),
        (super::ops::ROUTE_BUDGET_QUOTE, BUDGET_QUOTE),
        (super::ops::ROUTE_EXPLAIN, EXPLAIN),
        (super::ops::ROUTE_ACCOUNT_STATUS, ACCOUNT_STATUS),
        (super::ops::ROUTE_ACCOUNT_RELEASE, ACCOUNT_RELEASE),
        (super::ops::ROUTE_POOL_BLOCK, POOL_BLOCK),
        (super::ops::ROUTE_HEAD_CHOICES, HEAD_CHOICES),
        (super::ops::ROUTE_CONSUMER_MODELS, CONSUMER_MODELS),
        (super::ops::ROUTE_MEDIA_CHOICES, MEDIA_CHOICES),
        (super::ops::ROUTE_PINNABLE_MODELS, PINNABLE_MODELS),
    ];

    /// Every group this version defines.
    pub const KNOWN: &[&str] = &[
        CONSUMER_DECLARATIONS,
        CONSUMER_PRIORITY,
        CONSUMER_TITLES,
        CONSUMER_DESCRIPTIONS,
        RUNNER_HARNESS_FACTS,
        DECISION_HARNESS,
        SELECT_KIND,
        SELECT_MEDIA,
        SELECT_MEDIA_PREFERRED,
        SELECT_SEARCH,
        SELECT_ELIGIBLE_ROUTES,
        SELECT_PRICE,
        REPORT_ATTEMPT_OUTCOMES,
        ACCOUNT_OBSERVE_SUCCESS,
        ACCOUNT_HEAD_TURN,
        SELECT_ENGINE,
        ENGINE_REPORTS,
        ENGINE_EVALS,
        ACCOUNT_CONTINUE,
        ACCOUNT_CONTINUE_SIGNED_OUT,
        ACCOUNT_CONTINUE_BILLING,
        ACCOUNT_WARM_CREDENTIAL,
        ACCOUNT_FIRST_STEP,
        ACCOUNT_FORK_OF,
        ACCOUNT_FOR_CARD,
        ACCOUNT_FOR_OTHER_KEY,
        MEDIA_OTHER_KEY,
        COST_NOTHING_EXTRA,
        ACCOUNT_RELEASE,
        SERVICE_TIER,
        SELECT_HOLD_CONTROL,
        SELECT_HARNESS,
        SELECT_PREFER,
        SELECT_EXCLUDE_PROVIDERS,
        SELECT_TASK_REF,
        SELECT_PIN_ORIGIN,
        SELECT_WORKLOAD,
        SELECT_HARNESS_CAPABILITIES,
        SELECT_PANEL,
        SELECT_PANEL_ESTIMATE,
        BUDGET_QUOTE,
        EXPLAIN,
        ACCOUNT_STATUS,
        POOL_BLOCK,
        POOL_BLOCK_RUNNER,
        HEAD_CHOICES,
        CONSUMER_MODELS,
        MEDIA_CHOICES,
        PINNABLE_MODELS,
        SELECT_PIN_SLOT,
        SELECT_AVAILABLE_ROUTES,
        SELECT_PREFER_PROMPT_CACHE,
        SELECT_SETTINGS,
        RESOLVED_LIMITS,
        OBSERVE_BACKOFF,
        OBSERVE_CREDENTIAL_REFUSED,
        OBSERVE_MODEL_RETIRED,
        REPORT_OUTCOMES,
        REPORT_USAGE_RUN_ID,
        ROUTE_FACT_STREAM,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_fact_stream_capability_is_pinned() {
        assert_eq!(capabilities::ROUTE_FACT_STREAM, "route_fact_stream");
        assert!(capabilities::KNOWN.contains(&capabilities::ROUTE_FACT_STREAM));
    }

    #[test]
    fn provides_is_role_slash_version() {
        assert_eq!(PROVIDES, format!("{ROLE}/{VERSION}"));
        assert_eq!(VERSION, format!("v{VERSION_NUMBER}"));
    }

    #[test]
    fn provides_is_a_valid_capability_identifier() {
        assert!(subc_protocol::manifest::is_valid_capability_identifier(
            PROVIDES
        ));
    }

    #[test]
    fn required_ops_are_the_role_ops() {
        assert_eq!(
            REQUIRED_OPS,
            &[
                "role.describe",
                "route.select",
                "route.report",
                "route.account_for",
                "route.account_observe"
            ]
        );
        for op in RUNNER_OPS {
            assert!(REQUIRED_OPS.contains(op), "{op}");
        }
    }
}
