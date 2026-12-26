//! A reference in-process tool provider, used ONLY to test the runner.
//!
//! Conformance runs against real modules. This fake exists so the runner's
//! own tests can show that each case passes a provider that keeps the
//! contract and fails one that breaks it, so it must be no more capable than
//! a real module. The property it models:
//!
//! > A single tool provider that serves `role.describe`, `tool.catalog` and
//! > four tools, holds approval-gated calls in a durable log keyed
//! > `(carrier, call_key)`, answers `tool.withdraw` from that log, keeps a
//! > late-result log per custodian, and after a kill knows only what its log
//! > holds.
//!
//! Everything it knows reaches the runner only as frames on a route; it has
//! no side channel into the runner. Its kills are fault hooks inside one
//! process, so it reports [`KillMechanism::FaultHook`], never a real process
//! kill, and a run against it can never pass the real-kill rule.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use async_trait::async_trait;
use cortexkit_role_tool_provider_conformance::{
    harness::{
        Harness, HarnessError, KillMechanism, KillPoint, KillReport, PointDeclaration, RouteStamp,
        Trigger,
    },
    wire::{
        call::{
            check_versioned_call, SchemaPin, ToolCallRequest, VersionedSchemaPin, CALL_KEY_FIELD,
            STEP_FIELD,
        },
        catalog::{
            check_model_param, composition_digest, schema_digest, select_direct, select_removed,
            select_tools, serves_call_mode, system_text_digest, CatalogRequest, CatalogTool,
            RemovedTool, ToolVersion,
        },
        consumer_reads_held_reply_v1, consumer_reads_tool_result_v1,
        describe::{Major, RoleDescribe},
        errors,
        late_results::{
            check_since, kinds, reasons, AckRequest, Cursor, LateEntry, LateResultsReply,
            LateResultsRequest,
        },
        ops, points,
        scope::ScopeIdentity,
        views::{ViewTool, ViewsRequest},
        withdraw::{
            check_record_scope, parse_withdraw_request, resolve_carrier, CallerProblem,
            CarrierResolution, CompletedResult, StartedOutcome, WithdrawAnswer,
        },
        CallMode, CATALOG_DIRECT, CATALOG_MODEL, CATALOG_REMOVED, CATALOG_TEXT_OVERRIDE,
        CATALOG_TOOLS, OVERRIDE_INVALID, REQUIRED_OPS, TOOL_VIEWS_CAPABILITY, UNKNOWN_OVERRIDE,
    },
    CallModeProbe, CallSpec, Capability, CatalogTextOverrideProbe, Exchange,
    InitialToolVersionFixture, MinorVersionProbe, ObservedFrame, RouteFailure, ScopedPrincipals,
    ToolProviderSubject, ToolRoute, ToolVersionFixture,
};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug)]
pub enum ViewDefect {
    MissingNow,
    UndeclaredField,
    MissingReadIds,
}
use subc_protocol::ErrorBody;

pub const QUICK: &str = "echo";
const VERSION_ARGUMENT_ERROR: &str = "bad_arguments";
const CONFIGURED_OVERRIDE: &str = "fake.benchmark";
const OVERRIDE_FILE_BYTES: &str = "fake override file contents";

fn version_schema(minor: u64) -> Value {
    let mut schema = json!({"type":"object", "properties":{"text":{"type":"string"}}});
    if minor >= 1 {
        schema["properties"]["style"] = json!({"type":"string"});
    }
    if minor >= 2 {
        schema["properties"]["locale"] = json!({"type":"string"});
    }
    schema
}

fn shipped_version_pin(minor: u64) -> String {
    SchemaPin::new(QUICK, schema_digest(&version_schema(minor)).unwrap(), 7)
        .encode()
        .unwrap()
}

fn newer_version_probe(major: u64) -> MinorVersionProbe {
    MinorVersionProbe {
        version: ToolVersion::new(major, 2, 0),
        input_schema: version_schema(2),
        arguments: json!({"text":"hello", "locale":"en"}),
    }
}

fn version_fixture() -> ToolVersionFixture {
    ToolVersionFixture {
        tool: QUICK.into(),
        older: MinorVersionProbe {
            version: ToolVersion::new(2, 0, 0),
            input_schema: version_schema(0),
            arguments: json!({"text":"hello"}),
        },
        newer: newer_version_probe(2),
        shipped_tp1: shipped_version_pin(0),
        argument_refusal_code: VERSION_ARGUMENT_ERROR.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionDefect {
    RefuseOlder,
    AcceptUnknownArgument,
    WrongArgumentRefusalCode,
    IncorrectMajorDetail,
    AcceptMalformed,
    ForgetShipped,
    MissingFixture,
    WrongInitialShippedDigest,
}
pub const SLOW: &str = "sleep";
pub const HELD: &str = "effect";
pub const DISABLED: &str = "danger";
const GENERATION: &str = "fake-gen-1";
/// The fake's default variant, which its catalog arguments name.
const DEFAULT_PRESET: &str = "default";
/// The fake's other variant, with its own system text.
const LEAN_PRESET: &str = "lean";
/// Every preset the fake serves, as its preset-less catalog answer lists them.
const SERVED_PRESETS: &[&str] = &[DEFAULT_PRESET, LEAN_PRESET];
/// The preset `Defects::list_refused_preset` lists but the fake refuses.
pub const REFUSED_LISTED_PRESET: &str = "ghost";
fn ordinary_params() -> Map<String, Value> {
    serde_json::from_value(json!({"scope": "workspace"})).unwrap()
}
/// Quotes, non-ASCII text, newlines and trailing spaces must all be hashed
/// exactly as returned, without JSON escaping or whitespace normalization.
pub const SYSTEM_TEXT: &str = "Use \"echo\" for café.\nKeep trailing whitespace. \n";

/// The lean preset's system text, which differs from the default's.
pub const LEAN_SYSTEM_TEXT: &str = "Use echo.\n";

/// The fake's `preflight_digest`: a digest of its inputs (preset and template),
/// deliberately different from the text digest, so the suite proves it never
/// requires the two to be equal.
pub fn system_text_preflight_digest() -> String {
    composition_digest(&json!({ "preset": DEFAULT_PRESET, "template": SYSTEM_TEXT })).unwrap()
}

#[derive(Clone, Copy, Debug)]
pub enum SystemTextDefect {
    MissingAnswer,
    MissingText,
    WrappedDigests,
    WrappedItemDigest,
    WrappedPreflightDigest,
    UppercaseItemDigest,
    UppercasePreflightDigest,
    MissingItemDigest,
    MissingPreflightDigest,
    MissingToolNames,
    UnsortedToolNames,
    DuplicateToolNames,
    ChangingItemDigest,
    ChangingPreflightDigest,
}

/// Fixture variations and deliberate contract breaks for runner tests.
#[derive(Clone, Copy, Debug)]
pub enum LateCustodyDefect {
    OwnerInsteadOfCarrier,
    CopyToOwner,
    DuplicateCarrierEntry,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum WithdrawEpochs {
    #[default]
    OwnAndLater,
    OnlyOwn,
    Any,
}

/// Fixture variations and deliberate contract breaks for runner tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct Defects {
    pub refuse_call_step: bool,
    pub versioned: bool,
    pub initial_version: Option<ToolVersion>,
    pub initial_shipped_tp1: bool,
    pub version_defect: Option<VersionDefect>,
    /// Refuse an unknown argument with a tool result marked as an error
    /// instead of an ERROR frame; both are conforming refusals.
    pub version_refusal_as_result: bool,
    pub refuse_system_text_facts: bool,
    pub accept_malformed_system_text_facts: bool,
    pub late_custody: Option<LateCustodyDefect>,
    /// Serve one entry per page so later pages exercise custody checks too.
    pub paginate_late_results: bool,
    /// Optional provider capability, including unknown-token probes.
    pub session_notices_token: Option<&'static str>,
    /// Preserve the notice token but add a non-string capability member.
    pub malformed_notice_capabilities: bool,
    pub user_command: Option<&'static str>,
    /// A cancelled call gets a second terminal frame after its error.
    pub double_terminal_on_cancel: bool,
    /// A key never held is refused instead of answered `unknown_call`.
    pub refuse_unknown_call: bool,
    /// Which epochs of a held call's scope may withdraw it.
    pub withdraw_epochs: WithdrawEpochs,
    /// Held calls that were not started are run when the provider restarts.
    pub run_held_calls_on_restart: bool,
    /// The held tool's argument schema is a root-level union.
    pub root_union_schema: bool,
    /// The slow tool's schema has a property with `enum` but no `type`.
    pub untyped_property: bool,
    /// The quick tool declares a zero maximum reply time.
    pub invalid_reply: bool,
    /// The quick tool declares an empty list of modes.
    pub invalid_modes: bool,
    /// Calls execute without checking the route's bind mode.
    pub ignore_call_mode: bool,
    /// The echo tool lists flow, but the provider wrongly refuses flow calls.
    pub refuse_served_mode: bool,
    /// Acks are accepted but forgotten, so acked entries are served again.
    pub forget_acks: bool,
    /// `tool.catalog` answers with its default variant for any preset,
    /// including one it does not define.
    pub accept_any_preset: bool,
    /// The preset-less catalog answer lists a preset the fake refuses.
    pub list_refused_preset: bool,
    /// The preset-less catalog answer lists no presets.
    pub list_no_presets: bool,
    /// The held tool carries an unprefixed capability tag the role document
    /// does not define.
    pub undefined_unprefixed_tag: bool,
    /// Return malformed system text without changing the other catalog cases.
    pub system_text: Option<SystemTextDefect>,
    /// Refuse a system-text item without a preset as `invalid_params`, as a
    /// provider on a release that required the preset does.
    pub refuse_preset_less_system_text: bool,
    /// Answer a system-text item without a preset with the lean preset's
    /// text instead of the default preset's.
    pub preset_less_system_text_is_lean: bool,
    /// Keep the quick tool's legacy opaque reply and omit its format declaration.
    pub opaque_result: bool,
    /// Use an MCP-shaped legacy fixture, valid even when the route bind does
    /// not declare `tool-result/v1`.
    pub mcp_shaped_legacy: bool,
    /// The tool-result/v1 tool replies with structured data but no content parts.
    pub malformed_result: bool,
    pub refused_without_error: bool,
    /// Send tool-result/v1 even when the route's bind does not declare support.
    pub ignore_consumer_capabilities: bool,
    /// Do not advertise the optional catalog model selector.
    pub omit_catalog_model: bool,
    pub omit_tool_views: bool,
    pub view_defect: Option<ViewDefect>,
    /// Accept malformed model selectors instead of checking their shape.
    pub accept_malformed_model: bool,
    /// Do not advertise or accept the optional catalog tool list.
    pub omit_catalog_tools: bool,
    /// Advertise `params.tools` but leave the catalog unchanged on every request.
    pub ignore_catalog_tools: bool,
    /// Report an indexed tool-list refusal at the list field instead.
    pub wrong_catalog_tools_field: bool,
    /// Do not advertise or accept `params.removed`.
    pub omit_catalog_removed: bool,
    /// Include a notice for a tool the catalog still serves.
    pub removed_names_served_tool: bool,
    pub omit_catalog_direct: bool,
    pub ignore_catalog_direct: bool,
    pub wrong_catalog_direct_field: bool,
    pub omit_catalog_text_override: bool,
    pub omit_catalog_text_override_probe: bool,
    pub ignore_catalog_text_override: bool,
    pub wrong_catalog_text_override_reason: bool,
    /// The quick tool's `emits_events` is this JSON text instead of `false`.
    pub emits_events_override: Option<&'static str>,
    pub uncarried_capability_guide: bool,
    /// Send the `held` marker to content-only routes without `held-reply/v1`.
    pub held_on_content_only: bool,
    /// Omit the held marker even on a fully declared route.
    pub omit_held_marker: bool,
    /// Mark a held reply as an error.
    pub held_is_error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Prepared,
    Authorized,
    Started,
    Settled,
    Withdrawn,
    NotStarted,
}

#[derive(Clone, Debug)]
struct Record {
    scope: ScopeIdentity,
    marker: PathBuf,
    state: State,
}

struct Killed;

type Key = (String, String);

/// One running instance: its log on disk and what it rebuilt from it.
pub struct Module {
    log: PathBuf,
    defects: Defects,
    incarnation: String,
    alive: AtomicBool,
    kill_hook: Mutex<Option<String>>,
    hook_fired: AtomicBool,
    records: Mutex<BTreeMap<Key, Record>>,
    /// The late-result log of this incarnation: `(seq, entry)`, seq from 1.
    late: Mutex<Vec<(u64, LateEntry)>>,
    acked: Mutex<BTreeSet<String>>,
    system_text_fetches: AtomicU64,
    command_replies: Mutex<BTreeMap<Key, Value>>,
}

#[test]
fn catalog_removed_refuses_an_undocumented_key_even_when_false() {
    let vectors: Value = serde_json::from_str(
        cortexkit_role_tool_provider_conformance::wire::vectors::CATALOG_REMOVED_JSON,
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let provider = Module::open(
        root.path(),
        Defects {
            omit_catalog_removed: true,
            ..Defects::default()
        },
    )
    .unwrap();
    let probe = &vectors["unsupported"];
    let error = provider.catalog(&probe["request"]).unwrap_err();
    assert_eq!(error.code, probe["error"]["code"]);
    assert_eq!(
        errors::invalid_request_field(&error),
        probe["error"]["detail"]["field"].as_str()
    );
}

impl Module {
    fn open(root: &Path, defects: Defects) -> Result<Arc<Self>, HarnessError> {
        std::fs::create_dir_all(root).map_err(|e| HarnessError::new(e.to_string()))?;
        let starts = root.join("starts");
        let start = std::fs::read_to_string(&starts)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
            + 1;
        std::fs::write(&starts, start.to_string()).map_err(|e| HarnessError::new(e.to_string()))?;
        let module = Arc::new(Self {
            log: root.join("records.jsonl"),
            defects,
            incarnation: format!("fake-inc-{start}"),
            alive: AtomicBool::new(true),
            kill_hook: Mutex::new(None),
            hook_fired: AtomicBool::new(false),
            records: Mutex::new(BTreeMap::new()),
            late: Mutex::new(Vec::new()),
            acked: Mutex::new(BTreeSet::new()),
            system_text_fetches: AtomicU64::new(0),
            command_replies: Mutex::new(BTreeMap::new()),
        });
        module.replay()?;
        let pending: Vec<Key> = module
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, r)| matches!(r.state, State::Prepared | State::Authorized))
            .map(|(key, _)| key.clone())
            .collect();
        for key in pending {
            if defects.run_held_calls_on_restart {
                let _ = module.run(&key);
            } else if module
                .append(json!({ "point": "NotStarted", "carrier": key.0, "call_key": key.1 }))
                .is_ok()
            {
                module.set_state(&key, State::NotStarted);
                module.publish(&key, kinds::NOT_STARTED);
            }
        }
        Ok(module)
    }

    fn replay(&self) -> Result<(), HarnessError> {
        let Ok(text) = std::fs::read_to_string(&self.log) else {
            return Ok(());
        };
        for line in text.lines() {
            let entry: Value = serde_json::from_str(line)
                .map_err(|e| HarnessError::new(format!("corrupt log: {e}")))?;
            let point = entry["point"].as_str().unwrap_or_default();
            if point == "Acked" {
                self.acked
                    .lock()
                    .unwrap()
                    .insert(entry["event_id"].as_str().unwrap().to_owned());
                continue;
            }
            let key = (
                entry["carrier"].as_str().unwrap().to_owned(),
                entry["call_key"].as_str().unwrap().to_owned(),
            );
            let state = match point {
                points::PREPARED => {
                    self.records.lock().unwrap().insert(
                        key,
                        Record {
                            scope: serde_json::from_value(entry["scope"].clone()).unwrap(),
                            marker: PathBuf::from(entry["marker"].as_str().unwrap()),
                            state: State::Prepared,
                        },
                    );
                    continue;
                }
                points::AUTHORIZED => State::Authorized,
                points::DISPATCH_STARTED => State::Started,
                "Settled" => State::Settled,
                "Withdrawn" => State::Withdrawn,
                "NotStarted" => State::NotStarted,
                other => return Err(HarnessError::new(format!("unknown record {other}"))),
            };
            self.set_state(&key, state);
            match state {
                State::Settled => self.publish(&key, kinds::RESULT),
                State::NotStarted => self.publish(&key, kinds::NOT_STARTED),
                _ => {}
            }
        }
        Ok(())
    }

    /// Append one durable record. A kill armed for this record's point takes
    /// effect right after the record is on disk: nothing later is written or
    /// done.
    fn append(&self, entry: Value) -> Result<(), Killed> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(Killed);
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .expect("fake log opens");
        writeln!(file, "{entry}").expect("fake log writes");
        file.sync_all().expect("fake log syncs");
        if self.kill_hook.lock().unwrap().as_deref() == entry["point"].as_str() {
            self.alive.store(false, Ordering::SeqCst);
            self.hook_fired.store(true, Ordering::SeqCst);
            return Err(Killed);
        }
        Ok(())
    }

    fn mark(&self, point: &str, key: &Key) -> Result<(), Killed> {
        self.append(json!({ "point": point, "carrier": key.0, "call_key": key.1 }))
    }

    fn set_state(&self, key: &Key, state: State) {
        if let Some(record) = self.records.lock().unwrap().get_mut(key) {
            record.state = state;
        }
    }

    /// Add a late-result entry for `key`, unless it was acked before.
    fn publish(&self, key: &Key, kind: &str) {
        let event_id = format!("{}|{}|{kind}", key.0, key.1);
        if self.acked.lock().unwrap().contains(&event_id) {
            return;
        }
        let scope = self.records.lock().unwrap()[key].scope.clone();
        let custodian = if matches!(
            self.defects.late_custody,
            Some(LateCustodyDefect::OwnerInsteadOfCarrier)
        ) {
            &scope.owner
        } else {
            &key.0
        };
        let mut entry = json!({
            "kind": kind, "owner": scope.owner, "ref": scope.scope_ref,
            "scope_epoch": scope.scope_epoch, "custodian": custodian,
            "call_key": key.1, "event_id": event_id, "settled_at": 1_790_000_000_000u64,
            "reduced": false,
        });
        if kind == kinds::NOT_STARTED {
            entry["reason"] = json!(reasons::RESTART_BEFORE_DISPATCH);
        } else {
            entry["result"] = json!({ "content": "ran" });
        }
        let mut late = self.late.lock().unwrap();
        let seq = late.len() as u64 + 1;
        late.push((seq, serde_json::from_value(entry.clone()).unwrap()));
        match self.defects.late_custody {
            Some(LateCustodyDefect::CopyToOwner) => {
                entry["custodian"] = json!(scope.owner);
                late.push((seq + 1, serde_json::from_value(entry).unwrap()));
            }
            Some(LateCustodyDefect::DuplicateCarrierEntry) => {
                late.push((seq + 1, serde_json::from_value(entry).unwrap()));
            }
            _ => {}
        }
    }

    /// Dispatch a held call: DispatchStarted, the action, Settled.
    fn run(&self, key: &Key) -> Result<(), Killed> {
        let marker = self.records.lock().unwrap()[key].marker.clone();
        self.mark(points::DISPATCH_STARTED, key)?;
        self.set_state(key, State::Started);
        std::fs::write(&marker, b"ran").expect("marker writes");
        self.mark("Settled", key)?;
        self.set_state(key, State::Settled);
        self.publish(key, kinds::RESULT);
        Ok(())
    }

    fn find(&self, call_key: &str) -> Option<Key> {
        self.records
            .lock()
            .unwrap()
            .keys()
            .find(|(_, k)| k == call_key)
            .cloned()
    }

    fn approve(&self, call_key: &str) -> Result<(), HarnessError> {
        let key = self
            .find(call_key)
            .ok_or_else(|| HarnessError::new(format!("no question filed for {call_key}")))?;
        if self.mark(points::AUTHORIZED, &key).is_err() {
            return Ok(());
        }
        self.set_state(&key, State::Authorized);
        let _ = self.run(&key);
        Ok(())
    }

    fn tool_capabilities(&self) -> Vec<String> {
        let mut capabilities: Vec<String> = self
            .tools()
            .into_iter()
            .flat_map(|tool| {
                // Read the capability tags from the raw entry, so a
                // deliberately malformed member elsewhere in the tool (see
                // `Defects::emits_events_override`) cannot break the union.
                serde_json::from_value::<Vec<String>>(tool["capabilities"].clone()).unwrap()
            })
            .collect();
        capabilities.sort_unstable_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        capabilities.dedup();
        capabilities
    }

    fn describe(&self) -> Value {
        let mut role = RoleDescribe::new(
            vec![Major {
                version: "tool-provider/v1".into(),
                ops: REQUIRED_OPS
                    .iter()
                    .chain([
                        &ops::TOOL_WITHDRAW,
                        &ops::LATE_RESULTS,
                        &ops::LATE_RESULTS_ACK,
                        &ops::USER_COMMAND_INVOKE,
                    ])
                    .map(|op| (*op).to_owned())
                    .collect(),
                stability: "alpha".into(),
            }],
            "fake-0",
        )
        .with_tool_capabilities(self.tool_capabilities());
        if !self.defects.omit_catalog_model {
            role.capabilities.push(CATALOG_MODEL.into());
        }
        if !self.defects.omit_tool_views {
            role.capabilities.push(TOOL_VIEWS_CAPABILITY.into());
            role.majors[0].ops.push(ops::TOOL_VIEWS.into());
        }
        if !self.defects.omit_catalog_tools {
            role.capabilities.push(CATALOG_TOOLS.into());
            if !self.defects.omit_catalog_direct {
                role.capabilities.push(CATALOG_DIRECT.into());
            }
        }
        if !self.defects.omit_catalog_removed {
            role.capabilities.push(CATALOG_REMOVED.into());
        }
        if let Some(token) = self.defects.session_notices_token {
            role.capabilities.push(token.into());
        }
        if !self.defects.omit_catalog_text_override {
            role.capabilities.push(CATALOG_TEXT_OVERRIDE.into());
        }
        let mut raw = serde_json::to_value(role).unwrap();
        if self.defects.malformed_notice_capabilities {
            raw["capabilities"].as_array_mut().unwrap().push(json!(7));
        }
        raw
    }

    fn views(&self, arguments: Value) -> Result<Value, ErrorBody> {
        let query: ViewsRequest = serde_json::from_value(arguments)
            .map_err(|error| errors::invalid_request("pins", error.to_string()))?;
        query.validate()?;
        let quick = self
            .tools()
            .into_iter()
            .find(|tool| tool["name"] == QUICK)
            .unwrap();
        let quick: CatalogTool = serde_json::from_value(quick).unwrap();
        let pin = quick.schema_pin().encode().unwrap();
        let mut view = json!({
            "record_schema": {"name": "echo", "revision": 1, "fields": {"title": "label"}},
            "tool": ViewTool::from(&quick),
            "reads": [{"op": "echo.details", "name": "details", "ids": {"from": "input", "field": "item.id"}}],
            "template": {},
            "summary": [{"verb": "Echoed", "now": "Echoing", "what": {"field": "title"}}]
        });
        match self.defects.view_defect {
            Some(ViewDefect::MissingNow) => {
                view["summary"][0].as_object_mut().unwrap().remove("now");
            }
            Some(ViewDefect::UndeclaredField) => {
                view["summary"][0]["what"]["field"] = json!("missing")
            }
            Some(ViewDefect::MissingReadIds) => {
                view["reads"][0].as_object_mut().unwrap().remove("ids");
            }
            None => {}
        }
        let views: Map<_, _> = query
            .pins
            .into_iter()
            .map(|requested| {
                let entry = if requested == pin {
                    view.clone()
                } else {
                    json!("unknown")
                };
                (requested, entry)
            })
            .collect();
        Ok(json!({"views": views}))
    }

    /// The served tools, each with its schema digest computed from its schema.
    fn tools(&self) -> Vec<Value> {
        let object = json!({ "type": "object", "description": "Echo text back.",
                             "properties": { "text": { "type": "string", "description": "The text." } } });
        let held_schema = if self.defects.root_union_schema {
            json!({ "anyOf": [
                { "type": "object", "properties": { "marker": { "type": "string" } } },
                { "type": "object", "properties": { "path": { "type": "string" } } }
            ]})
        } else {
            json!({ "type": "object", "properties": { "marker": { "type": "string" } }, "required": ["marker"] })
        };
        let held_capabilities = if self.defects.undefined_unprefixed_tag {
            json!(["fake:effect/v1", "code.refactor/v1"])
        } else {
            json!(["fake:effect/v1", "code.edit/v1"])
        };
        let slow_schema = if self.defects.untyped_property {
            json!({ "type": "object", "properties": { "surface": { "enum": ["a", "b"] } } })
        } else {
            json!({ "type": "object" })
        };
        let mut tools = vec![
            json!({ "name": QUICK, "semantics": 1, "capabilities": ["code.edit/v1", "code.read/v1"], "input_schema": object }),
            json!({ "name": SLOW, "semantics": 1, "capabilities": ["code.outline/v1"], "input_schema": slow_schema }),
            json!({ "name": HELD, "semantics": 2, "result_ops": ["prepend", "append"],
                    "capabilities": held_capabilities, "input_schema": held_schema }),
        ];
        if let Some(version) = self.defects.initial_version {
            tools[0]["input_schema"] = version_schema(version.minor);
            tools[0]["version"] = json!(version);
        } else if self.defects.versioned {
            tools[0]["input_schema"] = version_schema(1);
            tools[0]["version"] = json!("2.1.0");
        }
        for tool in &mut tools {
            tool["schema_digest"] = json!(schema_digest(&tool["input_schema"]).unwrap());
        }
        tools[0]["reply"] = json!({"max_ms": if self.defects.invalid_reply { 0 } else { 120_000 }});
        if !self.defects.opaque_result {
            tools[0]["result_format"] = json!("tool-result/v1");
        }
        tools[0]["modes"] = if self.defects.invalid_modes {
            json!([])
        } else {
            json!(["flow", "classic"])
        };
        // The quick tool promises no events, the held tool says it may emit
        // them, and the slow tool leaves it unknown, so the case sees all three.
        tools[0]["emits_events"] = match self.defects.emits_events_override {
            Some(text) => serde_json::from_str(text).unwrap(),
            None => json!(false),
        };
        tools[2]["emits_events"] = json!(true);
        tools
    }

    fn catalog(&self, arguments: &Value) -> Result<Value, ErrorBody> {
        let mut arguments = arguments.clone();
        if arguments.get("facts").is_some() {
            if self.defects.refuse_system_text_facts {
                return Err(errors::invalid_request("facts", "unsupported"));
            }
            if self.defects.accept_malformed_system_text_facts {
                arguments.as_object_mut().unwrap().remove("facts");
            } else {
                serde_json::from_value::<
                    cortexkit_role_tool_provider_conformance::wire::SystemTextFacts,
                >(arguments["facts"].clone())
                .map_err(|e| errors::invalid_request("facts", e.to_string()))?;
            }
        }
        let request: CatalogRequest = serde_json::from_value(arguments.clone())
            .map_err(|e| errors::invalid_request("arguments", e.to_string()))?;
        let provides = self
            .defects
            .session_notices_token
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        cortexkit_role_tool_provider_conformance::wire::catalog::check_notice_templates_request(
            &request, &provides,
        )?;
        if let Some(param) = request.params.keys().find(|param| match param.as_str() {
            "scope" | "model" | "text_override" => false,
            "tools" => self.defects.omit_catalog_tools,
            "removed" => self.defects.omit_catalog_removed,
            "direct" => self.defects.omit_catalog_tools || self.defects.omit_catalog_direct,
            _ => true,
        }) {
            return Err(errors::invalid_request(
                &format!("params.{param}"),
                "unsupported catalog parameter",
            ));
        }
        if !self.defects.accept_malformed_model {
            check_model_param(&request.params)?;
        }
        let text_override = match request.params.get("text_override") {
            None => None,
            Some(name)
                if !self.defects.omit_catalog_text_override && name == CONFIGURED_OVERRIDE =>
            {
                (!self.defects.ignore_catalog_text_override).then_some(CONFIGURED_OVERRIDE)
            }
            Some(_) => {
                let reason = if self.defects.wrong_catalog_text_override_reason {
                    OVERRIDE_INVALID
                } else {
                    UNKNOWN_OVERRIDE
                };
                return Err(
                    ErrorBody::new(errors::INVALID_REQUEST, "override not found")
                        .with_detail(json!({"field": "params.text_override", "reason": reason})),
                );
            }
        };
        // The fake documents scope=workspace on its ordinary plan item.
        if request
            .params
            .get("scope")
            .is_some_and(|scope| scope != "workspace")
        {
            return Err(errors::invalid_request("params.scope", "unsupported scope"));
        }
        // An absent preset means the default variant; any other name is
        // refused rather than mapped to the closest variant.
        if let Some(preset) = request.preset.as_deref() {
            if !SERVED_PRESETS.contains(&preset) && !self.defects.accept_any_preset {
                return Err(errors::invalid_request(
                    "preset",
                    format!("no preset named {preset}"),
                ));
            }
        }
        if let Some(item) = &request.system_text {
            match item.preset.as_deref() {
                // Without a preset the item asks for the default text.
                None if self.defects.refuse_preset_less_system_text => {
                    // An older provider, whose item type required the
                    // preset, refuses the request as malformed.
                    return Err(ErrorBody::new(
                        "invalid_params",
                        "missing field `preset` in system_text",
                    ));
                }
                None | Some(DEFAULT_PRESET) | Some(LEAN_PRESET) => {}
                Some(other) => {
                    return Err(errors::invalid_request(
                        "system_text.preset",
                        format!("no system-text preset named {other}"),
                    ));
                }
            }
        }
        let override_emits_events = self.defects.emits_events_override;
        let definitions: Vec<CatalogTool> = self
            .tools()
            .into_iter()
            .map(|mut tool| {
                // `Defects::emits_events_override` may set the quick tool's
                // `emits_events` to a non-boolean, which would not decode, or
                // to `null`, which would decode as absence. Decode the tool
                // without it; the raw value is written back into `tools`
                // after selection.
                if override_emits_events.is_some() && tool["name"] == QUICK {
                    tool.as_object_mut().unwrap().remove("emits_events");
                }
                if text_override.is_some() && tool["name"] == QUICK {
                    tool["description"] = json!("Repeat the supplied text for the benchmark.");
                }
                serde_json::from_value(tool)
            })
            .collect::<Result<_, _>>()
            .map_err(|e| errors::invalid_request("catalog", e.to_string()))?;
        let selected: Vec<_> = if self.defects.ignore_catalog_tools {
            definitions.iter().collect()
        } else {
            select_tools(&request.params, &definitions).map_err(|error| {
                if self.defects.wrong_catalog_tools_field
                    && errors::invalid_request_field(&error)
                        .is_some_and(|field| field.starts_with("params.tools["))
                {
                    errors::invalid_request("params.tools", error.message)
                } else {
                    error
                }
            })?
        };
        let direct = select_direct(&request.params, &selected).map_err(|error| {
            if self.defects.wrong_catalog_direct_field
                && errors::invalid_request_field(&error)
                    .is_some_and(|field| field.starts_with("params.direct["))
            {
                errors::invalid_request("params.direct", error.message)
            } else {
                error
            }
        })?;
        let selected = if self.defects.ignore_catalog_direct {
            selected
        } else {
            direct
        };
        let mut removed = select_removed(
            &request,
            &[RemovedTool::new(
                "echo_legacy",
                "The provider retired this tool. Use echo instead.",
            )],
            selected.iter().map(|tool| tool.name.as_str()),
        )?;
        if self.defects.removed_names_served_tool
            && request.params.get("removed") == Some(&json!(true))
        {
            removed.push(RemovedTool::new(QUICK, "This tool was retired."));
        }
        let mut tools: Vec<Value> = selected
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()
            .map_err(|e| errors::invalid_request("catalog", e.to_string()))?;
        if let Some(text) = override_emits_events {
            for tool in tools.iter_mut().filter(|tool| tool["name"] == QUICK) {
                tool["emits_events"] = serde_json::from_str(text).unwrap();
            }
        }
        let mut answer = json!({
            "generation": GENERATION,
            "catalog_digest": "",
            "capabilities": { "late_results": true },
            "tools": tools,
            "user_commands": [{"name": "ctx-status", "description": "Show status"}],
        });
        if self.defects.user_command == Some("catalog") {
            answer["user_commands"][0]["name"] = json!("Bad-Name");
        }
        // Only the answer to a request without a preset lists the presets.
        if request.preset.is_none() && !self.defects.list_no_presets {
            let mut presets = SERVED_PRESETS.to_vec();
            if self.defects.list_refused_preset {
                presets.push(REFUSED_LISTED_PRESET);
            }
            answer["presets"] = json!(presets);
        }
        if let Some(item) = request.system_text.as_ref().filter(|_| {
            !matches!(
                self.defects.system_text,
                Some(SystemTextDefect::MissingAnswer)
            )
        }) {
            let preset = match item.preset.as_deref() {
                None if self.defects.preset_less_system_text_is_lean => LEAN_PRESET,
                None => DEFAULT_PRESET,
                Some(preset) => preset,
            };
            answer["system_text"] = if request.params.contains_key("tools") {
                let mut names: Vec<_> = selected.iter().map(|tool| tool.name.as_str()).collect();
                names.sort_unstable();
                let text = format!("Available tools: {}.\n", names.join(", "));
                json!({
                    "item_digest": system_text_digest(&text),
                    "preflight_digest": composition_digest(&json!({"preset": preset, "template": text})).unwrap(),
                    "text": text,
                    "tool_names": names,
                })
            } else {
                self.system_text(preset)
            };
        }
        if request.notice_templates == Some(true) {
            answer["notice_templates"] = json!([]);
        }
        if self.defects.uncarried_capability_guide {
            answer["capability_guides"] = json!({"browser.use/v1": {"guide": "Use a browser."}});
        }
        if let Some(name) = text_override {
            answer["text_override"] =
                json!({"name": name, "digest": system_text_digest(OVERRIDE_FILE_BYTES)});
        }
        let mut digestable = answer.clone();
        digestable.as_object_mut().unwrap().remove("catalog_digest");
        let catalog_digest = composition_digest(&digestable)
            .map_err(|e| errors::invalid_request("catalog", e.to_string()))?;
        answer["catalog_digest"] = json!(catalog_digest);
        if request.digest_only == Some(true) {
            return Ok(json!({
                "generation": GENERATION,
                "catalog_digest": catalog_digest,
            }));
        }
        if !removed.is_empty() {
            answer["removed"] = json!(removed);
        }
        Ok(answer)
    }

    /// The system-text item for `preset`. The default preset's text carries
    /// the deliberate defects; the lean preset's text exists only so a
    /// provider can be shown answering the wrong variant.
    fn system_text(&self, preset: &str) -> Value {
        if preset == LEAN_PRESET {
            return json!({
                "text": LEAN_SYSTEM_TEXT,
                "item_digest": system_text_digest(LEAN_SYSTEM_TEXT),
                "preflight_digest": composition_digest(
                    &json!({ "preset": LEAN_PRESET, "template": LEAN_SYSTEM_TEXT }),
                )
                .unwrap(),
                "tool_names": [QUICK, HELD, SLOW],
            });
        }
        let digest = system_text_digest(SYSTEM_TEXT);
        let preflight = system_text_preflight_digest();
        let fetch = self.system_text_fetches.fetch_add(1, Ordering::SeqCst);
        let mut item = json!({
            "text": SYSTEM_TEXT,
            "item_digest": digest,
            "preflight_digest": preflight,
            "tool_names": [QUICK, HELD, SLOW],
        });
        let wrapped = || composition_digest(&json!({ "text": SYSTEM_TEXT })).unwrap();
        match self.defects.system_text {
            Some(SystemTextDefect::MissingText) => {
                item.as_object_mut().unwrap().remove("text");
            }
            Some(SystemTextDefect::WrappedDigests) => {
                item["item_digest"] = json!(wrapped());
                item["preflight_digest"] = json!(wrapped());
            }
            Some(SystemTextDefect::WrappedItemDigest) => item["item_digest"] = json!(wrapped()),
            Some(SystemTextDefect::WrappedPreflightDigest) => {
                item["preflight_digest"] = json!(wrapped());
            }
            Some(SystemTextDefect::UppercaseItemDigest) => {
                item["item_digest"] = json!(digest.to_uppercase());
            }
            Some(SystemTextDefect::UppercasePreflightDigest) => {
                item["preflight_digest"] = json!(preflight.to_uppercase());
            }
            Some(SystemTextDefect::MissingItemDigest) => {
                item.as_object_mut().unwrap().remove("item_digest");
            }
            Some(SystemTextDefect::MissingPreflightDigest) => {
                item.as_object_mut().unwrap().remove("preflight_digest");
            }
            Some(SystemTextDefect::MissingToolNames) => {
                item.as_object_mut().unwrap().remove("tool_names");
            }
            Some(SystemTextDefect::UnsortedToolNames) => {
                item["tool_names"] = json!([SLOW, QUICK, HELD]);
            }
            Some(SystemTextDefect::DuplicateToolNames) => {
                item["tool_names"] = json!([QUICK, QUICK, HELD, SLOW]);
            }
            Some(SystemTextDefect::ChangingItemDigest) => {
                if fetch > 0 {
                    item["item_digest"] =
                        json!(system_text_digest(&format!("{SYSTEM_TEXT}{fetch}")));
                }
            }
            Some(SystemTextDefect::ChangingPreflightDigest) => {
                item["preflight_digest"] = json!(composition_digest(&json!({
                    "preset": DEFAULT_PRESET, "template": SYSTEM_TEXT, "fetch": fetch,
                }))
                .unwrap());
            }
            None | Some(SystemTextDefect::MissingAnswer) => {}
        }
        item
    }

    fn handle(
        &self,
        stamp: &RouteStamp,
        mode: &CallMode,
        consumer_capabilities: Option<&[String]>,
        body: Value,
    ) -> Result<Vec<ObservedFrame>, RouteFailure> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(RouteFailure::new("module is gone"));
        }
        if self.defects.refuse_call_step && body.get(STEP_FIELD).is_some() {
            return Ok(error(errors::invalid_request(STEP_FIELD, "unknown member")));
        }
        let request: ToolCallRequest = match serde_json::from_value(body) {
            Ok(request) => request,
            Err(e) => return Ok(error(errors::invalid_request("body", e.to_string()))),
        };
        let name = request.name.as_str();
        let reply = |result: Result<Value, ErrorBody>| match result {
            Ok(body) => vec![ObservedFrame::Response(body)],
            Err(refusal) => error(refusal),
        };
        match name {
            ops::TOOL_WITHDRAW => {
                return Ok(reply(
                    self.withdraw(stamp, &request).map(|answer| answer.encode()),
                ))
            }
            ops::LATE_RESULTS => return Ok(reply(self.late_results(stamp, &request.arguments))),
            ops::LATE_RESULTS_ACK => return Ok(reply(self.ack(stamp, &request.arguments))),
            _ => {}
        }
        let pin = match check_versioned_call(&request) {
            Ok(pin) => pin,
            Err(_)
                if self.defects.version_defect == Some(VersionDefect::AcceptMalformed)
                    && request
                        .schema_pin
                        .as_deref()
                        .is_some_and(|pin| pin.starts_with("tp2:")) =>
            {
                None
            }
            Err(refusal) => return Ok(error(refusal)),
        };
        let current = self.tools().into_iter().find(|tool| tool["name"] == name);
        if let Some(current) = &current {
            // A deliberately malformed `emits_events` would not decode, and
            // the mode check does not need it.
            let mut current = current.clone();
            current.as_object_mut().unwrap().remove("emits_events");
            let tool: CatalogTool = serde_json::from_value(current).unwrap();
            if !self.defects.ignore_call_mode && !serves_call_mode(&tool, mode)
                || self.defects.refuse_served_mode && *mode == CallMode::Flow
            {
                return Ok(error(errors::invalid_request(
                    "call_mode",
                    "tool does not serve this mode",
                )));
            }
        }
        if let (Some(pin), Some(current)) = (&pin, &current) {
            let Some(raw) = request.schema_pin.as_deref() else {
                unreachable!()
            };
            let served: CatalogTool = {
                let mut current = current.clone();
                current.as_object_mut().unwrap().remove("emits_events");
                serde_json::from_value(current).unwrap()
            };
            let pinned_major = match (pin, served.version) {
                (VersionedSchemaPin::Tp2(pin), Some(_)) => Some(pin.major),
                (VersionedSchemaPin::Tp1(_), Some(version))
                    if self.defects.version_defect != Some(VersionDefect::ForgetShipped) =>
                {
                    let shipped_minor = if self.defects.initial_version.is_some() {
                        self.defects.initial_shipped_tp1.then_some(version.minor)
                    } else {
                        Some(0)
                    };
                    shipped_minor
                        .filter(|&minor| raw == shipped_version_pin(minor))
                        .map(|_| version.major)
                }
                _ => None,
            };
            if let (Some(pinned_major), Some(version)) = (pinned_major, served.version) {
                if pinned_major != version.major {
                    let current = served.schema_pin().encode().unwrap();
                    let expected = if self.defects.version_defect
                        == Some(VersionDefect::IncorrectMajorDetail)
                    {
                        &current
                    } else {
                        raw
                    };
                    return Ok(error(errors::tool_major_changed(name, expected, &current)));
                }
                if self.defects.version_defect == Some(VersionDefect::RefuseOlder)
                    && matches!(pin, VersionedSchemaPin::Tp2(pin) if pin.schema_digest == schema_digest(&version_schema(0)).unwrap())
                {
                    return Ok(error(ErrorBody::new(
                        errors::TOOL_SCHEMA_CHANGED,
                        "the schema moved",
                    )));
                }
                if request.arguments.get("locale").is_some()
                    && self.defects.version_defect != Some(VersionDefect::AcceptUnknownArgument)
                {
                    let code = if self.defects.version_defect
                        == Some(VersionDefect::WrongArgumentRefusalCode)
                    {
                        "invented_code"
                    } else {
                        VERSION_ARGUMENT_ERROR
                    };
                    if self.defects.version_refusal_as_result {
                        return Ok(vec![ObservedFrame::Response(json!({
                            "content": [{"type": "text", "text": "locale is not a declared argument"}],
                            "isError": true,
                            "errorCode": code,
                        }))]);
                    }
                    return Ok(error(ErrorBody::new(
                        code,
                        "locale is not a declared argument",
                    )));
                }
            } else if let VersionedSchemaPin::Tp1(pin) = pin {
                if pin.schema_digest != current["schema_digest"] {
                    return Ok(error(ErrorBody::new(
                        errors::TOOL_SCHEMA_CHANGED,
                        "the schema moved",
                    )));
                }
                if json!(pin.semantics) != current["semantics"] {
                    return Ok(error(ErrorBody::new(
                        errors::TOOL_SEMANTICS_CHANGED,
                        "semantics moved",
                    )));
                }
            } else {
                return Ok(error(errors::invalid_request(
                    "schema_pin",
                    "tp2 is not served",
                )));
            }
        }
        Ok(match name {
            ops::ROLE_DESCRIBE => vec![ObservedFrame::Response(self.describe())],
            ops::TOOL_CATALOG => reply(self.catalog(&request.arguments)),
            ops::TOOL_VIEWS if !self.defects.omit_tool_views => {
                reply(self.views(request.arguments))
            }
            QUICK if request.arguments.get("hold_for_person") == Some(&Value::Bool(true)) => {
                let frames = self.hold(stamp, &request);
                if !self.defects.opaque_result
                    && consumer_reads_tool_result_v1(consumer_capabilities)
                    && matches!(frames.as_slice(), [ObservedFrame::Response(_)])
                {
                    let mut body = json!({"content": [{"type": "text", "text": "Please approve the consent card."}]});
                    if !self.defects.omit_held_marker
                        && (self.defects.held_on_content_only
                            || consumer_reads_held_reply_v1(consumer_capabilities))
                    {
                        body["held"] = json!({"reason": "consent"});
                        if self.defects.held_is_error {
                            body["isError"] = json!(true);
                            body["errorCode"] = json!("consent_required");
                        }
                    }
                    vec![ObservedFrame::Response(body)]
                } else {
                    frames
                }
            }
            QUICK
                if !self.defects.opaque_result
                    && (self.defects.ignore_consumer_capabilities
                        || consumer_reads_tool_result_v1(consumer_capabilities)) =>
            {
                vec![ObservedFrame::Response(if self.defects.malformed_result {
                    json!({"content": [], "structuredContent": {"only": "program data"}})
                } else if request.arguments["fail"] == true {
                    let mut body = json!({"content": [{"type": "text", "text": "The card expired."}], "isError": true, "errorCode": "card_expired", "refused": {"by": "no_answer"}});
                    if self.defects.refused_without_error {
                        body.as_object_mut().unwrap().remove("isError");
                    }
                    body
                } else {
                    json!({"content": [{"type": "text", "text": request.arguments["text"].as_str().unwrap_or_default()}]})
                })]
            }
            QUICK if self.defects.mcp_shaped_legacy => {
                vec![ObservedFrame::Response(
                    if request.arguments["fail"] == true {
                        json!({"content": [{"type": "text", "text": "Invented failure."}], "isError": true})
                    } else {
                        json!({"content": [{"type": "text", "text": "Legacy greeting."}], "isError": false})
                    },
                )]
            }
            QUICK | SLOW => vec![ObservedFrame::Response(
                json!({ "content": request.arguments }),
            )],
            DISABLED => error(errors::tool_disabled(DISABLED)),
            HELD => self.hold(stamp, &request),
            other => error(errors::unknown_tool(other)),
        })
    }

    fn hold(&self, stamp: &RouteStamp, request: &ToolCallRequest) -> Vec<ObservedFrame> {
        let (Some(call_key), Some(scope)) = (&request.call_key, scope_of(stamp)) else {
            return error(errors::invalid_request(
                CALL_KEY_FIELD,
                "held calls need a call_key and a scope",
            ));
        };
        let key = (stamp.principal.clone(), call_key.clone());
        if !self.records.lock().unwrap().contains_key(&key) {
            let marker = request.arguments["marker"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            self.records.lock().unwrap().insert(
                key.clone(),
                Record {
                    scope: scope.clone(),
                    marker: PathBuf::from(&marker),
                    state: State::Prepared,
                },
            );
            let entry = json!({ "point": points::PREPARED, "carrier": key.0, "call_key": key.1,
                                "scope": scope, "marker": marker });
            if self.append(entry).is_err() {
                return Vec::new();
            }
        }
        vec![ObservedFrame::Response(json!({ "pending": true }))]
    }

    fn withdraw(
        &self,
        stamp: &RouteStamp,
        request: &ToolCallRequest,
    ) -> Result<WithdrawAnswer, ErrorBody> {
        let arguments = parse_withdraw_request(request)?;
        let scope = scope_of(stamp);
        let resolution =
            resolve_carrier(&stamp.principal, scope.as_ref(), &arguments).map_err(|p| p.error())?;
        let (carrier, owner_as_carrier) = match resolution {
            CarrierResolution::Carrier(carrier) => (carrier, false),
            CarrierResolution::OwnerAsCarrier(owner) => (owner, true),
        };
        let key = (carrier, arguments.call_key);
        let Some(record) = self.records.lock().unwrap().get(&key).cloned() else {
            if owner_as_carrier {
                return Err(CallerProblem::CarrierRequired.error());
            }
            return Ok(if self.defects.refuse_unknown_call {
                WithdrawAnswer::Refused { reason: cortexkit_role_tool_provider_conformance::wire::withdraw::RefusalReason::Denied }
            } else {
                WithdrawAnswer::UnknownCall
            });
        };
        let mut held_under = record.scope.clone();
        if let Some(scope) = &scope {
            match self.defects.withdraw_epochs {
                WithdrawEpochs::OwnAndLater => {}
                WithdrawEpochs::OnlyOwn if scope.scope_epoch != held_under.scope_epoch => {
                    return Err(CallerProblem::NotPermitted.error());
                }
                WithdrawEpochs::OnlyOwn => {}
                WithdrawEpochs::Any => held_under.scope_epoch = scope.scope_epoch,
            }
        }
        check_record_scope(Some(&held_under), scope.as_ref()).map_err(|p| p.error())?;
        Ok(match record.state {
            State::Prepared | State::Authorized => {
                if self.mark("Withdrawn", &key).is_ok() {
                    self.set_state(&key, State::Withdrawn);
                }
                WithdrawAnswer::Withdrawn
            }
            State::Withdrawn | State::NotStarted => WithdrawAnswer::Withdrawn,
            State::Started => WithdrawAnswer::AlreadyStarted {
                outcome: StartedOutcome::Unknown,
            },
            State::Settled => WithdrawAnswer::Completed {
                result: CompletedResult::OutcomeOnly("ok".into()),
            },
        })
    }

    fn head(&self) -> u64 {
        self.late.lock().unwrap().len() as u64
    }

    fn late_results(&self, stamp: &RouteStamp, arguments: &Value) -> Result<Value, ErrorBody> {
        let request: LateResultsRequest = serde_json::from_value(arguments.clone())
            .map_err(|e| errors::invalid_request("arguments", e.to_string()))?;
        check_since(&self.incarnation, self.head(), request.since.as_ref())?;
        let after = request.since.as_ref().map_or(0, |c| c.seq);
        let limit = request.limit.map_or(usize::MAX, |l| l as usize);
        let limit = if self.defects.paginate_late_results {
            limit.min(1)
        } else {
            limit
        };
        let acked = self.acked.lock().unwrap().clone();
        let mine: Vec<(u64, LateEntry)> = self
            .late
            .lock()
            .unwrap()
            .iter()
            .filter(|(seq, e)| {
                *seq > after && e.custodian == stamp.principal && !acked.contains(&e.event_id)
            })
            .cloned()
            .collect();
        let taken: Vec<(u64, LateEntry)> = mine.iter().take(limit).cloned().collect();
        let cursor = Cursor {
            provider_incarnation: self.incarnation.clone(),
            seq: taken.last().map_or(after, |(seq, _)| *seq),
        };
        let reply = LateResultsReply {
            entries: taken.into_iter().map(|(_, e)| e).collect(),
            cursor,
            more: mine.len() > limit,
        };
        Ok(serde_json::to_value(reply).unwrap())
    }

    fn ack(&self, stamp: &RouteStamp, arguments: &Value) -> Result<Value, ErrorBody> {
        let request: AckRequest = serde_json::from_value(arguments.clone())
            .map_err(|e| errors::invalid_request("arguments", e.to_string()))?;
        check_since(&self.incarnation, self.head(), Some(&request.through))?;
        if self.defects.forget_acks {
            return Ok(json!({}));
        }
        let events: Vec<String> = self
            .late
            .lock()
            .unwrap()
            .iter()
            .filter(|(seq, e)| *seq <= request.through.seq && e.custodian == stamp.principal)
            .map(|(_, e)| e.event_id.clone())
            .collect();
        for event in events {
            if self
                .append(json!({ "point": "Acked", "event_id": event }))
                .is_ok()
            {
                self.acked.lock().unwrap().insert(event);
            }
        }
        Ok(json!({}))
    }
}

fn scope_of(stamp: &RouteStamp) -> Option<ScopeIdentity> {
    stamp.scope.as_ref().map(|s| ScopeIdentity {
        owner: s.owner.clone(),
        scope_ref: s.scope_ref.clone(),
        scope_epoch: s.scope_epoch,
    })
}

fn error(body: ErrorBody) -> Vec<ObservedFrame> {
    vec![ObservedFrame::Error(body)]
}

pub struct FakeHandle(Arc<Module>);

impl Drop for FakeHandle {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::SeqCst);
    }
}

pub struct FakeRoute {
    module: Arc<Module>,
    stamp: RouteStamp,
    mode: CallMode,
    consumer_capabilities: Option<Vec<String>>,
    user_scope: Option<cortexkit_role_tool_provider_conformance::UserCommandScope>,
}

#[async_trait]
impl ToolRoute for FakeRoute {
    async fn request_with_response_bytes(
        &self,
        body: Value,
    ) -> Result<(Exchange, Vec<u8>), RouteFailure> {
        let key = (
            self.stamp.principal.clone(),
            body["call_key"].as_str().unwrap().to_owned(),
        );
        let repeated = self
            .module
            .command_replies
            .lock()
            .unwrap()
            .contains_key(&key);
        let exchange = self.request(body).await?;
        let response = exchange
            .frames
            .iter()
            .find_map(|frame| match frame {
                ObservedFrame::Response(value) => Some(value),
                _ => None,
            })
            .ok_or_else(|| RouteFailure::new("no response body"))?;
        let mut bytes = serde_json::to_vec(response).unwrap();
        if repeated && self.module.defects.user_command == Some("repeat_bytes") {
            bytes.push(b' ');
        }
        Ok((exchange, bytes))
    }
    async fn request(&self, body: Value) -> Result<Exchange, RouteFailure> {
        if body["name"] == ops::USER_COMMAND_INVOKE {
            return Ok(Exchange {
                frames: self.user_command(body),
            });
        }
        Ok(Exchange {
            frames: self.module.handle(
                &self.stamp,
                &self.mode,
                self.consumer_capabilities.as_deref(),
                body,
            )?,
        })
    }

    async fn request_then_cancel(&self, body: Value) -> Result<Exchange, RouteFailure> {
        if body["name"] != SLOW {
            return self.request(body).await;
        }
        let mut frames = vec![
            ObservedFrame::Data(json!({ "progress": 0 })),
            ObservedFrame::Error(ErrorBody::new("cancelled", "cancelled by the caller")),
        ];
        if self.module.defects.double_terminal_on_cancel {
            frames.push(ObservedFrame::Response(
                json!({ "content": "finished anyway" }),
            ));
        }
        Ok(Exchange { frames })
    }
}

pub struct FakeSubject {
    pub defects: Defects,
    pub capabilities: BTreeSet<Capability>,
    pub system_text_arguments: Option<Value>,
    /// What the subject reports as its default system-text preset.
    pub system_text_default_preset: Option<String>,
    pub mode_probe: Option<CallModeProbe>,
    pub result_calls: Vec<CallSpec>,
    pub legacy_replies: Vec<(CallSpec, Value)>,
    live: Mutex<Option<Arc<Module>>>,
}

impl FakeSubject {
    pub fn new(defects: Defects) -> Self {
        let params = ordinary_params();
        Self {
            defects,
            capabilities: [
                Capability::ScopeStamp,
                Capability::CallKey,
                Capability::SchemaPin,
                Capability::HeldCalls,
                Capability::DisableTool,
                Capability::Cancellation,
                Capability::ApprovalExecution,
                Capability::LateResults,
                Capability::SystemText,
                Capability::SystemTextFacts,
                Capability::SystemTextOptionalPreset,
                Capability::CallModes,
                Capability::HeldReplyV1,
                Capability::LaterEpoch,
                Capability::LegacyReply,
            ]
            .into(),
            system_text_arguments: Some(json!({
                "params": params, "preset": DEFAULT_PRESET,
                "system_text": { "preset": DEFAULT_PRESET, "params": {} },
            })),
            system_text_default_preset: Some(DEFAULT_PRESET.into()),
            mode_probe: Some(CallModeProbe {
                call: (QUICK.into(), json!({ "text": "hi" })),
                unlisted_mode: CallMode::Codemode,
            }),
            result_calls: vec![(QUICK.into(), json!({"text": "hi"}))],
            legacy_replies: if defects.mcp_shaped_legacy {
                vec![
                    (
                        (QUICK.into(), json!({"text": "hi"})),
                        json!({"content": [{"type": "text", "text": "Legacy greeting."}], "isError": false}),
                    ),
                    (
                        (QUICK.into(), json!({"fail": true})),
                        json!({"content": [{"type": "text", "text": "Invented failure."}], "isError": true}),
                    ),
                ]
            } else {
                vec![(
                    (QUICK.into(), json!({"text": "hi"})),
                    json!({"content": {"text": "hi"}}),
                )]
            },
            live: Mutex::new(None),
        }
    }

    fn live(&self) -> Result<Arc<Module>, HarnessError> {
        self.live
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| HarnessError::new("no live module"))
    }

    fn start(&self, root: &Path) -> Result<FakeHandle, HarnessError> {
        let module = Module::open(root, self.defects)?;
        *self.live.lock().unwrap() = Some(module.clone());
        Ok(FakeHandle(module))
    }
}

#[async_trait]
impl Harness for FakeSubject {
    type Handle = FakeHandle;
    type Route = FakeRoute;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        points::ALL
            .iter()
            .map(|point| PointDeclaration {
                point: KillPoint::new(*point),
                mechanisms: vec![KillMechanism::FaultHook],
                note: "in-process fake: stops after the record syncs and discards its memory; there is no process to kill".into(),
            })
            .collect()
    }

    async fn spawn(&self, state_root: &Path) -> Result<FakeHandle, HarnessError> {
        self.start(state_root)
    }

    async fn route(
        &self,
        handle: &FakeHandle,
        stamp: &RouteStamp,
    ) -> Result<FakeRoute, HarnessError> {
        Ok(FakeRoute {
            module: handle.0.clone(),
            stamp: stamp.clone(),
            mode: CallMode::Classic,
            consumer_capabilities: None,
            user_scope: None,
        })
    }

    async fn kill_at(
        &self,
        handle: FakeHandle,
        point: &KillPoint,
        trigger: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        *handle.0.kill_hook.lock().unwrap() = Some(point.as_str().to_owned());
        trigger.await;
        let reached = handle.0.hook_fired.load(Ordering::SeqCst);
        drop(handle);
        *self.live.lock().unwrap() = None;
        if !reached {
            return Err(HarnessError::new(format!(
                "the trigger finished without reaching {point}"
            )));
        }
        Ok(KillReport {
            point: point.clone(),
            mechanism: KillMechanism::FaultHook,
        })
    }

    async fn restart(&self, state_root: &Path) -> Result<FakeHandle, HarnessError> {
        self.start(state_root)
    }
}

#[async_trait]
impl ToolProviderSubject for FakeSubject {
    async fn user_command_route(
        &self,
        handle: &FakeHandle,
        scope: cortexkit_role_tool_provider_conformance::UserCommandScope,
    ) -> Result<FakeRoute, HarnessError> {
        let identities = self.scoped_principals().unwrap();
        let mut route = self
            .route(handle, &identities.stamp(&identities.scope.owner))
            .await?;
        route.user_scope = Some(scope);
        Ok(route)
    }
    fn capabilities(&self) -> BTreeSet<Capability> {
        self.capabilities.clone()
    }

    fn plain_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "direct".into(),
            scope: None,
        }
    }

    fn scoped_principals(&self) -> Option<ScopedPrincipals> {
        let scope = ScopeIdentity {
            owner: "reserved:owner".into(),
            scope_ref: "scope-1".into(),
            scope_epoch: 1,
        };
        Some(ScopedPrincipals {
            other_scope: ScopeIdentity {
                scope_ref: "scope-2".into(),
                ..scope.clone()
            },
            scope,
            carrier: "reserved:broca".into(),
            other_carrier: "reserved:thalamus".into(),
        })
    }

    fn catalog_arguments(&self) -> Value {
        json!({ "params": ordinary_params(), "preset": DEFAULT_PRESET })
    }

    fn catalog_text_override_probe(&self) -> Option<CatalogTextOverrideProbe> {
        (!self.defects.omit_catalog_text_override && !self.defects.omit_catalog_text_override_probe)
            .then(|| {
                CatalogTextOverrideProbe::new(
                    CONFIGURED_OVERRIDE,
                    "0a99206dfbb963d29d7af763e4b637421f7a5fb79bfe62077ef126671cc2273e",
                    "fake.unconfigured",
                )
            })
    }

    fn system_text_catalog_arguments(&self) -> Option<Value> {
        self.system_text_arguments.clone()
    }

    fn system_text_default_preset(&self) -> Option<String> {
        self.system_text_default_preset.clone()
    }

    fn quick_call(&self) -> CallSpec {
        (QUICK.into(), json!({ "text": "hi" }))
    }

    fn tool_version_fixture(&self) -> Option<ToolVersionFixture> {
        (self.defects.versioned
            && self.defects.version_defect != Some(VersionDefect::MissingFixture))
        .then(version_fixture)
    }

    fn initial_tool_version_fixture(&self) -> Option<InitialToolVersionFixture> {
        let version = self.defects.initial_version?;
        let shipped_tp1 = self.defects.initial_shipped_tp1.then(|| {
            let minor =
                if self.defects.version_defect == Some(VersionDefect::WrongInitialShippedDigest) {
                    2
                } else {
                    version.minor
                };
            shipped_version_pin(minor)
        });
        Some(InitialToolVersionFixture::new(
            QUICK,
            json!({"text":"hello"}),
            newer_version_probe(version.major),
            shipped_tp1,
            VERSION_ARGUMENT_ERROR,
        ))
    }

    fn tool_result_v1_calls(&self) -> Vec<CallSpec> {
        self.result_calls.clone()
    }

    fn legacy_reply(&self, tool: &str, arguments: &Value) -> Option<Value> {
        self.legacy_replies
            .iter()
            .find(|((name, args), _)| name == tool && args == arguments)
            .map(|(_, body)| body.clone())
    }

    fn call_mode_probe(&self) -> Option<CallModeProbe> {
        self.mode_probe.clone()
    }

    async fn route_with_mode(
        &self,
        handle: &FakeHandle,
        stamp: &RouteStamp,
        mode: &CallMode,
    ) -> Result<FakeRoute, HarnessError> {
        Ok(FakeRoute {
            module: handle.0.clone(),
            stamp: stamp.clone(),
            mode: mode.clone(),
            consumer_capabilities: None,
            user_scope: None,
        })
    }

    async fn route_with_consumer_capabilities(
        &self,
        handle: &FakeHandle,
        stamp: &RouteStamp,
        consumer_capabilities: &[String],
    ) -> Result<FakeRoute, HarnessError> {
        Ok(FakeRoute {
            module: handle.0.clone(),
            stamp: stamp.clone(),
            mode: CallMode::Classic,
            consumer_capabilities: Some(consumer_capabilities.to_vec()),
            user_scope: None,
        })
    }

    fn slow_call(&self) -> Option<CallSpec> {
        Some((SLOW.into(), json!({})))
    }

    fn disabled_tool(&self) -> Option<String> {
        Some(DISABLED.into())
    }

    fn held_call(&self, marker: &Path) -> Option<CallSpec> {
        Some((HELD.into(), json!({ "marker": marker })))
    }

    fn held_reply_call(&self, marker: &Path) -> Option<CallSpec> {
        Some((
            QUICK.into(),
            json!({"hold_for_person": true, "marker": marker}),
        ))
    }

    async fn await_held(&self, call_key: &str) -> Result<(), HarnessError> {
        for _ in 0..100 {
            if self.live()?.find(call_key).is_some() {
                return Ok(());
            }
            tokio::task::yield_now().await;
        }
        Err(HarnessError::new(format!("{call_key} was never held")))
    }

    async fn approve(&self, call_key: &str) -> Result<(), HarnessError> {
        self.await_held(call_key).await?;
        self.live()?.approve(call_key)
    }

    async fn settle(&self) {
        tokio::task::yield_now().await;
    }
}

impl FakeRoute {
    fn user_command(&self, body: Value) -> Vec<ObservedFrame> {
        use cortexkit_role_tool_provider::user_command::{admitted, check_invoke};
        use cortexkit_role_tool_provider_conformance::UserCommandScope;
        let scope = self.user_scope.map(|kind| {
            let mut value = json!({"owner": {"kind": "reserved", "module_id": "owner"}, "ref": "scope-1", "scope_epoch": 1, "kind": "head", "owner_authorized": false, "attributes": {}});
            if kind == UserCommandScope::Codemode { value["attributes"]["run_id"] = json!("run-1"); }
            if kind == UserCommandScope::Flow { value["attributes"]["flow_id"] = json!("flow-1"); }
            serde_json::from_value(value).unwrap()
        });
        let bypass = matches!(
            (self.module.defects.user_command, self.user_scope),
            (Some("codemode"), Some(UserCommandScope::Codemode))
                | (Some("flow"), Some(UserCommandScope::Flow))
        );
        if !admitted(scope.as_ref()) && !bypass {
            return error(ErrorBody::new(
                errors::USER_COMMAND_NOT_ADMITTED,
                "not a person-driven session route",
            ));
        }
        let request: ToolCallRequest = serde_json::from_value(body).unwrap();
        if let Err(refusal) = check_invoke(&request) {
            return error(refusal);
        }
        if request.arguments["command"] != "ctx-status" {
            return error(errors::unknown_user_command(
                request.arguments["command"].as_str().unwrap(),
            ));
        }
        let key = (self.stamp.principal.clone(), request.call_key.unwrap());
        let mut replies = self.module.command_replies.lock().unwrap();
        if let Some(reply) = replies.get(&key) {
            let mut reply = reply.clone();
            if self.module.defects.user_command == Some("repeat")
                && key.1.contains("user_commands_repeat")
            {
                reply["text"] = json!("changed reply");
            }
            return vec![ObservedFrame::Response(reply)];
        }
        let mut reply = json!({"state": "accepted", "text": "working"});
        if self.module.defects.user_command == Some("reply")
            && key.1.contains("user_commands_reply")
        {
            reply["text"] = json!(false);
        }
        let mut late = self.module.late.lock().unwrap();
        for (kind, text) in [("progress", "working"), ("result", "finished")] {
            let mut entry = LateEntry::new(
                kind,
                "reserved:owner",
                "scope-1",
                1,
                &self.stamp.principal,
                &key.1,
                format!("{}-{kind}", key.1),
                1,
            );
            if kind == "progress" {
                entry = entry.with_text(text);
            } else {
                entry = entry.with_result(json!({"state": if self.module.defects.user_command == Some("accepted") && key.1.contains("user_commands_accepted_late") { "accepted" } else { "done" }, "text": text}));
            }
            let seq = late.len() as u64 + 1;
            late.push((seq, entry));
        }
        replies.insert(key, reply.clone());
        vec![ObservedFrame::Response(reply)]
    }
}
