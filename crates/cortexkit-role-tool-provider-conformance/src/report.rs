//! The suite's cases and what a run reports.

use cortexkit_role_harness::KillReport;

use crate::subject::Capability;

/// One conformance case: its stable name, what it requires, and what it
/// checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaseSpec {
    pub name: &'static str,
    pub requires: &'static [Capability],
    pub checks: &'static str,
}

use Capability::{
    ApprovalExecution, CallKey, CallModes, Cancellation, CatalogModel, DisableTool, HeldCalls,
    HeldReplyV1, LateResults, LaterEpoch, LegacyReply, SchemaPin, ScopeStamp, SystemText,
    SystemTextOptionalPreset, ToolResultV1, ToolVersions,
};

const WITHDRAW: &[Capability] = &[HeldCalls, ScopeStamp, CallKey];
const LATER_EPOCH: &[Capability] = &[HeldCalls, ScopeStamp, CallKey, LaterEpoch];
const LATE: &[Capability] = &[
    LateResults,
    ScopeStamp,
    HeldCalls,
    CallKey,
    ApprovalExecution,
];
const CRASH: &[Capability] = &[
    ApprovalExecution,
    HeldCalls,
    ScopeStamp,
    CallKey,
    LateResults,
];
const HELD_RELEASE: &[Capability] = &[HeldCalls, ScopeStamp, CallKey, LateResults];
const RESTART_HELD_RELEASE: &[Capability] = &[
    HeldCalls,
    ScopeStamp,
    CallKey,
    LateResults,
    Capability::HeldReleaseV1,
];

pub(crate) const CALL_YIELD_REASONS: &[&str] = &["person_message", "urgent_notice"];

/// Every case, in the order the runner runs them.
pub const CASES: &[CaseSpec] = &[
    CaseSpec { name: "session_notices_describe", requires: &[Capability::SessionNotices], checks: "a provider declaring session-notices/v1 has a well-formed role.describe answer; notice behavior is not checked" },
    CaseSpec { name: "reply_custody_dependencies", requires: &[Capability::ReplyCustody], checks: "reply_custody requires late_results and call_key declarations" },
    CaseSpec { name: "reply_custody_immediate", requires: &[Capability::ReplyCustody], checks: "an immediate keyed reply also has its terminal custody entry" },
    CaseSpec { name: "reply_custody_held", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyHeld], checks: "a held keyed call still writes its terminal entry" },
    CaseSpec { name: "reply_custody_refusal_after_dispatch", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyRefusal], checks: "a post-dispatch refusal is retained as an outcome" },
    CaseSpec { name: "reply_custody_route_close", requires: &[Capability::ReplyCustody], checks: "ordinary route closure does not cancel non-Pure keyed work" },
    CaseSpec { name: "reply_custody_restart", requires: &[Capability::ReplyCustody], checks: "a started call records its pinned observed outcome or unknown after restart, never re-running" },
    CaseSpec { name: "reply_custody_fresh_key", requires: &[Capability::ReplyCustody], checks: "a fresh key dispatches a new call with its own entry" },
    CaseSpec { name: "reply_custody_pure_direct", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyPure], checks: "Pure direct replies may omit custody; a kept entry agrees with the direct outcome" },
    CaseSpec { name: "reply_custody_pure_route_close", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyPure], checks: "a Pure call without a sent direct reply still records its outcome after route closure, even if stopped" },
    CaseSpec { name: "reply_custody_pure_held", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyPure, Capability::ReplyCustodyHeld], checks: "Pure held replies do not receive the direct-reply exemption" },
    CaseSpec { name: "reply_custody_frozen_catalog", requires: &[Capability::ReplyCustody, Capability::ReplyCustodyCatalogChange], checks: "changing the live catalog to pure cannot cancel or exempt an outstanding non-Pure call" },
    CaseSpec { name: "reply_custody_retention_ack", requires: &[Capability::ReplyCustody], checks: "reads retain an unacknowledged outcome unchanged; acknowledgement removes it" },
    CaseSpec { name: "stop_session_other_principal_isolated", requires: &[], checks: "the same harness/session pair under another principal cannot stop the runner's work" },
    CaseSpec { name: "stop_session_body_address_refused", requires: &[], checks: "body session addressing is refused without stopping work" },
    CaseSpec { name: "stop_session_label_bounded", requires: &[], checks: "stop labels contain at most 120 characters" },
    CaseSpec { name: "stop_session_items_bounded", requires: &[], checks: "at most 64 stop items are returned, with more counting omitted items" },
    CaseSpec { name: "stop_session_other_session_isolated", requires: &[], checks: "stopping one session never stops another session's work" },
    CaseSpec { name: "call_yield_accepted_final_deadline", requires: &[], checks: "an accepted yield sends the call's final frame within five seconds" },
    CaseSpec { name: "call_yield_untagged_not_yieldable", requires: &[], checks: "a tool without the call.yield/v1 tag is not yielded" },
    CaseSpec { name: "call_yield_repeat_unknown_call", requires: &[], checks: "a repeated yield answers unknown_call" },
    CaseSpec { name: "call_yield_non_carrier_unknown_call", requires: &[], checks: "a different carrier cannot yield the call" },
    CaseSpec { name: "call_yield_accepted_final_deadline_urgent_notice", requires: &[], checks: "an accepted yield sends the call's final frame within five seconds" },
    CaseSpec { name: "call_yield_untagged_not_yieldable_urgent_notice", requires: &[], checks: "a tool without the call.yield/v1 tag is not yielded" },
    CaseSpec { name: "call_yield_repeat_unknown_call_urgent_notice", requires: &[], checks: "a repeated yield answers unknown_call" },
    CaseSpec { name: "call_yield_non_carrier_unknown_call_urgent_notice", requires: &[], checks: "a different carrier cannot yield the call" },
    CaseSpec { name: crate::held_release::ACCEPTED, requires: HELD_RELEASE, checks: "an accepted release records exactly one terminal late entry, kind result, with no held member, within five seconds" },
    CaseSpec { name: crate::held_release::AFTER_RESTART_YIELD, requires: RESTART_HELD_RELEASE, checks: "a call held after accepting a runner_restart yield can still be released by person_message" },
    CaseSpec { name: crate::held_release::REPEAT, requires: HELD_RELEASE, checks: "a second release of the same held call answers unknown_call and adds no entry" },
    CaseSpec { name: crate::held_release::SETTLED_FIRST, requires: HELD_RELEASE, checks: "a release after the real result was recorded answers unknown_call and that result stays the one terminal entry" },
    CaseSpec { name: crate::held_release::RUNNER_RESTART, requires: HELD_RELEASE, checks: "a runner_restart yield for a held call answers unknown_call" },
    CaseSpec { name: crate::held_release::OTHER_SCOPE, requires: HELD_RELEASE, checks: "a release on a route under another scope answers unknown_call" },
    CaseSpec { name: crate::held_release::UNDECLARED, requires: HELD_RELEASE, checks: "a release on a route without held-release/v1 answers unknown_call" },
    CaseSpec { name: crate::held_release::WITHDRAW, requires: HELD_RELEASE, checks: "withdrawing a released call answers completed with the release result" },
    CaseSpec {
        name: "system_text_default_served",
        requires: &[Capability::SystemTextDefault],
        checks: "a provider declaring system-text-default/v1 serves valid default system text for an item without a preset, never a refusal",
    },
    CaseSpec { name: "user_commands_catalog", requires: &[], checks: "command declarations are valid, unique, and separate from reserved tools" },
    CaseSpec { name: "user_commands_reply", requires: &[Capability::UserCommands], checks: "a listed command replies within five seconds with bounded person-only text" },
    CaseSpec { name: "user_commands_repeat", requires: &[Capability::UserCommands], checks: "the same call key returns the identical stored reply" },
    CaseSpec { name: "user_commands_codemode_refused", requires: &[Capability::UserCommands], checks: "a session scope with run_id refuses user_command_not_admitted" },
    CaseSpec { name: "user_commands_flow_refused", requires: &[Capability::UserCommands], checks: "a session scope with flow_id refuses user_command_not_admitted" },
    CaseSpec { name: "user_commands_accepted_late", requires: &[Capability::UserCommands], checks: "accepted requires late_results, ordered progress and a terminal UserCommandReply result" },
    CaseSpec {
        name: "role_describe_shape",
        requires: &[],
        checks: "role.describe lists a tool-provider/v1 major with every required op, carries no tool list, and lists tool.withdraw or the late_results ops when the subject declares held_calls or late_results",
    },
    CaseSpec {
        name: "role_describe_cacheable",
        requires: &[],
        checks: "two role.describe answers from one module are identical",
    },
    CaseSpec {
        name: "tool_views_valid",
        requires: &[Capability::ToolViews],
        checks: "every view served for a current catalog pin has valid declared reads and any summary passes the writer's validation against its record schema",
    },
    CaseSpec {
        name: "catalog_schemas_flat",
        requires: &[],
        checks: "every catalog tool has a schema_digest, a flat input_schema and only defined or namespaced capability tags, no role op is listed as a tool, and the quick call's tool is listed",
    },
    CaseSpec {
        name: "catalog_schemas_portable",
        requires: &[],
        checks: "no catalog tool's input_schema has a lint_input_schema finding: every property, nested ones included, declares a type unless it is an anyOf, oneOf or allOf combinator or a $ref",
    },
    CaseSpec {
        name: "catalog_reply_valid",
        requires: &[],
        checks: "every catalog tool's optional reply metadata passes check_reply, with a bounded max_ms, positive bounded hold times and a declared numeric hold argument",
    },
    CaseSpec {
        name: "catalog_modes_valid",
        requires: &[],
        checks: "every catalog tool's optional modes passes check_modes: nonempty, unique, and containing only known modes",
    },
    CaseSpec {
        name: "catalog_emits_events_boolean",
        requires: &[],
        checks: "every catalog tool that carries emits_events declares a JSON boolean, not null or another type; the promise a false makes cannot be checked from outside the provider",
    },
    CaseSpec {
        name: "catalog_notice_templates",
        requires: &[],
        checks: "a session-notices/v1 provider accepts notice_templates: true with a present list within provider bounds, an unasked answer omits it, and a non-declarer refuses the flag as invalid_request naming notice_templates; no slot validation, plan composition or runner behavior is checked",
    },
    CaseSpec {
        name: "fork_calls_honour_marker",
        requires: &[],
        checks: "every read_only tool has a fork probe; calls change no observable state or approval activity and malformed fork_id is refused",
    },
    CaseSpec {
        name: "call_mode_matches_catalog",
        requires: &[CallModes],
        checks: "the restricted probe is refused on a route with a known bind mode its catalog entry does not list, and served on a route with a listed mode",
    },
    CaseSpec {
        name: "catalog_schema_digest_stable",
        requires: &[],
        checks: "two tool.catalog answers carry the same generation, catalog_digest and tools with the same semantics, and each schema_digest is the digest of its input_schema's structure",
    },
    CaseSpec {
        name: "catalog_digest_only",
        requires: &[],
        checks: "a digest_only answer carries the full answer's generation and catalog_digest, and no tools",
    },
    CaseSpec {
        name: "catalog_unknown_preset_refused",
        requires: &[],
        checks: "a tool.catalog request naming a preset the provider does not define is refused as invalid_request {field: \"preset\"}, never answered with a guessed variant",
    },
    CaseSpec {
        name: "catalog_listed_presets_served",
        requires: &[Capability::Presets],
        checks: "when the preset-less catalog answer lists presets, the list passes check_presets and tool.catalog answers each listed preset, without a presets list of its own, rather than refusing it",
    },
    CaseSpec {
        name: "catalog_model_malformed_refused",
        requires: &[CatalogModel],
        checks: "a provider advertising tool-catalog-model/v1 refuses each malformed model selector as invalid_request naming params.model",
    },
    CaseSpec {
        name: "catalog_tools_narrowed",
        requires: &[Capability::CatalogTools],
        checks: "the ordinary catalog's last tool, then its last and first tools requested in reverse order, are returned unchanged in provider order with no other tools",
    },
    CaseSpec {
        name: "catalog_tools_refused",
        requires: &[Capability::CatalogTools],
        checks: "each malformed params.tools list and a list naming an unserved tool are refused as invalid_request naming the vector's field",
    },
    CaseSpec {
        name: "catalog_removed",
        requires: &[Capability::CatalogRemoved],
        checks: "removed notices are opt-in, valid, disjoint from served names and outside the catalog identity; malformed requests name params.removed",
    },
    CaseSpec {
        name: "catalog_direct_narrowed",
        requires: &[Capability::CatalogDirect],
        checks: "params.direct returns exactly the named tools in provider order, or no tools for an empty list",
    },
    CaseSpec {
        name: "catalog_direct_refused",
        requires: &[Capability::CatalogDirect],
        checks: "each invalid params.direct request is refused as invalid_request naming the vector's field",
    },
    CaseSpec {
        name: "catalog_text_override_applied",
        requires: &[Capability::CatalogTextOverride],
        checks: "a configured override is identified by name and file digest, and has a distinct catalog digest even on digest-only reads",
    },
    CaseSpec {
        name: "catalog_text_override_refused",
        requires: &[Capability::CatalogTextOverride],
        checks: "an unconfigured params.text_override name is refused with the vector's code, field, and reason",
    },
    CaseSpec {
        name: "system_text_digests_match_text",
        requires: &[SystemText],
        checks: "a catalog requested with system_text includes text, item_digest equal to SHA-256 of its exact UTF-8 bytes, both digests as 64 lowercase hex characters, and sorted, deduplicated tool_names",
    },
    CaseSpec {
        name: "system_text_preflight_digest_stable",
        requires: &[SystemText],
        checks: "two identical full catalog requests with system_text carry the same item_digest and the same provider-defined preflight_digest",
    },
    CaseSpec {
        name: "system_text_preset_optional_served",
        requires: &[SystemText, SystemTextOptionalPreset],
        checks: "a system_text item without a preset, in a catalog request without a preset, is answered, not refused, with a well-formed system-text item whose item_digest a repeat request returns again, and whose text and item_digest equal the subject's named default preset's, when it names one",
    },
    CaseSpec { name: "system_text_facts_accepted", requires: &[SystemText, Capability::SystemTextFacts], checks: "a declaring provider accepts valid plan-carried facts" },
    CaseSpec { name: "system_text_facts_malformed_refused", requires: &[SystemText, Capability::SystemTextFacts], checks: "malformed facts are refused rather than ignored or normalized" },
    CaseSpec { name: "system_text_facts_legacy_omitted", requires: &[SystemText], checks: "requests to a non-declaring provider omit facts" },
    CaseSpec {
        name: "catalog_disabled_tool_absent",
        requires: &[DisableTool],
        checks: "a tool disabled by its exact name is absent from tool.catalog",
    },
    CaseSpec {
        name: "call_disabled_tool_refused_by_name",
        requires: &[DisableTool],
        checks: "a call to the disabled tool is refused as tool_disabled {tool}",
    },
    CaseSpec {
        name: "terminal_frame_on_success",
        requires: &[],
        checks: "a successful call gets exactly one terminal frame, not an error",
    },
    CaseSpec {
        name: "call_step_accepted",
        requires: &[],
        checks: "the quick call succeeds with the same answer when it carries a well-formed step",
    },
    CaseSpec {
        name: "tool_result_v1_valid",
        requires: &[ToolResultV1],
        checks: "each declared tool-result/v1 tool is listed on both routes and returns a valid tool-result/v1 body under 3 MiB to a route whose consumer declares support",
    },
    CaseSpec {
        name: "tool_result_legacy_route_unchanged",
        requires: &[ToolResultV1, LegacyReply],
        checks: "each declared tool-result/v1 tool returns exactly the subject's legacy_reply body to a route without the consumer declaration; the reply's shape does not determine its format",
    },
    CaseSpec {
        name: "tool_result_held_reply_route_gating",
        requires: &[HeldReplyV1, HeldCalls, LateResults, ScopeStamp, CallKey, ToolResultV1, ApprovalExecution],
        checks: "a provider advertising late_results sends a valid held reply only on routes declaring both held-reply/v1 and tool-result/v1, then delivers the approved call's answer through late_results",
    },
    CaseSpec {
        name: "terminal_frame_on_refusal",
        requires: &[],
        checks: "a call to a tool the provider does not serve gets exactly one terminal frame, an unknown_tool error",
    },
    CaseSpec {
        name: "terminal_frame_on_cancel",
        requires: &[Cancellation],
        checks: "a cancelled call gets exactly one terminal frame",
    },
    CaseSpec {
        name: "call_key_malformed_refused",
        requires: &[CallKey],
        checks: "every invalid call_key vector is refused as invalid_request {field: \"call_key\"}",
    },
    CaseSpec {
        name: "call_key_well_formed_accepted",
        requires: &[CallKey],
        checks: "every valid call_key vector is accepted",
    },
    CaseSpec {
        name: "schema_pin_current_accepted",
        requires: &[SchemaPin],
        checks: "a call pinned to its tool's current catalog pin is accepted",
    },
    CaseSpec {
        name: "schema_pin_malformed_refused",
        requires: &[SchemaPin],
        checks: "every refused schema-pin vector, and a pin naming another tool, is refused as invalid_request {field: \"schema_pin\"}",
    },
    CaseSpec {
        name: "tool_versions_older_minor_accepted",
        requires: &[ToolVersions],
        checks: "a same-major tp2 with an older structural digest (the current digest for an initial version) admits valid arguments",
    },
    CaseSpec {
        name: "tool_versions_newer_minor_argument_refused",
        requires: &[ToolVersions],
        checks: "a same-major tp2 with a newer structural digest gets an argument refusal for a newer-only argument",
    },
    CaseSpec {
        name: "tool_versions_different_major_refused",
        requires: &[ToolVersions],
        checks: "a different major is refused as tool_major_changed with the exact tool and pins",
    },
    CaseSpec {
        name: "tool_versions_malformed_pin_refused",
        requires: &[ToolVersions],
        checks: "malformed tp2 is refused as invalid_request naming schema_pin",
    },
    CaseSpec {
        name: "tool_versions_shipped_tp1_admitted",
        requires: &[ToolVersions],
        checks: "a historical tp1 mapped to the same major is admitted despite its older digest; an initial version admits a shipped tp1 with the current digest, or passes if none shipped",
    },
    CaseSpec {
        name: "withdraw_unknown_call",
        requires: WITHDRAW,
        checks: "withdrawing a key the provider never held answers unknown_call, never a refusal",
    },
    CaseSpec {
        name: "withdraw_answer_identical_on_repeat_and_owner",
        requires: WITHDRAW,
        checks: "a held call's carrier gets withdrawn, the same bytes on repeat and for the owner naming the carrier, and the action never runs",
    },
    CaseSpec {
        name: "withdraw_owner_as_carrier_needs_no_carrier",
        requires: WITHDRAW,
        checks: "the scope's owner withdrawing a call it raised itself, without arguments.carrier, is treated as the carrier and gets withdrawn",
    },
    CaseSpec {
        name: "withdraw_owner_without_carrier_refused",
        requires: WITHDRAW,
        checks: "the scope's owner withdrawing another carrier's call without arguments.carrier gets the route error withdraw_carrier_required",
    },
    CaseSpec {
        name: "withdraw_carrier_naming_other_carrier_refused",
        requires: WITHDRAW,
        checks: "a carrier naming a different carrier gets the route error withdraw_carrier_mismatch",
    },
    CaseSpec {
        name: "withdraw_scope_mismatch_refused",
        requires: WITHDRAW,
        checks: "arguments.scope differing from the route's stamp gets the route error withdraw_scope_mismatch",
    },
    CaseSpec {
        name: "withdraw_top_level_call_key_refused",
        requires: WITHDRAW,
        checks: "a tool.withdraw request with its own top-level call_key is refused as invalid_request {field: \"call_key\"}",
    },
    CaseSpec {
        name: "withdraw_malformed_target_key_refused",
        requires: WITHDRAW,
        checks: "a malformed arguments.call_key is refused as invalid_request {field: \"arguments.call_key\"}",
    },
    CaseSpec {
        name: "withdraw_under_a_later_epoch",
        requires: LATER_EPOCH,
        checks: "the carrier withdraws its held call on a route under a later epoch of the call's own scope",
    },
    CaseSpec {
        name: "withdraw_under_an_earlier_epoch_refused",
        requires: LATER_EPOCH,
        checks: "a call held under one epoch, withdrawn on a route under an earlier one, gets the route error withdraw_not_permitted",
    },
    CaseSpec {
        name: "withdraw_not_permitted_is_route_error",
        requires: WITHDRAW,
        checks: "the carrier withdrawing its call from a route under another scope gets the route error withdraw_not_permitted",
    },
    CaseSpec {
        name: "late_results_cursor_round_trip",
        requires: LATE,
        checks: "the custodian reads a settled call's result entry from null, and reading on from the returned cursor yields nothing already read, identically twice",
    },
    CaseSpec {
        name: "late_results_ack",
        requires: LATE,
        checks: "after late_results.ack through a cursor, a read from null no longer returns the acked entry",
    },
    CaseSpec {
        name: "late_results_incarnation_change_refused",
        requires: &[LateResults, ScopeStamp],
        checks: "the catalog declares late_results, and a cursor from another incarnation or past the log is refused as cursor_incarnation_changed",
    },
    CaseSpec {
        name: "crash_after_prepared_not_started",
        requires: CRASH,
        checks: "killed at Prepared and restarted, the provider never runs the call, reports a not_started late result for it, and its withdraw answer guarantees it never runs",
    },
    CaseSpec {
        name: "crash_after_authorized_not_started",
        requires: CRASH,
        checks: "killed at Authorized, before DispatchStarted, and restarted, the provider never runs the call, reports a not_started late result for it, and its withdraw answer guarantees it never runs",
    },
];
/// How one case ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaseOutcome {
    /// The case checks an optional promise the provider does not make, such
    /// as a manifest capability it does not declare, so it does not apply and
    /// does not count against the provider. Compare [`Self::Skipped`], where
    /// the subject cannot supply what the case needs to run.
    Inapplicable {
        reason: String,
    },
    Passed,
    Failed {
        reason: String,
    },
    /// Not run: the subject does not declare these capabilities.
    Skipped {
        missing: Vec<Capability>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaseReport {
    pub case: &'static str,
    pub requires: Vec<Capability>,
    pub outcome: CaseOutcome,
}

/// The run's overall result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuiteVerdict {
    /// Every case ran and passed, and at least one kill ended a real process.
    Passed,
    /// Nothing failed, but the subject does not declare every capability, so
    /// the cases requiring `skipped` were not run. The provider conforms for
    /// the capabilities it declares, and for no others. Never a plain pass.
    ConformingForDeclaredCapabilities {
        skipped: Vec<Capability>,
    },
    Failed {
        reasons: Vec<String>,
    },
}

/// Everything a run found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteReport {
    pub cases: Vec<CaseReport>,
    /// Every kill the run made, with the mechanism the harness reported.
    pub kills: Vec<KillReport>,
    pub verdict: SuiteVerdict,
}

impl SuiteReport {
    pub fn outcome(&self, case: &str) -> Option<&CaseOutcome> {
        self.cases
            .iter()
            .find(|report| report.case == case)
            .map(|report| &report.outcome)
    }

    /// A human-readable summary, one line per case, for a CI log.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for case in &self.cases {
            let requires: Vec<&str> = case.requires.iter().map(|c| c.name()).collect();
            let line = match &case.outcome {
                CaseOutcome::Passed => format!("PASS {}", case.case),
                CaseOutcome::Inapplicable { reason } => {
                    format!("N/A {}: {reason}", case.case)
                }
                CaseOutcome::Failed { reason } => format!("FAIL {}: {reason}", case.case),
                CaseOutcome::Skipped { missing } => {
                    let missing: Vec<&str> = missing.iter().map(|c| c.name()).collect();
                    format!(
                        "SKIP {} (requires {}; missing {})",
                        case.case,
                        requires.join(", "),
                        missing.join(", ")
                    )
                }
            };
            out.push_str(&line);
            out.push('\n');
        }
        for kill in &self.kills {
            out.push_str(&format!("KILL at {} by {}\n", kill.point, kill.mechanism));
        }
        out.push_str(&format!("VERDICT {:?}\n", self.verdict));
        out
    }
}
