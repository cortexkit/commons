//! What a provider under test supplies beyond its harness.

use std::{collections::BTreeSet, path::Path};

use async_trait::async_trait;
use cortexkit_role_harness::{Harness, HarnessError, RouteStamp};
use cortexkit_role_tool_provider::{catalog::ToolVersion, scope::ScopeIdentity, CallMode};
use serde_json::Value;

/// A capability a conformance case requires of the provider or its harness.
/// A case whose requirement the subject does not declare is reported as
/// skipped with the missing names, never as passed.
/// Additional capabilities may be added; consumers keep a wildcard match arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Capability {
    /// The suite infers this capability from the live catalog, not the adapter.
    UserCommands,
    /// The harness can open routes under a scope stamp, as distinct
    /// principals (a carrier, a second carrier and the scope's owner), and
    /// under a second scope of the same owner. See
    /// [`ToolProviderSubject::scoped_principals`].
    ScopeStamp,
    /// The provider decodes the top-level `call_key` and refuses a malformed
    /// one.
    CallKey,
    /// The provider decodes the top-level `schema_pin` and checks it against
    /// its catalog.
    SchemaPin,
    /// At least one live catalog tool publishes a semantic version.
    ToolVersions,
    /// The provider holds calls past its reply and serves `tool.withdraw`.
    /// See [`ToolProviderSubject::held_call`].
    HeldCalls,
    /// The harness spawns the provider with one tool disabled by its exact
    /// name. See [`ToolProviderSubject::disabled_tool`].
    DisableTool,
    /// The provider has a call that runs long enough to be cancelled. See
    /// [`ToolProviderSubject::slow_call`].
    Cancellation,
    /// The provider persists an approval-gated call's Prepared and Authorized
    /// states, and its harness can kill at both. See
    /// [`ToolProviderSubject::approve`].
    ApprovalExecution,
    /// The provider declares the `late_results` session capability and
    /// serves `late_results` and `late_results.ack`.
    LateResults,
    /// The provider opts into reply custody and supplies real lifecycle probes.
    ReplyCustody,
    /// Supplies Pure-tool probes in addition to the core custody fixture.
    ReplyCustodyPure,
    /// Supplies held-call probes for custody, independently of approval APIs.
    ReplyCustodyHeld,
    /// Supplies a call refused after dispatch, with a pinned error body.
    ReplyCustodyRefusal,
    /// Can change the live execution mode while a non-Pure call is running.
    ReplyCustodyCatalogChange,
    /// The provider serves system text alongside its catalog. See
    /// [`ToolProviderSubject::system_text_catalog_arguments`].
    SystemText,
    /// The module manifest declares `system-text-facts/v1`. Supplied by the
    /// adapter because the provider route does not expose the module catalog.
    SystemTextFacts,
    /// The harness can open real routes with known bind modes, and the
    /// subject supplies a restricted tool probe. Omit this when no tool
    /// excludes a known mode; the mode case is then skipped, never passed.
    /// See [`ToolProviderSubject::call_mode_probe`] and
    /// [`ToolProviderSubject::route_with_mode`].
    CallModes,
    /// At least one catalog tool declares `result_format: "tool-result/v1"`.
    /// Inferred by the runner, not an opt-out subject flag.
    ToolResultV1,
    /// The subject supplies the provider's legacy body for each
    /// `tool_result_v1_calls` probe. See [`ToolProviderSubject::legacy_reply`].
    LegacyReply,
    /// The provider and harness can exercise a `tool-result/v1` call that sends
    /// a held reply when both consumer capabilities are declared.
    /// See [`ToolProviderSubject::held_reply_call`].
    HeldReplyV1,
    /// Source-compatibility name for the removed catalog filter. No
    /// conformance case infers or requires this capability.
    CatalogCapabilityFilter,
    /// The provider advertises `tool-catalog-model/v1` in `role.describe`.
    /// Inferred from the live answer, not a subject flag.
    CatalogModel,
    /// The provider advertises `tool-catalog-tools/v1` in `role.describe`.
    /// Inferred from the live answer, not a subject flag.
    CatalogTools,
    /// The provider advertises `tool-catalog-removed/v1` in its live `role.describe`.
    CatalogRemoved,
    /// The provider advertises `tool-catalog-direct/v1` in `role.describe`.
    /// Inferred from the live answer, not a subject flag.
    CatalogDirect,
    /// The provider advertises `tool-catalog-text-override/v1` in `role.describe`.
    /// Inferred from the live answer, not a subject flag.
    CatalogTextOverride,
    /// The provider's catalog answer to a request without a preset lists the
    /// presets it serves. Inferred from the live catalog, not a subject flag.
    Presets,
    /// The provider reads `system_text.preset` as optional and answers a
    /// system-text item without one with its default text. Declared by the
    /// subject, so a provider on an older release skips the case rather than
    /// failing it. See [`ToolProviderSubject::system_text_default_preset`].
    SystemTextOptionalPreset,
    /// The module manifest declares `system-text-default/v1` in
    /// `capabilities.provides`. The adapter supplies this fact because the
    /// provider route does not expose the daemon's module catalog.
    SystemTextDefault,
    /// Inferred from the exact session-notices/v1 token in live role.describe.
    SessionNotices,
    /// The module manifest declares `held-release/v1` in `capabilities.provides`.
    /// The adapter supplies this fact for the restart-yielded held-release case.
    HeldReleaseV1,
    /// The provider advertises `tool-views/v1` in its live `role.describe`.
    ToolViews,
    /// The harness can stamp routes with [`ScopedPrincipals::scope`] and with
    /// its next epoch, for the cases of a scope whose epoch rose while a call
    /// was held.
    LaterEpoch,
}

impl Capability {
    /// The `requires` tag the report prints.
    pub fn name(self) -> &'static str {
        match self {
            Self::UserCommands => "user_commands",
            Self::ScopeStamp => "scope_stamp",
            Self::CallKey => "call_key",
            Self::SchemaPin => "schema_pin",
            Self::ToolVersions => "tool_versions",
            Self::HeldCalls => "held_calls",
            Self::DisableTool => "disable_tool",
            Self::Cancellation => "cancellation",
            Self::ApprovalExecution => "approval_execution",
            Self::LateResults => "late_results",
            Self::ReplyCustody => "reply_custody",
            Self::ReplyCustodyPure => "reply_custody_pure_fixture",
            Self::ReplyCustodyHeld => "reply_custody_held_fixture",
            Self::ReplyCustodyRefusal => "reply_custody_refusal_fixture",
            Self::ReplyCustodyCatalogChange => "reply_custody_catalog_change_fixture",
            Self::SystemText => "system_text",
            Self::SystemTextFacts => cortexkit_role_tool_provider::SYSTEM_TEXT_FACTS_V1,
            Self::CallModes => "call_modes",
            Self::ToolResultV1 => "tool-result/v1",
            Self::LegacyReply => "legacy_reply",
            Self::HeldReplyV1 => "held-reply/v1",
            Self::CatalogCapabilityFilter => "tool-catalog-capability-filter/v1",
            Self::CatalogModel => cortexkit_role_tool_provider::CATALOG_MODEL,
            Self::CatalogTools => cortexkit_role_tool_provider::CATALOG_TOOLS,
            Self::CatalogRemoved => cortexkit_role_tool_provider::CATALOG_REMOVED,
            Self::CatalogDirect => cortexkit_role_tool_provider::CATALOG_DIRECT,
            Self::CatalogTextOverride => cortexkit_role_tool_provider::CATALOG_TEXT_OVERRIDE,
            Self::Presets => "presets",
            Self::SystemTextOptionalPreset => "system_text_optional_preset",
            Self::SystemTextDefault => cortexkit_role_tool_provider::SYSTEM_TEXT_DEFAULT,
            Self::SessionNotices => cortexkit_role_tool_provider::SESSION_NOTICES_V1,
            Self::HeldReleaseV1 => cortexkit_role_tool_provider::HELD_RELEASE_V1,
            Self::ToolViews => cortexkit_role_tool_provider::TOOL_VIEWS_CAPABILITY,
            Self::LaterEpoch => "later_epoch",
        }
    }
}

/// The identities the withdraw, late-result and crash cases open routes as.
/// Scoped routes are under `scope` unless a case says otherwise; the scope's
/// owner is `scope.owner`, but the custodian of a call's late results is its
/// carrier. Supply distinct principals so the cases can detect owner delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPrincipals {
    pub scope: ScopeIdentity,
    /// The principal that raises the held calls, for example `reserved:broca`.
    pub carrier: String,
    /// Another principal that may carry calls under the scope.
    pub other_carrier: String,
    /// A second scope of the same owner, which the harness can also stamp
    /// routes with. A call held under `scope` is not withdrawable from it, so
    /// its ref differs, not only its epoch.
    pub other_scope: ScopeIdentity,
}

impl ScopedPrincipals {
    /// A route stamp for `principal` under `scope`.
    pub fn stamp(&self, principal: &str) -> RouteStamp {
        stamp_under(principal, &self.scope)
    }

    /// A route stamp for `principal` under the next epoch of `scope`.
    pub fn stamp_at_the_next_epoch(&self, principal: &str) -> RouteStamp {
        let mut scope = self.scope.clone();
        scope.scope_epoch += 1;
        stamp_under(principal, &scope)
    }

    /// A route stamp for `principal` under `other_scope`.
    pub fn stamp_in_other_scope(&self, principal: &str) -> RouteStamp {
        stamp_under(principal, &self.other_scope)
    }
}

fn stamp_under(principal: &str, scope: &ScopeIdentity) -> RouteStamp {
    RouteStamp {
        principal: principal.to_owned(),
        scope: Some(cortexkit_role_harness::ScopeStamp {
            owner: scope.owner.clone(),
            scope_ref: scope.scope_ref.clone(),
            scope_epoch: scope.scope_epoch,
        }),
    }
}

/// A tool call as `(tool name, arguments)`.
pub type CallSpec = (String, Value);

/// The route's user-command scope, independent of its call-mode declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserCommandScope {
    Session,
    Codemode,
    Flow,
}

/// A prompt, successful tool call and a known mode its catalog entry does
/// not list. The suite chooses a served mode from that same entry.
#[derive(Clone, Debug, PartialEq)]
pub struct CallModeProbe {
    pub call: CallSpec,
    pub unlisted_mode: CallMode,
}

/// A configured text override and an unconfigured name for the catalog cases.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogTextOverrideProbe {
    /// The name the test configures in the provider's operator settings.
    pub configured_name: String,
    /// SHA-256 of the installed file's exact bytes, written as 64 lowercase hex characters.
    pub expected_digest: String,
    /// A valid override name that is not configured in the test provider.
    pub unknown_name: String,
}

impl CatalogTextOverrideProbe {
    /// Supply the configured name, its file digest, and an unconfigured name.
    pub fn new(
        configured_name: impl Into<String>,
        expected_digest: impl Into<String>,
        unknown_name: impl Into<String>,
    ) -> Self {
        Self {
            configured_name: configured_name.into(),
            expected_digest: expected_digest.into(),
            unknown_name: unknown_name.into(),
        }
    }
}

/// The schema and safe call sent by another minor in the same major.
#[derive(Clone, Debug, PartialEq)]
pub struct MinorVersionProbe {
    pub version: ToolVersion,
    pub input_schema: Value,
    pub arguments: Value,
}

/// Version history for one tool in the live catalog. Both minor probes must
/// have schemas structurally different from the live version's schema.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolVersionFixture {
    pub tool: String,
    pub older: MinorVersionProbe,
    /// Supplies an argument declared only by the newer schema.
    pub newer: MinorVersionProbe,
    /// Shipped `tp1` pin mapped to `older.version`, with its exact old digest.
    pub shipped_tp1: String,
    /// The code this provider uses for arguments that fail its schema: the
    /// ERROR frame's code, or the `errorCode` of a tool result marked
    /// `isError` when the provider refuses that way.
    pub argument_refusal_code: String,
}

/// Probes for a live tool at `MAJOR.0.0` with no earlier release in the same major.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct InitialToolVersionFixture {
    pub tool: String,
    /// Safe arguments that validate against the current schema.
    pub arguments: Value,
    /// Supplies an argument declared only by the newer schema.
    pub newer: MinorVersionProbe,
    /// A pin the provider shipped for this tool, with the current schema's
    /// exact digest. Use `None` if the provider never shipped a `tp1` for it.
    pub shipped_tp1: Option<String>,
    /// See [`ToolVersionFixture::argument_refusal_code`].
    pub argument_refusal_code: String,
}

impl InitialToolVersionFixture {
    pub fn new(
        tool: impl Into<String>,
        arguments: Value,
        newer: MinorVersionProbe,
        shipped_tp1: Option<String>,
        argument_refusal_code: impl Into<String>,
    ) -> Self {
        Self {
            tool: tool.into(),
            arguments,
            newer,
            shipped_tp1,
            argument_refusal_code: argument_refusal_code.into(),
        }
    }
}

/// A live tool provider under test: its harness plus the few facts the
/// runner cannot know about it. Every call the runner makes still goes over
/// the harness's real route; nothing here answers on the module's behalf.
#[async_trait]
pub trait ToolProviderSubject: Harness {
    /// A fresh instance for this custody scenario, under an unused state root.
    /// Required only when declaring ReplyCustody. Calls and log reads must use
    /// real routes; lifecycle controls must not synthesize their outcomes.
    async fn reply_custody_fixture(
        &self,
        _state_root: &Path,
        _scenario: crate::ReplyCustodyScenario,
    ) -> Result<crate::ReplyCustodyFixture<Self::Route>, HarnessError>
    where
        Self::Route: crate::ToolRoute,
    {
        Err(HarnessError::new(
            "no reply-custody lifecycle fixture supplied",
        ))
    }

    /// Seed fresh live work in two sessions. The alternate-principal route
    /// binds the primary harness/session pair under another attested principal.
    /// Supplied fixtures require a manifest declaring `stop-session/v1`.
    async fn stop_session_fixture(
        &self,
        _handle: &Self::Handle,
    ) -> Result<Option<crate::StopSessionFixture<Self::Route>>, HarnessError> {
        Ok(None)
    }
    /// Independently inspect provider-owned work, not the stop reply.
    async fn stop_session_work_running(
        &self,
        _handle: &Self::Handle,
        _id: &str,
    ) -> Result<bool, HarnessError> {
        Err(HarnessError::new("no stop-session work observation"))
    }
    /// A waiting call for the call-yield cases, or no fixture. `tagged` selects
    /// a tool whose catalog does or does not carry `call.yield/v1`. Supplying
    /// either fixture promises the manifest provides `call-yield/v1`.
    fn call_yield_call(&self, _tagged: bool) -> Option<CallSpec> {
        None
    }

    /// Observe the real incoming call before sending `tool.yield` on its route.
    async fn await_yield_call(&self, _call_key: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new("no call-yield provider observation hook"))
    }

    /// A call whose first reply is a held reply (without `held.yielded`) that
    /// the provider can release under `held-release/v1`, or no fixture. Each
    /// call must be a fresh hold with work that keeps running. Supplying it
    /// promises the manifest provides both `call-yield/v1` and
    /// `held-release/v1`, and that the routes this adapter opens let the
    /// provider deliver its own notice to the session, the condition for
    /// accepting a release. The held-release cases open their routes with
    /// [`Self::route_with_consumer_capabilities`] under the scoped carrier.
    fn held_release_call(&self) -> Option<CallSpec> {
        None
    }

    /// Let the real work of the held-release call sent with `call_key` finish,
    /// and resolve once its terminal late entry is durably recorded. Required
    /// with [`Self::held_release_call`]; used by the case that releases a call
    /// after its real result was written.
    async fn settle_held_release_call(
        &self,
        _handle: &Self::Handle,
        _call_key: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("no held-release settlement hook"))
    }
    /// Open a real session scope; codemode adds `run_id`, flow adds `flow_id`.
    /// The adapter must stamp these fields on the bind, not in the call body.
    async fn user_command_route(
        &self,
        _handle: &Self::Handle,
        _scope: UserCommandScope,
    ) -> Result<Self::Route, HarnessError> {
        Err(HarnessError::new("no user-command scope adapter supplied"))
    }

    /// A safe input for the listed command. Returning an empty input is valid;
    /// a usage reply still exercises the first-reply and repeat rules.
    fn user_command_input(&self, _command: &str) -> String {
        String::new()
    }
    /// The capabilities this provider and harness declare. Cases requiring
    /// anything missing are skipped, with the reason.
    fn capabilities(&self) -> BTreeSet<Capability>;

    /// The stamp for the cases that need no scope: `role.describe`,
    /// `tool.catalog` and plain calls.
    fn plain_stamp(&self) -> RouteStamp;

    /// Open a real route whose bind declares the supplied consumer
    /// capabilities. The adapter must put this list on `route.open` exactly
    /// as provided; it must not infer the declaration from a call body.
    /// Required when the catalog declares a `tool-result/v1` tool.
    async fn route_with_consumer_capabilities(
        &self,
        _handle: &Self::Handle,
        _stamp: &RouteStamp,
        _consumer_capabilities: &[String],
    ) -> Result<Self::Route, HarnessError> {
        Err(HarnessError::new(
            "no consumer-capability route adapter supplied",
        ))
    }

    /// The identities for the scoped cases. Required by
    /// [`Capability::ScopeStamp`].
    fn scoped_principals(&self) -> Option<ScopedPrincipals>;

    /// The arguments of the `tool.catalog` request: the plan item's params
    /// this provider serves and, optionally, a preset it defines. Its catalog
    /// must be non-empty. The `catalog_unknown_preset_refused` case sends these
    /// arguments with the
    /// preset replaced by one no provider defines, and expects a refusal.
    /// The `catalog_listed_presets_served` case sends them without the
    /// preset to read the provider's `presets` list, then once per listed
    /// preset.
    fn catalog_arguments(&self) -> Value;

    /// Install an override file when setting up the test provider, configure
    /// its name in the provider's operator settings, and return the name and
    /// file digest here along with a valid unconfigured name. If the live
    /// provider advertises [`Capability::CatalogTextOverride`], both text
    /// override cases fail when this hook returns `None`.
    fn catalog_text_override_probe(&self) -> Option<CatalogTextOverrideProbe> {
        None
    }

    /// The arguments of a full `tool.catalog` request for system text, including
    /// `system_text: {preset, params}` with a preset this provider defines.
    /// Do not set `digest_only: true`: these cases need the full answer's text
    /// and digests. The `system_text_preset_optional_served` case sends them
    /// with both the top-level and the item's `preset` removed. Required by
    /// [`Capability::SystemText`]; the default keeps existing subjects opt-in.
    fn system_text_catalog_arguments(&self) -> Option<Value> {
        None
    }

    /// The system-text preset whose text this provider serves when a
    /// system-text item omits `preset`. When this names one, the
    /// `system_text_preset_optional_served` case requires the preset-less
    /// answer's `text` and `item_digest` to equal that preset's. Return `None`
    /// when the default text is not a named preset: the case then checks only
    /// that the preset-less request is answered with a well-formed item and
    /// that a repeat gives the same `item_digest`, so it cannot tell whether
    /// the text is really the default. Used only with
    /// [`Capability::SystemTextOptionalPreset`].
    fn system_text_default_preset(&self) -> Option<String> {
        None
    }

    /// A call that completes promptly and successfully. Its tool must be in
    /// the catalog. Use arguments safe to repeat and with a stable answer so
    /// the kit can compare replies to calls with and without `step`.
    fn quick_call(&self) -> CallSpec;

    /// Supply this or [`Self::initial_tool_version_fixture`] when a tool in the
    /// catalog publishes `version`. The runner sends the probes to the live
    /// route; the fixture only supplies history.
    fn tool_version_fixture(&self) -> Option<ToolVersionFixture> {
        None
    }

    /// Use instead of [`Self::tool_version_fixture`] for a first release in
    /// the tool's current major.
    fn initial_tool_version_fixture(&self) -> Option<InitialToolVersionFixture> {
        None
    }

    /// Safe prompt calls covering each tool marked `read_only`. The fixture's
    /// [`Self::plain_stamp`] must bind the probe to the head's own session
    /// route. Include arguments
    /// that would normally require consent when that tool has such an input.
    fn fork_calls(&self) -> Vec<CallSpec> {
        vec![self.quick_call()]
    }

    /// Capture observable application state and approval/consent activity,
    /// including the head and other sessions. Read native state independently
    /// of replies; exclude only derived caches, logs and delivery ledgers.
    async fn fork_observable_state(&self, _handle: &Self::Handle) -> Result<Value, HarnessError> {
        Err(HarnessError::new(
            "fork observable state is not implemented",
        ))
    }

    /// Prompt calls covering every tool that declares `tool-result/v1`. Multiple
    /// probes per tool may exercise success and tool-level error bodies.
    /// The default reuses `quick_call`; override when other tools opt in.
    /// Missing probes for a declared tool fail the case, rather than skip it.
    fn tool_result_v1_calls(&self) -> Vec<CallSpec> {
        vec![self.quick_call()]
    }

    /// The exact legacy reply body for this tool and these probe arguments on
    /// a route without the `tool-result/v1` consumer declaration. Prefer a
    /// pinned fixture or the legacy rendering code path; do not call the live
    /// provider again to obtain the expected body.
    ///
    /// Declare [`Capability::LegacyReply`] when supplying a body for every
    /// `tool_result_v1_calls` probe. Without that capability the legacy-route
    /// case is skipped by name, never passed. Declaring it but returning
    /// `None` for a probe fails the case by tool name.
    fn legacy_reply(&self, _tool: &str, _arguments: &Value) -> Option<Value> {
        None
    }

    /// A tool probe for both mode acceptance and refusal. Required by
    /// [`Capability::CallModes`]. If every tool lists all known modes, omit
    /// that capability or return `None`; either reports a skip rather than
    /// a vacuous pass.
    fn call_mode_probe(&self) -> Option<CallModeProbe> {
        None
    }

    /// Open a real route whose daemon-stamped bind mode is `mode`. Required by
    /// [`Capability::CallModes`]. The adapter must arrange the appropriate
    /// live scope (plain, run or flow); it must not put a caller-selected mode
    /// in a request body or bypass the daemon to invoke provider code.
    async fn route_with_mode(
        &self,
        _handle: &Self::Handle,
        _stamp: &RouteStamp,
        _mode: &CallMode,
    ) -> Result<Self::Route, HarnessError> {
        Err(HarnessError::new("no call-mode route adapter supplied"))
    }

    /// A call that keeps running until cancelled. Required by
    /// [`Capability::Cancellation`].
    fn slow_call(&self) -> Option<CallSpec>;

    /// The tool the harness disables, by its exact name, in every module it
    /// spawns. Required by [`Capability::DisableTool`].
    fn disabled_tool(&self) -> Option<String>;

    /// An approval-gated call the provider holds past its reply, whose action,
    /// if it ever runs, creates the file `marker`. Required by
    /// [`Capability::HeldCalls`]. The runner watches `marker` to prove the
    /// action never ran.
    fn held_call(&self, marker: &Path) -> Option<CallSpec>;

    /// A person-gated `tool-result/v1` call for the held-reply route-gating case.
    /// Required by [`Capability::HeldReplyV1`]. The default reuses `held_call`;
    /// override when that tool does not opt into `tool-result/v1`.
    fn held_reply_call(&self, marker: &Path) -> Option<CallSpec> {
        self.held_call(marker)
    }

    /// Resolve once the provider holds the call sent with `call_key`, that is,
    /// once the provider has filed the call's approval question.
    /// Implementations typically wait for that question to reach whatever
    /// stands in for the elicitation provider in their harness.
    async fn await_held(&self, call_key: &str) -> Result<(), HarnessError>;

    /// Answer "approve" to the question filed for `call_key`, through the same
    /// channel a real answer arrives on. Waits until the question exists.
    /// Required by [`Capability::ApprovalExecution`].
    async fn approve(&self, call_key: &str) -> Result<(), HarnessError>;

    /// Wait long enough that a provider that wrongly runs a held call (after
    /// a restart, or after a withdraw) would have created its marker.
    async fn settle(&self);
}
