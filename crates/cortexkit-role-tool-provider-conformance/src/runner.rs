//! The cases, run against a live provider.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::{Path, PathBuf},
};

use cortexkit_role_harness::{
    CrashDriver, DriverHandle, KillPoint, RealKillVerdict, RouteStamp, Trigger,
};
use cortexkit_role_tool_provider::{
    call::{step_body, CallStep, SchemaPin, ToolMajorPin, CALL_KEY_FIELD, SCHEMA_PIN_FIELD},
    catalog::{
        check_capability_guides, check_flat_schema, check_modes, check_presets, check_reply,
        is_schema_digest, schema_digest, session_capabilities, system_text_digest, CatalogAnswer,
        CatalogTextOverride,
    },
    check_capability_tag,
    describe::check_describe,
    errors,
    late_results::{kinds, LateResultsReply, CURSOR_INCARNATION_CHANGED},
    lint_input_schema, ops, points,
    result::{validate, ResultFormat, ToolResult, MAX_RESULT_BYTES},
    views::{ViewsReply, ViewsRequest, MAX_PINS},
    withdraw::{WithdrawAnswer, TARGET_CALL_KEY_FIELD},
    CallMode, CATALOG_DIRECT, CATALOG_MODEL, CATALOG_REMOVED, CATALOG_TEXT_OVERRIDE, CATALOG_TOOLS,
    HELD_REPLY_V1, PROVIDES, TOOL_RESULT_V1_CAPABILITY, TOOL_VIEWS_CAPABILITY,
};
use futures_util::future::join;
use serde_json::{json, Value};
use subc_protocol::ErrorBody;

use crate::{
    report::{CaseOutcome, CaseReport, SuiteReport, SuiteVerdict, CASES},
    route::{single_terminal, Exchange, ObservedFrame, ToolRoute},
    subject::{Capability, CatalogTextOverrideProbe, ScopedPrincipals, ToolProviderSubject},
};

/// The shared vectors, compiled in so every provider's CI checks the same
/// bytes the wire crate's own tests check.
///
/// The bytes come from the wire crate's public `vectors` module. Its
/// `test-vectors` feature is enabled by this crate's dependency, so consumers
/// need neither vendored copies nor a repository checkout.
const CALL_KEY_VECTORS: &str = cortexkit_role_tool_provider::vectors::CALL_KEY_JSON;
const SCHEMA_PIN_VECTORS: &str = cortexkit_role_tool_provider::vectors::SCHEMA_PIN_JSON;

/// A tool name no provider serves, for the refusal case.
const UNSERVED_TOOL: &str = "conformance.not-a-served-tool";

/// A preset no provider defines, for the unknown-preset case.
const UNDEFINED_PRESET: &str = "cortexkit-conformance-undefined-preset";

/// The `tool.catalog` request member naming the plan item's preset.
const PRESET_FIELD: &str = "preset";

/// The run could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// The work directory is not empty. Each run needs a fresh one, because
    /// call keys must never be reused against the same state root.
    WorkDirNotEmpty(PathBuf),
    Io(String),
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WorkDirNotEmpty(path) => write!(f, "{} is not empty", path.display()),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SetupError {}

type CaseResult = Result<(), String>;

enum VersionCase {
    Older,
    NewerArgument,
    DifferentMajor,
    Malformed,
    Shipped,
}

/// Mints call keys that are unique within one run.
struct KeyMint(u64);

impl KeyMint {
    fn next(&mut self, case: &str) -> String {
        self.0 += 1;
        format!("conformance/{case}/{}", self.0)
    }
}

/// Run every case against `subject`, with state roots and marker files under
/// `work_dir`, which must be empty or absent.
pub async fn run_suite<S>(subject: &S, work_dir: &Path) -> Result<SuiteReport, SetupError>
where
    S: ToolProviderSubject,
    S::Route: ToolRoute,
{
    if work_dir
        .read_dir()
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
    {
        return Err(SetupError::WorkDirNotEmpty(work_dir.to_owned()));
    }
    for dir in ["main", "markers"] {
        std::fs::create_dir_all(work_dir.join(dir))
            .map_err(|e| SetupError::Io(format!("creating {dir}: {e}")))?;
    }

    let mut capabilities = subject.capabilities();
    capabilities.remove(&Capability::CatalogModel);
    capabilities.remove(&Capability::CatalogTools);
    capabilities.remove(&Capability::CatalogRemoved);
    capabilities.remove(&Capability::CatalogDirect);
    capabilities.remove(&Capability::CatalogTextOverride);
    capabilities.remove(&Capability::ToolViews);
    capabilities.remove(&Capability::SessionNotices);
    // A provider may serve every known mode on every tool. Without a
    // restricted probe there is no refusal to exercise, so report a skip.
    if subject.call_mode_probe().is_none() {
        capabilities.remove(&Capability::CallModes);
    }
    let mut driver = CrashDriver::new(subject);
    let mut mint = KeyMint(0);
    let main = driver
        .spawn(&work_dir.join("main"))
        .await
        .map_err(|e| format!("spawning the provider failed: {e}"));

    // The live role.describe answer, not a subject flag, decides whether
    // these optional catalog, tool-view and session-notice cases run.
    let catalog_capabilities = match &main {
        Ok(handle) => {
            let case = Case {
                subject,
                driver: &driver,
                handle,
                work_dir,
                capabilities: &capabilities,
            };
            match case.plain_route().await {
                Ok(route) => case
                    .describe(&route)
                    .await
                    .ok()
                    .and_then(|answer| answer["capabilities"].as_array().cloned())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        }
        Err(_) => Vec::new(),
    };
    for (token, capability) in [
        (CATALOG_MODEL, Capability::CatalogModel),
        (CATALOG_TOOLS, Capability::CatalogTools),
        (CATALOG_REMOVED, Capability::CatalogRemoved),
        (CATALOG_DIRECT, Capability::CatalogDirect),
        (CATALOG_TEXT_OVERRIDE, Capability::CatalogTextOverride),
        (TOOL_VIEWS_CAPABILITY, Capability::ToolViews),
        (
            cortexkit_role_tool_provider::SESSION_NOTICES_V1,
            Capability::SessionNotices,
        ),
    ] {
        if catalog_capabilities
            .iter()
            .any(|declared| declared.as_str() == Some(token))
        {
            capabilities.insert(capability);
        }
    }

    // The catalog's own declarations decide whether result and fork checks apply;
    // adapter capabilities cannot opt out of a promise. Catalog/setup errors must
    // fail the case rather than hide as a skip.
    let (has_tool_result_v1, has_read_only, has_tool_versions) = match &main {
        Err(_) => (true, true, true),
        Ok(handle) => {
            let case = Case {
                subject,
                driver: &driver,
                handle,
                work_dir,
                capabilities: &capabilities,
            };
            match case.plain_route().await {
                Err(_) => (true, true, true),
                Ok(route) => match case.catalog(&route).await {
                    Err(_) => (true, true, true),
                    Ok(catalog) => (
                        catalog
                            .tools
                            .iter()
                            .any(|tool| tool.result_format == Some(ResultFormat::ToolResultV1)),
                        catalog.tools.iter().any(|tool| tool.read_only),
                        catalog.tools.iter().any(|tool| tool.version.is_some()),
                    ),
                },
            }
        }
    };
    capabilities.remove(&Capability::ToolResultV1);
    if has_tool_result_v1 {
        capabilities.insert(Capability::ToolResultV1);
    }
    capabilities.remove(&Capability::ToolVersions);
    if has_tool_versions {
        capabilities.insert(Capability::ToolVersions);
    }

    capabilities.remove(&Capability::UserCommands);
    if let Ok(handle) = &main {
        let case = Case {
            subject,
            driver: &driver,
            handle,
            work_dir,
            capabilities: &capabilities,
        };
        let listed = match case.plain_route().await {
            Ok(route) => case
                .catalog(&route)
                .await
                .map(|answer| !answer.user_commands.is_empty())
                .unwrap_or(true),
            Err(_) => true,
        };
        if listed {
            capabilities.insert(Capability::UserCommands);
        }
    }

    // The provider's own preset-less catalog answer, not a subject flag,
    // decides whether the served-presets case applies. A catalog error runs
    // the case, so it fails instead of hiding as a skip.
    capabilities.remove(&Capability::Presets);
    if let Ok(handle) = &main {
        let case = Case {
            subject,
            driver: &driver,
            handle,
            work_dir,
            capabilities: &capabilities,
        };
        let listed = match case.plain_route().await {
            Ok(route) => case
                .preset_less_catalog(&route)
                .await
                .map(|answer| !answer.presets.is_empty())
                .unwrap_or(true),
            Err(_) => true,
        };
        if listed {
            capabilities.insert(Capability::Presets);
        }
    }

    let mut cases = Vec::with_capacity(CASES.len());
    for spec in CASES {
        let missing: Vec<Capability> = spec
            .requires
            .iter()
            .filter(|required| !capabilities.contains(required))
            .copied()
            .collect();
        let outcome = if spec.name.starts_with("stop_session_") {
            match &main {
                Err(reason) => CaseOutcome::Failed {
                    reason: reason.clone(),
                },
                Ok(handle) => {
                    crate::stop_session::run(
                        subject,
                        handle.inner(),
                        spec.name,
                        &mint.next(spec.name),
                    )
                    .await
                }
            }
        } else if (spec.name.starts_with("call_yield_")
            || spec.name == crate::held_release::AFTER_RESTART_YIELD)
            && subject
                .call_yield_call(
                    crate::call_yield::case_parts(spec.name).map(|(name, _)| name)
                        != Some("call_yield_untagged_not_yieldable"),
                )
                .is_none()
        {
            CaseOutcome::Inapplicable {
                reason: "adapter supplies no call-yield fixture for this tool".into(),
            }
        } else if spec.name.starts_with("held_release_")
            && spec.name != crate::held_release::AFTER_RESTART_YIELD
            && subject.held_release_call().is_none()
        {
            CaseOutcome::Inapplicable {
                reason: "adapter supplies no held-release fixture".into(),
            }
        } else if spec.name == "fork_calls_honour_marker" && !has_read_only {
            CaseOutcome::Inapplicable {
                reason: "provider does not mark any tool read_only".into(),
            }
        } else if spec.name == "session_notices_describe"
            && !capabilities.contains(&Capability::SessionNotices)
        {
            CaseOutcome::Inapplicable {
                reason: "provider does not declare session-notices/v1".into(),
            }
        } else if spec.name == "system_text_default_served"
            && !capabilities.contains(&Capability::SystemTextDefault)
        {
            CaseOutcome::Inapplicable {
                reason: "provider does not declare system-text-default/v1".into(),
            }
        } else if !missing.is_empty() {
            CaseOutcome::Skipped { missing }
        } else {
            let result = match spec.name {
                "crash_after_prepared_not_started" => {
                    crash_case(subject, &mut driver, work_dir, &mut mint, points::PREPARED).await
                }
                "crash_after_authorized_not_started" => {
                    crash_case(
                        subject,
                        &mut driver,
                        work_dir,
                        &mut mint,
                        points::AUTHORIZED,
                    )
                    .await
                }
                name => match &main {
                    Err(error) => Err(error.clone()),
                    Ok(handle) => {
                        let case = Case {
                            subject,
                            driver: &driver,
                            handle,
                            work_dir,
                            capabilities: &capabilities,
                        };
                        case.run(name, &mut mint).await
                    }
                },
            };
            match result {
                Ok(()) => CaseOutcome::Passed,
                Err(reason) => CaseOutcome::Failed { reason },
            }
        };
        cases.push(CaseReport {
            case: spec.name,
            requires: spec.requires.to_vec(),
            outcome,
        });
    }
    drop(main);

    let kills = driver.ledger().kills().to_vec();
    let mut failures: Vec<String> = cases
        .iter()
        .filter_map(|case| match &case.outcome {
            CaseOutcome::Failed { reason } => Some(format!("{}: {reason}", case.case)),
            _ => None,
        })
        .collect();
    if driver.ledger().verdict() == RealKillVerdict::OnlySimulated {
        let used: Vec<String> = kills
            .iter()
            .map(|kill| format!("{} by {}", kill.point, kill.mechanism))
            .collect();
        failures.push(format!(
            "no kill in this run ended a real process ({}), so the run cannot tell whether \
             the provider keeps something only in memory",
            used.join(", ")
        ));
    }
    let skipped: BTreeSet<Capability> = cases
        .iter()
        .filter_map(|case| match &case.outcome {
            CaseOutcome::Skipped { missing } => Some(missing.iter().copied()),
            _ => None,
        })
        .flatten()
        .collect();
    let verdict = if !failures.is_empty() {
        SuiteVerdict::Failed { reasons: failures }
    } else if !skipped.is_empty() {
        SuiteVerdict::ConformingForDeclaredCapabilities {
            skipped: skipped.into_iter().collect(),
        }
    } else {
        SuiteVerdict::Passed
    };
    Ok(SuiteReport {
        cases,
        kills,
        verdict,
    })
}

/// The context of a case that runs on the shared module.
struct Case<'a, S: ToolProviderSubject> {
    subject: &'a S,
    driver: &'a CrashDriver<'a, S>,
    handle: &'a DriverHandle<S>,
    work_dir: &'a Path,
    capabilities: &'a BTreeSet<Capability>,
}

impl<S> Case<'_, S>
where
    S: ToolProviderSubject,
    S::Route: ToolRoute,
{
    async fn run(&self, name: &str, mint: &mut KeyMint) -> CaseResult {
        if let Some(scenario) = crate::ReplyCustodyScenario::from_name(name) {
            let root = self.work_dir.join(name);
            std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            return crate::reply_custody::run(self.subject, &root, scenario, &mint.next(name))
                .await;
        }
        if name.starts_with("held_release_") {
            return self.held_release(name, mint).await;
        }
        if name.starts_with("call_yield_") {
            let principals = self.principals()?;
            let caps = ["tool-result/v1", "held-reply/v1", "call-yield/v1"].map(str::to_owned);
            let carrier = self
                .subject
                .route_with_consumer_capabilities(
                    self.handle.inner(),
                    &principals.stamp(&principals.carrier),
                    &caps,
                )
                .await
                .map_err(|e| e.to_string())?;
            let other = self
                .subject
                .route_with_consumer_capabilities(
                    self.handle.inner(),
                    &principals.stamp(&principals.other_carrier),
                    &caps,
                )
                .await
                .map_err(|e| e.to_string())?;
            let tagged = crate::call_yield::case_parts(name).map(|(name, _)| name)
                != Some("call_yield_untagged_not_yieldable");
            let spec = self.call_yield_fixture(&carrier, tagged).await?;
            let key = mint.next(name);
            return crate::call_yield::check(
                name,
                &carrier,
                &other,
                &key,
                spec,
                self.subject.await_yield_call(&key),
            )
            .await;
        }
        match name {
            "fork_calls_honour_marker" => {
                let route = self.plain_route().await?;
                let catalog = self.catalog(&route).await?;
                let probes = self.subject.fork_calls();
                for tool in catalog.tools.iter().filter(|tool| tool.read_only) {
                    let matching: Vec<_> =
                        probes.iter().filter(|probe| probe.0 == tool.name).collect();
                    if matching.is_empty() {
                        return Err(format!(
                            "fork_calls_honour_marker: no probe for {}",
                            tool.name
                        ));
                    }
                    for spec in matching {
                        let body = json!({"name":spec.0,"arguments":spec.1,"fork_id":mint.next(name),
                            "call_key":mint.next(name),"schema_pin":SchemaPin::new(&tool.name, &tool.schema_digest, tool.semantics).encode().map_err(|e| e.to_string())?});
                        crate::fork_calls::probe(&route, body, || async {
                            self.subject
                                .fork_observable_state(self.handle.inner())
                                .await
                                .map_err(|e| e.to_string())
                        })
                        .await?;
                    }
                }
                Ok(())
            }
            "session_notices_describe" => {
                let route = self.plain_route().await?;
                crate::session_notices::check(&route).await
            }
            name if name.starts_with("user_commands_") => {
                self.user_commands(name, mint.next(name)).await
            }
            "role_describe_shape" => self.role_describe_shape().await,
            "role_describe_cacheable" => self.role_describe_cacheable().await,
            "tool_views_valid" => self.tool_views_valid().await,
            "catalog_schemas_flat" => self.catalog_schemas_flat().await,
            "catalog_schemas_portable" => self.catalog_schemas_portable().await,
            "catalog_reply_valid" => self.catalog_reply_valid().await,
            "catalog_modes_valid" => self.catalog_modes_valid().await,
            "catalog_emits_events_boolean" => self.catalog_emits_events_boolean().await,
            "catalog_notice_templates" => {
                let route = self.plain_route().await?;
                crate::notice_templates::check(
                    &route,
                    self.subject.catalog_arguments(),
                    self.capabilities.contains(&Capability::SessionNotices),
                )
                .await
            }
            "call_mode_matches_catalog" => self.call_mode_matches_catalog().await,
            "catalog_schema_digest_stable" => self.catalog_schema_digest_stable().await,
            "catalog_digest_only" => self.catalog_digest_only().await,
            "catalog_unknown_preset_refused" => self.catalog_unknown_preset_refused().await,
            "catalog_listed_presets_served" => self.catalog_listed_presets_served().await,
            "catalog_model_malformed_refused" => self.catalog_model_malformed_refused().await,
            "catalog_tools_narrowed" => self.catalog_tools_narrowed().await,
            "catalog_tools_refused" => self.catalog_tools_refused().await,
            "catalog_removed" => self.catalog_removed().await,
            "catalog_direct_narrowed" => self.catalog_direct_narrowed().await,
            "catalog_direct_refused" => self.catalog_direct_refused().await,
            "catalog_text_override_applied" => self.catalog_text_override_applied().await,
            "catalog_text_override_refused" => self.catalog_text_override_refused().await,
            "system_text_digests_match_text" => self.system_text_digests_match_text().await,
            "system_text_facts_accepted"
            | "system_text_facts_malformed_refused"
            | "system_text_facts_legacy_omitted" => self.system_text_facts(name).await,
            "system_text_preflight_digest_stable" => {
                self.system_text_preflight_digest_stable().await
            }
            "system_text_preset_optional_served" => self.system_text_preset_optional_served().await,
            "system_text_default_served" => self.system_text_preset_optional_served().await,
            "catalog_disabled_tool_absent" => self.catalog_disabled_tool_absent().await,
            "call_disabled_tool_refused_by_name" => self.call_disabled_tool_refused().await,
            "terminal_frame_on_success" => self.terminal_frame_on_success().await,
            "call_step_accepted" => self.call_step_accepted(mint).await,
            "tool_result_v1_valid" => self.tool_result_v1_valid().await,
            "tool_result_legacy_route_unchanged" => self.tool_result_legacy_route_unchanged().await,
            "tool_result_held_reply_route_gating" => self.held_reply_route_gating(mint).await,
            "terminal_frame_on_refusal" => self.terminal_frame_on_refusal().await,
            "terminal_frame_on_cancel" => self.terminal_frame_on_cancel().await,
            "call_key_malformed_refused" => self.call_key_malformed_refused().await,
            "call_key_well_formed_accepted" => self.call_key_well_formed_accepted().await,
            "schema_pin_current_accepted" => self.schema_pin_current_accepted().await,
            "schema_pin_malformed_refused" => self.schema_pin_malformed_refused().await,
            "tool_versions_older_minor_accepted" => self.tool_versions(VersionCase::Older).await,
            "tool_versions_newer_minor_argument_refused" => {
                self.tool_versions(VersionCase::NewerArgument).await
            }
            "tool_versions_different_major_refused" => {
                self.tool_versions(VersionCase::DifferentMajor).await
            }
            "tool_versions_malformed_pin_refused" => {
                self.tool_versions(VersionCase::Malformed).await
            }
            "tool_versions_shipped_tp1_admitted" => self.tool_versions(VersionCase::Shipped).await,
            "withdraw_unknown_call" => self.withdraw_unknown_call(mint.next(name)).await,
            "withdraw_answer_identical_on_repeat_and_owner" => {
                self.withdraw_identical(mint.next(name)).await
            }
            "withdraw_owner_as_carrier_needs_no_carrier" => {
                self.withdraw_owner_as_carrier(mint.next(name)).await
            }
            "withdraw_owner_without_carrier_refused" => {
                self.withdraw_owner_without_carrier(mint.next(name)).await
            }
            "withdraw_carrier_naming_other_carrier_refused" => {
                self.withdraw_carrier_naming_other(mint.next(name)).await
            }
            "withdraw_scope_mismatch_refused" => {
                self.withdraw_scope_mismatch(mint.next(name)).await
            }
            "withdraw_top_level_call_key_refused" => {
                let own_key = mint.next(name);
                self.withdraw_top_level_call_key(mint.next(name), own_key)
                    .await
            }
            "withdraw_malformed_target_key_refused" => self.withdraw_malformed_target().await,
            "withdraw_under_a_later_epoch" => {
                self.withdraw_under_a_later_epoch(mint.next(name)).await
            }
            "withdraw_under_an_earlier_epoch_refused" => {
                self.withdraw_under_an_earlier_epoch(mint.next(name)).await
            }
            "withdraw_not_permitted_is_route_error" => {
                self.withdraw_not_permitted(mint.next(name)).await
            }
            "late_results_cursor_round_trip" => self.late_results_round_trip(mint.next(name)).await,
            "late_results_ack" => self.late_results_ack(mint.next(name)).await,
            "late_results_incarnation_change_refused" => {
                self.late_results_incarnation_change().await
            }
            other => Err(format!("the runner has no case named {other}")),
        }
    }

    async fn route(&self, stamp: &RouteStamp) -> Result<S::Route, String> {
        self.driver
            .route(self.handle, stamp)
            .await
            .map_err(|e| format!("opening a route as {}: {e}", stamp.principal))
    }

    async fn plain_route(&self) -> Result<S::Route, String> {
        self.route(&self.subject.plain_stamp()).await
    }

    async fn consumer_route(&self, consumer_capabilities: &[String]) -> Result<S::Route, String> {
        let stamp = self.subject.plain_stamp();
        self.subject
            .route_with_consumer_capabilities(self.handle.inner(), &stamp, consumer_capabilities)
            .await
            .map_err(|e| format!("opening a route with consumer capabilities: {e}"))
    }

    fn principals(&self) -> Result<ScopedPrincipals, String> {
        principals(self.subject)
    }

    async fn call_yield_fixture(
        &self,
        route: &S::Route,
        tagged: bool,
    ) -> Result<crate::CallSpec, String> {
        let spec = self
            .subject
            .call_yield_call(tagged)
            .ok_or("missing call-yield fixture")?;
        let catalog = self.catalog(route).await?;
        let tool = catalog
            .tools
            .iter()
            .find(|tool| tool.name == spec.0)
            .ok_or("call-yield tool missing from catalog")?;
        if tool
            .capabilities
            .iter()
            .any(|tag| tag == cortexkit_role_tool_provider::CALL_YIELD_TOOL_TAG)
            != tagged
        {
            return Err("call-yield fixture disagrees with the live catalog tag".into());
        }
        if !catalog.declares(session_capabilities::LATE_RESULTS) {
            return Err("call yielding requires late_results".into());
        }
        Ok(spec)
    }

    /// Drive a fresh fixture call and open a separate release route under the
    /// same carrier. Direct-held cases also probe routes that cannot release.
    async fn held_release(&self, name: &str, mint: &mut KeyMint) -> CaseResult {
        let principals = self.principals()?;
        let carrier = principals.stamp(&principals.carrier);
        let other_scope = principals.stamp_in_other_scope(&principals.carrier);
        let base = [
            cortexkit_role_tool_provider::TOOL_RESULT_V1_CAPABILITY,
            cortexkit_role_tool_provider::HELD_REPLY_V1,
            cortexkit_role_tool_provider::CALL_YIELD_V1,
        ]
        .map(str::to_owned);
        let mut all = base.to_vec();
        all.push(cortexkit_role_tool_provider::HELD_RELEASE_V1.to_owned());
        let open = |stamp, capabilities: Vec<String>| async move {
            self.subject
                .route_with_consumer_capabilities(self.handle.inner(), &stamp, &capabilities)
                .await
                .map_err(|e| format!("opening a held-release route: {e}"))
        };
        let hold = open(carrier.clone(), base.to_vec()).await?;
        if name == crate::held_release::AFTER_RESTART_YIELD {
            let spec = self.call_yield_fixture(&hold, true).await?;
            let key = mint.next(name);
            return crate::held_release::check_after_restart(
                &hold,
                open(carrier, all),
                &key,
                spec,
                self.subject.await_yield_call(&key),
            )
            .await;
        }
        let release = open(carrier.clone(), all.clone()).await?;
        let other = open(other_scope, all).await?;
        let undeclared = open(carrier, base.to_vec()).await?;
        let spec = self
            .subject
            .held_release_call()
            .ok_or("missing held-release fixture")?;
        let key = mint.next(name);
        crate::held_release::check(
            name,
            crate::held_release::Routes {
                hold: &hold,
                release: &release,
                other_scope: &other,
                undeclared: &undeclared,
            },
            &key,
            spec,
            self.subject
                .settle_held_release_call(self.handle.inner(), &key),
        )
        .await
    }

    async fn describe(&self, route: &S::Route) -> Result<Value, String> {
        expect_response(
            "role.describe",
            request(route, op_body(ops::ROLE_DESCRIBE, json!({}))).await?,
        )
    }

    async fn catalog_for(
        &self,
        route: &S::Route,
        arguments: Value,
    ) -> Result<CatalogAnswer, String> {
        let answer = serde_json::from_value(self.catalog_body(route, arguments).await?)
            .map_err(|e| format!("tool.catalog answer does not decode: {e}"))?;
        check_capability_guides(&answer).map_err(|e| format!("invalid_answer: {e}"))?;
        Ok(answer)
    }

    async fn catalog_body(&self, route: &S::Route, arguments: Value) -> Result<Value, String> {
        expect_response(
            "tool.catalog",
            request(route, op_body(ops::TOOL_CATALOG, arguments)).await?,
        )
    }

    async fn catalog_with(
        &self,
        route: &S::Route,
        digest_only: bool,
    ) -> Result<CatalogAnswer, String> {
        let mut arguments = self.subject.catalog_arguments();
        if digest_only {
            arguments["digest_only"] = json!(true);
        }
        self.catalog_for(route, arguments).await
    }

    async fn catalog(&self, route: &S::Route) -> Result<CatalogAnswer, String> {
        self.catalog_with(route, false).await
    }

    async fn tool_views_valid(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let pins = self
            .catalog(&route)
            .await?
            .tools
            .iter()
            .map(|tool| {
                tool.schema_pin()
                    .encode()
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        for pins in pins.chunks(MAX_PINS) {
            let query = ViewsRequest::new(pins.to_vec());
            let response = expect_response(
                ops::TOOL_VIEWS,
                request(&route, op_body(ops::TOOL_VIEWS, json!(query))).await?,
            )?;
            let reply: ViewsReply = serde_json::from_value(response)
                .map_err(|error| format!("tool.views answer does not decode: {error}"))?;
            reply.validate_writer_for(&query).map_err(|error| {
                format!(
                    "tool.views answer is invalid: {} {:?}",
                    error.message, error.detail
                )
            })?;
        }
        Ok(())
    }

    async fn tool_result_v1_valid(&self) -> CaseResult {
        let legacy_route = self.plain_route().await?;
        let catalog = self.catalog(&legacy_route).await?;
        let calls = self.subject.tool_result_v1_calls();
        let tools: Vec<_> = catalog
            .tools
            .iter()
            .filter(|tool| tool.result_format == Some(ResultFormat::ToolResultV1))
            .collect();
        if tools.is_empty() {
            return Err("tool-result/v1 catalog declaration disappeared during the run".into());
        }
        let capabilities = vec![TOOL_RESULT_V1_CAPABILITY.to_owned()];
        let tool_result_v1_route = self.consumer_route(&capabilities).await?;
        let opted_in_catalog = self.catalog(&tool_result_v1_route).await?;
        for tool in tools {
            if !opted_in_catalog.tools.iter().any(|listed| {
                listed.name == tool.name && listed.result_format == Some(ResultFormat::ToolResultV1)
            }) {
                return Err(format!(
                    "{}: catalog did not list result_format tool-result/v1 on the declared route",
                    tool.name
                ));
            }
            let probes: Vec<_> = calls
                .iter()
                .filter(|(name, _)| name == &tool.name)
                .collect();
            if probes.is_empty() {
                return Err(format!(
                    "{}: no tool_result_v1_calls probe for declared tool-result/v1 tool",
                    tool.name
                ));
            }
            for (name, arguments) in probes {
                let call = call_body(name, arguments.clone(), None);
                let body = expect_response(name, request(&tool_result_v1_route, call).await?)?;
                cortexkit_role_tool_provider::result::read_refused(&body)
                    .map_err(|error| format!("{name}: {error}"))?;
                let bytes = serde_json::to_vec(&body)
                    .map_err(|e| format!("{name}: reply serialization: {e}"))?;
                if bytes.len() >= MAX_RESULT_BYTES {
                    return Err(format!(
                        "{name}: reply: serialized reply must be under 3 MiB"
                    ));
                }
                let result: ToolResult = serde_json::from_value(body)
                    .map_err(|e| format!("{name}: tool-result/v1 reply does not decode: {e}"))?;
                validate(&result).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        Ok(())
    }

    async fn tool_result_legacy_route_unchanged(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let calls = self.subject.tool_result_v1_calls();
        let tools: Vec<_> = catalog
            .tools
            .iter()
            .filter(|tool| tool.result_format == Some(ResultFormat::ToolResultV1))
            .collect();
        if tools.is_empty() {
            return Err("tool-result/v1 catalog declaration disappeared during the run".into());
        }
        for tool in tools {
            let probes: Vec<_> = calls
                .iter()
                .filter(|(name, _)| name == &tool.name)
                .collect();
            if probes.is_empty() {
                return Err(format!(
                    "{}: no tool_result_v1_calls probe for declared tool-result/v1 tool",
                    tool.name
                ));
            }
            for (name, arguments) in probes {
                let expected = self.subject.legacy_reply(name, arguments).ok_or_else(|| {
                    format!("{name}: legacy_reply missing for probe despite declared legacy_reply capability")
                })?;
                let body = expect_response(
                    name,
                    request(&route, call_body(name, arguments.clone(), None)).await?,
                )?;
                cortexkit_role_tool_provider::result::read_refused(&body)
                    .map_err(|error| format!("{name}: {error}"))?;
                if let Some(path) = first_json_difference(&expected, &body) {
                    return Err(format!(
                        "{name}: route without consumer declaration changed legacy reply at JSON pointer {path:?}"
                    ));
                }
            }
        }
        Ok(())
    }

    async fn held_reply_route_gating(&self, mint: &mut KeyMint) -> CaseResult {
        let principals = self.principals()?;
        let stamp = principals.stamp(&principals.carrier);
        // Expected decisions are independent of the provider's gating helper.
        for (declarations, expected_held) in [
            (None, false),
            (Some(vec![]), false),
            (Some(vec![TOOL_RESULT_V1_CAPABILITY.to_owned()]), false),
            (Some(vec![HELD_REPLY_V1.to_owned()]), false),
            (
                Some(vec![
                    TOOL_RESULT_V1_CAPABILITY.to_owned(),
                    HELD_REPLY_V1.to_owned(),
                ]),
                true,
            ),
        ] {
            let route = match declarations {
                None => self.route(&stamp).await?,
                Some(ref caps) => self
                    .subject
                    .route_with_consumer_capabilities(self.handle.inner(), &stamp, caps)
                    .await
                    .map_err(|e| format!("opening held-reply route: {e}"))?,
            };
            let key = mint.next("held-reply");
            let (name, arguments) = self
                .subject
                .held_reply_call(&self.marker(&key))
                .ok_or("no held_reply_call fixture supplied")?;
            let catalog = self.catalog(&route).await?;
            if !catalog.declares(session_capabilities::LATE_RESULTS) {
                return Err("held replies require the late_results catalog capability".into());
            }
            if !catalog.tools.iter().any(|tool| {
                tool.name == name && tool.result_format == Some(ResultFormat::ToolResultV1)
            }) {
                return Err(format!(
                    "{name}: held_reply_call tool must declare tool-result/v1"
                ));
            }
            let body = expect_response(
                &name,
                request(&route, call_body(&name, arguments, Some(&key))).await?,
            )?;
            if body.get("held").is_some() != expected_held {
                return Err(format!(
                    "{name}: held marker disagrees with route declarations {declarations:?}"
                ));
            }
            if expected_held
                || declarations
                    .as_ref()
                    .is_some_and(|caps| caps.iter().any(|cap| cap == TOOL_RESULT_V1_CAPABILITY))
            {
                if serde_json::to_vec(&body).map_err(|e| e.to_string())?.len() >= MAX_RESULT_BYTES {
                    return Err(format!(
                        "{name}: reply: serialized reply must be under 3 MiB"
                    ));
                }
                let result: ToolResult = serde_json::from_value(body).map_err(|e| {
                    format!("{name}: tool-result/v1 held reply does not decode: {e}")
                })?;
                validate(&result).map_err(|e| format!("{name}: {e}"))?;
            }
            self.subject
                .await_held(&key)
                .await
                .map_err(|e| e.to_string())?;
            if self.marker(&key).exists() {
                return Err(format!("{name}: held call ran before approval"));
            }
            self.subject
                .approve(&key)
                .await
                .map_err(|e| e.to_string())?;
            self.subject.settle().await;
            self.carrier_late_results(&key, kinds::RESULT).await?;
        }
        Ok(())
    }

    async fn role_describe_shape(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let answer = self.describe(&route).await?;
        let describe =
            check_describe(&answer).map_err(|problems| format!("refused: {problems:?}"))?;
        let describe = describe
            .major(PROVIDES)
            .ok_or("check_describe accepted an answer without the v1 major")?;
        if self.capabilities.contains(&Capability::HeldCalls) && !describe.holds_calls() {
            return Err(format!(
                "the subject declares held_calls but role.describe does not list {}",
                ops::TOOL_WITHDRAW
            ));
        }
        if self.capabilities.contains(&Capability::UserCommands)
            && !describe.serves(ops::USER_COMMAND_INVOKE)
        {
            return Err(
                "catalog lists commands but role.describe omits user_command.invoke".into(),
            );
        }
        if self.capabilities.contains(&Capability::LateResults) {
            for op in [ops::LATE_RESULTS, ops::LATE_RESULTS_ACK] {
                if !describe.serves(op) {
                    return Err(format!(
                        "the subject declares late_results but role.describe does not list {op}"
                    ));
                }
            }
        }
        Ok(())
    }

    async fn role_describe_cacheable(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let first = self.describe(&route).await?;
        let second = self.describe(&route).await?;
        if first != second {
            return Err(format!("two answers differ: {first} then {second}"));
        }
        Ok(())
    }

    async fn catalog_schemas_flat(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let (quick, _) = self.subject.quick_call();
        if !catalog.tools.iter().any(|tool| tool.name == quick) {
            return Err(format!(
                "the quick call's tool {quick} is not in the catalog"
            ));
        }
        for tool in &catalog.tools {
            if [
                ops::ROLE_DESCRIBE,
                ops::TOOL_CATALOG,
                ops::TOOL_WITHDRAW,
                ops::LATE_RESULTS,
                ops::LATE_RESULTS_ACK,
            ]
            .contains(&tool.name.as_str())
            {
                return Err(format!("role op {} is listed as a model tool", tool.name));
            }
            if tool.schema_digest.is_empty() {
                return Err(format!("{} has an empty schema_digest", tool.name));
            }
            check_flat_schema(&tool.input_schema)
                .map_err(|problem| format!("{} schema is not flat: {problem:?}", tool.name))?;
            for tag in &tool.capabilities {
                check_capability_tag(tag).map_err(|problem| {
                    format!("{} carries capability tag {tag:?}: {problem}", tool.name)
                })?;
            }
        }
        Ok(())
    }

    /// Every property in every served tool's `input_schema` declares a
    /// `type`. Some model providers refuse an untyped property even though
    /// JSON Schema allows it, and refuse every request offering the tool, so
    /// the finding is reported here, at the provider's own gate. All findings
    /// are listed, each by tool and JSON pointer.
    async fn catalog_schemas_portable(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let findings: Vec<String> = catalog
            .tools
            .iter()
            .flat_map(|tool| {
                lint_input_schema(&tool.input_schema)
                    .into_iter()
                    .map(move |lint| format!("{} input_schema {lint}", tool.name))
            })
            .collect();
        if findings.is_empty() {
            Ok(())
        } else {
            Err(findings.join("; "))
        }
    }

    async fn catalog_reply_valid(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        for tool in &catalog.tools {
            check_reply(tool).map_err(|problem| format!("invalid_answer: {problem}"))?;
        }
        Ok(())
    }

    async fn catalog_modes_valid(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        for tool in &catalog.tools {
            check_modes(tool).map_err(|problem| format!("invalid_answer: {problem}"))?;
        }
        Ok(())
    }

    /// Every tool that carries `emits_events` declares a JSON boolean.
    ///
    /// This reads the raw answer rather than the decoded `CatalogTool`,
    /// because decoding turns an explicit `null` into absence, and a provider
    /// that writes `null` has declared nothing. The case checks only the
    /// declaration's shape: whether a tool declaring `false` really never
    /// makes the provider emit an event cannot be observed from outside the
    /// provider, so a pass says nothing about that promise.
    async fn catalog_emits_events_boolean(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let arguments = self.subject.catalog_arguments();
        let body = expect_response(
            "tool.catalog",
            request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
        )?;
        // An absent list is no tools, as the decoder treats it.
        let tools = match body.get("tools") {
            None => return Ok(()),
            Some(tools) => tools
                .as_array()
                .ok_or("tool.catalog answer's tools is not a list")?,
        };
        for tool in tools {
            let Some(declared) = tool.get("emits_events") else {
                continue;
            };
            if !declared.is_boolean() {
                let name = tool["name"].as_str().unwrap_or("<unnamed>");
                return Err(format!(
                    "invalid_answer: {name} emits_events: must be a boolean, got {declared}"
                ));
            }
        }
        Ok(())
    }

    async fn call_mode_matches_catalog(&self) -> CaseResult {
        let probe = self.subject.call_mode_probe().ok_or(
            "call_modes declared without a restricted tool probe; omit the capability to skip",
        )?;
        if matches!(probe.unlisted_mode, CallMode::Unknown(_)) {
            return Err("the probe must name a known unlisted mode".into());
        }
        let catalog = self.catalog(&self.plain_route().await?).await?;
        let (name, arguments) = probe.call;
        let tool = catalog
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| format!("the mode probe's tool {name} is not in the catalog"))?;
        check_modes(tool).map_err(|problem| format!("invalid_answer: {problem}"))?;
        let default = [CallMode::Classic];
        let modes = tool.modes.as_deref().unwrap_or(&default);
        if modes.contains(&probe.unlisted_mode) {
            return Err(format!(
                "the mode probe's tool {name} lists its supposed unlisted mode"
            ));
        }
        let served_mode = &modes[0];
        let stamp = self.subject.plain_stamp();
        let unlisted_route = self
            .subject
            .route_with_mode(self.handle.inner(), &stamp, &probe.unlisted_mode)
            .await
            .map_err(|e| format!("opening an unlisted-mode route: {e}"))?;
        // The same call body goes over both routes: the bind, not an argument,
        // must decide which mode the provider enforces.
        let body = call_body(&name, arguments, None);
        expect_error(
            "an unlisted-mode call",
            request(&unlisted_route, body.clone()).await?,
        )?;
        let served_route = self
            .subject
            .route_with_mode(self.handle.inner(), &stamp, served_mode)
            .await
            .map_err(|e| format!("opening a served-mode route: {e}"))?;
        let exchange = request(&served_route, body).await?;
        match single_terminal(&exchange).map_err(|p| p.to_string())? {
            ObservedFrame::Error(error) => Err(format!("the listed-mode call failed: {error:?}")),
            _ => Ok(()),
        }
    }

    async fn catalog_schema_digest_stable(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let pins = |catalog: &CatalogAnswer| -> BTreeMap<String, (String, u64)> {
            catalog
                .tools
                .iter()
                .map(|tool| {
                    (
                        tool.name.clone(),
                        (tool.schema_digest.clone(), tool.semantics),
                    )
                })
                .collect()
        };
        let first = self.catalog(&route).await?;
        let second = self.catalog(&route).await?;
        if first.tools.is_empty() {
            return Err("the catalog lists no tools".to_owned());
        }
        if first.generation.is_empty() || first.generation != second.generation {
            return Err(format!(
                "generation {:?} then {:?}",
                first.generation, second.generation
            ));
        }
        if pins(&first) != pins(&second) {
            return Err(format!(
                "two answers differ: {:?} then {:?}",
                pins(&first),
                pins(&second)
            ));
        }
        if first.catalog_digest.is_empty() || first.catalog_digest != second.catalog_digest {
            return Err(format!(
                "catalog_digest {:?} then {:?}",
                first.catalog_digest, second.catalog_digest
            ));
        }
        for tool in &first.tools {
            let computed =
                schema_digest(&tool.input_schema).map_err(|e| format!("{}: {e}", tool.name))?;
            if !is_schema_digest(&tool.schema_digest) || tool.schema_digest != computed {
                return Err(format!(
                    "{} carries schema_digest {:?}; the digest of its schema's structure is {computed}",
                    tool.name, tool.schema_digest
                ));
            }
        }
        Ok(())
    }

    async fn catalog_digest_only(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let full = self.catalog(&route).await?;
        let digest = self.catalog_with(&route, true).await?;
        if !digest.tools.is_empty() {
            return Err("a digest_only answer lists tools".to_owned());
        }
        if !digest.user_commands.is_empty() {
            return Err("a digest_only answer lists user commands".into());
        }
        if digest.generation != full.generation {
            return Err(format!(
                "digest_only generation {:?}, full answer {:?}",
                digest.generation, full.generation
            ));
        }
        if digest.catalog_digest.is_empty() || digest.catalog_digest != full.catalog_digest {
            return Err(format!(
                "digest_only catalog_digest {:?}, full answer {:?}",
                digest.catalog_digest, full.catalog_digest
            ));
        }
        Ok(())
    }

    async fn catalog_model_malformed_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let vectors: Value =
            serde_json::from_str(cortexkit_role_tool_provider::vectors::CATALOG_MODEL_JSON)
                .map_err(|e| format!("catalog model vectors do not decode: {e}"))?;
        for case in vectors["refuse"]
            .as_array()
            .ok_or("missing model refusal vectors")?
        {
            let mut arguments = self.subject.catalog_arguments();
            arguments["params"]["model"] = case["params"]["model"].clone();
            let what = format!("tool.catalog with malformed model: {}", case["name"]);
            let error = expect_error(
                &what,
                request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
            )?;
            expect_invalid_field(&error, "params.model")
                .map_err(|reason| format!("{what}: {reason}"))?;
        }
        Ok(())
    }

    fn catalog_arguments_without_tools(&self) -> Value {
        let mut arguments = self.subject.catalog_arguments();
        if let Some(params) = arguments.get_mut("params").and_then(Value::as_object_mut) {
            params.remove("tools");
            params.remove("direct");
        }
        arguments
    }

    async fn catalog_removed(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let mut arguments = self.catalog_arguments_without_tools();
        if let Some(params) = arguments.get_mut("params").and_then(Value::as_object_mut) {
            params.remove("removed");
            params.remove("tools_missing");
        }
        arguments
            .as_object_mut()
            .ok_or("catalog arguments must be an object")?
            .remove("digest_only");
        let ordinary = self.catalog_body(&route, arguments.clone()).await?;
        if ordinary.get("removed").is_some() {
            return Err("a catalog without params.removed returned removed notices".into());
        }
        for enabled in [false, true] {
            arguments["params"]["removed"] = json!(enabled);
            let reply = self.catalog_body(&route, arguments.clone()).await?;
            if reply["catalog_digest"] != ordinary["catalog_digest"]
                || reply["generation"] != ordinary["generation"]
            {
                return Err(format!(
                    "params.removed: {enabled} changed the catalog identity"
                ));
            }
            if let Some(removed) = reply.get("removed") {
                if !enabled {
                    return Err("params.removed: false returned removed notices".into());
                }
                let count = removed
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .ok_or("removed must be omitted or a nonempty array")?
                    .len();
                let catalog: CatalogAnswer = serde_json::from_value(reply)
                    .map_err(|e| format!("tool.catalog answer did not decode: {e}"))?;
                if catalog.read_removed().count() != count {
                    return Err(
                        "removed contains invalid or repeated entries or names a served tool"
                            .into(),
                    );
                }
            }
        }
        let mut digest_only = arguments.clone();
        digest_only["digest_only"] = json!(true);
        let digest = self.catalog_body(&route, digest_only).await?;
        if digest.get("removed").is_some()
            || digest["catalog_digest"] != ordinary["catalog_digest"]
            || digest["generation"] != ordinary["generation"]
        {
            return Err("params.removed changed the digest_only reply".into());
        }
        if let Some(name) = ordinary["tools"][0]["name"]
            .as_str()
            .filter(|_| self.capabilities.contains(&Capability::CatalogTools))
        {
            let mut narrowed = arguments.clone();
            narrowed["params"]["tools"] = json!([name]);
            let reply = self.catalog_body(&route, narrowed).await?;
            if reply.get("removed").is_some() {
                return Err("a selection of only a served tool returned removed notices".into());
            }
        }
        let vectors: Value =
            serde_json::from_str(cortexkit_role_tool_provider::vectors::CATALOG_REMOVED_JSON)
                .map_err(|e| format!("catalog removed vectors do not decode: {e}"))?;
        for case in vectors["refuse"]
            .as_array()
            .ok_or("missing removed refusal vectors")?
        {
            arguments["params"]["removed"] = case["params"]["removed"].clone();
            let what = format!("tool.catalog with malformed removed: {}", case["name"]);
            let error = expect_error(
                &what,
                request(&route, op_body(ops::TOOL_CATALOG, arguments.clone())).await?,
            )?;
            expect_invalid_field(&error, "params.removed")
                .map_err(|reason| format!("{what}: {reason}"))?;
        }
        Ok(())
    }

    async fn catalog_tools_narrowed(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let arguments = self.catalog_arguments_without_tools();
        let ordinary = self.catalog_body(&route, arguments.clone()).await?;
        let tools = ordinary["tools"]
            .as_array()
            .filter(|tools| !tools.is_empty())
            .ok_or("ordinary tool.catalog must answer with at least one tool")?;
        let first = &tools[0];
        let last = &tools[tools.len() - 1];
        let last_name = last["name"].as_str().ok_or("last tool has no name")?;
        let mut probes = vec![(vec![last_name], vec![last])];
        if tools.len() > 1 {
            let first_name = first["name"].as_str().ok_or("first tool has no name")?;
            probes.push((vec![last_name, first_name], vec![first, last]));
        }
        for (names, expected) in probes {
            let mut arguments = arguments.clone();
            arguments["params"]["tools"] = json!(names);
            let narrowed = self.catalog_body(&route, arguments).await?;
            // Compare the entries as sent, including fields an older reader
            // would discard when decoding the catalog.
            if !narrowed["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().eq(expected))
            {
                return Err(format!(
                    "params.tools {names:?} did not return exactly those unchanged entries in provider order"
                ));
            }
        }
        Ok(())
    }

    async fn catalog_tools_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let arguments = self.catalog_arguments_without_tools();
        let ordinary = self.catalog_for(&route, arguments.clone()).await?;
        let first = ordinary
            .tools
            .first()
            .ok_or("ordinary tool.catalog must answer with at least one tool")?;
        let vectors: Value =
            serde_json::from_str(cortexkit_role_tool_provider::vectors::CATALOG_TOOLS_JSON)
                .map_err(|e| format!("catalog tools vectors do not decode: {e}"))?;
        let mut probes = vectors["refuse"]
            .as_array()
            .ok_or("missing tools refusal vectors")?
            .clone();
        for case in &mut probes {
            if let Some(tools) = case["params"]["tools"].as_array_mut() {
                for tool in tools {
                    // Use a served name so availability cannot mask the
                    // shape error. Each list uses at most one distinct name.
                    if tool.as_str().is_some_and(|name| !name.is_empty()) {
                        *tool = json!(first.name);
                    }
                }
            }
        }
        let mut unserved = vectors["unserved"].clone();
        let mut absent = unserved["params"]["tools"][0]
            .as_str()
            .ok_or("missing unserved tool name in vector")?
            .to_owned();
        while ordinary.tools.iter().any(|tool| tool.name == absent) {
            absent.push('_');
        }
        unserved["params"]["tools"] = json!([absent]);
        probes.push(unserved);

        for case in probes {
            let mut arguments = arguments.clone();
            arguments["params"]["tools"] = case["params"]["tools"].clone();
            let what = format!("tool.catalog with params.tools: {}", case["name"]);
            let field = case["error"]["detail"]["field"]
                .as_str()
                .ok_or_else(|| format!("{what}: missing expected refusal field"))?;
            let error = expect_error(
                &what,
                request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
            )?;
            expect_invalid_field(&error, field).map_err(|reason| format!("{what}: {reason}"))?;
        }
        Ok(())
    }

    async fn catalog_direct_narrowed(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let arguments = self.catalog_arguments_without_tools();
        let ordinary = self.catalog_for(&route, arguments.clone()).await?;
        let names: Vec<_> = ordinary
            .tools
            .iter()
            .take(3)
            .map(|tool| tool.name.as_str())
            .collect();
        let (_, subset) = names
            .split_last()
            .ok_or("ordinary tool.catalog must answer with at least one tool")?;
        let tools: Vec<_> = names.iter().rev().collect();
        let mut probes = vec![names.as_slice(), &[]];
        if !subset.is_empty() {
            probes.push(subset);
        }
        for expected in probes {
            let mut arguments = arguments.clone();
            let direct: Vec<_> = expected.iter().rev().collect();
            arguments["params"]["tools"] = json!(tools);
            arguments["params"]["direct"] = json!(direct);
            let answer = self.catalog_for(&route, arguments).await?;
            let actual: Vec<_> = answer.tools.iter().map(|tool| tool.name.as_str()).collect();
            if actual != expected {
                return Err(format!(
                    "params.direct {direct:?}: expected {expected:?} in provider order, got {actual:?}"
                ));
            }
        }
        Ok(())
    }

    async fn catalog_direct_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let arguments = self.catalog_arguments_without_tools();
        let ordinary = self.catalog_for(&route, arguments.clone()).await?;
        let first = ordinary
            .tools
            .first()
            .ok_or("ordinary tool.catalog must answer with at least one tool")?;
        let vectors: Value =
            serde_json::from_str(cortexkit_role_tool_provider::vectors::CATALOG_DIRECT_JSON)
                .map_err(|e| format!("catalog direct vectors do not decode: {e}"))?;
        for case in vectors["refuse"]
            .as_array()
            .ok_or("missing direct refusal vectors")?
        {
            let mut arguments = arguments.clone();
            let mut direct = case["params"]["direct"].clone();
            if let Some(fixture_name) = case["params"]["tools"][0].as_str() {
                arguments["params"]["tools"] = json!([first.name]);
                if let Some(list) = direct.as_array_mut() {
                    for entry in list {
                        if entry.as_str() == Some(fixture_name) {
                            *entry = json!(first.name);
                        } else if entry.as_str() == Some(first.name.as_str()) {
                            // An outside name in the vector can match the live tool's name.
                            *entry = json!(format!("{}_outside", first.name));
                        }
                    }
                }
            }
            arguments["params"]["direct"] = direct;
            let what = format!("tool.catalog with params.direct: {}", case["name"]);
            let field = case["error"]["detail"]["field"]
                .as_str()
                .ok_or_else(|| format!("{what}: missing expected refusal field"))?;
            let error = expect_error(
                &what,
                request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
            )?;
            expect_invalid_field(&error, field).map_err(|reason| format!("{what}: {reason}"))?;
        }
        Ok(())
    }

    fn catalog_text_override_probe(&self) -> Result<CatalogTextOverrideProbe, String> {
        let probe = self.subject.catalog_text_override_probe().ok_or_else(|| {
            format!(
                "a provider advertising {CATALOG_TEXT_OVERRIDE} needs catalog_text_override_probe"
            )
        })?;
        let valid_name = |name: &str| {
            let alphanumeric = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
            let mut bytes = name.bytes();
            name.len() <= 64
                && bytes.next().is_some_and(alphanumeric)
                && bytes.all(|b| alphanumeric(b) || matches!(b, b'.' | b'_' | b'-'))
        };
        if !valid_name(&probe.configured_name)
            || !valid_name(&probe.unknown_name)
            || probe.configured_name == probe.unknown_name
        {
            return Err("catalog_text_override_probe must supply distinct valid names".into());
        }
        if probe.expected_digest.len() != 64
            || !probe
                .expected_digest
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(
                "catalog_text_override_probe must supply a lowercase hex SHA-256 digest".into(),
            );
        }
        Ok(probe)
    }

    fn catalog_text_override_arguments(&self) -> Value {
        let mut arguments = self.subject.catalog_arguments();
        if let Some(members) = arguments.as_object_mut() {
            members.remove("digest_only");
        }
        if let Some(params) = arguments.get_mut("params").and_then(Value::as_object_mut) {
            params.remove("text_override");
        }
        arguments
    }

    async fn catalog_text_override_applied(&self) -> CaseResult {
        let probe = self.catalog_text_override_probe()?;
        let route = self.plain_route().await?;
        let vectors = catalog_text_override_vectors()?;
        let ordinary_arguments = self.catalog_text_override_arguments();
        let mut arguments = ordinary_arguments.clone();
        arguments["params"]["text_override"] = json!(probe.configured_name);
        let full = self.catalog_for(&route, arguments.clone()).await?;
        let expected = CatalogTextOverride::new(&probe.configured_name, &probe.expected_digest);
        if full.text_override.as_ref() != Some(&expected) {
            return Err(format!(
                "expected text_override {expected:?}, got {:?}",
                full.text_override
            ));
        }

        let digest_only = &vectors["digest_only"];
        arguments["digest_only"] = digest_only["digest_only"].clone();
        let digest = self.catalog_body(&route, arguments).await?;
        let mut expected_digest = digest_only["answer"].clone();
        expected_digest["generation"] = json!(full.generation);
        expected_digest["catalog_digest"] = json!(full.catalog_digest);
        if digest != expected_digest {
            return Err(format!(
                "expected digest-only answer {expected_digest}, got {digest}"
            ));
        }

        let ordinary = self.catalog_body(&route, ordinary_arguments).await?;
        if ordinary.get("text_override").is_some() {
            return Err(
                "a tool.catalog request without params.text_override received a stamp".into(),
            );
        }
        let ordinary_digest = ordinary["catalog_digest"]
            .as_str()
            .filter(|digest| !digest.is_empty())
            .ok_or("the ordinary answer must have a nonempty catalog_digest")?;
        if full.catalog_digest.is_empty() || full.catalog_digest == ordinary_digest {
            return Err("the overridden answer must have its own nonempty catalog_digest".into());
        }
        Ok(())
    }

    async fn catalog_text_override_refused(&self) -> CaseResult {
        let probe = self.catalog_text_override_probe()?;
        let route = self.plain_route().await?;
        let vectors = catalog_text_override_vectors()?;
        let mut arguments = self.catalog_text_override_arguments();
        arguments["params"]["text_override"] = json!(probe.unknown_name);
        let expected = &vectors["refuse"][0]["error"];
        let error = expect_error(
            "tool.catalog with an unconfigured params.text_override",
            request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
        )?;
        let code = expected["code"]
            .as_str()
            .ok_or("missing override refusal code")?;
        expect_code(&error, code)?;
        let detail = error.detail.as_ref();
        for key in ["field", "reason"] {
            if detail.and_then(|detail| detail.get(key)) != expected["detail"].get(key) {
                return Err(format!(
                    "override refusal detail.{key} must be {}, got {detail:?}",
                    expected["detail"][key]
                ));
            }
        }
        Ok(())
    }

    async fn catalog_unknown_preset_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let mut arguments = self.subject.catalog_arguments();
        arguments[PRESET_FIELD] = json!(UNDEFINED_PRESET);
        let error = expect_error(
            &format!("tool.catalog with preset {UNDEFINED_PRESET:?}"),
            request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
        )?;
        expect_invalid_field(&error, PRESET_FIELD)
    }

    /// The subject's catalog arguments without `preset`, `digest_only` or
    /// `system_text`: the request whose answer lists the served presets.
    fn preset_less_arguments(&self) -> Value {
        let mut arguments = self.subject.catalog_arguments();
        if let Some(members) = arguments.as_object_mut() {
            for member in [PRESET_FIELD, "digest_only", "system_text"] {
                members.remove(member);
            }
        }
        arguments
    }

    async fn preset_less_catalog(&self, route: &S::Route) -> Result<CatalogAnswer, String> {
        self.catalog_for(route, self.preset_less_arguments()).await
    }

    async fn catalog_listed_presets_served(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let listing = self.preset_less_catalog(&route).await?;
        check_presets(&listing, None).map_err(|error| {
            format!(
                "the preset-less catalog's presets list is malformed: {} {:?}",
                error.message, error.detail
            )
        })?;
        if listing.presets.is_empty() {
            return Err("the preset-less catalog no longer lists presets".into());
        }
        for preset in &listing.presets {
            let mut arguments = self.preset_less_arguments();
            arguments[PRESET_FIELD] = json!(preset);
            let what = format!("tool.catalog with listed preset {preset:?}");
            let body = expect_response(
                &what,
                request(&route, op_body(ops::TOOL_CATALOG, arguments)).await?,
            )?;
            let answer: CatalogAnswer = serde_json::from_value(body)
                .map_err(|e| format!("{what}: the answer does not decode: {e}"))?;
            check_presets(&answer, Some(preset))
                .map_err(|error| format!("{what}: {}", error.message))?;
        }
        Ok(())
    }

    fn system_text_arguments(&self) -> Result<Value, String> {
        let arguments = self
            .subject
            .system_text_catalog_arguments()
            .ok_or("declares system_text but supplies no system-text catalog arguments")?;
        if !arguments["system_text"].is_object() {
            return Err(format!(
                "request system_text received {}; expected {{preset, params}}",
                arguments["system_text"]
            ));
        }
        if arguments["digest_only"] == json!(true) {
            return Err(
                "system-text catalog arguments request digest_only, not a full answer".to_owned(),
            );
        }
        Ok(arguments)
    }

    async fn system_text_facts(&self, name: &str) -> CaseResult {
        use cortexkit_role_tool_provider::{
            catalog::CatalogRequest, SystemTextFacts, SYSTEM_TEXT_FACTS_V1,
        };
        let facts: SystemTextFacts = serde_json::from_value(json!({"model":{"provider":"vendor","id":"model"},"harness":{"id":"host","facts":["files","shell"]},"tools":["read","write"],"idle_start":["sender"]})).map_err(|e| e.to_string())?;
        let arguments = self.system_text_arguments()?;
        let route = self.plain_route().await?;
        if name == "system_text_facts_legacy_omitted" {
            let request: CatalogRequest =
                serde_json::from_value(arguments).map_err(|e| e.to_string())?;
            let request = request.with_system_text_facts(facts, &[]);
            let arguments = serde_json::to_value(request).map_err(|e| e.to_string())?;
            if arguments.get("facts").is_some() {
                return Err("non-declarer received facts".into());
            }
            self.system_text_catalog(&route, arguments).await?;
            return Ok(());
        }
        let request: CatalogRequest =
            serde_json::from_value(arguments).map_err(|e| e.to_string())?;
        let mut arguments = serde_json::to_value(
            request.with_system_text_facts(facts, &[SYSTEM_TEXT_FACTS_V1.into()]),
        )
        .map_err(|e| e.to_string())?;
        if name == "system_text_facts_accepted" {
            self.system_text_catalog(&route, arguments).await?;
        } else {
            for malformed in [
                json!(null),
                json!({}),
                json!(["wrong"]),
                json!({"model":{"provider":"vendor","id":"model"},"harness":{"id":"host","facts":[]},"tools":["z","a"],"idle_start":[]}),
                json!({"model":{"provider":"vendor","id":"model"},"harness":{"id":"host","facts":[]},"tools":["a","a"],"idle_start":[]}),
                json!({"model":{"provider":"vendor","id":"model"},"harness":{"id":"host","facts":[]},"tools":[""],"idle_start":[]}),
            ] {
                arguments["facts"] = malformed;
                let error = expect_error(
                    "malformed system-text facts",
                    crate::runner::request(&route, op_body(ops::TOOL_CATALOG, arguments.clone()))
                        .await?,
                )?;
                expect_invalid_field(&error, "facts")?;
            }
        }
        Ok(())
    }

    async fn system_text_catalog(
        &self,
        route: &S::Route,
        arguments: Value,
    ) -> Result<Value, String> {
        expect_response(
            "tool.catalog with system_text",
            request(route, op_body(ops::TOOL_CATALOG, arguments)).await?,
        )
    }

    async fn system_text_digests_match_text(&self) -> CaseResult {
        let arguments = self.system_text_arguments()?;
        let route = self.plain_route().await?;
        let answer = self.system_text_catalog(&route, arguments).await?;
        check_system_text_item(&answer)
    }

    /// The subject's system-text request with the top-level `preset` and
    /// the item's own `preset` removed: a request for the provider's default
    /// catalog variant and its default system text.
    fn preset_less_system_text_arguments(&self) -> Result<Value, String> {
        let mut arguments = self.system_text_arguments()?;
        if let Some(members) = arguments.as_object_mut() {
            members.remove(PRESET_FIELD);
        }
        if let Some(item) = arguments["system_text"].as_object_mut() {
            item.remove(PRESET_FIELD);
        }
        Ok(arguments)
    }

    /// Fetch system text with `arguments`, requiring an answer rather than a
    /// refusal, and a well-formed system-text item in it.
    async fn served_system_text(
        &self,
        route: &S::Route,
        what: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        let exchange = request(route, op_body(ops::TOOL_CATALOG, arguments)).await?;
        let answer = match single_terminal(&exchange).map_err(|p| format!("{what}: {p}"))? {
            ObservedFrame::Response(body) => body.clone(),
            ObservedFrame::Error(error) => {
                return Err(format!(
                    "{what} was refused as {} ({}) {:?}; a provider reading system_text.preset \
                     as optional answers with its default system text",
                    error.code, error.message, error.detail
                ))
            }
            other => return Err(format!("{what} ended with {other:?}, not a response")),
        };
        check_system_text_item(&answer).map_err(|reason| format!("{what}: {reason}"))?;
        Ok(answer)
    }

    async fn system_text_preset_optional_served(&self) -> CaseResult {
        let arguments = self.preset_less_system_text_arguments()?;
        let route = self.plain_route().await?;
        let what = "tool.catalog with a system_text item without a preset";
        let first = self
            .served_system_text(&route, what, arguments.clone())
            .await?;
        let second = self
            .served_system_text(&route, what, arguments.clone())
            .await?;
        let digest = &first["system_text"]["item_digest"];
        let repeated = &second["system_text"]["item_digest"];
        if repeated != digest {
            return Err(format!(
                "{what}: a repeat received system_text.item_digest {repeated}; expected digest \
                 {digest} from the identical first request"
            ));
        }
        let Some(default) = self.subject.system_text_default_preset() else {
            return Ok(());
        };
        let mut named = arguments;
        named["system_text"][PRESET_FIELD] = json!(default);
        let named_what = format!("tool.catalog with system_text preset {default:?}");
        let named = self.served_system_text(&route, &named_what, named).await?;
        for field in ["text", "item_digest"] {
            let expected = &named["system_text"][field];
            let received = &first["system_text"][field];
            if received != expected {
                return Err(format!(
                    "{what}: system_text.{field} received {received}; expected {expected}, the \
                     answer for the default preset {default:?}"
                ));
            }
        }
        Ok(())
    }

    async fn system_text_preflight_digest_stable(&self) -> CaseResult {
        let arguments = self.system_text_arguments()?;
        let route = self.plain_route().await?;
        let first = self.system_text_catalog(&route, arguments.clone()).await?;
        let second = self.system_text_catalog(&route, arguments).await?;
        for field in ["item_digest", "preflight_digest"] {
            let expected = &first["system_text"][field];
            if !expected.as_str().is_some_and(is_schema_digest) {
                return Err(format!(
                    "first system_text.{field} received {expected}; expected a digest as 64 lowercase hex characters"
                ));
            }
            let received = &second["system_text"][field];
            if received != expected {
                return Err(format!(
                    "second system_text.{field} received {received}; expected digest {expected} \
                     from the identical first request"
                ));
            }
        }
        Ok(())
    }

    fn disabled_tool(&self) -> Result<String, String> {
        self.subject
            .disabled_tool()
            .ok_or_else(|| "declares disable_tool but names no disabled tool".to_owned())
    }

    async fn catalog_disabled_tool_absent(&self) -> CaseResult {
        let disabled = self.disabled_tool()?;
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        if catalog.tools.iter().any(|tool| tool.name == disabled) {
            return Err(format!("disabled tool {disabled} is in the catalog"));
        }
        let (quick, _) = self.subject.quick_call();
        if !catalog.tools.iter().any(|tool| tool.name == quick) {
            return Err(format!(
                "the quick call's tool {quick} is not in the catalog either, so the absence proves nothing"
            ));
        }
        Ok(())
    }

    async fn call_disabled_tool_refused(&self) -> CaseResult {
        let disabled = self.disabled_tool()?;
        let route = self.plain_route().await?;
        let error = expect_error(
            "a call to the disabled tool",
            request(&route, call_body(&disabled, json!({}), None)).await?,
        )?;
        match errors::disabled_tool(&error) {
            Some(tool) if tool == disabled => Ok(()),
            _ => Err(format!(
                "refused as {} {:?}, not {} {{tool: {disabled}}}",
                error.code,
                error.detail,
                errors::TOOL_DISABLED
            )),
        }
    }

    async fn terminal_frame_on_success(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let (name, arguments) = self.subject.quick_call();
        let exchange = request(&route, call_body(&name, arguments, None)).await?;
        match single_terminal(&exchange).map_err(|p| p.to_string())? {
            ObservedFrame::Error(error) => Err(format!("the quick call failed: {error:?}")),
            _ => Ok(()),
        }
    }

    async fn call_step_accepted(&self, mint: &mut KeyMint) -> CaseResult {
        let route = self.plain_route().await?;
        let (name, arguments) = self.subject.quick_call();
        let plain_body = call_body(&name, arguments, None);
        let position = CallStep::new(mint.next("call-step"), 0, vec![], vec![]);
        let step_body = step_body(plain_body.clone(), &position).map_err(|e| e.message)?;
        let plain = request(&route, plain_body).await?;
        let marked = request(&route, step_body).await?;
        let plain_terminal = single_terminal(&plain).map_err(|e| format!("plain call: {e}"))?;
        let marked_terminal =
            single_terminal(&marked).map_err(|e| format!("call with step: {e}"))?;
        if matches!(plain_terminal, ObservedFrame::Error(_)) {
            return Err(format!("plain quick call failed: {plain_terminal:?}"));
        }
        if plain_terminal != marked_terminal
            || (matches!(plain_terminal, ObservedFrame::StreamEnd) && plain != marked)
        {
            return Err(format!(
                "the quick call with step changed its answer: plain {plain:?}, with step {marked:?}"
            ));
        }
        Ok(())
    }

    async fn terminal_frame_on_refusal(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let error = expect_error(
            "a call to an unserved tool",
            request(&route, call_body(UNSERVED_TOOL, json!({}), None)).await?,
        )?;
        expect_code(&error, errors::UNKNOWN_TOOL)
    }

    async fn terminal_frame_on_cancel(&self) -> CaseResult {
        let (name, arguments) = self
            .subject
            .slow_call()
            .ok_or("declares cancellation but supplies no slow call")?;
        let route = self.plain_route().await?;
        let exchange = route
            .request_then_cancel(call_body(&name, arguments, None))
            .await
            .map_err(|e| format!("route failed: {}", e.message))?;
        single_terminal(&exchange)
            .map(drop)
            .map_err(|problem| format!("the cancelled call got {problem}"))
    }

    async fn call_key_malformed_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let (name, arguments) = self.subject.quick_call();
        for key in vector_strings(CALL_KEY_VECTORS, "invalid", "key") {
            let error = expect_error(
                &format!("call_key {key:?}"),
                request(&route, call_body(&name, arguments.clone(), Some(&key))).await?,
            )?;
            expect_invalid_field(&error, CALL_KEY_FIELD)
                .map_err(|e| format!("call_key {key:?}: {e}"))?;
        }
        Ok(())
    }

    async fn call_key_well_formed_accepted(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let (name, arguments) = self.subject.quick_call();
        for key in vector_strings(CALL_KEY_VECTORS, "valid", "key") {
            let exchange = request(&route, call_body(&name, arguments.clone(), Some(&key))).await?;
            if let ObservedFrame::Error(error) = single_terminal(&exchange)
                .map_err(|problem| format!("call_key {key:?}: {problem}"))?
            {
                return Err(format!("call_key {key:?} was refused: {error:?}"));
            }
        }
        Ok(())
    }

    /// The quick call's body, pinned with `pin` as a raw string.
    fn pinned_quick_call(&self, pin: &str) -> Value {
        let (name, arguments) = self.subject.quick_call();
        let mut body = call_body(&name, arguments, None);
        body[SCHEMA_PIN_FIELD] = json!(pin);
        body
    }

    async fn schema_pin_current_accepted(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let (name, _) = self.subject.quick_call();
        let tool = catalog
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| format!("the quick call's tool {name} is not in the catalog"))?;
        let pin = tool
            .schema_pin()
            .encode()
            .map_err(|e| format!("the current pin cannot be encoded: {e}"))?;
        let exchange = request(&route, self.pinned_quick_call(&pin)).await?;
        match single_terminal(&exchange).map_err(|p| p.to_string())? {
            ObservedFrame::Error(error) => Err(format!("pin {pin} was refused: {error:?}")),
            _ => Ok(()),
        }
    }

    async fn schema_pin_malformed_refused(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let mut pins = vector_strings(SCHEMA_PIN_VECTORS, "refused", "pin");
        let (quick, _) = self.subject.quick_call();
        let digest = catalog
            .tools
            .iter()
            .find(|tool| tool.name == quick)
            .map(|tool| tool.schema_digest.clone())
            .ok_or_else(|| format!("the quick call's tool {quick} is not in the catalog"))?;
        let other = SchemaPin::new(UNSERVED_TOOL, digest, 0)
            .encode()
            .map_err(|e| e.to_string())?;
        pins.push(other);
        for pin in pins {
            let error = expect_error(
                &format!("schema_pin {pin:?}"),
                request(&route, self.pinned_quick_call(&pin)).await?,
            )?;
            expect_invalid_field(&error, SCHEMA_PIN_FIELD)
                .map_err(|e| format!("schema_pin {pin:?}: {e}"))?;
        }
        Ok(())
    }

    async fn tool_versions(&self, case: VersionCase) -> CaseResult {
        let history = self.subject.tool_version_fixture();
        let initial = self.subject.initial_tool_version_fixture();
        let (name, arguments, older, newer, shipped_tp1, argument_refusal_code) =
            match (&history, &initial) {
                (Some(fixture), None) => (
                    &fixture.tool,
                    &fixture.older.arguments,
                    Some(&fixture.older),
                    &fixture.newer,
                    Some(fixture.shipped_tp1.as_str()),
                    &fixture.argument_refusal_code,
                ),
                (None, Some(fixture)) => (
                    &fixture.tool,
                    &fixture.arguments,
                    None,
                    &fixture.newer,
                    fixture.shipped_tp1.as_deref(),
                    &fixture.argument_refusal_code,
                ),
                (Some(_), Some(_)) => {
                    return Err(
                        "supply only one of tool_version_fixture and initial_tool_version_fixture"
                            .into(),
                    );
                }
                (None, None) => {
                    return Err("versioned catalog requires tool_version_fixture".into())
                }
            };
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        let tool = catalog
            .tools
            .iter()
            .find(|tool| &tool.name == name)
            .ok_or("fixture tool is not in the live catalog")?;
        let version = tool.version.ok_or("fixture tool has no version")?;
        if initial.is_some() && (version.minor != 0 || version.patch != 0) {
            return Err(format!(
                "initial_tool_version_fixture requires {name} at MAJOR.0.0, but its live version is {version}"
            ));
        }
        let current_digest = schema_digest(&tool.input_schema).map_err(|e| e.to_string())?;
        if tool.schema_digest != current_digest {
            return Err("fixture tool's live catalog digest does not match its schema".into());
        }
        let current = tool.schema_pin().encode().map_err(|e| e.to_string())?;
        let pin_for = |digest: &str, major| {
            ToolMajorPin::new(name, digest, major)
                .encode()
                .map_err(|e| e.to_string())
        };
        let other_digest = |probe: &crate::MinorVersionProbe, older: bool| {
            let digest = schema_digest(&probe.input_schema).map_err(|e| e.to_string())?;
            let minor_order = if older {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
            if probe.version.major != version.major
                || probe.version.minor.cmp(&version.minor) != minor_order
                || digest == current_digest
            {
                return Err(format!(
                    "fixture needs a structurally distinct {} minor of major {}",
                    if older { "older" } else { "newer" },
                    version.major
                ));
            }
            Ok(digest)
        };
        let admission_digest = || match older {
            Some(probe) => other_digest(probe, true),
            None => Ok(current_digest.clone()),
        };
        let (pin, arguments) = match case {
            VersionCase::Older => (pin_for(&admission_digest()?, version.major)?, arguments),
            VersionCase::NewerArgument => {
                let digest = other_digest(newer, false)?;
                if !newer.arguments.as_object().is_some_and(|arguments| {
                    arguments.keys().any(|key| {
                        newer.input_schema["properties"].get(key).is_some()
                            && tool.input_schema["properties"].get(key).is_none()
                    })
                }) {
                    return Err(
                        "fixture must send an argument declared only by the newer schema".into(),
                    );
                }
                (pin_for(&digest, version.major)?, &newer.arguments)
            }
            VersionCase::DifferentMajor => (
                pin_for(&current_digest, version.major.wrapping_add(1))?,
                arguments,
            ),
            VersionCase::Malformed => {
                let (prefix, major) = current.rsplit_once(':').ok_or("missing pin major")?;
                (format!("{prefix}:0{major}"), arguments)
            }
            VersionCase::Shipped => {
                let Some(shipped_tp1) = shipped_tp1 else {
                    return Ok(());
                };
                let digest = admission_digest()?;
                let legacy = SchemaPin::parse(shipped_tp1).map_err(|e| e.to_string())?;
                if &legacy.tool != name || legacy.schema_digest != digest {
                    let source = if initial.is_some() {
                        "current"
                    } else {
                        "older"
                    };
                    return Err(format!(
                        "shipped tp1 must name the fixture tool and its exact {source} digest"
                    ));
                }
                (shipped_tp1.to_owned(), arguments)
            }
        };
        let mut body = call_body(name, arguments.clone(), None);
        body[SCHEMA_PIN_FIELD] = json!(pin);
        let exchange = request(&route, body).await?;
        match case {
            VersionCase::Older | VersionCase::Shipped => {
                match single_terminal(&exchange).map_err(|e| e.to_string())? {
                    ObservedFrame::Error(error) => Err(format!("pin {pin} was refused: {error:?}")),
                    _ => Ok(()),
                }
            }
            VersionCase::NewerArgument => {
                // The contract refuses this call the way the provider refuses any
                // argument that fails its schema, so either shape it uses counts:
                // an ERROR frame, or a tool result marked as an error. Both must
                // carry the code the fixture declares for argument refusals.
                let code = match single_terminal(&exchange).map_err(|e| e.to_string())? {
                    ObservedFrame::Error(error) => error.code.clone(),
                    ObservedFrame::Response(body) => {
                        let result: ToolResult =
                            serde_json::from_value(body.clone()).map_err(|e| {
                                format!("newer minor with an unknown argument ran: {e}")
                            })?;
                        validate(&result).map_err(|e| e.to_string())?;
                        if result.is_error != Some(true) {
                            return Err(
                                "newer minor with an unknown argument ran instead of being refused"
                                    .into(),
                            );
                        }
                        result.error_code.unwrap_or_default()
                    }
                    other => {
                        return Err(format!("newer minor argument call ended with {other:?}"));
                    }
                };
                if code == errors::TOOL_MAJOR_CHANGED {
                    return Err(format!(
                        "same major got a major refusal instead of an argument refusal ({})",
                        argument_refusal_code
                    ));
                }
                if &code != argument_refusal_code {
                    return Err(format!(
                        "newer minor with an unknown argument was refused as {code}, not as this provider's argument refusal {}",
                        argument_refusal_code
                    ));
                }
                Ok(())
            }
            VersionCase::DifferentMajor => {
                let error = expect_error("different tool major", exchange)?;
                if error.code != errors::TOOL_MAJOR_CHANGED
                    || error.detail != Some(json!({"tool":name,"expected":pin,"current":current}))
                {
                    return Err(format!("different major did not identify the exact refused and current pins: {error:?}"));
                }
                Ok(())
            }
            VersionCase::Malformed => expect_invalid_field(
                &expect_error("malformed tp2 pin", exchange)?,
                SCHEMA_PIN_FIELD,
            ),
        }
    }

    async fn withdraw_unknown_call(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let route = self.route(&principals.stamp(&principals.carrier)).await?;
        let answer = decode_answer(withdraw(&route, json!({ "call_key": key })).await?)?;
        match answer {
            WithdrawAnswer::UnknownCall => Ok(()),
            other => Err(format!(
                "a key never held answered {other:?}, not unknown_call"
            )),
        }
    }

    fn marker(&self, key: &str) -> PathBuf {
        marker_path(self.work_dir, key)
    }

    /// Hold a call raised on `raiser`, run `work` while the provider holds
    /// it, then withdraw it on `raiser` so a provider whose held request only
    /// ends on withdrawal still ends it.
    async fn while_held<'w>(
        &'w self,
        raiser: &'w S::Route,
        key: &'w str,
        work: impl Future<Output = CaseResult> + 'w,
    ) -> CaseResult {
        let (name, arguments) = self
            .subject
            .held_call(&self.marker(key))
            .ok_or("declares held_calls but supplies no held call")?;
        let body = call_body(&name, arguments, Some(key));
        let during = async {
            self.subject
                .await_held(key)
                .await
                .map_err(|e| format!("the provider never held the call: {e}"))?;
            let result = work.await;
            let _ = withdraw(raiser, json!({ "call_key": key })).await;
            result
        };
        let (sent, result) = join(raiser.request(body), during).await;
        result?;
        let sent = sent.map_err(|e| format!("the held call's route failed: {}", e.message))?;
        single_terminal(&sent)
            .map(drop)
            .map_err(|problem| format!("the held call's own request got {problem}"))
    }

    async fn withdraw_identical(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let owner = self
            .route(&principals.stamp(&principals.scope.owner))
            .await?;
        self.while_held(&carrier, &key, async {
            let first = expect_response(
                "the carrier's withdraw",
                withdraw(&carrier, json!({ "call_key": key })).await?,
            )?;
            let answer = WithdrawAnswer::decode(&first).map_err(|e| e.to_string())?;
            if answer != WithdrawAnswer::Withdrawn {
                return Err(format!(
                    "a held, unapproved call answered {answer:?}, not withdrawn"
                ));
            }
            let repeat = expect_response(
                "the carrier's repeat",
                withdraw(&carrier, json!({ "call_key": key })).await?,
            )?;
            if repeat != first {
                return Err(format!("the repeat answered {repeat}, the first {first}"));
            }
            let by_owner = expect_response(
                "the owner's withdraw",
                withdraw(
                    &owner,
                    json!({ "call_key": key, "carrier": principals.carrier }),
                )
                .await?,
            )?;
            if by_owner != first {
                return Err(format!("the owner got {by_owner}, the carrier {first}"));
            }
            Ok(())
        })
        .await?;
        self.subject.settle().await;
        if self.marker(&key).exists() {
            return Err("the withdrawn call's action ran".to_owned());
        }
        Ok(())
    }

    async fn withdraw_owner_as_carrier(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let owner = self
            .route(&principals.stamp(&principals.scope.owner))
            .await?;
        self.while_held(&owner, &key, async {
            let answer = decode_answer(withdraw(&owner, json!({ "call_key": key })).await?)?;
            if answer != WithdrawAnswer::Withdrawn {
                return Err(format!(
                    "the owner withdrawing its own held call answered {answer:?}, not withdrawn"
                ));
            }
            Ok(())
        })
        .await
    }

    async fn withdraw_owner_without_carrier(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let owner = self
            .route(&principals.stamp(&principals.scope.owner))
            .await?;
        self.while_held(&carrier, &key, async {
            let error = expect_error(
                "the owner's withdraw without carrier",
                withdraw(&owner, json!({ "call_key": key })).await?,
            )?;
            expect_code(&error, errors::WITHDRAW_CARRIER_REQUIRED)
        })
        .await
    }

    async fn withdraw_carrier_naming_other(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        self.while_held(&carrier, &key, async {
            let error = expect_error(
                "the carrier's withdraw naming another carrier",
                withdraw(
                    &carrier,
                    json!({ "call_key": key, "carrier": principals.other_carrier }),
                )
                .await?,
            )?;
            expect_code(&error, errors::WITHDRAW_CARRIER_MISMATCH)
        })
        .await
    }

    async fn withdraw_scope_mismatch(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let mut other_scope = principals.scope.clone();
        other_scope.scope_epoch += 1;
        self.while_held(&carrier, &key, async {
            let error = expect_error(
                "a withdraw naming another scope",
                withdraw(&carrier, json!({ "call_key": key, "scope": other_scope })).await?,
            )?;
            expect_code(&error, errors::WITHDRAW_SCOPE_MISMATCH)
        })
        .await
    }

    async fn withdraw_top_level_call_key(&self, key: String, own_key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        self.while_held(&carrier, &key, async {
            let body = json!({
                "name": ops::TOOL_WITHDRAW,
                "arguments": { "call_key": key },
                "call_key": own_key,
            });
            let error = expect_error(
                "a withdraw with its own call_key",
                request(&carrier, body).await?,
            )?;
            expect_invalid_field(&error, CALL_KEY_FIELD)
        })
        .await
    }

    async fn withdraw_malformed_target(&self) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        for key in vector_strings(CALL_KEY_VECTORS, "invalid", "key") {
            let error = expect_error(
                &format!("a withdraw of {key:?}"),
                withdraw(&carrier, json!({ "call_key": key })).await?,
            )?;
            expect_invalid_field(&error, TARGET_CALL_KEY_FIELD)
                .map_err(|e| format!("arguments.call_key {key:?}: {e}"))?;
        }
        Ok(())
    }

    async fn withdraw_under_a_later_epoch(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let later = self
            .route(&principals.stamp_at_the_next_epoch(&principals.carrier))
            .await?;
        self.while_held(&carrier, &key, async {
            let answer = decode_answer(withdraw(&later, json!({ "call_key": key })).await?)?;
            if answer != WithdrawAnswer::Withdrawn {
                return Err(format!(
                    "the carrier's withdraw under a later epoch answered {answer:?}, not withdrawn"
                ));
            }
            Ok(())
        })
        .await
    }

    async fn withdraw_under_an_earlier_epoch(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self
            .route(&principals.stamp_at_the_next_epoch(&principals.carrier))
            .await?;
        let earlier = self.route(&principals.stamp(&principals.carrier)).await?;
        self.while_held(&carrier, &key, async {
            let error = expect_error(
                "the carrier's withdraw under an earlier epoch",
                withdraw(&earlier, json!({ "call_key": key })).await?,
            )?;
            expect_code(&error, errors::WITHDRAW_NOT_PERMITTED)
        })
        .await
    }

    async fn withdraw_not_permitted(&self, key: String) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let elsewhere = self
            .route(&principals.stamp_in_other_scope(&principals.carrier))
            .await?;
        self.while_held(&carrier, &key, async {
            let error = expect_error(
                "the carrier's withdraw from another scope",
                withdraw(&elsewhere, json!({ "call_key": key })).await?,
            )?;
            expect_code(&error, errors::WITHDRAW_NOT_PERMITTED)
        })
        .await
    }

    /// Raise a held call as the carrier, approve it, and let it settle, so
    /// the provider has a late result for `key`.
    async fn settle_a_call(&self, key: &str) -> CaseResult {
        let principals = self.principals()?;
        let carrier = self.route(&principals.stamp(&principals.carrier)).await?;
        let (name, arguments) = self
            .subject
            .held_call(&self.marker(key))
            .ok_or("declares held_calls but supplies no held call")?;
        let (sent, approved) = join(
            carrier.request(call_body(&name, arguments, Some(key))),
            self.subject.approve(key),
        )
        .await;
        approved.map_err(|e| format!("approving {key}: {e}"))?;
        let sent = sent.map_err(|e| format!("the held call's route failed: {}", e.message))?;
        single_terminal(&sent).map_err(|p| format!("the held call got {p}"))?;
        self.subject.settle().await;
        Ok(())
    }

    async fn carrier_route(&self) -> Result<S::Route, String> {
        let principals = self.principals()?;
        self.route(&principals.stamp(&principals.carrier)).await
    }

    async fn carrier_late_results(
        &self,
        key: &str,
        kind: &str,
    ) -> Result<LateResultsReply, String> {
        let principals = self.principals()?;
        let carrier = self.carrier_route().await?;
        let owner = if principals.carrier != principals.scope.owner {
            Some(
                self.route(&principals.stamp(&principals.scope.owner))
                    .await?,
            )
        } else {
            None
        };
        carrier_late_results(&carrier, owner.as_ref(), &principals, key, kind).await
    }

    async fn late_results_round_trip(&self, key: String) -> CaseResult {
        self.settle_a_call(&key).await?;
        let carrier = self.carrier_route().await?;
        let first = self.carrier_late_results(&key, kinds::RESULT).await?;
        let since = serde_json::to_value(&first.cursor).expect("cursor serializes");
        let next = pull(&carrier, since.clone()).await?;
        let seen: BTreeSet<&str> = first.entries.iter().map(|e| e.event_id.as_str()).collect();
        if let Some(again) = next
            .entries
            .iter()
            .find(|e| seen.contains(e.event_id.as_str()))
        {
            return Err(format!(
                "reading on from the cursor returned {} again",
                again.event_id
            ));
        }
        let repeat = pull(&carrier, since).await?;
        if repeat != next {
            return Err("reading twice from one cursor gave different replies".to_owned());
        }
        Ok(())
    }

    async fn late_results_ack(&self, key: String) -> CaseResult {
        self.settle_a_call(&key).await?;
        let carrier = self.carrier_route().await?;
        let first = self.carrier_late_results(&key, kinds::RESULT).await?;
        let event = first
            .entries
            .iter()
            .find(|entry| entry.call_key == key)
            .map(|entry| entry.event_id.clone())
            .ok_or_else(|| format!("no late result for the settled call {key}"))?;
        let through = serde_json::to_value(&first.cursor).expect("cursor serializes");
        expect_response(
            "late_results.ack",
            request(
                &carrier,
                op_body(ops::LATE_RESULTS_ACK, json!({ "through": through })),
            )
            .await?,
        )?;
        let after = pull_all(&carrier).await?;
        if after.entries.iter().any(|entry| entry.event_id == event) {
            return Err(format!("the acked entry {event} is still served"));
        }
        Ok(())
    }

    async fn late_results_incarnation_change(&self) -> CaseResult {
        let route = self.plain_route().await?;
        let catalog = self.catalog(&route).await?;
        if !catalog.declares(session_capabilities::LATE_RESULTS) {
            return Err("the catalog does not declare late_results".to_owned());
        }
        let carrier = self.carrier_route().await?;
        let cursor = pull(&carrier, Value::Null).await?.cursor;
        let foreign = json!({
            "provider_incarnation": format!("{}-another", cursor.provider_incarnation),
            "seq": cursor.seq,
        });
        let past = json!({
            "provider_incarnation": cursor.provider_incarnation,
            "seq": cursor.seq + 1_000_000,
        });
        for (what, since) in [("another incarnation", foreign), ("past the log", past)] {
            let error = expect_error(
                &format!("a cursor from {what}"),
                request(
                    &carrier,
                    op_body(ops::LATE_RESULTS, json!({ "since": since })),
                )
                .await?,
            )?;
            expect_code(&error, CURSOR_INCARNATION_CHANGED)
                .map_err(|e| format!("a cursor from {what}: {e}"))?;
        }
        Ok(())
    }
}

/// Return the first differing JSON pointer, sorting object keys and visiting
/// array elements in order. The empty pointer denotes a difference at the root.
fn first_json_difference(expected: &Value, actual: &Value) -> Option<String> {
    if expected == actual {
        return None;
    }
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            let keys: BTreeSet<_> = expected.keys().chain(actual.keys()).collect();
            for key in keys {
                let difference = match (expected.get(key), actual.get(key)) {
                    (Some(expected), Some(actual)) => first_json_difference(expected, actual),
                    _ => Some(String::new()),
                };
                if let Some(suffix) = difference {
                    let member = key.replace('~', "~0").replace('/', "~1");
                    return Some(format!("/{member}{suffix}"));
                }
            }
            None
        }
        (Value::Array(expected), Value::Array(actual)) => {
            for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
                if let Some(suffix) = first_json_difference(expected, actual) {
                    return Some(format!("/{index}{suffix}"));
                }
            }
            Some(format!("/{}", expected.len().min(actual.len())))
        }
        _ => Some(String::new()),
    }
}

fn principals<S: ToolProviderSubject>(subject: &S) -> Result<ScopedPrincipals, String> {
    subject
        .scoped_principals()
        .ok_or_else(|| "declares scope_stamp but supplies no scoped principals".to_owned())
}

fn marker_path(work_dir: &Path, key: &str) -> PathBuf {
    work_dir
        .join("markers")
        .join(format!("{}.marker", key.replace('/', "_")))
}

/// Kill the provider at `point` while it holds a call, restart it on the same
/// root, and check that it never runs the call, that it reports the call to
/// the carrier as a `not_started` late result, and that its withdraw answer
/// guarantees the call will never run.
async fn crash_case<S>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    mint: &mut KeyMint,
    point: &str,
) -> CaseResult
where
    S: ToolProviderSubject,
    S::Route: ToolRoute,
{
    let principals = principals(subject)?;
    let carrier_stamp = principals.stamp(&principals.carrier);
    let owner_stamp = principals.stamp(&principals.scope.owner);
    let root = work_dir.join(format!("crash-{point}"));
    std::fs::create_dir_all(&root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let key = mint.next(&format!("crash-{point}"));
    let marker = marker_path(work_dir, &key);
    let (name, arguments) = subject
        .held_call(&marker)
        .ok_or("declares held_calls but supplies no held call")?;
    let body = call_body(&name, arguments, Some(&key));

    let handle = driver
        .spawn(&root)
        .await
        .map_err(|e| format!("spawning: {e}"))?;
    let route = driver
        .route(&handle, &carrier_stamp)
        .await
        .map_err(|e| format!("opening the carrier's route: {e}"))?;
    let trigger: Trigger<'_> = if point == points::AUTHORIZED {
        Box::pin(async {
            let _ = join(route.request(body), subject.approve(&key)).await;
        })
    } else {
        Box::pin(async {
            let _ = route.request(body).await;
        })
    };
    driver
        .kill_at(handle, &KillPoint::new(point), trigger)
        .await
        .map_err(|e| format!("killing at {point}: {e}"))?;
    drop(route);

    let handle = driver
        .restart(&root)
        .await
        .map_err(|e| format!("restarting after {point}: {e}"))?;
    subject.settle().await;
    if marker.exists() {
        return Err(format!(
            "the provider ran the call after restarting from {point}"
        ));
    }

    let carrier = driver
        .route(&handle, &carrier_stamp)
        .await
        .map_err(|e| format!("opening the carrier's route after restart: {e}"))?;
    let owner = if principals.carrier != principals.scope.owner {
        Some(
            driver
                .route(&handle, &owner_stamp)
                .await
                .map_err(|e| format!("opening the owner's route after restart: {e}"))?,
        )
    } else {
        None
    };
    let late = carrier_late_results(
        &carrier,
        owner.as_ref(),
        &principals,
        &key,
        kinds::NOT_STARTED,
    )
    .await?;
    let not_started = late
        .entries
        .iter()
        .find(|e| e.call_key == key)
        .expect("carrier_late_results checked the entry");
    if not_started.reason.as_deref().is_none_or(str::is_empty) {
        return Err("the not_started entry carries no reason".to_owned());
    }
    let answer = decode_answer(withdraw(&carrier, json!({ "call_key": key })).await?)?;
    if !answer.guarantees_not_run() {
        return Err(format!(
            "after restarting from {point} the withdraw answered {answer:?}; a call cut there \
             was never started, so the answer must be withdrawn or a refusal"
        ));
    }
    subject.settle().await;
    if marker.exists() {
        return Err(format!(
            "the provider ran the call after restarting from {point} and answering {answer:?}"
        ));
    }
    Ok(())
}

fn op_body(op: &str, arguments: Value) -> Value {
    json!({ "name": op, "arguments": arguments })
}

/// A call body built as raw JSON, so the runner can send keys a typed
/// constructor would refuse.
fn call_body(name: &str, arguments: Value, call_key: Option<&str>) -> Value {
    let mut body = json!({ "name": name, "arguments": arguments });
    if let Some(key) = call_key {
        body[CALL_KEY_FIELD] = json!(key);
    }
    body
}

async fn request<R: ToolRoute>(route: &R, body: Value) -> Result<Exchange, String> {
    route
        .request(body)
        .await
        .map_err(|e| format!("route failed: {}", e.message))
}

async fn withdraw<R: ToolRoute>(route: &R, arguments: Value) -> Result<Exchange, String> {
    request(route, op_body(ops::TOOL_WITHDRAW, arguments)).await
}

async fn pull<R: ToolRoute>(route: &R, since: Value) -> Result<LateResultsReply, String> {
    let body = expect_response(
        "late_results",
        request(route, op_body(ops::LATE_RESULTS, json!({ "since": since }))).await?,
    )?;
    serde_json::from_value(body.clone())
        .map_err(|e| format!("late_results reply {body} does not decode: {e}"))
}

/// Read the whole feed so pagination cannot hide duplicate or misrouted entries.
async fn pull_all<R: ToolRoute>(route: &R) -> Result<LateResultsReply, String> {
    let mut since = Value::Null;
    let mut entries = Vec::new();
    loop {
        let mut page = pull(route, since.clone()).await?;
        entries.append(&mut page.entries);
        if !page.more {
            page.entries = entries;
            return Ok(page);
        }
        let next = serde_json::to_value(&page.cursor).expect("cursor serializes");
        if next == since {
            return Err("late-results pagination did not advance its cursor".into());
        }
        since = next;
    }
}

async fn carrier_late_results<R: ToolRoute>(
    carrier: &R,
    owner: Option<&R>,
    principals: &ScopedPrincipals,
    key: &str,
    kind: &str,
) -> Result<LateResultsReply, String> {
    if let Some(owner) = owner {
        if pull_all(owner)
            .await?
            .entries
            .iter()
            .any(|entry| entry.call_key == key)
        {
            return Err(format!(
                "scope owner {} received late entry for {key}; only carrier {} may receive it",
                principals.scope.owner, principals.carrier
            ));
        }
    }
    let late = pull_all(carrier).await?;
    let mine: Vec<_> = late.entries.iter().filter(|e| e.call_key == key).collect();
    if mine.len() != 1 {
        return Err(format!(
            "carrier {} must receive exactly one {kind} entry for {key}, found {}; \
             scope owner {} is not the custodian",
            principals.carrier,
            mine.len(),
            principals.scope.owner
        ));
    }
    let entry = mine[0];
    if entry.custodian != principals.carrier {
        return Err(format!(
            "late entry for {key} names custodian {}, expected carrier {} (not scope owner {})",
            entry.custodian, principals.carrier, principals.scope.owner
        ));
    }
    if entry.kind != kind
        || entry.owner != principals.scope.owner
        || entry.scope_ref != principals.scope.scope_ref
        || entry.scope_epoch != principals.scope.scope_epoch
    {
        return Err(format!(
            "carrier {} expected a {kind} entry for {key} under scope owner {}: {entry:?}",
            principals.carrier, principals.scope.owner
        ));
    }
    Ok(late)
}

fn expect_response(what: &str, exchange: Exchange) -> Result<Value, String> {
    match single_terminal(&exchange).map_err(|problem| format!("{what}: {problem}"))? {
        ObservedFrame::Response(body) => Ok(body.clone()),
        other => Err(format!("{what} ended with {other:?}, not a response")),
    }
}

fn expect_error(what: &str, exchange: Exchange) -> Result<ErrorBody, String> {
    match single_terminal(&exchange).map_err(|problem| format!("{what}: {problem}"))? {
        ObservedFrame::Error(error) => Ok(error.clone()),
        other => Err(format!("{what} ended with {other:?}, not an error frame")),
    }
}

fn catalog_text_override_vectors() -> Result<Value, String> {
    serde_json::from_str(cortexkit_role_tool_provider::vectors::CATALOG_TEXT_OVERRIDE_JSON)
        .map_err(|e| format!("catalog text override vectors do not decode: {e}"))
}

fn expect_code(error: &ErrorBody, code: &str) -> CaseResult {
    if error.code == code {
        Ok(())
    } else {
        Err(format!(
            "refused as {} {:?}, not {code}",
            error.code, error.detail
        ))
    }
}

fn expect_invalid_field(error: &ErrorBody, field: &str) -> CaseResult {
    if errors::invalid_request_field(error) == Some(field) {
        Ok(())
    } else {
        Err(format!(
            "refused as {} {:?}, not {} {{field: \"{field}\"}}",
            error.code,
            error.detail,
            errors::INVALID_REQUEST
        ))
    }
}

/// Check the `system_text` item of a full catalog answer: its text, an
/// `item_digest` that hashes that text, a provider-defined
/// `preflight_digest`, and sorted, deduplicated `tool_names`.
fn check_system_text_item(answer: &Value) -> CaseResult {
    // Inspect the raw fields so even a missing digest reports its received
    // value and the digest expected from the returned text.
    let item = &answer["system_text"];
    if !item.is_object() {
        return Err(format!(
            "system_text received {item}; expected a system-text answer"
        ));
    }
    let text = item["text"].as_str().ok_or_else(|| {
        format!(
            "system_text.text received {}; expected the resolved text as a string",
            item["text"]
        )
    })?;
    let expected = system_text_digest(text);
    let received = &item["item_digest"];
    if !received
        .as_str()
        .is_some_and(|digest| is_schema_digest(digest) && digest == expected)
    {
        return Err(format!(
            "system_text.item_digest received {received}; expected digest {expected} \
             (SHA-256 of the exact UTF-8 text bytes, as 64 lowercase hex characters)"
        ));
    }
    let preflight = &item["preflight_digest"];
    if !preflight.as_str().is_some_and(is_schema_digest) {
        return Err(format!(
            "system_text.preflight_digest received {preflight}; expected a provider-defined \
             digest as 64 lowercase hex characters (not necessarily {expected}, the text digest)"
        ));
    }
    let names: Vec<String> = serde_json::from_value(item["tool_names"].clone()).map_err(|e| {
        format!(
            "system_text.tool_names received {}; expected a sorted, deduplicated list of tool names: {e}",
            item["tool_names"]
        )
    })?;
    let mut ordered = names.clone();
    ordered.sort();
    ordered.dedup();
    if names != ordered {
        return Err(format!(
            "system_text.tool_names received {names:?}; expected sorted, deduplicated {ordered:?}"
        ));
    }
    Ok(())
}

fn decode_answer(exchange: Exchange) -> Result<WithdrawAnswer, String> {
    let body = expect_response("tool.withdraw", exchange)?;
    WithdrawAnswer::decode(&body).map_err(|e| format!("tool.withdraw reply {body}: {e}"))
}

fn vector_strings(vectors: &str, set: &str, member: &str) -> Vec<String> {
    let vectors: Value = serde_json::from_str(vectors).expect("vectors parse");
    vectors[set]
        .as_array()
        .expect("vector set")
        .iter()
        .map(|case| case[member].as_str().expect("vector member").to_owned())
        .collect()
}

impl<S> Case<'_, S>
where
    S: ToolProviderSubject,
    S::Route: ToolRoute,
{
    async fn user_commands(&self, name: &str, key: String) -> CaseResult {
        let catalog = self.catalog(&self.plain_route().await?).await?;
        if name == "user_commands_catalog" {
            return cortexkit_role_tool_provider::user_command::check_catalog(&catalog)
                .map_err(|e| e.message);
        }
        if catalog.user_commands.is_empty() {
            return Err("catalog no longer lists commands".into());
        }
        for (index, command) in catalog.user_commands.iter().enumerate() {
            self.user_command_case(name, format!("{key}/{index}"), &catalog, command)
                .await?;
        }
        Ok(())
    }

    async fn user_command_case(
        &self,
        name: &str,
        key: String,
        catalog: &CatalogAnswer,
        command: &cortexkit_role_tool_provider::user_command::UserCommand,
    ) -> CaseResult {
        use crate::subject::UserCommandScope;
        use cortexkit_role_tool_provider::user_command::UserCommandReply;
        let scope = match name {
            "user_commands_codemode_refused" => UserCommandScope::Codemode,
            "user_commands_flow_refused" => UserCommandScope::Flow,
            _ => UserCommandScope::Session,
        };
        let route = self
            .subject
            .user_command_route(self.handle.inner(), scope)
            .await
            .map_err(|e| e.to_string())?;
        let body = json!({"name": ops::USER_COMMAND_INVOKE, "arguments": {"command": command.name, "input": self.subject.user_command_input(&command.name)}, "call_key": key});
        let (exchange, first_bytes) =
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                if name == "user_commands_repeat" {
                    route
                        .request_with_response_bytes(body.clone())
                        .await
                        .map(|(exchange, bytes)| (exchange, Some(bytes)))
                        .map_err(|error| error.message)
                } else {
                    request(&route, body.clone())
                        .await
                        .map(|exchange| (exchange, None))
                }
            })
            .await
            .map_err(|_| "user command exceeded five seconds")??;
        if scope != UserCommandScope::Session {
            return expect_code(
                &expect_error("user_command.invoke", exchange)?,
                errors::USER_COMMAND_NOT_ADMITTED,
            );
        }
        let first = expect_response("user_command.invoke", exchange)?;
        let reply: UserCommandReply =
            serde_json::from_value(first.clone()).map_err(|e| format!("command reply: {e}"))?;
        reply.check().map_err(|e| e.message)?;
        if !["done", "failed", "accepted"].contains(&reply.state.as_str()) {
            return Err(format!(
                "provider emitted unknown reply state {}",
                reply.state
            ));
        }
        if name == "user_commands_repeat" {
            let (exchange, repeated_bytes) = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                route.request_with_response_bytes(body),
            )
            .await
            .map_err(|_| "repeated user command exceeded five seconds")?
            .map_err(|error| error.message)?;
            let repeated = expect_response("repeated user_command.invoke", exchange)?;
            let bytes = first_bytes.ok_or("missing first reply bytes")?;
            let raw: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            let repeated_raw: Value =
                serde_json::from_slice(&repeated_bytes).map_err(|error| error.to_string())?;
            if raw != first || repeated_raw != repeated {
                return Err("raw response bytes do not match decoded responses".into());
            }
            if bytes != repeated_bytes || first != repeated {
                return Err("repeat changed the stored user-command reply".into());
            }
        }
        if name != "user_commands_accepted_late" || reply.state != "accepted" {
            return Ok(());
        }
        if catalog.capabilities.get("late_results") != Some(&json!(true)) {
            return Err("accepted without late_results".into());
        }
        let mut since = None;
        let mut terminal = false;
        for _ in 0..15 {
            let args = match &since {
                Some(cursor) => json!({"since": cursor}),
                None => json!({}),
            };
            let late: LateResultsReply = serde_json::from_value(expect_response(
                "late_results",
                request(&route, op_body(ops::LATE_RESULTS, args)).await?,
            )?)
            .map_err(|e| e.to_string())?;
            for entry in late.entries.iter().filter(|entry| entry.call_key == key) {
                if terminal {
                    return Err("entry after terminal user-command result".into());
                }
                match entry.kind.as_str() {
                    "progress" => {
                        if entry.text.is_none() {
                            return Err("invalid progress text".into());
                        }
                    }
                    "result" => {
                        let result: UserCommandReply = serde_json::from_value(
                            entry.result.clone().ok_or("missing command result")?,
                        )
                        .map_err(|e| e.to_string())?;
                        result.check().map_err(|e| e.message)?;
                        if !["done", "failed"].contains(&result.state.as_str()) {
                            return Err("non-terminal user-command result".into());
                        }
                        terminal = true;
                    }
                    _ => {
                        return Err("accepted user command produced a non-command late entry".into())
                    }
                }
            }
            since = Some(late.cursor);
            if terminal && !late.more {
                return Ok(());
            }
            if late.more {
                continue;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        Err(
            "accepted user command did not produce a terminal result within the fixture deadline"
                .into(),
        )
    }
}
