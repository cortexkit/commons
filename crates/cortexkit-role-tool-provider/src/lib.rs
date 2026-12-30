//! Wire contract of the `tool-provider/v1` role.
//!
//! A tool provider is a module that serves tool definitions and executes
//! calls to them. It claims the role by listing [`PROVIDES`] in its manifest's
//! `capabilities.provides`, answers [`ops::ROLE_DESCRIBE`] and
//! [`ops::TOOL_CATALOG`], and executes calls to the tools its catalog names.
//! A provider that can hold a call past its own reply also serves
//! [`ops::TOOL_WITHDRAW`].
//!
//! `CONTRACT.md`, next to this crate's `Cargo.toml`, is the role document: it
//! lists every item this role pins and every item it leaves open. The types
//! here are the pinned wire shapes; where a shape is still open the type says
//! so and decodes leniently.
//!
//! Role ops travel as ordinary named requests on the provider's tool route,
//! `{name: <op>, arguments: {...}}`, like a tool call. They are never model
//! tools: a provider never lists them in its catalog.

#![forbid(unsafe_code)]

pub mod call;
pub mod call_yield;
pub mod capability;
pub mod catalog;
pub mod describe;
pub mod errors;
pub mod late_result_ready;
pub mod late_results;
pub mod points;
pub mod reply_custody;
pub mod result;
pub mod rich_ui;
pub mod schema_lint;
pub mod scope;
pub mod stop_session;
pub mod system_text_facts;
pub mod user_command;
#[cfg(any(test, feature = "test-vectors"))]
pub mod vectors;
pub mod views;
pub mod withdraw;

pub use late_result_ready::{
    late_result_ready_msg_id, late_result_ready_reader, LateResultReady, LATE_RESULT_READY_EVENT,
    LATE_RESULT_READY_VERSION,
};

/// The daemon's bind-mode vocabulary and the manifest capability promising
/// that a provider reads it on every bind.
pub use subc_protocol::call_mode::{CallMode, CALL_MODES_CAPABILITY};

/// The input-schema portability lint, re-exported so a provider's own gate
/// can call it without naming the module.
pub use schema_lint::{lint_input_schema, SchemaLint, SchemaLintKind};

/// The role name as `role.describe` reports it.
pub const ROLE: &str = "tool-provider";

/// The only major this crate defines.
pub const VERSION: &str = "v1";

/// The string a provider lists in its manifest's `capabilities.provides`.
pub const PROVIDES: &str = "tool-provider/v1";

/// The removed catalog capability-filter token.
#[deprecated(
    note = "the catalog capability filter was removed from the contract; this item goes at the next minor release"
)]
pub const CATALOG_CAPABILITY_FILTER: &str = "tool-catalog-capability-filter/v1";

/// The optional `role.describe` capability for accepting `params.model` on
/// ordinary catalog requests.
pub const CATALOG_MODEL: &str = "tool-catalog-model/v1";

/// The optional `role.describe` capability for accepting `params.tools` on
/// ordinary catalog requests.
pub const CATALOG_TOOLS: &str = "tool-catalog-tools/v1";

/// The optional `role.describe` capability for accepting
/// `params.tools_missing: "omit"` alongside `params.tools` on ordinary catalog
/// requests.
pub const CATALOG_TOOLS_OMIT: &str = "tool-catalog-tools-omit/v1";

/// The optional `role.describe` capability for accepting `params.removed` on
/// catalog requests.
pub const CATALOG_REMOVED: &str = "tool-catalog-removed/v1";

/// The optional `role.describe` capability for accepting `params.direct` on
/// ordinary catalog requests.
pub const CATALOG_DIRECT: &str = "tool-catalog-direct/v1";

/// The `role.describe` capability for accepting `params.text_override` on
/// catalog requests. Advertise it only while at least one override is configured.
pub const CATALOG_TEXT_OVERRIDE: &str = "tool-catalog-text-override/v1";

/// The `invalid_request` detail reason for a `params.text_override` value
/// that is malformed, names no configured override, or was sent without the
/// provider advertising [`CATALOG_TEXT_OVERRIDE`].
pub const UNKNOWN_OVERRIDE: &str = "unknown_override";

/// The `invalid_request` detail reason for a `params.text_override` name
/// whose configured override fails the provider's validation.
pub const OVERRIDE_INVALID: &str = "override_invalid";

/// Optional capability promising the `tool.views` operation.
pub const TOOL_VIEWS_CAPABILITY: &str = "tool-views/v1";

/// The manifest capability promising default text for a `system_text` item
/// without a preset. Consumers discover it through the daemon's catalog.
pub const SYSTEM_TEXT_DEFAULT: &str = "system-text-default/v1";

/// Manifest opt-in for plan-carried system-text rendering facts.
pub const SYSTEM_TEXT_FACTS_V1: &str = "system-text-facts/v1";

pub use system_text_facts::{
    SystemTextFacts, SystemTextHarness, SystemTextModel, SYSTEM_TEXT_FACTS_SCHEMA,
};

/// The route-bind capability a consumer declares when it decodes `tool-result/v1` results.
pub const TOOL_RESULT_V1_CAPABILITY: &str = "tool-result/v1";

/// The route-bind capability a consumer declares when it understands held replies.
pub const HELD_REPLY_V1: &str = "held-reply/v1";

/// Provider manifest and consumer bind opt-in for `tool.yield`.
/// Tools opt in separately with [`CALL_YIELD_TOOL_TAG`].
pub const CALL_YIELD_V1: &str = "call-yield/v1";

/// Provider manifest capability for notices about work started by a session's
/// own calls. Only completions may start a run; progress never does.
pub const SESSION_NOTICES_V1: &str = "session-notices/v1";

/// Per-tool catalog tag for a tool that can hand back a waiting call.
pub const CALL_YIELD_TOOL_TAG: &str = "call.yield/v1";

/// Per-tool catalog tag for a tool that opens the files in which a runner
/// saved a cut result. It opens only those of the session its route is bound
/// to; §11.3.1 of the `cortexkit-role-llm-runner` contract has the rules.
pub const OUTPUT_READ_TOOL_TAG: &str = "output.read/v1";

/// Provider manifest opt-in for stopping all work on a session's behalf.
pub const STOP_SESSION_V1: &str = "stop-session/v1";

/// Maximum delay from an accepted yield to the call's final frame. For an
/// accepted held release it bounds the provider's write of the release entry.
pub const CALL_YIELD_DEADLINE_MS: u64 = 5_000;

/// Provider manifest and consumer bind opt-in for releasing a held call with
/// `tool.yield` (§4.6.1). Declared beside [`CALL_YIELD_V1`]; see
/// [`consumer_reads_held_release_v1`] for the bind side.
pub const HELD_RELEASE_V1: &str = "held-release/v1";

/// Whether the bind declares all four capabilities a held release needs:
/// `held-release/v1`, `call-yield/v1`, `tool-result/v1` and `held-reply/v1`.
/// A `tool.yield` for a held call on any other route answers `unknown_call`.
pub fn consumer_reads_held_release_v1(consumer_capabilities: Option<&[String]>) -> bool {
    consumer_reads_call_yield_v1(consumer_capabilities)
        && consumer_capabilities.is_some_and(|capabilities| {
            capabilities
                .iter()
                .any(|capability| capability == HELD_RELEASE_V1)
        })
}

/// Whether the bind declares all three capabilities needed for call yielding.
pub fn consumer_reads_call_yield_v1(consumer_capabilities: Option<&[String]>) -> bool {
    consumer_reads_held_reply_v1(consumer_capabilities)
        && consumer_capabilities.is_some_and(|capabilities| {
            capabilities
                .iter()
                .any(|capability| capability == CALL_YIELD_V1)
        })
}

/// The route-bind capability a consumer declares when it understands non-terminal
/// held-reason updates in `late_results`. Readers must opt in before providers
/// send them; `held-reply/v1` and `tool-result/v1` are also required.
pub const HELD_UPDATE_CAPABILITY: &str = "held-update/v1";

/// The provider manifest and consumer route-bind capability for call keepalives.
///
/// Providers promise keepalives and stopping work on CANCEL for an outstanding
/// request. They send keepalives only on binds whose consumer also declares this
/// capability.
pub const CALL_KEEPALIVE_CAPABILITY: &str = "call-keepalive/v1";

/// Maximum time between PUSH frames while a keepalive-enabled call's work is
/// advancing. Work that stops advancing goes silent.
pub const KEEPALIVE_INTERVAL_MS: u64 = 30_000;

/// Silence after which a runner gives up on a keepalive-enabled call.
pub const KEEPALIVE_SILENCE_MS: u64 = 90_000;

/// The exact keepalive PUSH body. Send it on the running call's correlation,
/// only as that call's own work advances, never from an independent timer.
pub fn keepalive_body() -> &'static [u8] {
    br#"{"kind":"keepalive"}"#
}

/// Whether a PUSH body is a JSON object whose `kind` is `"keepalive"`.
///
/// Extra object members are allowed and ignored. Non-objects, malformed JSON,
/// and other `kind` values are not keepalives. Consumers drop keepalives before
/// showing progress or recording history, logs, or model input.
pub fn is_keepalive(body: &[u8]) -> bool {
    matches!(
        serde_json::from_slice::<serde_json::Value>(body),
        Ok(serde_json::Value::Object(object))
            if object.get("kind").and_then(serde_json::Value::as_str) == Some("keepalive")
    )
}

/// Whether a route's bind says that its consumer decodes `tool-result/v1` results.
///
/// Providers use this bind-scoped declaration, together with the tool's
/// catalog `result_format`, to choose the result body for each route.
pub fn consumer_reads_tool_result_v1(consumer_capabilities: Option<&[String]>) -> bool {
    consumer_capabilities.is_some_and(|capabilities| {
        capabilities
            .iter()
            .any(|capability| capability == TOOL_RESULT_V1_CAPABILITY)
    })
}

/// Whether a route's bind permits the `held-reply/v1` marker.
///
/// Both consumer declarations are required. Providers must also check that the
/// tool uses `tool-result/v1`, the call has a `call_key`, and they advertise
/// `late_results`. Neither per-call arguments nor `call_mode` grant support.
pub fn consumer_reads_held_reply_v1(consumer_capabilities: Option<&[String]>) -> bool {
    consumer_reads_tool_result_v1(consumer_capabilities)
        && consumer_capabilities.is_some_and(|capabilities| {
            capabilities
                .iter()
                .any(|capability| capability == HELD_REPLY_V1)
        })
}

/// Whether a route's bind permits non-terminal held-reason updates.
///
/// All three consumer declarations are required. Providers may send an update
/// only for a call whose first reply was held; per-call arguments do not opt in.
pub fn consumer_reads_held_update_v1(consumer_capabilities: Option<&[String]>) -> bool {
    consumer_reads_held_reply_v1(consumer_capabilities)
        && consumer_capabilities.is_some_and(|capabilities| {
            capabilities
                .iter()
                .any(|capability| capability == HELD_UPDATE_CAPABILITY)
        })
}

/// Names of the role's ops, as the `name` of the request that carries them.
pub mod ops {
    /// Discovery before use: the role's version, stability and ops. Required.
    pub const ROLE_DESCRIBE: &str = "role.describe";
    /// The catalog-and-text fetch. Required.
    pub const TOOL_CATALOG: &str = "tool.catalog";
    /// Fetch immutable display views by schema pin; requires `tool-views/v1`.
    pub const TOOL_VIEWS: &str = "tool.views";
    /// Invoke a frozen command on behalf of the person driving a session.
    pub const USER_COMMAND_INVOKE: &str = "user_command.invoke";
    /// Withdraw a call the provider holds. Required of a provider that can
    /// hold a call past its own reply; absent otherwise.
    pub const TOOL_WITHDRAW: &str = "tool.withdraw";
    /// Hand back a waiting call without cancelling its work; requires `call-yield/v1`.
    pub const TOOL_YIELD: &str = "tool.yield";
    /// Stop or pause the work belonging to the route's bound session.
    pub const TOOL_STOP_SESSION: &str = "tool.stop_session";
    /// Pull late results. Served by a provider that declares the
    /// `late_results` session capability.
    pub const LATE_RESULTS: &str = "late_results";
    /// Acknowledge late results through a cursor. Served with `late_results`.
    pub const LATE_RESULTS_ACK: &str = "late_results.ack";
}

/// Ops every `tool-provider/v1` module must list in `role.describe`. A
/// consumer refuses a module missing any of them before routing anything.
pub const REQUIRED_OPS: &[&str] = &[ops::ROLE_DESCRIBE, ops::TOOL_CATALOG];

/// Whether a route's bind declared this role at `v1` (§1.1). Pass the role
/// versions the daemon forwarded on the bind; `None` means the consumer
/// declared none. A declaration is the consumer's word, not a privilege: it
/// says which role the route speaks, nothing about what the caller may do.
pub fn route_declares_v1(
    role_versions: Option<&std::collections::BTreeMap<String, String>>,
) -> bool {
    role_versions
        .and_then(|versions| versions.get(ROLE))
        .is_some_and(|version| version == VERSION)
}

/// Whether the role declaration never gates `op` (§1.1): true for the
/// read-only `role.describe`, `tool.catalog` and `tool.views`. True only means
/// a missing declaration is no reason to refuse it; it says nothing about
/// whether the provider serves the optional `tool.views`. This role's other
/// requests and tool calls on an undeclared route may be refused with
/// [`errors::tool_role_not_declared`] once every consumer that sends them
/// declares the role. The helper only classifies the name; it doesn't track
/// which consumers have declared.
pub fn op_allowed_without_role(op: &str) -> bool {
    op == ops::ROLE_DESCRIBE || op == ops::TOOL_CATALOG || op == ops::TOOL_VIEWS
}

#[cfg(test)]
mod route_role_tests {
    use super::{op_allowed_without_role, ops, route_declares_v1};
    use std::collections::BTreeMap;

    fn versions(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(role, version)| (role.to_string(), version.to_string()))
            .collect()
    }

    #[test]
    fn only_tool_provider_v1_declares_the_role() {
        assert!(route_declares_v1(Some(&versions(&[(
            "tool-provider",
            "v1"
        )]))));
        assert!(route_declares_v1(Some(&versions(&[
            ("other", "v3"),
            ("tool-provider", "v1"),
        ]))));
        assert!(!route_declares_v1(None));
        assert!(!route_declares_v1(Some(&versions(&[]))));
        assert!(!route_declares_v1(Some(&versions(&[(
            "tool-provider",
            "v2"
        )]))));
        assert!(!route_declares_v1(Some(&versions(&[("other", "v1")]))));
    }

    #[test]
    fn only_the_read_only_ops_run_without_the_role() {
        assert!(op_allowed_without_role(ops::ROLE_DESCRIBE));
        assert!(op_allowed_without_role(ops::TOOL_CATALOG));
        assert!(op_allowed_without_role(ops::TOOL_VIEWS));
        for op in [
            ops::USER_COMMAND_INVOKE,
            ops::TOOL_WITHDRAW,
            ops::LATE_RESULTS,
            ops::LATE_RESULTS_ACK,
            "some_tool",
        ] {
            assert!(!op_allowed_without_role(op), "{op}");
        }
    }

    #[test]
    fn the_refusal_names_the_role_and_what_the_bind_declared() {
        let refusal = crate::errors::tool_role_not_declared(Some("v2"));
        assert_eq!(refusal.code, crate::errors::TOOL_ROLE_NOT_DECLARED);
        assert_eq!(
            refusal.detail,
            Some(serde_json::json!({"role": "tool-provider", "declared": "v2"}))
        );
        let none = crate::errors::tool_role_not_declared(None);
        assert_eq!(
            none.detail,
            Some(serde_json::json!({"role": "tool-provider", "declared": null}))
        );
    }
}

#[cfg(test)]
mod consumer_capability_tests {
    use super::{consumer_reads_tool_result_v1, TOOL_RESULT_V1_CAPABILITY};

    #[test]
    fn absent_capabilities_do_not_declare_tool_result_v1() {
        assert!(!consumer_reads_tool_result_v1(None));
    }

    #[test]
    fn empty_capabilities_do_not_declare_tool_result_v1() {
        assert!(!consumer_reads_tool_result_v1(Some(&[])));
    }

    #[test]
    fn other_capabilities_do_not_declare_tool_result_v1() {
        let capabilities = vec!["other/v1".to_owned(), "content/v2".to_owned()];
        assert!(!consumer_reads_tool_result_v1(Some(&capabilities)));
    }

    #[test]
    fn the_retired_content_v1_name_is_not_an_alias() {
        // The format was renamed with no alias: a route that still declares
        // the old name gets the legacy body, never a tool-result/v1 one.
        let capabilities = vec!["content/v1".to_owned()];
        assert!(!consumer_reads_tool_result_v1(Some(&capabilities)));
    }

    #[test]
    fn tool_result_v1_capability_declares_support() {
        let capabilities = vec!["other/v1".to_owned(), TOOL_RESULT_V1_CAPABILITY.to_owned()];
        assert!(consumer_reads_tool_result_v1(Some(&capabilities)));
    }
}

/// The unprefixed capability tags this role defines. Each is a promise any
/// provider can make about a tool, so a preset or peer can match the tag
/// without naming a provider. Every other tag must carry a `<namespace>:`
/// prefix; see [`check_capability_tag`].
pub const DEFINED_CAPABILITY_TAGS: &[&str] = &[
    // Runs a shell command in the session's project and returns its output
    // and exit status.
    "shell.exec/v1",
    // Returns file contents, whole or by range.
    "code.read/v1",
    // Changes files in the project.
    "code.edit/v1",
    // Finds code in the session's own project by text, regular expression
    // or meaning. Searching code hosted elsewhere is code.search.public/v1.
    "code.search/v1",
    // Lists or finds files by path pattern.
    "code.files/v1",
    // Returns the structure of a file or directory (symbols, headings).
    "code.outline/v1",
    // Answers caller, callee and impact questions about code.
    "code.callgraph/v1",
    // Returns compiler or linter diagnostics.
    "code.diagnostics/v1",
    // Drives a web browser session: navigate, read the page and act on it.
    // The tool's own schema and contract say how; this tag promises only that
    // a browser is driven, so a preset can ask for one without naming a
    // provider. A provider adds its own namespaced tag for its specific
    // contract.
    "browser.use/v1",
    // Drives desktop applications: read their state and act on them. Promises
    // only that much, like browser.use/v1.
    "computer.use/v1",
    // Runs the abilities the person turned on for this Alfonso. Promises only that much, like browser.use/v1.
    "ability.use/v1",
    // Reads repository history: commits, file contents at a revision and
    // diffs between revisions. Read-only; how revisions are named and what
    // the output looks like are the provider's own.
    "git.history/v1",
    // Searches the general web and returns results. How results are ranked
    // and what each one carries are the provider's own.
    "web.search/v1",
    // Reads GitHub issues, pull requests and repository data without changing
    // anything on GitHub.
    "github.read/v1",
    // Searches code across public code hosts, outside the session's own
    // project.
    "code.search.public/v1",
    // Lists and opens the messages that the person assigned to the calling
    // agent at one address, each checked against the person's rule at every
    // call. Never sends or changes mail.
    "mail.read/v1",
    // Has an interface view the apps can render for its calls. The view is
    // published in the module's `rich_ui` manifest descriptor and keyed by the
    // tool's schema pin; the tag promises only that such a view exists.
    "tool.view/v1",
    // Classifies one item with a model and returns its answers. Unlike the
    // tags above, the three `llm.*` tags also promise the request and result
    // shapes the `cortexkit-llm-tools` crate defines for them.
    "llm.classify/v1",
    // Extracts typed fields from one item with a model.
    "llm.extract/v1",
    // Returns one model completion for a prompt, with no tools, from a model
    // chosen for an iq/eq demand.
    "llm.complete/v1",
    // Hands a waiting call back without cancelling its work.
    "call.yield/v1",
    // Opens the whole text of a result that a runner cut and saved, for the
    // session that made the call and for no other.
    "output.read/v1",
];

/// Why a capability tag is not acceptable in a catalog.
///
/// `#[non_exhaustive]` so a later check can add a variant without breaking
/// callers that match on this.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CapabilityTagProblem {
    /// The tag has no `<namespace>:` prefix and this role does not define it.
    UndefinedUnprefixed,
    /// The tag has a `:` but nothing before it.
    EmptyNamespace,
    /// The namespace is not lowercase letters and digits in `-`-separated
    /// words.
    MalformedNamespace,
    /// The part after the namespace is not `<name>/v<N>`: a name of
    /// `.`-separated words of lowercase letters, digits and `_`, then `/v` and
    /// a version with no leading zero.
    MalformedName,
}

impl std::fmt::Display for CapabilityTagProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UndefinedUnprefixed => write!(
                f,
                "an unprefixed tag must be one this role defines (DEFINED_CAPABILITY_TAGS); prefix it with a namespace"
            ),
            Self::EmptyNamespace => write!(f, "the namespace before ':' is empty"),
            Self::MalformedNamespace => write!(
                f,
                "the namespace must be lowercase letters and digits in '-'-separated words"
            ),
            Self::MalformedName => write!(
                f,
                "after the namespace a tag must be <name>/v<N>, for example code.callgraph/v1"
            ),
        }
    }
}

/// True for `<name>/v<N>`: `.`-separated words of `[a-z0-9_]`, then `/v` and
/// a positive version with no leading zero.
fn is_tag_name(text: &str) -> bool {
    let Some((name, version)) = text.rsplit_once("/v") else {
        return false;
    };
    let word = |w: &str| {
        !w.is_empty()
            && w.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    let version_ok = !version.is_empty()
        && !version.starts_with('0')
        && version.bytes().all(|b| b.is_ascii_digit());
    version_ok && name.split('.').all(word)
}

/// True for lowercase letters and digits in `-`-separated words.
fn is_namespace(text: &str) -> bool {
    text.split('-').all(|w| {
        !w.is_empty()
            && w.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Check one capability tag: either one of [`DEFINED_CAPABILITY_TAGS`], or
/// `<namespace>:<name>/v<N>`, which anyone may define.
pub fn check_capability_tag(tag: &str) -> Result<(), CapabilityTagProblem> {
    match tag.split_once(':') {
        Some(("", _)) => Err(CapabilityTagProblem::EmptyNamespace),
        Some((namespace, _)) if !is_namespace(namespace) => {
            Err(CapabilityTagProblem::MalformedNamespace)
        }
        Some((_, name)) if !is_tag_name(name) => Err(CapabilityTagProblem::MalformedName),
        Some(_) => Ok(()),
        None if DEFINED_CAPABILITY_TAGS.contains(&tag) => Ok(()),
        None => Err(CapabilityTagProblem::UndefinedUnprefixed),
    }
}

/// The namespace reserved for capabilities that a catalog plugin package
/// defines. No module uses it for its own tags.
pub const PLUGIN_NAMESPACE: &str = "plugin";

/// The namespace reserved for capabilities that a catalog ability package
/// defines. No module uses it for its own tags.
pub const ABILITY_NAMESPACE: &str = "ability";

/// The capability tag of the plugin package `@<scope>/plugin-<name>` at
/// version `version`: `plugin:<scope>.<name>/v<version>`, with each `-` in
/// `<scope>` and `<name>` written as `_`. Catalog scopes and package names
/// never contain `_`, so the mapping can be undone and two packages never
/// share a tag name. `None` when `package` isn't a well-formed plugin package
/// name or `version` is 0.
pub fn plugin_capability_tag(package: &str, version: u32) -> Option<String> {
    package_capability_tag(PLUGIN_NAMESPACE, package, version)
}

/// The plugin package name a `plugin:` tag was derived from, the inverse of
/// [`plugin_capability_tag`]. `None` for any other tag.
pub fn plugin_package_for_tag(tag: &str) -> Option<String> {
    package_for_tag(PLUGIN_NAMESPACE, tag)
}

/// The capability tag of the ability package `@<scope>/ability-<name>` at
/// version `version`: `ability:<scope>.<name>/v<version>`, derived exactly as
/// [`plugin_capability_tag`] derives a plugin's. `None` when `package` isn't a
/// well-formed ability package name or `version` is 0.
pub fn ability_capability_tag(package: &str, version: u32) -> Option<String> {
    package_capability_tag(ABILITY_NAMESPACE, package, version)
}

/// The ability package name an `ability:` tag was derived from, the inverse
/// of [`ability_capability_tag`]. `None` for any other tag.
pub fn ability_package_for_tag(tag: &str) -> Option<String> {
    package_for_tag(ABILITY_NAMESPACE, tag)
}

/// A catalog package kind whose packages define a capability names its
/// packages `@<scope>/<kind>-<name>` and its tags `<kind>:<scope>.<name>/v<N>`.
fn package_capability_tag(kind: &str, package: &str, version: u32) -> Option<String> {
    let (scope, name) = package.strip_prefix('@')?.split_once('/')?;
    let name = name.strip_prefix(kind)?.strip_prefix('-')?;
    if version == 0 || !is_namespace(scope) || !is_namespace(name) {
        return None;
    }
    Some(format!(
        "{kind}:{}.{}/v{version}",
        scope.replace('-', "_"),
        name.replace('-', "_")
    ))
}

fn package_for_tag(kind: &str, tag: &str) -> Option<String> {
    check_capability_tag(tag).ok()?;
    let rest = tag.strip_prefix(kind)?.strip_prefix(':')?;
    let (name, _version) = rest.rsplit_once("/v")?;
    let (scope, name) = name.split_once('.')?;
    let (scope, name) = (scope.replace('_', "-"), name.replace('_', "-"));
    // A second '.', or a '_' at a word edge, has no package name to map back to.
    if !is_namespace(&scope) || !is_namespace(&name) {
        return None;
    }
    Some(format!("@{scope}/{kind}-{name}"))
}

#[cfg(test)]
mod capability_tag_tests {
    use super::*;

    #[test]
    fn defined_unprefixed_tags_are_accepted() {
        for tag in DEFINED_CAPABILITY_TAGS {
            assert_eq!(check_capability_tag(tag), Ok(()), "{tag}");
        }
    }

    /// The contract table and Rust definitions give each tag the same position
    /// and display information.
    #[test]
    fn the_contract_table_lists_exactly_the_defined_tags() {
        let contract = include_str!("../CONTRACT.md");
        let table = contract
            .split_once("| Tag | The tool | Title | Summary | Kind |")
            .expect("CONTRACT.md has the defined-tag table")
            .1;
        let rows: Vec<_> = table
            .lines()
            .skip(2)
            .map(str::trim)
            .take_while(|line| line.starts_with('|'))
            .map(|line| {
                let columns: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
                let [tag, _, title, summary, kind] = columns.as_slice() else {
                    panic!("expected five columns in {line}");
                };
                (tag.trim_matches('`'), *title, *summary, *kind)
            })
            .collect();
        let tags: Vec<_> = rows.iter().map(|row| row.0).collect();
        assert_eq!(tags, DEFINED_CAPABILITY_TAGS);
        assert_eq!(rows.len(), capability::CAPABILITY_INFO.len());
        for ((tag, title, summary, kind), info) in rows.into_iter().zip(capability::CAPABILITY_INFO)
        {
            assert_eq!((tag, title, summary), (info.tag, info.title, info.summary));
            assert_eq!(serde_json::to_value(info.kind).unwrap(), kind, "{tag}");
        }
    }

    #[test]
    fn namespaced_tags_are_accepted() {
        assert_eq!(check_capability_tag("acme:code.callgraph/v1"), Ok(()));
        assert_eq!(check_capability_tag("aft:safety/v1"), Ok(()));
    }

    #[test]
    fn a_plugin_tag_is_derived_from_its_package_and_back() {
        for (package, version, tag) in [
            ("@cortexkit/plugin-notion", 1, "plugin:cortexkit.notion/v1"),
            (
                "@my-org/plugin-linear-issues",
                3,
                "plugin:my_org.linear_issues/v3",
            ),
        ] {
            let derived = plugin_capability_tag(package, version).unwrap();
            assert_eq!(derived, tag);
            assert_eq!(check_capability_tag(&derived), Ok(()));
            assert_eq!(plugin_package_for_tag(tag).as_deref(), Some(package));
        }
    }

    #[test]
    fn only_well_formed_plugin_packages_and_tags_map() {
        for (package, version) in [
            ("@cortexkit/plugin-notion", 0),
            ("@cortexkit/skill-notion", 1),
            ("@cortexkit/plugin-", 1),
            ("cortexkit/plugin-notion", 1),
            ("@Cortexkit/plugin-notion", 1),
            ("@cortexkit/plugin-no--tion", 1),
        ] {
            assert_eq!(plugin_capability_tag(package, version), None, "{package}");
        }
        for tag in [
            "acme:cortexkit.notion/v1",
            "plugin:notion/v1",
            "plugin:cortexkit.notion.pages/v1",
            "plugin:cortexkit._notion/v1",
            "plugin:cortexkit.notion/v0",
            "web.search/v1",
        ] {
            assert_eq!(plugin_package_for_tag(tag), None, "{tag}");
        }
    }

    #[test]
    fn an_ability_tag_is_derived_from_its_package_and_back() {
        for (package, version, tag) in [
            (
                "@acme/ability-notion-sync",
                1,
                "ability:acme.notion_sync/v1",
            ),
            ("@my-org/ability-mail", 2, "ability:my_org.mail/v2"),
        ] {
            let derived = ability_capability_tag(package, version).unwrap();
            assert_eq!(derived, tag);
            assert_eq!(check_capability_tag(&derived), Ok(()));
            assert_eq!(ability_package_for_tag(tag).as_deref(), Some(package));
        }
    }

    /// Each kind's tags map back only to that kind's packages.
    #[test]
    fn ability_and_plugin_tags_never_cross() {
        assert_eq!(ability_capability_tag("@cortexkit/plugin-notion", 1), None);
        assert_eq!(plugin_capability_tag("@acme/ability-mail", 1), None);
        assert_eq!(ability_package_for_tag("plugin:cortexkit.notion/v1"), None);
        assert_eq!(plugin_package_for_tag("ability:acme.mail/v1"), None);
        for (package, version) in [
            ("@acme/ability-mail", 0),
            ("@acme/ability-", 1),
            ("@acme/abilitymail", 1),
            ("acme/ability-mail", 1),
            ("@acme/ability-ma--il", 1),
        ] {
            assert_eq!(ability_capability_tag(package, version), None, "{package}");
        }
    }

    #[test]
    fn undefined_unprefixed_tags_are_refused() {
        assert_eq!(
            check_capability_tag("code.refactor/v1"),
            Err(CapabilityTagProblem::UndefinedUnprefixed)
        );
        assert_eq!(
            check_capability_tag("context.reduce/v1"),
            Err(CapabilityTagProblem::UndefinedUnprefixed)
        );
    }

    #[test]
    fn an_empty_namespace_is_refused() {
        assert_eq!(
            check_capability_tag(":code.read/v1"),
            Err(CapabilityTagProblem::EmptyNamespace)
        );
    }

    #[test]
    fn every_defined_tag_has_the_name_shape() {
        for tag in DEFINED_CAPABILITY_TAGS {
            assert!(is_tag_name(tag), "{tag}");
        }
    }

    #[test]
    fn known_namespaced_tags_have_the_shape() {
        for tag in [
            "aft:code.ast_grep/v1",
            "aft:git.conflicts/v1",
            "magic-context:context.reduce/v1",
            "fake:effect/v1",
            "acme:code.callgraph/v12",
        ] {
            assert_eq!(check_capability_tag(tag), Ok(()), "{tag}");
        }
    }

    #[test]
    fn a_namespaced_tag_without_a_name_and_version_is_refused() {
        for tag in [
            "acme:",
            "acme:code.read",
            "acme:code.read/v",
            "acme:code.read/v0",
            "acme:code.read/v01",
            "acme:Code.read/v1",
            "acme:code..read/v1",
            "acme:code.read/v1/extra",
        ] {
            assert_eq!(
                check_capability_tag(tag),
                Err(CapabilityTagProblem::MalformedName),
                "{tag}"
            );
        }
    }

    #[test]
    fn a_malformed_namespace_is_refused() {
        for tag in [
            "Acme:code.read/v1",
            "ac_me:code.read/v1",
            "acme-:code.read/v1",
        ] {
            assert_eq!(
                check_capability_tag(tag),
                Err(CapabilityTagProblem::MalformedNamespace),
                "{tag}"
            );
        }
    }
}
