//! `tool.catalog`: the catalog-and-text fetch.
//!
//! One op serves preflight's tool section, the runner's fetch of the
//! session's plan item and the live view. The answer is a pure function of
//! its inputs (the plan item's preset and params, the composition, the
//! provider's user and project configuration and host facts); the scope,
//! owner and agent on the route are attribution only and never change it.
//! Tools the project disables are omitted. Tool names and argument schemas
//! never depend on the composition; descriptions and system text may.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{errors, CallMode};
use subc_protocol::ErrorBody;

/// The result operations a hook may apply to a tool's result. A tool that
/// does not list `result_ops` accepts all three.
pub const RESULT_OPS_ALL: &[&str] = &["prepend", "append", "replace"];

/// Session-level capabilities a provider may report in its catalog answer
/// for a session. The runner freezes them with the tools it fetched.
pub mod session_capabilities {
    /// Parameters marked host-only exist, and a host may supply them.
    pub const HOST_PARAMS: &str = "host_params";
    /// The provider may settle a call later and serves `late_results`.
    pub const LATE_RESULTS: &str = "late_results";
    /// The provider accepts keyed calls.
    pub const CALL_KEY: &str = "call_key";
    /// Keyed terminal outcomes are also retained for their custodian.
    pub const REPLY_CUSTODY: &str = crate::reply_custody::CAPABILITY;
}

/// The schema keyword marking a host-only parameter, and its value. Such a
/// parameter is always optional and is refused in a call from the model.
pub const AUDIENCE_KEY: &str = "x-ck-audience";
pub const AUDIENCE_HOST: &str = "host";

/// Root-level schema keywords a flat argument schema must not carry.
pub const ROOT_UNION_KEYWORDS: &[&str] = &["anyOf", "oneOf", "allOf"];

/// Build the `params` map for a capability-filtered `tool.catalog` request.
/// Tags are sorted by their UTF-8 bytes and deduplicated so the request is
/// canonical regardless of the caller's input order.
#[deprecated(
    note = "the catalog capability filter was removed from the contract; this item goes at the next minor release"
)]
pub fn params_for_capabilities<I, S>(capabilities: I) -> Map<String, Value>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut tags: Vec<String> = capabilities
        .into_iter()
        .map(|tag| tag.as_ref().to_owned())
        .collect();
    tags.sort_unstable_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    tags.dedup();
    Map::from_iter([(
        "capabilities".to_owned(),
        Value::Array(tags.into_iter().map(Value::String).collect()),
    )])
}

/// Check that a capability-filter request has no other params.
///
/// The presence of `capabilities`, not the provider's advertised capabilities,
/// makes a request a filter request. Ordinary requests retain the provider's
/// own documented params and preset rules.
#[deprecated(
    note = "the catalog capability filter was removed from the contract; this item goes at the next minor release"
)]
pub fn check_capability_params(params: &Map<String, Value>) -> Result<(), ErrorBody> {
    check_capability_params_impl(params)
}

fn check_capability_params_impl(params: &Map<String, Value>) -> Result<(), ErrorBody> {
    if params.contains_key("capabilities") {
        if let Some(field) = params.keys().find(|field| field.as_str() != "capabilities") {
            return Err(errors::invalid_request(
                &format!("params.{field}"),
                "unknown catalog filter parameter",
            ));
        }
    }
    Ok(())
}

/// Check the optional model selector's shape on an ordinary catalog request.
///
/// A model selector is exactly an object with non-empty `provider` and `model`
/// strings. Providers advertise [`crate::CATALOG_MODEL`] to accept it and apply
/// their own documented rule to models they do not recognise.
pub fn check_model_param(params: &Map<String, Value>) -> Result<(), ErrorBody> {
    let Some(model) = params.get("model") else {
        return Ok(());
    };
    if model.as_object().is_some_and(|model| {
        model.len() == 2
            && ["provider", "model"].iter().all(|key| {
                model
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty())
            })
    }) {
        Ok(())
    } else {
        Err(errors::invalid_request(
            "params.model",
            "model must contain only non-empty provider and model strings",
        ))
    }
}

/// Check the optional `params.tools` list's shape without a served catalog.
/// Also validate `params.tools_missing` when it is present.
///
/// Providers advertise [`crate::CATALOG_TOOLS`] to accept this list and
/// [`crate::CATALOG_TOOLS_OMIT`] to accept `"omit"`. Use [`select_tools`] to
/// check both shape and availability in request order, refusing every unserved
/// name, or [`select_tools_omitting`] to honour `"omit"`.
pub fn check_tools_param(params: &Map<String, Value>) -> Result<(), ErrorBody> {
    let omit_unserved = tools_missing_omits(params)?;
    requested_tool_names(params, None, omit_unserved).map(|_| ())
}

/// Whether `params.removed` asks for removal notices. Providers that do not
/// advertise [`crate::CATALOG_REMOVED`] refuse the key as undocumented instead.
pub fn check_removed_param(params: &Map<String, Value>) -> Result<bool, ErrorBody> {
    match params.get("removed") {
        None => Ok(false),
        Some(Value::Bool(removed)) => Ok(*removed),
        Some(_) => Err(errors::invalid_request(
            "params.removed",
            "removed must be a boolean",
        )),
    }
}

/// Select the named tools in provider order, or return every tool if the list
/// is absent. Supply the tools this request would serve after applying its
/// preset and all other parameters.
///
/// This checks the full list itself: an unserved name before a malformed
/// element must be reported before the later shape error. It always refuses an
/// unserved name, even if the request carries `params.tools_missing: "omit"`;
/// use [`select_tools_omitting`] to honour that key.
pub fn select_tools<'a>(
    params: &Map<String, Value>,
    tools: &'a [CatalogTool],
) -> Result<Vec<&'a CatalogTool>, ErrorBody> {
    Ok(select_tools_with_policy(params, tools, false)?.tools)
}

/// The tools selected for a catalog reply and any requested names left out.
#[derive(Debug)]
pub struct ToolSelection<'a> {
    /// Served tools in the provider's catalog order.
    pub tools: Vec<&'a CatalogTool>,
    /// Unserved names in request order. This is `Some`, possibly empty, exactly
    /// when the request sent `params.tools_missing: "omit"`.
    pub omitted: Option<Vec<String>>,
}

/// Select named tools in provider order, honouring `params.tools_missing`.
///
/// Without that key this has the same result and refusals as [`select_tools`],
/// with `omitted` set to `None`. With `"omit"`, unserved names are left out and
/// returned in `omitted` in request order. Any other value, or `"omit"` without
/// `params.tools`, is refused naming `params.tools_missing`. Providers advertise
/// [`crate::CATALOG_TOOLS_OMIT`] alongside [`crate::CATALOG_TOOLS`] to accept it.
pub fn select_tools_omitting<'a>(
    params: &Map<String, Value>,
    tools: &'a [CatalogTool],
) -> Result<ToolSelection<'a>, ErrorBody> {
    let omit_unserved = tools_missing_omits(params)?;
    select_tools_with_policy(params, tools, omit_unserved)
}

fn tools_missing_omits(params: &Map<String, Value>) -> Result<bool, ErrorBody> {
    let Some(value) = params.get("tools_missing") else {
        return Ok(false);
    };
    if value.as_str() != Some("omit") {
        return Err(errors::invalid_request(
            "params.tools_missing",
            "tools_missing must be the string \"omit\"",
        ));
    }
    if !params.contains_key("tools") {
        return Err(errors::invalid_request(
            "params.tools_missing",
            "tools_missing requires params.tools",
        ));
    }
    Ok(true)
}

fn select_tools_with_policy<'a>(
    params: &Map<String, Value>,
    tools: &'a [CatalogTool],
    omit_unserved: bool,
) -> Result<ToolSelection<'a>, ErrorBody> {
    let requested = requested_tool_names(params, Some(tools), omit_unserved)?;
    let selected = tools
        .iter()
        .filter(|tool| {
            requested
                .names
                .as_ref()
                .is_none_or(|names| names.contains(tool.name.as_str()))
        })
        .collect();
    Ok(ToolSelection {
        tools: selected,
        omitted: omit_unserved.then_some(requested.omitted),
    })
}

struct RequestedToolNames<'a> {
    names: Option<HashSet<&'a str>>,
    omitted: Vec<String>,
}

fn requested_tool_names<'a>(
    params: &'a Map<String, Value>,
    tools: Option<&[CatalogTool]>,
    omit_unserved: bool,
) -> Result<RequestedToolNames<'a>, ErrorBody> {
    let Some(list) = params.get("tools") else {
        return Ok(RequestedToolNames {
            names: None,
            omitted: Vec::new(),
        });
    };
    let list = list
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| {
            errors::invalid_request("params.tools", "tools must be a non-empty array")
        })?;
    let served = tools.map(|tools| {
        tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<HashSet<_>>()
    });
    let mut names = HashSet::new();
    let mut omitted = Vec::new();
    for (index, entry) in list.iter().enumerate() {
        let refusal = |message| errors::invalid_request(&format!("params.tools[{index}]"), message);
        let name = entry
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| refusal("tool name must be a non-empty string"))?;
        if !names.insert(name) {
            return Err(refusal("tool name is repeated"));
        }
        if served.as_ref().is_some_and(|served| !served.contains(name)) {
            if omit_unserved {
                omitted.push(name.to_owned());
            } else {
                return Err(refusal("this request does not serve the named tool"));
            }
        }
    }
    Ok(RequestedToolNames {
        names: Some(names),
        omitted,
    })
}

/// Check the optional `params.direct` list against the same request's `params.tools`.
/// Providers advertise [`crate::CATALOG_DIRECT`] to accept this list.
pub fn check_direct_param(params: &Map<String, Value>) -> Result<(), ErrorBody> {
    requested_direct_names(params).map(|_| ())
}

/// Narrow the tools returned by [`select_tools`] to the direct tools, in
/// provider order. With no `direct` list, keep the existing selection.
pub fn select_direct<'a>(
    params: &Map<String, Value>,
    tools: &[&'a CatalogTool],
) -> Result<Vec<&'a CatalogTool>, ErrorBody> {
    let direct = requested_direct_names(params)?;
    Ok(tools
        .iter()
        .copied()
        .filter(|tool| {
            direct
                .as_ref()
                .is_none_or(|names| names.contains(tool.name.as_str()))
        })
        .collect())
}

fn requested_direct_names(params: &Map<String, Value>) -> Result<Option<HashSet<&str>>, ErrorBody> {
    let Some(list) = params.get("direct") else {
        return Ok(None);
    };
    let list = list
        .as_array()
        .ok_or_else(|| errors::invalid_request("params.direct", "direct must be an array"))?;
    let tools = requested_tool_names(params, None, false)?
        .names
        .ok_or_else(|| errors::invalid_request("params.direct", "direct requires params.tools"))?;
    let mut names = HashSet::new();
    for (index, entry) in list.iter().enumerate() {
        let refusal =
            |message| errors::invalid_request(&format!("params.direct[{index}]"), message);
        let name = entry
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| refusal("tool name must be a non-empty string"))?;
        if !names.insert(name) {
            return Err(refusal("tool name is repeated"));
        }
        if !tools.contains(name) {
            return Err(refusal("tool name is not in params.tools"));
        }
    }
    Ok(Some(names))
}

/// Select tools carrying any requested capability tag.
///
/// A request carrying `capabilities` is a filter request; an empty list selects
/// no tools. Other params, malformed lists, unsorted or repeated tags, and tags
/// the provider does not serve are refused as `invalid_request`.
/// Without `capabilities`, this returns the supplied tools unchanged: the
/// provider must apply its ordinary documented params and preset rules.
#[deprecated(
    note = "the catalog capability filter was removed from the contract; this item goes at the next minor release"
)]
pub fn select_by_capabilities<'a>(
    params: &Map<String, Value>,
    tools: &'a [CatalogTool],
) -> Result<Vec<&'a CatalogTool>, ErrorBody> {
    check_capability_params_impl(params)?;
    let Some(capabilities) = params.get("capabilities") else {
        return Ok(tools.iter().collect());
    };
    let capabilities = capabilities.as_array().ok_or_else(|| {
        errors::invalid_request(
            "params.capabilities",
            "capabilities must be an array of tags",
        )
    })?;
    let tags: Vec<&str> = capabilities
        .iter()
        .enumerate()
        .map(|(index, capability)| {
            capability.as_str().ok_or_else(|| {
                errors::invalid_request(
                    &format!("params.capabilities[{index}]"),
                    "capability tag must be a string",
                )
            })
        })
        .collect::<Result<_, _>>()?;
    if tags
        .windows(2)
        .any(|pair| pair[0].as_bytes() >= pair[1].as_bytes())
    {
        return Err(errors::invalid_request(
            "params.capabilities",
            "capability tags must be sorted bytewise with no repeats",
        ));
    }

    for (index, tag) in tags.iter().enumerate() {
        if !tools
            .iter()
            .any(|tool| tool.capabilities.iter().any(|served| served == tag))
        {
            let field = format!("params.capabilities[{index}]");
            return Err(errors::invalid_request(
                &field,
                format!("provider serves no capability {tag}"),
            )
            .with_detail(serde_json::json!({
                "field": field,
                "capability": tag,
            })));
        }
    }

    Ok(tools
        .iter()
        .filter(|tool| {
            tool.capabilities
                .iter()
                .any(|served| tags.contains(&served.as_str()))
        })
        .collect())
}

/// The arguments of a `tool.catalog` request.
///
/// Non-exhaustive so a later optional member is an additive change: build one
/// with [`CatalogRequest::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CatalogRequest {
    /// The plan item's params. Every key is per-provider: a provider accepts
    /// only the keys it documents and refuses any other key or value, never
    /// guessing. `behavior`, `scope`, `tool_descs` and `exclude` are
    /// conventional names for axes a provider may support, not keys every
    /// provider must accept. `text_override` names an operator-configured text
    /// override on providers advertising [`crate::CATALOG_TEXT_OVERRIDE`].
    #[serde(default)]
    pub params: Map<String, Value>,
    /// The plan item's named variant, defined by the provider. Absent means
    /// the provider's default variant. A preset the provider does not define
    /// is refused as `invalid_request {field: "preset"}`, never guessed. It
    /// sits beside `params`, not inside it, so it can never collide with one
    /// of the provider's own param axes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// The session's composition, carried verbatim as an opaque JSON object.
    /// Providers never interpret it beyond resolving their own text against
    /// it. Absent on a preflight call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<Map<String, Value>>,
    /// The provider's system-prompt item, when the plan has one for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_text: Option<SystemTextItem>,
    /// Ask for this preset's system-notice templates. Send only to a provider
    /// declaring [`crate::SESSION_NOTICES_V1`]; false and absence are equivalent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_templates: Option<bool>,
    /// Plan-carried rendering facts, beside (not inside) `system_text` to keep
    /// the original item type source-compatible. Send only to a provider whose
    /// manifest declares [`crate::SYSTEM_TEXT_FACTS_V1`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::system_text_facts::decode_optional"
    )]
    pub facts: Option<crate::SystemTextFacts>,
    /// Ask for `{generation, catalog_digest}` only, for a cheap change check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_only: Option<bool>,
}

impl CatalogRequest {
    /// A request for the plan item's `params`, with every optional member
    /// absent.
    pub fn new(params: Map<String, Value>) -> Self {
        Self {
            params,
            ..Self::default()
        }
    }

    /// Select a text override by `params.text_override`. The name must match
    /// `^[a-z0-9][a-z0-9._-]{0,63}$`. Send it only to a provider advertising
    /// [`crate::CATALOG_TEXT_OVERRIDE`]; the provider validates the name.
    pub fn with_text_override(mut self, name: impl Into<String>) -> Self {
        self.params
            .insert("text_override".into(), Value::String(name.into()));
        self
    }

    /// Ask for removal notices in a full catalog answer. Send `params.removed`
    /// only to a provider advertising [`crate::CATALOG_REMOVED`].
    pub fn with_removed(mut self, removed: bool) -> Self {
        self.params.insert("removed".into(), Value::Bool(removed));
        self
    }

    /// Name the plan item's preset.
    pub fn with_preset(mut self, preset: impl Into<String>) -> Self {
        self.preset = Some(preset.into());
        self
    }

    /// Carry the session's composition.
    pub fn with_composition(mut self, composition: Map<String, Value>) -> Self {
        self.composition = Some(composition);
        self
    }

    /// Fetch the provider's system-prompt item alongside the catalog.
    pub fn with_system_text(mut self, system_text: SystemTextItem) -> Self {
        self.system_text = Some(system_text);
        self
    }

    /// Fetch this preset's system-notice templates alongside the catalog.
    pub fn with_notice_templates(mut self, notice_templates: bool) -> Self {
        self.notice_templates = Some(notice_templates);
        self
    }

    /// Include facts only when the provider's manifest opts in; older providers
    /// may refuse unknown request members. Call for every destination, including
    /// when reusing a request previously built for another provider.
    pub fn with_system_text_facts(
        mut self,
        facts: crate::SystemTextFacts,
        provides: &[String],
    ) -> Self {
        self.facts = provides
            .iter()
            .any(|token| token == crate::SYSTEM_TEXT_FACTS_V1)
            .then_some(facts);
        self
    }

    /// Ask for `{generation, catalog_digest}` only (`true`), or say
    /// explicitly that the full answer is wanted (`false`).
    pub fn with_digest_only(mut self, digest_only: bool) -> Self {
        self.digest_only = Some(digest_only);
        self
    }
}

/// A system-prompt plan item fetched alongside the catalog.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct SystemTextItem {
    /// The item's named variant, defined by the provider. Absent means the
    /// provider's default system text, as an absent [`CatalogRequest::preset`]
    /// means its default catalog variant; an encoder omits the member rather
    /// than sending `null`. A present preset the provider does not define is
    /// refused, never guessed. Send `None` only to a provider whose release
    /// reads this member as optional: an older one refuses a missing preset
    /// as `invalid_params`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default)]
    pub params: Map<String, Value>,
}

impl SystemTextItem {
    /// An item for `params` without a preset, asking for the provider's
    /// default system text.
    pub fn new(params: Map<String, Value>) -> Self {
        Self {
            preset: None,
            params,
        }
    }

    /// Name the item's preset.
    pub fn with_preset(mut self, preset: impl Into<String>) -> Self {
        self.preset = Some(preset.into());
        self
    }
}

/// The operator-configured text override applied to a full catalog answer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CatalogTextOverride {
    /// The name selected by `params.text_override`.
    pub name: String,
    /// SHA-256 of the override file's bytes as loaded by the provider,
    /// written as 64 lowercase hex characters.
    pub digest: String,
}

impl CatalogTextOverride {
    /// Identify an applied override by its requested name and file digest.
    pub fn new(name: impl Into<String>, digest: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            digest: digest.into(),
        }
    }
}

/// The maximum number of removal notices sent or read in a catalog answer.
pub const MAX_REMOVED_TOOLS: usize = 128;
/// The maximum UTF-8 byte length of a removal message.
pub const MAX_REMOVED_MESSAGE_BYTES: usize = 300;

/// A provider-written reason for a removed tool. This is not a tool definition.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RemovedTool {
    /// The tool's name exactly as it was listed.
    pub name: String,
    /// One line of plain text, written by the provider rather than the vendor.
    pub message: String,
}

impl RemovedTool {
    /// Make a candidate notice; [`select_removed`] applies the wire bounds.
    pub fn new(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            message: message.into(),
        }
    }

    fn valid_message(&self) -> bool {
        (1..=MAX_REMOVED_MESSAGE_BYTES).contains(&self.message.len())
            && !self
                .message
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    }
}

/// Build the removal list for a full catalog answer. Pass only candidates this
/// caller could have been offered, newest removal first, and the names of the
/// tools in the reply. The result respects `params.tools`, excludes served
/// names, and keeps at most 128 valid, distinct entries in input order.
pub fn select_removed<'a>(
    request: &CatalogRequest,
    candidates: &[RemovedTool],
    served_names: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<RemovedTool>, ErrorBody> {
    if !check_removed_param(&request.params)? || request.digest_only == Some(true) {
        return Ok(Vec::new());
    }
    let requested = requested_tool_names(&request.params, None, false)?.names;
    let mut excluded: HashSet<&str> = served_names.into_iter().collect();
    Ok(candidates
        .iter()
        .filter(|entry| {
            requested
                .as_ref()
                .is_none_or(|names| names.contains(entry.name.as_str()))
                && entry.valid_message()
                && excluded.insert(&entry.name)
        })
        .take(MAX_REMOVED_TOOLS)
        .cloned()
        .collect())
}

fn decode_removed<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<RemovedTool>, D::Error> {
    let Value::Array(entries) = Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(entries
        .into_iter()
        .take(MAX_REMOVED_TOOLS)
        .filter(Value::is_object)
        .filter_map(|entry| serde_json::from_value::<RemovedTool>(entry).ok())
        .filter(RemovedTool::valid_message)
        .collect())
}

/// The `tool.catalog` answer. A `digest_only` answer carries only
/// `generation` and `catalog_digest`.
///
/// Non-exhaustive so later optional members are additive: use
/// [`CatalogAnswer::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CatalogAnswer {
    /// Opaque; changes whenever the catalog's content changes.
    pub generation: String,
    /// Opaque digest of the answer's content under these inputs. A full
    /// answer and a `digest_only` answer to the same inputs carry the same
    /// value, so a caller holding a full answer can check it later with a
    /// cheap `digest_only` fetch. An applied override's name and file digest
    /// are part of the covered content, even on a digest-only fetch.
    pub catalog_digest: String,
    /// The composition the answer was resolved against; absent on preflight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition_digest: Option<String>,
    /// Every tool the provider serves under these inputs. A provider with only
    /// system text, and every `digest_only` answer, has none.
    #[serde(default, deserialize_with = "decode_catalog_tools")]
    pub tools: Vec<CatalogTool>,
    /// The system-prompt item's answer, when the request named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_text: Option<SystemTextAnswer>,
    /// The override applied to this full answer. Omitted for requests without
    /// an override and for digest-only answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_override: Option<CatalogTextOverride>,
    /// This preset's runner `delivery_order::Template` objects, only when asked
    /// for. Decoding checks provider bounds, not the runner's template rules.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_notice_templates"
    )]
    pub notice_templates: Option<Vec<Value>>,
    /// Provider-specific help for capability tags carried by the tools.
    /// Nonempty maps are covered by `catalog_digest`.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "decode_capability_guides"
    )]
    pub capability_guides: BTreeMap<String, CapabilityGuide>,
    /// Session-level capabilities, keyed by name ([`session_capabilities`]),
    /// each declared with the value `true`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub capabilities: Map<String, Value>,
    /// Commands for the person, never tools offered to a model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_commands: Vec<crate::user_command::UserCommand>,
    /// The names of the presets this provider serves. Listed only in the
    /// answer to a request without a preset, and omitted when the provider
    /// serves none, so catalogs without presets keep their bytes and digests.
    /// A caller sends a preset only to a provider that lists it. Checked by
    /// [`check_presets`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<String>,
    /// Removal notices, outside `catalog_digest` and `generation`. Readers
    /// use [`Self::read_removed`] to exclude repeats and names in `tools`.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "decode_removed"
    )]
    pub removed: Vec<RemovedTool>,
}

impl CatalogAnswer {
    /// Add user commands to the catalog without adding them to the model-tool list.
    pub fn with_user_commands(mut self, commands: Vec<crate::user_command::UserCommand>) -> Self {
        self.user_commands = commands;
        self
    }
    /// An answer with its required digests and no optional content.
    pub fn new(generation: impl Into<String>, catalog_digest: impl Into<String>) -> Self {
        Self {
            generation: generation.into(),
            catalog_digest: catalog_digest.into(),
            ..Self::default()
        }
    }

    /// Name the composition the answer was resolved against.
    pub fn with_composition_digest(mut self, composition_digest: impl Into<String>) -> Self {
        self.composition_digest = Some(composition_digest.into());
        self
    }

    /// Set the tools served under these inputs.
    pub fn with_tools(mut self, tools: Vec<CatalogTool>) -> Self {
        self.tools = tools;
        self
    }

    /// Include the notices built by [`select_removed`] after computing the
    /// catalog digest. An empty list encodes as absence.
    pub fn with_removed(mut self, removed: Vec<RemovedTool>) -> Self {
        self.removed = removed;
        self
    }

    /// Read only valid removal notices, keeping the first valid occurrence of
    /// each name and dropping entries for tools that the answer still serves.
    pub fn read_removed(&self) -> impl Iterator<Item = &RemovedTool> {
        let mut excluded: HashSet<&str> =
            self.tools.iter().map(|tool| tool.name.as_str()).collect();
        self.removed
            .iter()
            .take(MAX_REMOVED_TOOLS)
            .filter(move |entry| entry.valid_message() && excluded.insert(&entry.name))
    }

    /// Include the system-prompt item's answer.
    pub fn with_system_text(mut self, system_text: SystemTextAnswer) -> Self {
        self.system_text = Some(system_text);
        self
    }

    /// Mark the override applied to this full answer.
    pub fn with_text_override(mut self, text_override: CatalogTextOverride) -> Self {
        self.text_override = Some(text_override);
        self
    }

    /// Include the requested preset's system-notice templates; an empty list
    /// means the provider sends no system-text notices for that preset.
    pub fn with_notice_templates(mut self, notice_templates: Vec<Value>) -> Self {
        self.notice_templates = Some(notice_templates);
        self
    }

    /// Include provider-specific capability help; an empty map encodes as absence.
    pub fn with_capability_guides(mut self, guides: BTreeMap<String, CapabilityGuide>) -> Self {
        self.capability_guides = guides;
        self
    }

    /// Set the session-level capability declarations.
    pub fn with_capabilities(mut self, capabilities: Map<String, Value>) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Whether the answer declares the session capability `name`.
    pub fn declares(&self, name: &str) -> bool {
        self.capabilities.get(name) == Some(&Value::Bool(true))
    }

    /// List the presets the provider serves. Set this only on the answer to
    /// a request without a preset; an empty list encodes as absence.
    pub fn with_presets<I, S>(mut self, presets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.presets = presets.into_iter().map(Into::into).collect();
        self
    }

    /// Whether this answer lists `preset` among the presets the provider
    /// serves. A caller sends `preset`, on `tool.catalog` or on a tool call,
    /// only when the provider's preset-less answer says so.
    pub fn lists_preset(&self, preset: &str) -> bool {
        self.presets.iter().any(|listed| listed == preset)
    }
}

/// A provider's entry for a capability: Markdown help for agents, plus the
/// title and summary the apps show. Only namespaced tags supply their own title
/// and summary; defined tags use [`crate::capability::info`]. A namespaced
/// entry may carry no help text, so a provider can name its capability without
/// writing any. Help that only applies when the agent also has another
/// capability goes in a [`GuideSection`]; see [`CapabilityGuide::compose`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CapabilityGuide {
    /// Markdown help an agent can load for this capability. Empty (absent on
    /// the wire) only for a namespaced tag, whose entry then carries just its
    /// title and summary for the apps.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub guide: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_present_string"
    )]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_present_string"
    )]
    pub summary: Option<String>,
    /// Help appended after `guide`, in order, each part only for an agent that
    /// has every capability it requires.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<GuideSection>,
}

/// Part of a capability guide that applies only when the agent also has other
/// capabilities, for example a step that uses a classifier model.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct GuideSection {
    /// Capability tags the agent must all have for this section to show. Empty
    /// means it always shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Nonempty Markdown.
    pub text: String,
}

impl GuideSection {
    pub fn new(requires: Vec<String>, text: impl Into<String>) -> Self {
        Self {
            requires,
            text: text.into(),
        }
    }
}

impl CapabilityGuide {
    /// Make a guide using the shared title and summary of a defined tag.
    pub fn new(guide: impl Into<String>) -> Self {
        Self {
            guide: guide.into(),
            title: None,
            summary: None,
            sections: Vec::new(),
        }
    }

    /// Make an entry for a namespaced tag that carries only its title and
    /// summary, with no guide for agents.
    pub fn titled(title: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            guide: String::new(),
            title: Some(title.into()),
            summary: Some(summary.into()),
            sections: Vec::new(),
        }
    }

    /// Add a section to the end of this entry.
    #[must_use]
    pub fn with_section(mut self, section: GuideSection) -> Self {
        self.sections.push(section);
        self
    }

    /// The help one agent sees: `guide`, then each section whose required tags
    /// the agent all has, in order, separated by blank lines. Every consumer
    /// that shows a guide builds it this way, so all agents read the same text
    /// for the same capabilities.
    pub fn compose(&self, has_capability: impl Fn(&str) -> bool) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.guide.is_empty() {
            parts.push(&self.guide);
        }
        for section in &self.sections {
            if section.requires.iter().all(|tag| has_capability(tag)) {
                parts.push(&section.text);
            }
        }
        parts.join("\n\n")
    }
}

fn decode_present_string<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(decoder).map(Some)
}

fn decode_capability_guides<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<BTreeMap<String, CapabilityGuide>, D::Error> {
    use serde::de::Error;

    let guides = BTreeMap::<String, Value>::deserialize(decoder)
        .map_err(|error| D::Error::custom(format!("capability_guides: {error}")))?;
    let guides = guides
        .into_iter()
        .map(|(tag, value)| {
            let guide = serde_json::from_value(value)
                .map_err(|error| D::Error::custom(format!("capability_guides[{tag}]: {error}")))?;
            Ok((tag, guide))
        })
        .collect::<Result<_, D::Error>>()?;
    check_capability_guide_entries(&guides).map_err(D::Error::custom)?;
    Ok(guides)
}

fn check_capability_guide_entries(
    guides: &BTreeMap<String, CapabilityGuide>,
) -> Result<(), String> {
    if guides.len() > 32 {
        return Err("capability_guides: at most 32 entries".into());
    }
    for (tag, entry) in guides {
        let field = format!("capability_guides[{tag}]");
        crate::check_capability_tag(tag).map_err(|error| format!("{field}: {error}"))?;
        if entry.sections.len() > MAX_GUIDE_SECTIONS {
            return Err(format!(
                "{field}.sections: at most {MAX_GUIDE_SECTIONS} sections"
            ));
        }
        for (index, section) in entry.sections.iter().enumerate() {
            let at = format!("{field}.sections[{index}]");
            if section.text.is_empty() {
                return Err(format!("{at}.text: expected nonempty Markdown"));
            }
            if section.requires.len() > MAX_SECTION_REQUIRES {
                return Err(format!(
                    "{at}.requires: at most {MAX_SECTION_REQUIRES} capability tags"
                ));
            }
            for required in &section.requires {
                crate::check_capability_tag(required)
                    .map_err(|error| format!("{at}.requires: {error}"))?;
            }
        }
        let text_bytes = entry.guide.len()
            + entry
                .sections
                .iter()
                .map(|section| section.text.len())
                .sum::<usize>();
        if text_bytes == 0 && !tag.contains(':') {
            return Err(format!(
                "{field}.guide: a defined tag's entry needs Markdown in its guide or a section"
            ));
        }
        if text_bytes > MAX_GUIDE_BYTES {
            return Err(format!(
                "{field}.guide: the guide and its sections together exceed {MAX_GUIDE_BYTES} bytes of Markdown"
            ));
        }
        for (name, value, max_chars) in [
            ("title", entry.title.as_deref(), 40),
            ("summary", entry.summary.as_deref(), 120),
        ] {
            if tag.contains(':') {
                if !value.is_some_and(|text| (1..=max_chars).contains(&text.chars().count())) {
                    return Err(format!(
                        "{field}.{name}: a namespaced tag requires 1–{max_chars} characters"
                    ));
                }
            } else if value.is_some() {
                return Err(format!("{field}.{name}: must be absent for a defined tag"));
            }
        }
    }
    Ok(())
}

/// Check the guide bounds and that each guide's tag is carried by at least one
/// tool in this answer. Decoding the guide map alone cannot check the tools.
pub fn check_capability_guides(answer: &CatalogAnswer) -> Result<(), String> {
    check_capability_guide_entries(&answer.capability_guides)?;
    for tag in answer.capability_guides.keys() {
        if !answer
            .tools
            .iter()
            .any(|tool| tool.capabilities.contains(tag))
        {
            return Err(format!(
                "capability_guides[{tag}]: no tool in the answer carries this tag"
            ));
        }
    }
    Ok(())
}

/// The most system-notice templates one catalog answer may carry.
pub const MAX_NOTICE_TEMPLATES: usize = 16;

/// Largest `capability_guides` entry text, in UTF-8 bytes: the guide plus every
/// section's text. Room for a full skill, such as the automations guide, so an
/// agent loads one document instead of a summary that points to a second one.
pub const MAX_GUIDE_BYTES: usize = 16384;

/// Most conditional sections in one `capability_guides` entry.
pub const MAX_GUIDE_SECTIONS: usize = 16;

/// Most capability tags one guide section may require.
pub const MAX_SECTION_REQUIRES: usize = 8;

/// The largest compact JSON encoding of one system-notice template, in bytes.
pub const MAX_NOTICE_TEMPLATE_BYTES: usize = 4096;

/// Check the request member against the provider's manifest capabilities.
/// Even `false` must not be sent to a provider that does not declare support.
pub fn check_notice_templates_request(
    request: &CatalogRequest,
    provides: &[String],
) -> Result<(), ErrorBody> {
    if request.notice_templates.is_none() {
        return Ok(());
    }
    if !provides
        .iter()
        .any(|token| token == crate::SESSION_NOTICES_V1)
    {
        return Err(errors::invalid_request(
            "notice_templates",
            "notice_templates requires session-notices/v1",
        ));
    }
    Ok(())
}

fn decode_notice_templates<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<Vec<Value>>, D::Error> {
    use serde::de::Error;

    let templates = Vec::<Value>::deserialize(decoder)
        .map_err(|error| D::Error::custom(format!("notice_templates: {error}")))?;
    if templates.len() > MAX_NOTICE_TEMPLATES {
        return Err(D::Error::custom("notice_templates: at most 16 templates"));
    }
    let mut ids = std::collections::BTreeSet::new();
    for (index, template) in templates.iter().enumerate() {
        if !template.is_object() {
            return Err(D::Error::custom(format!(
                "notice_templates[{index}]: template must be an object"
            )));
        }
        let id = template
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                D::Error::custom(format!(
                    "notice_templates[{index}].id: expected a non-empty string"
                ))
            })?;
        if !ids.insert(id) {
            return Err(D::Error::custom(format!(
                "notice_templates[{index}].id: duplicate id"
            )));
        }
        let bytes = serde_json::to_vec(template).map_err(D::Error::custom)?;
        if bytes.len() > MAX_NOTICE_TEMPLATE_BYTES {
            return Err(D::Error::custom(format!(
                "notice_templates[{index}]: compact JSON exceeds 4096 bytes"
            )));
        }
    }
    Ok(Some(templates))
}

/// The most presets one catalog answer may list.
pub const MAX_PRESETS: usize = 16;

/// The longest preset name a catalog answer may list, in bytes.
pub const MAX_PRESET_NAME_BYTES: usize = 32;

/// The catalog answer member listing the presets a provider serves.
pub const PRESETS_FIELD: &str = "presets";

/// Whether `name` may be listed in `presets`: 1 to 32 bytes matching
/// `^[a-z][a-z0-9_-]*$`. Every such name also passes subc-protocol's
/// `validate_preset`, so a listed name can be sent on a tool call as is.
pub fn valid_preset_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=MAX_PRESET_NAME_BYTES).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// Check `answer.presets` against the request it answers. `request_preset`
/// is the `preset` that request carried.
///
/// A list may appear only in the answer to a request without a preset, so a
/// list in an answer to a preset request is refused naming `presets`. A list
/// of more than [`MAX_PRESETS`] entries is refused naming `presets`. An entry
/// failing [`valid_preset_name`], or repeating an earlier entry, is refused
/// naming `presets[]`, with the entry in `detail.preset`.
pub fn check_presets(
    answer: &CatalogAnswer,
    request_preset: Option<&str>,
) -> Result<(), ErrorBody> {
    if answer.presets.is_empty() {
        return Ok(());
    }
    if request_preset.is_some() {
        return Err(errors::invalid_request(
            PRESETS_FIELD,
            "presets are listed only in the answer to a request without a preset",
        ));
    }
    if answer.presets.len() > MAX_PRESETS {
        return Err(errors::invalid_request(
            PRESETS_FIELD,
            format!("at most {MAX_PRESETS} presets may be listed"),
        ));
    }
    let entry_error = |preset: &str, message: &str| {
        let field = format!("{PRESETS_FIELD}[]");
        errors::invalid_request(&field, message).with_detail(serde_json::json!({
            "field": field,
            "preset": preset,
        }))
    };
    let mut seen = std::collections::BTreeSet::new();
    for preset in &answer.presets {
        if !valid_preset_name(preset) {
            return Err(entry_error(
                preset,
                "a preset name is 1-32 bytes matching ^[a-z][a-z0-9_-]*$",
            ));
        }
        if !seen.insert(preset.as_str()) {
            return Err(entry_error(preset, "a preset is listed twice"));
        }
    }
    Ok(())
}

/// Open per-tool load-hint vocabulary. Readers treat unknown strings as absent,
/// but preserve them when re-encoding the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum ToolLoad {
    /// `"upfront"`: keep the tool's definition visible from the first turn.
    Upfront,
    /// A value this release doesn't define, kept so re-encoding preserves it.
    Unknown(String),
}

impl ToolLoad {
    /// The wire string, for a known value or an unknown one alike.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Upfront => "upfront",
            Self::Unknown(value) => value,
        }
    }
}

impl From<String> for ToolLoad {
    fn from(value: String) -> Self {
        match value.as_str() {
            "upfront" => Self::Upfront,
            _ => Self::Unknown(value),
        }
    }
}

impl From<ToolLoad> for String {
    fn from(value: ToolLoad) -> Self {
        value.as_str().to_owned()
    }
}

/// One tool in a catalog answer.
///
/// Non-exhaustive so later optional members are additive: use
/// [`CatalogTool::new`] and the `with_*` setters, or decode one.
/// External callers cannot construct a tool with a struct literal:
///
/// ```compile_fail,E0639
/// use cortexkit_role_tool_provider::catalog::CatalogTool;
/// let tool = CatalogTool {
///     name: "example".into(),
///     schema_digest: "digest".into(),
///     semantics: 1,
///     input_schema: serde_json::json!({"type": "object"}),
///     result_ops: None,
///     capabilities: Vec::new(),
///     description: None,
/// };
/// ```
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CatalogTool {
    /// The provider honours `fork_id` without observable changes or approval.
    /// Only true is sent; absence is not read-only. Older catalog readers are
    /// lenient, so emitting the mark needs no request opt-in.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "decode_read_only"
    )]
    pub read_only: bool,
    /// The provider serves this tool with the same name and input schema on
    /// every computer that shares it. Only true is sent; absence is local only.
    /// This mark does not grant sharing or consent on the serving computer.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "decode_remote"
    )]
    pub remote: bool,
    /// The provider's exact tool name, which is also how the user disables it.
    pub name: String,
    /// The digest of the argument schema's structure ([`schema_digest`]):
    /// 64 lowercase hex characters. Description text never changes it. A
    /// call's schema pin names it.
    pub schema_digest: String,
    /// The legacy behaviour version used by `tp1` callers.
    pub semantics: u64,
    /// The semantic version advertised to `tp2` callers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_version"
    )]
    pub version: Option<ToolVersion>,
    /// Call modes this tool serves. Absent means classic only. Providers
    /// validate this with [`check_modes`] and check every call with
    /// [`serves_call_mode`] against the mode on its route bind, not its body.
    ///
    /// Decoding an explicit `["classic"]` normalizes it to `None`; encoding
    /// either representation omits the member. Hash the encoded catalog so
    /// explicitly writing the default cannot change its content digest.
    #[serde(
        default,
        deserialize_with = "decode_modes",
        skip_serializing_if = "is_default_modes"
    )]
    pub modes: Option<Vec<CallMode>>,
    /// The result operations the tool accepts from hooks; `None` means all
    /// of [`RESULT_OPS_ALL`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_ops: Option<Vec<String>>,
    /// Opt-in reply body format. Absence keeps the provider's opaque JSON body
    /// and emits no new catalog bytes. Unknown formats round-trip unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_format: Option<crate::result::ResultFormat>,
    /// Optional hint for hosts that defer tool definitions behind a search.
    /// `Upfront` asks for visibility from the first turn. Hosts may ignore it;
    /// readers treat unknown values as absent but round-trip them unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<ToolLoad>,
    /// Execution semantics, frozen for the run. Only an explicit `pure`
    /// permits the direct-reply custody exemption; absent and unknown do not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<crate::reply_custody::ExecutionMode>,
    /// Capability tags naming what the tool does, for example
    /// `code.outline/v1` or `acme:code.callgraph/v1`. Data only; never in the
    /// module's HELLO manifest.
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Per-tool reply deadline metadata, frozen with the catalog at admission.
    /// Absent metadata leaves the runner's fallback unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    /// Whether a call to this tool can make this provider emit an event.
    ///
    /// `Some(false)` is the provider's promise that no call to this tool,
    /// with any arguments and any op, causes this provider to emit an event:
    /// neither one it publishes directly nor one it relays from an upstream
    /// system (such as a webhook the upstream sends because of the call).
    /// `Some(true)` means it may. `None` (absent) means unknown, and a
    /// consumer must treat it like `Some(true)`; only `Some(false)` lets a
    /// consumer skip a loop check. The declaration covers the whole tool, so
    /// a tool whose ops differ must not declare `false`.
    ///
    /// Absence emits no catalog bytes, so catalogs that never declare it keep
    /// their digests. An explicit JSON `null` decodes as absent, like every
    /// other optional member; any other non-boolean value does not decode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emits_events: Option<bool>,
    /// Top-level string arguments in which an opted-in runner reads output
    /// references. Empty lists emit no bytes, preserving existing digests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_slots: Vec<ReferenceSlot>,
    /// The argument schema, which must be flat (see [`check_flat_schema`]).
    pub input_schema: Value,
}

impl CatalogTool {
    pub fn with_version(mut self, version: ToolVersion) -> Self {
        self.version = Some(version);
        self
    }

    /// Construct the current pin, using `tp2` when the tool declares a version.
    pub fn schema_pin(&self) -> crate::call::VersionedSchemaPin {
        use crate::call::{SchemaPin, ToolMajorPin, VersionedSchemaPin};
        match self.version {
            Some(version) => VersionedSchemaPin::Tp2(ToolMajorPin::new(
                &self.name,
                &self.schema_digest,
                version.major,
            )),
            None => VersionedSchemaPin::Tp1(SchemaPin::new(
                &self.name,
                &self.schema_digest,
                self.semantics,
            )),
        }
    }

    pub fn with_read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Mark this tool as served through federation.
    pub fn with_remote(mut self) -> Self {
        self.remote = true;
        self
    }

    /// Declare reference arguments. Validate with [`check_reference_slots`].
    pub fn with_reference_slots(mut self, slots: Vec<ReferenceSlot>) -> Self {
        self.reference_slots = slots;
        self
    }
    /// A tool with its required identity and schema, and no optional content.
    pub fn new(
        name: impl Into<String>,
        schema_digest: impl Into<String>,
        semantics: u64,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            schema_digest: schema_digest.into(),
            semantics,
            input_schema,
            ..Self::default()
        }
    }

    /// Set the result operations accepted from hooks.
    pub fn with_result_ops(mut self, result_ops: Vec<String>) -> Self {
        self.result_ops = Some(result_ops);
        self
    }

    /// Declare the tool's reply body format.
    pub fn with_result_format(mut self, result_format: crate::result::ResultFormat) -> Self {
        self.result_format = Some(result_format);
        self
    }

    /// Ask the host how to load this tool's definition.
    pub fn with_load(mut self, load: ToolLoad) -> Self {
        self.load = Some(load);
        self
    }

    /// Set execution semantics to freeze with this catalog entry.
    pub fn with_execution_mode(mut self, mode: crate::reply_custody::ExecutionMode) -> Self {
        self.execution_mode = Some(mode);
        self
    }

    /// Set the call modes this tool serves. The classic-only default is
    /// normalized to absence. Validate other lists with [`check_modes`].
    pub fn with_modes(mut self, modes: Vec<CallMode>) -> Self {
        self.modes = Some(modes).filter(|modes| modes.as_slice() != [CallMode::Classic]);
        self
    }

    /// Set the tool's capability tags.
    pub fn with_capabilities(mut self, capabilities: Vec<String>) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Set the tool's description.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the tool's reply deadline metadata. Validate with [`check_reply`].
    pub fn with_reply(mut self, reply: Reply) -> Self {
        self.reply = Some(reply);
        self
    }

    /// Declare whether a call to this tool can make this provider emit an
    /// event. Pass `false` only when no call, with any arguments and any op,
    /// causes an event, published directly or relayed from upstream; see
    /// [`CatalogTool::emits_events`].
    pub fn with_emits_events(mut self, emits_events: bool) -> Self {
        self.emits_events = Some(emits_events);
        self
    }

    pub fn effective_result_ops(&self) -> Vec<&str> {
        match &self.result_ops {
            Some(ops) => ops.iter().map(String::as_str).collect(),
            None => RESULT_OPS_ALL.to_vec(),
        }
    }
}

fn decode_catalog_tools<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Vec<CatalogTool>, D::Error> {
    Vec::<Value>::deserialize(decoder)?
        .into_iter()
        .map(|tool| {
            CatalogTool::deserialize(&tool).map_err(|error| {
                let name = tool
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("<unnamed>");
                serde::de::Error::custom(format!("tool {name}: {error}"))
            })
        })
        .collect()
}

/// A tool version in canonical `MAJOR.MINOR.PATCH` form on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
#[non_exhaustive]
pub struct ToolVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl ToolVersion {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

impl std::fmt::Display for ToolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl std::str::FromStr for ToolVersion {
    type Err = &'static str;

    fn from_str(wire: &str) -> Result<Self, Self::Err> {
        let mut parts = wire.split('.');
        let (Some(major), Some(minor), Some(patch), None) = (
            parts.next().and_then(parse_decimal),
            parts.next().and_then(parse_decimal),
            parts.next().and_then(parse_decimal),
            parts.next(),
        ) else {
            return Err("version must be three canonical decimal u64 components");
        };
        Ok(Self::new(major, minor, patch))
    }
}

impl TryFrom<String> for ToolVersion {
    type Error = &'static str;

    fn try_from(wire: String) -> Result<Self, Self::Error> {
        wire.parse()
    }
}

impl From<ToolVersion> for String {
    fn from(version: ToolVersion) -> Self {
        version.to_string()
    }
}

pub(crate) fn parse_decimal(wire: &str) -> Option<u64> {
    if wire.is_empty()
        || (wire.len() > 1 && wire.starts_with('0'))
        || !wire.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    wire.parse().ok()
}

pub(crate) fn decode_version<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<ToolVersion>, D::Error> {
    ToolVersion::deserialize(decoder)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("invalid version: {error}")))
}

fn decode_read_only<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom(
            "read_only must be true or omitted",
        ))
    }
}

fn decode_remote<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("remote must be true or omitted"))
    }
}

/// A top-level argument containing a token or program source. Kinds are open
/// strings on decode; providers validate them before publishing a catalog.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReferenceSlot {
    pub name: String,
    pub kind: String,
}

impl ReferenceSlot {
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
        }
    }
}

/// The named field a provider must refuse when a slot declaration is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReferenceSlotsProblem {
    pub field: &'static str,
    pub name: Option<String>,
}

/// Check the eight-slot bound, distinct non-empty argument names and kinds.
/// Names are literal top-level keys, never paths into an argument value.
pub fn check_reference_slots(slots: &[ReferenceSlot]) -> Result<(), ReferenceSlotsProblem> {
    let fail = |field, name: Option<String>| ReferenceSlotsProblem { field, name };
    if slots.len() > 8 {
        return Err(fail("reference_slots", None));
    }
    let mut names = std::collections::HashSet::new();
    for slot in slots {
        if slot.name.is_empty() || !names.insert(&slot.name) {
            return Err(fail("reference_slots[].name", Some(slot.name.clone())));
        }
        if slot.kind != "token"
            && !slot
                .kind
                .strip_prefix("source:")
                .is_some_and(|dialect| !dialect.is_empty())
        {
            return Err(fail("reference_slots[].kind", Some(slot.name.clone())));
        }
    }
    Ok(())
}

fn is_default_modes(modes: &Option<Vec<CallMode>>) -> bool {
    modes
        .as_ref()
        .is_none_or(|modes| modes.as_slice() == [CallMode::Classic])
}

fn decode_modes<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<Vec<CallMode>>, D::Error> {
    let modes = Option::<Vec<CallMode>>::deserialize(decoder)?;
    Ok(modes.filter(|modes| modes.as_slice() != [CallMode::Classic]))
}

/// The tool, member and reason reported for invalid mode declarations:
/// an empty list, a duplicate, or an unknown mode.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModesProblem {
    pub tool: String,
    /// The member path within the tool.
    pub member: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for ModesProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.tool, self.member, self.reason)
    }
}

impl std::error::Error for ModesProblem {}

/// Validate a provider's own mode declarations. A runner refuses a failing
/// catalog as `invalid_answer`, naming the tool and `modes`, just as it does
/// for invalid reply metadata. Unknown strings survive decoding for forward
/// compatibility, but a provider may declare only modes it understands.
pub fn check_modes(tool: &CatalogTool) -> Result<(), ModesProblem> {
    let Some(modes) = &tool.modes else {
        return Ok(());
    };
    let problem = |reason| ModesProblem {
        tool: tool.name.clone(),
        member: "modes",
        reason,
    };
    if modes.is_empty() {
        return Err(problem("must not be empty"));
    }
    for (index, mode) in modes.iter().enumerate() {
        if matches!(mode, CallMode::Unknown(_)) {
            return Err(problem("must contain only known call modes"));
        }
        if modes[..index].contains(mode) {
            return Err(problem("must not contain duplicate call modes"));
        }
    }
    Ok(())
}

/// Whether this tool serves a call stamped with `mode` on its route bind.
/// Providers must check this on every tool call before executing it. Absence
/// means classic only; unknown modes are never served, even if an invalid
/// catalog lists the same unknown string.
pub fn serves_call_mode(tool: &CatalogTool, mode: &CallMode) -> bool {
    if matches!(mode, CallMode::Unknown(_)) {
        return false;
    }
    match &tool.modes {
        Some(modes) => modes.contains(mode),
        None => *mode == CallMode::Classic,
    }
}

/// The contract ceiling for `reply.max_ms`, also used for keepalive-enabled
/// calls whose tool declares no reply metadata.
pub const REPLY_MAX_MS: u64 = 86_400_000;

/// The longest reply time a provider declares for one tool, in milliseconds.
/// This is catalog metadata, never part of the argument schema or schema pin.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Reply {
    /// From receiving the request to sending its terminal frame: 1..=86,400,000.
    pub max_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_argument: Option<HoldArgument>,
}

impl Reply {
    /// Declare a fixed maximum reply time. Validate with [`check_reply`].
    pub fn new(max_ms: u64) -> Self {
        Self {
            max_ms,
            hold_argument: None,
        }
    }

    /// Derive the deadline from a numeric hold argument, plus reply grace.
    pub fn with_hold_argument(mut self, hold_argument: HoldArgument) -> Self {
        self.hold_argument = Some(hold_argument);
        self
    }
}

/// A top-level numeric argument that determines how long a tool holds a call.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HoldArgument {
    /// A property declared with type `integer` or `number` in `input_schema`.
    pub name: String,
    /// Used when the call's argument is absent or not an integral number >= 1.
    pub default_ms: u64,
    /// Time allowed for the reply to arrive after the hold.
    pub grace_ms: u64,
}

impl HoldArgument {
    /// Both times must be positive and at most the enclosing [`Reply::max_ms`].
    pub fn new(name: impl Into<String>, default_ms: u64, grace_ms: u64) -> Self {
        Self {
            name: name.into(),
            default_ms,
            grace_ms,
        }
    }
}

/// The system-prompt item's answer, from the same configuration resolution
/// as the catalog in the same reply.
///
/// Non-exhaustive so later optional members are additive: use
/// [`SystemTextAnswer::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SystemTextAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// SHA-256 of the exact UTF-8 bytes of the text, as 64 lowercase hex
    /// ([`system_text_digest`]), present whether or not `text` is.
    pub item_digest: String,
    /// Provider-defined; changes whenever the text this request resolves to
    /// would. Compared only with an earlier `preflight_digest`.
    pub preflight_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition_digest: Option<String>,
    /// The model-facing names of the tools the text was composed for, sorted.
    /// A runner compares them with the tools it fetched for the same
    /// provider and refuses the plan as stale (`text_tool_names`) when they
    /// differ. Required whenever `text` is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_names: Option<Vec<String>>,
    /// The rich UI dialect and catalog this text teaches, declared only by
    /// the module that owns the rich UI catalog, and only on a text that
    /// teaches that dialect against that catalog. Both values are copied
    /// from the catalog's own published export, never re-derived. Omitted
    /// when absent, so an unstamped answer keeps its bytes; a malformed
    /// stamp is refused on decode naming the member at fault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_ui: Option<crate::rich_ui::RichUiStamp>,
}

impl SystemTextAnswer {
    /// An answer with its required digests and no optional content.
    pub fn new(item_digest: impl Into<String>, preflight_digest: impl Into<String>) -> Self {
        Self {
            item_digest: item_digest.into(),
            preflight_digest: preflight_digest.into(),
            ..Self::default()
        }
    }

    /// Set the resolved system-prompt text.
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Name the composition the text was resolved against.
    pub fn with_composition_digest(mut self, composition_digest: impl Into<String>) -> Self {
        self.composition_digest = Some(composition_digest.into());
        self
    }

    /// Set the tool names the text was composed for. They are stored sorted
    /// and deduplicated, so the same set always serializes to the same bytes.
    pub fn with_tool_names<I, S>(mut self, tool_names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut names: Vec<String> = tool_names.into_iter().map(Into::into).collect();
        names.sort();
        names.dedup();
        self.tool_names = Some(names);
        self
    }

    /// Declare the rich UI stamp this text teaches.
    pub fn with_rich_ui(mut self, rich_ui: crate::rich_ui::RichUiStamp) -> Self {
        self.rich_ui = Some(rich_ui);
        self
    }
}

/// Why an argument schema is not flat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlatnessProblem {
    /// The schema is not a JSON object.
    NotAnObject,
    /// The schema's root carries a union keyword.
    RootUnion { keyword: &'static str },
    /// The schema's root `type` is an array, which is a union of types.
    RootTypeArray,
}

/// Check an argument schema is flat: an object with no root-level `anyOf`,
/// `oneOf` or `allOf`, and no root-level `type` array. Unions below the root
/// are allowed.
pub fn check_flat_schema(schema: &Value) -> Result<(), FlatnessProblem> {
    let Some(object) = schema.as_object() else {
        return Err(FlatnessProblem::NotAnObject);
    };
    for keyword in ROOT_UNION_KEYWORDS {
        if object.contains_key(*keyword) {
            return Err(FlatnessProblem::RootUnion { keyword });
        }
    }
    if object.get("type").is_some_and(Value::is_array) {
        return Err(FlatnessProblem::RootTypeArray);
    }
    Ok(())
}

/// Why a tool's reply metadata makes a catalog answer invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReplyProblem {
    pub tool: String,
    /// The member path within the tool, such as `reply.max_ms`.
    pub member: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for ReplyProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.tool, self.member, self.reason)
    }
}

impl std::error::Error for ReplyProblem {}

/// Validate per-tool reply metadata. A runner refuses a failing catalog as
/// `invalid_answer`, naming the tool and the member this check reports.
pub fn check_reply(tool: &CatalogTool) -> Result<(), ReplyProblem> {
    let Some(reply) = &tool.reply else {
        return Ok(());
    };
    let problem = |member, reason| ReplyProblem {
        tool: tool.name.clone(),
        member,
        reason,
    };
    if !(1..=REPLY_MAX_MS).contains(&reply.max_ms) {
        return Err(problem("reply.max_ms", "must be between 1 and 86,400,000"));
    }
    if let Some(hold) = &reply.hold_argument {
        for (member, ms) in [
            ("reply.hold_argument.default_ms", hold.default_ms),
            ("reply.hold_argument.grace_ms", hold.grace_ms),
        ] {
            if ms == 0 || ms > reply.max_ms {
                return Err(problem(member, "must be between 1 and reply.max_ms"));
            }
        }
        let property = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get(&hold.name));
        let Some(property) = property else {
            return Err(problem(
                "reply.hold_argument.name",
                "must name a top-level input_schema property",
            ));
        };
        if !matches!(
            property.get("type").and_then(Value::as_str),
            Some("integer" | "number")
        ) {
            return Err(problem(
                "reply.hold_argument.name",
                "input_schema property must declare type integer or number",
            ));
        }
    }
    Ok(())
}

/// Compute how long a runner waits for one call's terminal frame, using frozen,
/// validated reply metadata and the call's coerced arguments. This never changes
/// the arguments or the provider's limits, and never lowers the runner's fallback.
pub fn reply_deadline_ms(reply: Option<&Reply>, arguments: &Value, runner_fallback_ms: u64) -> u64 {
    let Some(reply) = reply else {
        return runner_fallback_ms;
    };
    let deadline = match &reply.hold_argument {
        None => reply.max_ms,
        Some(hold) => {
            let ms = arguments
                .get(&hold.name)
                .and_then(|value| {
                    value.as_u64().filter(|ms| *ms >= 1).or_else(|| {
                        value
                            .as_f64()
                            .filter(|ms| ms.is_finite() && *ms >= 1.0 && ms.fract() == 0.0)
                            .map(|ms| ms as u64)
                    })
                })
                .unwrap_or(hold.default_ms);
            ms.saturating_add(hold.grace_ms).min(reply.max_ms)
        }
    };
    deadline.max(runner_fallback_ms)
}

/// Compute a call's deadline when both provider and consumer may opt in to
/// [`crate::CALL_KEEPALIVE_CAPABILITY`].
///
/// Set `keepalive` only when the provider's manifest and the consumer's route
/// bind both declare the capability. Without reply metadata, such a pair uses
/// [`REPLY_MAX_MS`] instead of the runner's fallback. Declared reply metadata
/// uses [`reply_deadline_ms`] unchanged, including its fallback floor. The
/// independent [`crate::KEEPALIVE_SILENCE_MS`] timer can end the call sooner.
pub fn reply_deadline_ms_with_keepalive(
    reply: Option<&Reply>,
    arguments: &Value,
    runner_fallback_ms: u64,
    keepalive: bool,
) -> u64 {
    if keepalive && reply.is_none() {
        REPLY_MAX_MS
    } else {
        reply_deadline_ms(reply, arguments, runner_fallback_ms)
    }
}

/// Schema keywords whose value is one subschema.
const SUBSCHEMA_KEYWORDS: &[&str] = &[
    "items",
    "additionalItems",
    "additionalProperties",
    "unevaluatedItems",
    "unevaluatedProperties",
    "not",
    "if",
    "then",
    "else",
    "contains",
    "propertyNames",
];

/// Schema keywords whose value is an array of subschemas.
const SUBSCHEMA_ARRAY_KEYWORDS: &[&str] = &["prefixItems", "anyOf", "oneOf", "allOf"];

/// Schema keywords whose value maps names to subschemas. The names are part
/// of the structure (a property may itself be called `description`), so only
/// the subschemas under them are stripped.
const SUBSCHEMA_MAP_KEYWORDS: &[&str] = &[
    "properties",
    "patternProperties",
    "dependentSchemas",
    "$defs",
    "definitions",
];

/// The structural form of an argument schema: the schema with the
/// `description` keyword removed from every schema object in it.
///
/// Only schema objects lose `description`: the root, and every subschema
/// reached through the keywords above. Property names are kept even when a
/// property is called `description`, and data values (`enum`, `const`,
/// `default`, `examples`) and unknown keywords are kept verbatim.
pub fn structural_schema(schema: &Value) -> Value {
    let Value::Object(object) = schema else {
        return schema.clone();
    };
    let mut out = Map::new();
    for (key, value) in object {
        if key == "description" {
            continue;
        }
        let value = if SUBSCHEMA_KEYWORDS.contains(&key.as_str()) {
            structural_schema(value)
        } else if SUBSCHEMA_ARRAY_KEYWORDS.contains(&key.as_str()) {
            match value {
                Value::Array(items) => Value::Array(items.iter().map(structural_schema).collect()),
                other => other.clone(),
            }
        } else if SUBSCHEMA_MAP_KEYWORDS.contains(&key.as_str()) {
            match value {
                Value::Object(map) => Value::Object(
                    map.iter()
                        .map(|(name, sub)| (name.clone(), structural_schema(sub)))
                        .collect(),
                ),
                other => other.clone(),
            }
        } else {
            value.clone()
        };
        out.insert(key.clone(), value);
    }
    Value::Object(out)
}

/// Why a schema digest could not be computed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaDigestError(pub String);

impl std::fmt::Display for SchemaDigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "schema cannot be canonicalized: {}", self.0)
    }
}

impl std::error::Error for SchemaDigestError {}

/// A tool's `schema_digest`: SHA-256 of the RFC 8785 (JCS) canonical JSON of
/// [`structural_schema`], as 64 lowercase hex characters.
///
/// It covers the schema's structure (property names, types, `required`,
/// enums, bounds and every other keyword) and never description text, so a
/// deploy that only rewrites descriptions keeps every pin valid.
pub fn schema_digest(schema: &Value) -> Result<String, SchemaDigestError> {
    let bytes = serde_jcs::to_vec(&structural_schema(schema))
        .map_err(|e| SchemaDigestError(e.to_string()))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A `composition_digest`: SHA-256 of the RFC 8785 (JCS) canonical JSON of the
/// composition object exactly as the caller sent it, as 64 lowercase hex
/// characters.
///
/// Unlike [`schema_digest`] nothing is stripped first: the composition is
/// opaque to providers, so every byte of it is what the runner and the
/// provider must agree on. Canonicalizing first makes the digest independent
/// of key order and whitespace, so two sides that build the same object hash
/// the same bytes.
pub fn composition_digest(composition: &Value) -> Result<String, SchemaDigestError> {
    let bytes = serde_jcs::to_vec(composition).map_err(|e| SchemaDigestError(e.to_string()))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A system-text item's `item_digest`: SHA-256 of the exact UTF-8 bytes of
/// the text, as 64 lowercase hex characters.
///
/// The text itself is hashed, not a JSON object wrapping it, so a runner can
/// check a fetched `text` against the digest by hashing what it received.
/// `preflight_digest` is not defined by this function: a provider may digest
/// its inputs instead, as long as it changes whenever the text would.
pub fn system_text_digest(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `digest` has the `schema_digest` form: 64 lowercase hex characters.
pub fn is_schema_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::vectors;

    #[test]
    fn catalog_model_vectors_check_the_exact_shape() {
        let vectors = vectors::load("catalog-model.json");
        for case in vectors["accept"].as_array().unwrap() {
            let params = serde_json::from_value(case["params"].clone()).unwrap();
            assert!(check_model_param(&params).is_ok(), "{}", case["name"]);
        }
        for case in vectors["refuse"].as_array().unwrap() {
            let params = serde_json::from_value(case["params"].clone()).unwrap();
            let error = check_model_param(&params).unwrap_err();
            assert_eq!(error.code, case["error"]["code"], "{}", case["name"]);
            assert_eq!(
                serde_json::to_value(error).unwrap()["detail"],
                case["error"]["detail"],
                "{}",
                case["name"]
            );
        }
        for model in [
            json!(null),
            json!([]),
            json!(17),
            json!({"provider": "", "model": "m"}),
            json!({"provider": "p", "model": 17}),
            json!({"provider": "p"}),
            json!({"provider": "p", "model": "m", "extra": true}),
        ] {
            let params = serde_json::from_value(json!({"model": model})).unwrap();
            assert_eq!(
                errors::invalid_request_field(&check_model_param(&params).unwrap_err()),
                Some("params.model")
            );
        }
    }

    #[test]
    fn catalog_tools_vectors_check_shape_selection_and_order() {
        let vectors = vectors::load("catalog-tools.json");
        let served: Vec<_> = vectors["served"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| CatalogTool {
                name: name.as_str().unwrap().into(),
                ..CatalogTool::default()
            })
            .collect();
        for case in vectors["accept"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            assert!(check_tools_param(params).is_ok(), "{}", case["name"]);
            let selected = select_tools(params, &served).unwrap();
            let selection = select_tools_omitting(params, &served).unwrap();
            assert_eq!(selection.tools, selected, "{}", case["name"]);
            assert_eq!(selection.omitted, None, "{}", case["name"]);
            let names: Vec<_> = selected.iter().map(|tool| &tool.name).collect();
            assert_eq!(json!(names), case["selected"], "{}", case["name"]);
        }
        let unserved = &vectors["unserved"];
        for case in vectors["refuse"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            assert_tools_refusal(case, check_tools_param(params).unwrap_err());
            assert_tools_refusal(case, select_tools(params, &served).unwrap_err());
            assert_tools_refusal(case, select_tools_omitting(params, &served).unwrap_err());
        }
        let params = unserved["params"].as_object().unwrap();
        assert!(check_tools_param(params).is_ok());
        assert_tools_refusal(unserved, select_tools(params, &served).unwrap_err());
        assert_tools_refusal(
            unserved,
            select_tools_omitting(params, &served).unwrap_err(),
        );
    }

    #[test]
    fn catalog_tools_omit_vectors_check_selection_and_refusals() {
        let vectors = vectors::load("catalog-tools.json");
        let served: Vec<_> = vectors["served"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| CatalogTool {
                name: name.as_str().unwrap().into(),
                ..CatalogTool::default()
            })
            .collect();
        for case in vectors["omit"]["accept"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            assert!(check_tools_param(params).is_ok(), "{}", case["name"]);
            let selection = select_tools_omitting(params, &served).unwrap();
            assert_eq!(
                json!(&selection.omitted),
                case["omitted"],
                "{}",
                case["name"]
            );
            let selected = if params.contains_key("direct") {
                assert!(check_direct_param(params).is_ok(), "{}", case["name"]);
                select_direct(params, &selection.tools).unwrap()
            } else {
                selection.tools.clone()
            };
            let names: Vec<_> = selected.iter().map(|tool| &tool.name).collect();
            assert_eq!(json!(names), case["selected"], "{}", case["name"]);
        }
        for case in vectors["omit"]["refuse"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            assert_tools_refusal(case, check_tools_param(params).unwrap_err());
            assert_tools_refusal(case, select_tools_omitting(params, &served).unwrap_err());
        }
        for case in vectors["refuse"].as_array().unwrap() {
            let mut params = case["params"].as_object().unwrap().clone();
            params.insert("tools_missing".into(), json!("omit"));
            assert_tools_refusal(case, check_tools_param(&params).unwrap_err());
            assert_tools_refusal(case, select_tools_omitting(&params, &served).unwrap_err());
        }
        for value in [json!(null), json!(true), json!("Omit"), json!(["omit"])] {
            let params = json!({"tools": ["example_read"], "tools_missing": value});
            let params = params.as_object().unwrap();
            for result in [
                check_tools_param(params),
                select_tools_omitting(params, &served).map(|_| ()),
            ] {
                assert_eq!(
                    errors::invalid_request_field(&result.unwrap_err()),
                    Some("params.tools_missing"),
                    "{value}"
                );
            }
        }
    }

    #[test]
    fn catalog_tools_select_tools_still_refuses_an_unserved_name_with_omit() {
        let vectors = vectors::load("catalog-tools.json");
        let served: Vec<_> = vectors["served"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| CatalogTool {
                name: name.as_str().unwrap().into(),
                ..CatalogTool::default()
            })
            .collect();
        let case = &vectors["omit"]["accept"][0];
        let params = case["params"].as_object().unwrap();
        assert_eq!(
            errors::invalid_request_field(&select_tools(params, &served).unwrap_err()),
            Some("params.tools[1]")
        );
    }

    #[test]
    fn catalog_direct_vectors_check_shape_selection_and_order() {
        let vectors = vectors::load("catalog-direct.json");
        let served: Vec<_> = vectors["served"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| CatalogTool {
                name: name.as_str().unwrap().into(),
                ..CatalogTool::default()
            })
            .collect();
        for case in vectors["accept"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            assert!(check_direct_param(params).is_ok(), "{}", case["name"]);
            let selected = select_tools(params, &served).unwrap();
            let direct = select_direct(params, &selected).unwrap();
            let names: Vec<_> = direct.iter().map(|tool| &tool.name).collect();
            assert_eq!(json!(names), case["selected"], "{}", case["name"]);
        }
        for case in vectors["refuse"].as_array().unwrap() {
            let params = case["params"].as_object().unwrap();
            let selected = select_tools(params, &served).unwrap();
            assert_tools_refusal(case, check_direct_param(params).unwrap_err());
            assert_tools_refusal(case, select_direct(params, &selected).unwrap_err());
        }
    }

    #[test]
    fn catalog_text_override_absence_preserves_wire_bytes() {
        let request = CatalogRequest::new(Map::new()).with_preset("default");
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"params":{},"preset":"default"}"#
        );
        let answer = CatalogAnswer::new("generation", "catalog-digest");
        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"generation":"generation","catalog_digest":"catalog-digest","tools":[]}"#
        );
    }

    #[test]
    fn catalog_text_override_vectors_pin_the_wire_shape() {
        let vectors = vectors::load("catalog-text-override.json");
        let full = &vectors["accept"][0];
        let stamp = &full["answer"]["text_override"];
        let name = stamp["name"].as_str().unwrap();
        let request = CatalogRequest::new(Map::new()).with_text_override(name);
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"params": full["params"]})
        );

        let digest = format!(
            "{:x}",
            Sha256::digest(full["fixture_bytes"].as_str().unwrap())
        );
        assert_eq!(stamp["digest"], digest);
        let answer = CatalogAnswer::new("test-generation", "test-overridden-catalog-digest")
            .with_text_override(CatalogTextOverride::new(name, digest));
        assert_eq!(serde_json::to_value(&answer).unwrap(), full["answer"]);
        let mut future_answer = full["answer"].clone();
        future_answer["text_override"]["future_member"] = json!(true);
        assert_eq!(
            serde_json::from_value::<CatalogAnswer>(future_answer).unwrap(),
            answer
        );

        let digest_only = &vectors["digest_only"];
        assert_eq!(
            serde_json::to_value(request.with_digest_only(true)).unwrap(),
            json!({"params": digest_only["params"], "digest_only": digest_only["digest_only"]})
        );
        let digest_answer = &digest_only["answer"];
        assert_eq!(digest_answer.as_object().unwrap().len(), 2);
        let digest_answer: CatalogAnswer = serde_json::from_value(digest_answer.clone()).unwrap();
        assert_eq!(digest_answer.generation, answer.generation);
        assert_eq!(digest_answer.catalog_digest, answer.catalog_digest);
        assert!(digest_answer.text_override.is_none());

        let refusal = &vectors["refuse"][0]["error"];
        assert_eq!(refusal["code"], errors::INVALID_REQUEST);
        assert_eq!(refusal["detail"]["field"], "params.text_override");
        assert_eq!(refusal["detail"]["reason"], crate::UNKNOWN_OVERRIDE);
    }

    fn assert_tools_refusal(case: &Value, error: ErrorBody) {
        assert_eq!(error.code, case["error"]["code"], "{}", case["name"]);
        assert_eq!(
            serde_json::to_value(error).unwrap()["detail"],
            case["error"]["detail"],
            "{}",
            case["name"]
        );
    }

    #[test]
    fn catalog_tools_selection_reports_an_earlier_unserved_name_before_a_shape_error() {
        let served = [CatalogTool {
            name: "example_read".into(),
            ..CatalogTool::default()
        }];
        let params = json!({"tools": ["provider.example_read", ""]});
        let params = params.as_object().unwrap();
        assert_eq!(
            errors::invalid_request_field(&check_tools_param(params).unwrap_err()),
            Some("params.tools[1]")
        );
        assert_eq!(
            errors::invalid_request_field(&select_tools(params, &served).unwrap_err()),
            Some("params.tools[0]")
        );
        let mut params = params.clone();
        params.insert("tools_missing".into(), json!("omit"));
        assert_eq!(
            errors::invalid_request_field(&select_tools_omitting(&params, &served).unwrap_err()),
            Some("params.tools[1]")
        );
    }

    #[test]
    fn schema_vectors_check_as_recorded() {
        let vectors = vectors::load("catalog-schemas.json");
        for case in vectors["flat"].as_array().unwrap() {
            assert_eq!(
                check_flat_schema(&case["schema"]),
                Ok(()),
                "{}",
                case["name"]
            );
        }
        for case in vectors["not_flat"].as_array().unwrap() {
            assert!(
                check_flat_schema(&case["schema"]).is_err(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn catalog_vectors_decode_as_recorded() {
        let vectors = vectors::load("catalog-answers.json");
        let full: CatalogAnswer = serde_json::from_value(vectors["full"].clone()).unwrap();
        assert_eq!(full.tools[0].effective_result_ops(), ["prepend", "append"]);
        assert_eq!(full.tools[1].effective_result_ops(), RESULT_OPS_ALL);
        assert_eq!(full.tools[1].semantics, 3);
        assert!(full.declares(session_capabilities::LATE_RESULTS));
        assert!(!full.declares(session_capabilities::HOST_PARAMS));

        let digest: CatalogAnswer = serde_json::from_value(vectors["digest_only"].clone()).unwrap();
        assert!(digest.tools.is_empty());
        assert_eq!(digest.generation, full.generation);
        assert_eq!(digest.catalog_digest, full.catalog_digest);
        for tool in &full.tools {
            assert_eq!(
                schema_digest(&tool.input_schema).as_ref(),
                Ok(&tool.schema_digest)
            );
        }

        for case in vectors["refused_tools"].as_array().unwrap() {
            assert!(
                serde_json::from_value::<CatalogTool>(case["tool"].clone()).is_err(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn a_request_carries_the_composition_verbatim() {
        let request: CatalogRequest = serde_json::from_value(json!({
            "params": {},
            "preset": "main",
            "composition": {"anything": [1, {"nested": true}]},
            "digest_only": true
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&request).unwrap()["composition"],
            json!({"anything": [1, {"nested": true}]})
        );
    }

    #[test]
    fn catalog_request_vectors_round_trip_and_omit_absent_members() {
        let vectors = vectors::load("catalog-requests.json");
        let cases = vectors["round_trip"].as_array().unwrap();
        let params: Map<String, Value> =
            serde_json::from_value(json!({"max_results": 50})).unwrap();
        // The `round_trip` requests of `catalog-requests.json`, in its order,
        // built with the constructor and setters, so the builder's output is
        // checked against the recorded wire form too.
        let text_params: Map<String, Value> =
            serde_json::from_value(json!({"tone": "brief"})).unwrap();
        let built = [
            CatalogRequest::new(params.clone()),
            CatalogRequest::new(params.clone()).with_preset("default"),
            CatalogRequest::new(params.clone())
                .with_system_text(SystemTextItem::new(text_params.clone()).with_preset("default")),
            CatalogRequest::new(params).with_system_text(SystemTextItem::new(text_params)),
        ];
        assert_eq!(cases.len(), built.len());
        for (case, built) in cases.iter().zip(built) {
            let name = &case["name"];
            let decoded: CatalogRequest = serde_json::from_value(case["request"].clone()).unwrap();
            assert_eq!(decoded, built, "{name}");
            let encoded = serde_json::to_value(&decoded).unwrap();
            // An absent member is named by its path: `preset` at the top
            // level, or `system_text.preset` inside the system-text item.
            for member in case["absent"].as_array().unwrap() {
                let member = member.as_str().unwrap();
                let (parent, key) = match member.split_once('.') {
                    Some((parent, key)) => (&encoded[parent], key),
                    None => (&encoded, member),
                };
                assert!(
                    !parent.as_object().unwrap().contains_key(key),
                    "{name}: the encoding carries absent member {member}: {encoded}"
                );
            }
            // Byte for byte, in canonical (JCS) form, so the comparison does
            // not depend on member order.
            assert_eq!(
                serde_jcs::to_string(&decoded).unwrap(),
                serde_jcs::to_string(&case["request"]).unwrap(),
                "{name}"
            );
            assert_eq!(encoded, case["request"], "{name}");
        }
    }

    #[test]
    fn a_system_text_item_with_a_preset_encodes_exactly_as_before() {
        // Before the preset became optional, an item encoded as
        // `{"preset": ..., "params": ...}` in this member order. A present
        // preset must keep exactly those bytes, so digests and stored
        // requests that cover the item do not change.
        let params: Map<String, Value> = serde_json::from_value(json!({"tone": "brief"})).unwrap();
        let item = SystemTextItem::new(params.clone()).with_preset("default");
        assert_eq!(
            serde_json::to_string(&item).unwrap(),
            r#"{"preset":"default","params":{"tone":"brief"}}"#
        );
        // Without a preset the member is omitted, never sent as `null`, and
        // a decoded item without one reads as `None`.
        let item = SystemTextItem::new(params);
        assert_eq!(
            serde_json::to_string(&item).unwrap(),
            r#"{"params":{"tone":"brief"}}"#
        );
        let decoded: SystemTextItem =
            serde_json::from_str(r#"{"params":{"tone":"brief"}}"#).unwrap();
        assert_eq!(decoded.preset, None);
        let decoded: SystemTextItem =
            serde_json::from_str(r#"{"preset":null,"params":{}}"#).unwrap();
        assert_eq!(decoded.preset, None);
    }

    #[test]
    fn an_unknown_preset_is_well_formed_and_refused_by_naming_it() {
        // A preset is the provider's to define, so the wire accepts any
        // string; the provider refuses one it does not define, naming the
        // field, with exactly the error body `catalog-requests.json` records.
        let vectors = vectors::load("catalog-requests.json");
        for case in vectors["refused"].as_array().unwrap() {
            let name = &case["name"];
            let request: CatalogRequest = serde_json::from_value(case["request"].clone()).unwrap();
            assert!(request.preset.is_some(), "{name}");
            let error: subc_protocol::ErrorBody =
                serde_json::from_value(case["error"].clone()).unwrap();
            assert_eq!(
                crate::errors::invalid_request_field(&error),
                Some("preset"),
                "{name}"
            );
            assert_eq!(
                serde_json::to_value(crate::errors::invalid_request("preset", "m")).unwrap(),
                case["error"],
                "{name}"
            );
        }
    }

    #[test]
    fn system_text_digest_hashes_the_text_bytes_not_a_wrapper() {
        // FIPS 180-2 test vectors.
        assert_eq!(
            system_text_digest(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            system_text_digest("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // A provider that hashed the canonical JSON of `{"text": ...}` produced
        // a different digest for the same text, which runners refused.
        let wrapped = composition_digest(&serde_json::json!({ "text": "abc" })).unwrap();
        assert_ne!(system_text_digest("abc"), wrapped);
        // Non-ASCII text hashes its UTF-8 bytes.
        assert!(is_schema_digest(&system_text_digest("café")));
    }

    #[test]
    fn composition_digest_vectors_hold() {
        // Each vector carries the composition, its canonical (JCS) bytes and
        // the digest, so a runner and a provider in any language can check
        // that they hash the same bytes.
        let vectors = vectors::load("composition-digest.json");
        for case in vectors["digests"].as_array().unwrap() {
            let canonical = serde_jcs::to_string(&case["composition"]).unwrap();
            assert_eq!(canonical, case["jcs"].as_str().unwrap(), "{}", case["name"]);
            assert_eq!(
                composition_digest(&case["composition"]).unwrap(),
                case["composition_digest"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
        for case in vectors["same_digest"].as_array().unwrap() {
            assert_eq!(
                composition_digest(&case["a"]).unwrap(),
                composition_digest(&case["b"]).unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn schema_digest_vectors_hold() {
        let vectors = vectors::load("schema-digest.json");
        for case in vectors["digests"].as_array().unwrap() {
            let digest = schema_digest(&case["schema"]).unwrap();
            assert!(is_schema_digest(&digest));
            assert_eq!(
                digest,
                case["schema_digest"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn descriptions_never_change_the_schema_digest() {
        let vectors = vectors::load("schema-digest.json");
        for case in vectors["same_digest"].as_array().unwrap() {
            assert_eq!(
                schema_digest(&case["a"]),
                schema_digest(&case["b"]),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn structural_changes_always_change_the_schema_digest() {
        let vectors = vectors::load("schema-digest.json");
        for case in vectors["different_digest"].as_array().unwrap() {
            assert_ne!(
                schema_digest(&case["a"]),
                schema_digest(&case["b"]),
                "{}",
                case["name"]
            );
        }
    }

    fn removed_vectors() -> Value {
        serde_json::from_str(crate::vectors::CATALOG_REMOVED_JSON).unwrap()
    }

    #[test]
    fn catalog_removed_vectors_check_requests_and_selection() {
        let vectors = removed_vectors();
        assert_eq!(vectors["capability"], crate::CATALOG_REMOVED);
        let base: CatalogAnswer = serde_json::from_value(vectors["catalog"].clone()).unwrap();
        let candidates: Vec<RemovedTool> =
            serde_json::from_value(vectors["candidates"].clone()).unwrap();
        for case in vectors["accept"].as_array().unwrap() {
            let request: CatalogRequest = serde_json::from_value(case["request"].clone()).unwrap();
            let eligible: Option<Vec<RemovedTool>> = case
                .get("eligible_candidates")
                .map(|entries| serde_json::from_value(entries.clone()).unwrap());
            let selection = select_tools_omitting(&request.params, &base.tools).unwrap();
            assert_eq!(
                serde_json::to_value(selection.omitted).unwrap(),
                case["omitted"]
            );
            let removed = select_removed(
                &request,
                eligible.as_deref().unwrap_or(&candidates),
                selection.tools.iter().map(|tool| tool.name.as_str()),
            )
            .unwrap();
            let reply = serde_json::to_value(
                base.clone()
                    .with_tools(selection.tools.into_iter().cloned().collect())
                    .with_removed(removed),
            )
            .unwrap();
            assert_eq!(
                reply.get("removed"),
                case.get("removed"),
                "{}",
                case["name"]
            );
            assert_eq!(reply["generation"], vectors["catalog"]["generation"]);
            assert_eq!(
                reply["catalog_digest"],
                vectors["catalog"]["catalog_digest"]
            );
        }
        for case in vectors["refuse"].as_array().unwrap() {
            let error = check_removed_param(case["params"].as_object().unwrap()).unwrap_err();
            assert_tools_refusal(case, error);
        }
        let request = CatalogRequest::default().with_removed(true);
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"params": {"removed": true}})
        );
    }

    #[test]
    fn catalog_removed_reader_keeps_the_rest_of_the_catalog() {
        let vectors = removed_vectors();
        for case in vectors["reader"].as_array().unwrap() {
            let mut wire = vectors["catalog"].clone();
            if let Some(removed) = case.get("removed") {
                wire["removed"] = removed.clone();
            }
            let answer: CatalogAnswer = serde_json::from_value(wire).unwrap();
            assert_eq!(
                json!(answer.read_removed().collect::<Vec<_>>()),
                case["kept"],
                "{}",
                case["name"]
            );
            let ordinary = serde_json::to_value(answer.with_removed(Vec::new())).unwrap();
            assert_eq!(ordinary, vectors["catalog"]);
        }
    }

    #[test]
    fn catalog_removed_bounds_count_bytes_and_ignore_the_wire_tail() {
        let vectors = removed_vectors();
        let request = CatalogRequest::default().with_removed(true);
        let bounds = &vectors["bounds"];
        for case in bounds["messages"].as_array().unwrap() {
            let notice = RemovedTool::new(
                "brindle_old",
                case["text"]
                    .as_str()
                    .unwrap()
                    .repeat(case["repeat"].as_u64().unwrap() as usize),
            );
            let selected = select_removed(&request, std::slice::from_ref(&notice), []).unwrap();
            let mut wire = vectors["catalog"].clone();
            wire["removed"] = json!([notice]);
            let decoded: CatalogAnswer = serde_json::from_value(wire).unwrap();
            let valid = case["valid"].as_bool().unwrap();
            assert_eq!(!selected.is_empty(), valid);
            assert_eq!(decoded.read_removed().next().is_some(), valid);
        }
        let count = &bounds["count"];
        let mut candidates: Vec<_> = (0..count["candidates"].as_u64().unwrap())
            .map(|index| RemovedTool::new(format!("brindle_old_{index}"), "Retired."))
            .collect();
        let selected = select_removed(&request, &candidates, []).unwrap();
        assert_eq!(json!(selected.len()), count["max_sent"]);
        assert_eq!(selected, candidates[..selected.len()]);

        candidates[0].message.clear();
        let mut wire = vectors["catalog"].clone();
        wire["removed"] = json!(candidates);
        let decoded: CatalogAnswer = serde_json::from_value(wire).unwrap();
        let kept: Vec<_> = decoded.read_removed().collect();
        assert_eq!(json!(kept.len()), count["kept_after_one_invalid"]);
        assert_eq!(kept.last().unwrap().name, "brindle_old_127");
    }
}
