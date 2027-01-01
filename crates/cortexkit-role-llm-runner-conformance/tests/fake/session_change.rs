//! The fake's `session_change` group: `session.refresh`,
//! `session.refresh_policy` and `session.flush_prefix`, kept in the same
//! durable log as everything else. A change waits for the start of the next
//! run (`apply_due_change`), so no step of a running run sees it; the
//! defects below break that and the answers one at a time.

use super::*;
use cortexkit_role_llm_runner::plan_notes::{
    tool_removal, PlanNotesRefreshRequest, NOTES_UNTIL_REBUILD,
};
use cortexkit_role_llm_runner_conformance::{
    wire::{
        baseline::{EffectiveBaseline, PendingChange, Rungs},
        rungs,
        session_change::{
            check_refetch, outside_host_set, refresh_order_with_refetch, surfaces,
            AlreadyAppliedDetail, FlushPrefixReply, FlushPrefixRequest, GenerationStaleDetail,
            PendingSupersededDetail, RefreshOrder, RefreshPolicyReply, RefreshPolicyRequest,
            RefreshReply, RefreshRequest, RungUnsupportedDetail, ToolDefinition,
            ToolOutsideHostSetDetail,
        },
    },
    RefreshPlan, RefreshVariant,
};

/// A second tool the host registered at start, which a refreshed plan may
/// add.
pub const EXTRA_TOOL: &str = "conformance_extra";

/// A tool the host never registered.
const UNREGISTERED_TOOL: &str = "conformance_unregistered";

/// The rungs every fake session supports, on both surfaces.
const FAKE_RUNGS: &[&str] = &[rungs::ON_PREFIX_REBUILD, rungs::IMMEDIATELY];

/// The rungs a fake session states, on both surfaces: [`FAKE_RUNGS`], or
/// only `immediately` when `defects.states_only_immediately` is set.
pub fn fake_rungs(defects: &Defects) -> Rungs {
    let stated: &[&str] = if defects.states_only_immediately {
        &[rungs::IMMEDIATELY]
    } else {
        FAKE_RUNGS
    };
    Rungs {
        tools: stated.iter().map(|rung| (*rung).to_owned()).collect(),
        system_text: stated.iter().map(|rung| (*rung).to_owned()).collect(),
    }
}

/// The tool set the fake's host fixes when it starts, as OpenCode registers
/// every tool's name, description and input schema then.
pub(super) fn host_tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition::new(
            SCRIPTED_TOOL,
            "Echo the call's arguments.",
            json!({"type":"object"}),
        ),
        ToolDefinition::new(EXTRA_TOOL, "A second echo.", json!({"type":"object"})),
    ]
}

/// The definitions a plan offers: its `tools` by name, each with the host's
/// definition unless the plan's `definitions` member gives another, and an
/// empty one for a name the host does not know.
fn offered(plan: &Map<String, Value>) -> (Vec<String>, Vec<ToolDefinition>) {
    let names: Vec<String> = plan
        .get("tools")
        .and_then(|tools| serde_json::from_value(tools.clone()).ok())
        .unwrap_or_default();
    let host = host_tools();
    let definitions = names
        .iter()
        .map(|name| {
            if let Some(given) = plan.get("definitions").and_then(|d| d.get(name)) {
                return ToolDefinition::new(
                    name.as_str(),
                    given["description"].as_str().unwrap_or_default(),
                    given["input_schema"].clone(),
                );
            }
            host.iter()
                .find(|tool| &tool.name == name)
                .cloned()
                .unwrap_or_else(|| ToolDefinition::new(name.as_str(), "", Value::Null))
        })
        .collect();
    (names, definitions)
}

/// A change accepted and not yet applied.
#[derive(Clone, Debug)]
pub struct PendingRec {
    generation: u64,
    policy: String,
    digest: String,
    tools: Vec<String>,
    senders: Vec<super::order::PlanSender>,
    system_text: Option<String>,
    turn_end_word: Option<String>,
    reply_method: Option<super::reply_method::ReplyMethod>,
    rich_ui: Option<Value>,
    system_note: Option<String>,
    surface_unchanged: bool,
    notes_delivered: bool,
    compaction_item: Option<Value>,
    optional_tool_item: Option<kept_items::Item>,
}

type AcceptedRefresh = (String, String, Option<Vec<String>>, Value);

/// What a session's `session_change` records built.
#[derive(Clone, Debug, Default)]
pub struct ChangeState {
    accepted: u64,
    pub(super) applied: u64,
    /// Every accepted refresh by generation: its plan identity, policy,
    /// refetch list and answer, which an identical repeat replays.
    refreshes: BTreeMap<u64, AcceptedRefresh>,
    pending: Option<PendingRec>,
    pub(super) applied_system_text: Option<String>,
    pub(super) applied_turn_end_word: Option<String>,
    pub(super) applied_reply_method: Option<super::reply_method::ReplyMethod>,
    pub(super) optional_tool_item: Option<kept_items::Item>,
    prefix_optional_tool_item: Option<kept_items::Item>,
    mid_run_apply: bool,
    noted_system_text: Option<String>,
    noted_tools: Option<Vec<String>>,
    delivered_notes: Vec<String>,
    /// The latest applied change: generation, how, plan identity.
    effective: Option<(u64, String, String)>,
    /// A flush waits for the next run.
    flush: bool,
    /// Answered flushes and policy changes, by `send_id`.
    flushes: BTreeMap<String, Value>,
    policies: BTreeMap<String, (Value, Value)>,
}

impl ChangeState {
    pub(super) fn plan_view_pending(
        &self,
    ) -> Option<cortexkit_role_llm_runner::plan_view::Pending> {
        use cortexkit_role_llm_runner::plan_view::Pending;

        let pending = Pending::new(self.pending.as_ref()?.generation);
        Some(if self.delivered_notes.is_empty() {
            pending
        } else {
            pending.with_notes(self.delivered_notes.clone()).unwrap()
        })
    }

    pub(super) fn pending_turn_end_word(&self) -> Option<&str> {
        self.pending.as_ref()?.turn_end_word.as_deref()
    }

    /// The word and the method of the pending plan.
    pub(super) fn pending_reply(
        &self,
    ) -> Option<(Option<&str>, Option<super::reply_method::ReplyMethod>)> {
        let pending = self.pending.as_ref()?;
        Some((pending.turn_end_word.as_deref(), pending.reply_method))
    }
}

/// Apply one of the group's durable records to the session it names.
pub fn apply(sess: &mut Sess, kind: &str, record: &Value) {
    let change = &mut sess.change;
    match kind {
        "start" => {
            change.optional_tool_item = kept_items::Item::from_record(record);
            change.prefix_optional_tool_item = change.optional_tool_item.clone();
            change.applied_system_text = record["system_text"].as_str().map(str::to_owned);
            change.applied_turn_end_word = record["turn_end_word"].as_str().map(str::to_owned);
            change.applied_reply_method =
                serde_json::from_value(record["reply_method"].clone()).unwrap_or_default();
            change.mid_run_apply = record["mid_run_apply"] == true;
            change.noted_system_text = change.applied_system_text.clone();
        }
        "refresh" => {
            let generation = record["generation"].as_u64().unwrap_or_default();
            let policy = record["policy"].as_str().unwrap_or_default().to_owned();
            let digest = record["digest"].as_str().unwrap_or_default().to_owned();
            change.accepted = change.accepted.max(generation);
            change.refreshes.insert(
                generation,
                (
                    digest.clone(),
                    policy.clone(),
                    serde_json::from_value(record["refetch"].clone()).unwrap(),
                    record["answer"].clone(),
                ),
            );
            change.pending = Some(PendingRec {
                generation,
                policy,
                digest,
                tools: serde_json::from_value(record["tools"].clone()).unwrap_or_default(),
                senders: serde_json::from_value(record["senders"].clone()).unwrap_or_default(),
                system_text: record["system_text"].as_str().map(str::to_owned),
                turn_end_word: record["turn_end_word"].as_str().map(str::to_owned),
                reply_method: serde_json::from_value(record["reply_method"].clone())
                    .unwrap_or_default(),
                rich_ui: record
                    .get("rich_ui")
                    .filter(|stamp| !stamp.is_null())
                    .cloned(),
                system_note: record["system_note"].as_str().map(str::to_owned),
                surface_unchanged: record["surface_unchanged"] == true,
                notes_delivered: false,
                optional_tool_item: kept_items::Item::from_record(record),
                compaction_item: record
                    .get("compaction_item")
                    .filter(|item| !item.is_null())
                    .cloned(),
            });
            if record["defer_senders"] != true {
                sess.senders =
                    serde_json::from_value(record["senders"].clone()).unwrap_or_default();
            }
            sess.readers = record
                .get("readers")
                .filter(|value| !value.is_null())
                .map(|value| serde_json::from_value(value.clone()).unwrap());
            if record["store_note"] == true {
                let mut message = sess.messages.last().unwrap().clone();
                message.ordinal += 1;
                message.mid.push_str("-plan-note");
                message.body =
                    json!({"role":"system","parts":[{"type":"text","text":record["system_note"]}]});
                message.host_body = message.body.clone();
                sess.messages.push(message);
            }
        }
        "plan_notes_delivered" => {
            let pending = change
                .pending
                .as_mut()
                .expect("notes have a pending change");
            pending.notes_delivered = true;
            if pending.system_note.is_some() {
                change.noted_system_text = pending.system_text.clone();
            }
            change.noted_tools = serde_json::from_value(record["noted_tools"].clone()).unwrap();
            let notes: Vec<String> = serde_json::from_value(record["notes"].clone()).unwrap();
            change.delivered_notes.extend(notes);
        }
        "refresh_policy" => {
            change.policies.insert(
                record["send_id"].as_str().unwrap_or_default().to_owned(),
                (record["request"].clone(), record["answer"].clone()),
            );
            if let Some(pending) = &mut change.pending {
                pending.policy = record["policy"].as_str().unwrap_or_default().to_owned();
            }
        }
        "flush" => {
            change.flushes.insert(
                record["send_id"].as_str().unwrap_or_default().to_owned(),
                record["answer"].clone(),
            );
            change.flush = true;
        }
        "change_applied" => {
            if let Some(pending) = change.pending.take() {
                change.applied = pending.generation;
                change.effective = Some((
                    pending.generation,
                    record["applied_by"].as_str().unwrap_or_default().to_owned(),
                    pending.digest.clone(),
                ));
                if record["keep_old_tools"] != true {
                    sess.tools = pending.tools;
                }
                change.optional_tool_item = pending.optional_tool_item;
                if record["applied_by"] == "fold" {
                    change.prefix_optional_tool_item = change.optional_tool_item.clone();
                }
                sess.senders = pending.senders;
                sess.plan_digest = Some(pending.digest);
                sess.has_compaction_item = pending.compaction_item.is_some();
                sess.compaction_item = pending.compaction_item;
                change.applied_system_text = pending.system_text;
                change.applied_turn_end_word = pending.turn_end_word;
                change.applied_reply_method = pending.reply_method;
                sess.rich_ui_plan |= pending.rich_ui.is_some();
                sess.rich_ui = pending.rich_ui;
                change.noted_system_text = change.applied_system_text.clone();
                change.noted_tools = None;
                change.delivered_notes.clear();
            }
            sess.change.flush = false;
            if record["rewrite_history"] == true {
                if let Some(message) = sess.messages.first_mut() {
                    message.body = json!({"text":"rewritten by host relaunch"});
                }
            }
            let rich_ui = sess.rich_ui.clone();
            if let Some(run) = record["mid_run"].as_str().and_then(|id| sess.run_mut(id)) {
                run.last_reply_method =
                    serde_json::from_value(record["reply_method"].clone()).unwrap_or_default();
                run.rich_ui = rich_ui;
            }
        }
        "change_dropped" => change.pending = None,
        _ => {}
    }
}

impl Module {
    /// Serve one of the group's ops.
    pub(super) fn session_change(
        &self,
        stamp: &RouteStamp,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Reply, Killed> {
        let plan_notes = (self.world.serves(groups::PLAN_NOTES)
            || self.world.defects.plan_notes == Some("undeclared_policy"))
            && params.get("refetch").is_none();
        let allowed: &[&str] = match method {
            ops::SESSION_REFRESH if plan_notes => &["plan", "policy", "generation", "system_note"],
            ops::SESSION_REFRESH => &["plan", "policy", "generation", "refetch"],
            ops::SESSION_REFRESH_POLICY => &["generation", "policy", "send_id"],
            _ => &["send_id"],
        };
        if let Some(field) = unknown_field(&params, allowed) {
            return Ok(invalid(&field));
        }
        let missing = |error: serde_json::Error| {
            let text = error.to_string();
            let field = allowed
                .iter()
                .find(|field| text.contains(*field))
                .unwrap_or(&allowed[0]);
            invalid(field)
        };
        let Some(sess) = self.sessions.lock().unwrap().get(session).cloned() else {
            return Ok(invalid(allowed[0]));
        };
        if sess.owner != stamp.principal {
            return Ok(refuse(
                errors::SCOPE_OWNER_MISMATCH,
                Some(json!({ "accepted": sess.owner })),
            ));
        }
        match method {
            ops::SESSION_REFRESH if plan_notes => {
                let request: PlanNotesRefreshRequest = match serde_json::from_value(params) {
                    Ok(request) => request,
                    Err(error) => return Ok(missing(error)),
                };
                let groups = if self.world.defects.plan_notes == Some("undeclared_policy") {
                    vec![groups::PLAN_NOTES.to_owned()]
                } else {
                    self.world.groups.clone()
                };
                let change = &sess.change;
                let system_text = request.plan.get("system_text").and_then(Value::as_str);
                let old_rule = self.world.defects.plan_notes == Some("applied_plan_notes");
                let last_sent = match &change.pending {
                    Some(pending) if !old_rule => pending.system_text.as_deref(),
                    _ => change.applied_system_text.as_deref(),
                };
                if let Err(field) = request.check(&groups, system_text != last_sent) {
                    return Ok(invalid(field));
                }
                let noted = if old_rule {
                    &change.applied_system_text
                } else {
                    &change.noted_system_text
                };
                let note = request
                    .system_note
                    .filter(|_| system_text != noted.as_deref());
                self.refresh(
                    session,
                    &sess,
                    RefreshRequest::new(request.plan, request.policy, request.generation),
                    note,
                )
            }
            ops::SESSION_REFRESH => match serde_json::from_value(params) {
                Ok(request) => self.refresh(session, &sess, request, None),
                Err(error) => Ok(missing(error)),
            },
            ops::SESSION_REFRESH_POLICY => match serde_json::from_value(params) {
                Ok(request) => self.refresh_policy(session, &sess, request),
                Err(error) => Ok(missing(error)),
            },
            _ => match serde_json::from_value(params) {
                Ok(request) => self.flush_prefix(session, &sess, request),
                Err(error) => Ok(missing(error)),
            },
        }
    }

    fn refresh(
        &self,
        session: &str,
        sess: &Sess,
        request: RefreshRequest,
        system_note: Option<String>,
    ) -> Result<Reply, Killed> {
        if let Some(reply) = super::plan_view::admit_turn_end_word(self, &request.plan) {
            return Ok(reply);
        }
        if let Some(reply) = super::reply_method::admit(self, &request.plan) {
            return Ok(reply);
        }
        let rich_ui = match self.admit_rich_ui(session, Some(&request.plan)) {
            Ok((_, stamp)) => stamp,
            Err(reply) => return Ok(reply),
        };
        if let Err(field) = super::check_sender_modules(&request.plan) {
            return Ok(invalid(&field));
        }
        let selection = match self.selection(&request.plan) {
            Ok(model) => model,
            Err(reply) => return Ok(reply),
        };
        if let Err(field) = request.check_sender_succession(&self.world.groups) {
            return Ok(invalid(&field));
        }
        if self.world.defects.frozen_plan_senders_accepted != Some("refresh") {
            let senders =
                match cortexkit_role_llm_runner::delivery_order::plan_senders(&request.plan) {
                    Ok(senders) => senders,
                    Err(field) => return Ok(invalid(field)),
                };
            if let Err(field) = cortexkit_role_llm_runner::scope_admission::check_plan_senders(
                sess.frozen_opener.as_deref().map(super::sender_module),
                &senders,
            ) {
                if self.world.defects.frozen_plan_senders_accepted == Some("refresh_write") {
                    self.commit(
                        session,
                        json!({"kind":"start", "owner":sess.owner, "lineage":"refused-plan-write"}),
                    )?;
                }
                return Ok(invalid(field));
            }
        }
        let notes = request.policy == NOTES_UNTIL_REBUILD;
        if let Err(field) = if notes
            && (self.world.serves(groups::PLAN_NOTES)
                || self.world.defects.plan_notes == Some("undeclared_policy"))
        {
            Ok(())
        } else {
            request.check_policy()
        } {
            return Ok(invalid(field));
        }
        let defects = &self.world.defects;
        if let Err(field) = check_refetch(
            request.refetch.as_deref(),
            self.world.serves(groups::TOOL_VERSIONS),
        ) {
            return Ok(invalid(field));
        }
        let next_item = request
            .plan
            .get("compaction_item")
            .filter(|item| !item.is_null());
        match (sess.compaction_item.as_ref(), next_item) {
            (None, Some(_)) if defects.compaction_change == Some("refuse_add") => {
                return Ok(invalid("plan.compaction_item"));
            }
            (Some(_), None) if defects.compaction_change != Some("accept_remove") => {
                return Ok(invalid(
                    if defects.compaction_change == Some("wrong_remove_field") {
                        "plan"
                    } else {
                        "plan.compaction_item"
                    },
                ));
            }
            (Some(old), Some(new)) if old != new => {
                if defects.compaction_change == Some("wrong_switch_field") {
                    return Ok(invalid("plan"));
                }
                if defects.compaction_change == Some("refuse_switch") {
                    return Ok(invalid("plan.compaction_item"));
                }
            }
            _ => {}
        }
        let change = &sess.change;
        let digest = plan_digest(&request.plan);
        let earlier =
            change
                .refreshes
                .get(&request.generation)
                .map(|(digest, policy, refetch, _)| {
                    (digest.as_str(), policy.as_str(), refetch.as_deref())
                });
        let order = match refresh_order_with_refetch(
            change.accepted,
            request.generation,
            (&digest, &request.policy, request.refetch.as_deref()),
            earlier,
        ) {
            RefreshOrder::Repeat if defects.refresh_repeat_refused => RefreshOrder::Stale,
            RefreshOrder::Stale if defects.refresh_stale_accepted => RefreshOrder::New,
            order => order,
        };
        match order {
            RefreshOrder::Repeat => {
                return Ok(Reply::Response(
                    change.refreshes[&request.generation].3.clone(),
                ))
            }
            RefreshOrder::Stale => {
                return Ok(refuse(
                    errors::GENERATION_STALE,
                    Some(json!(GenerationStaleDetail::new(change.accepted))),
                ))
            }
            RefreshOrder::New => {}
        }
        let optional_tool_item = match kept_items::fetch(
            self,
            session,
            &request.plan,
            [
                change
                    .pending
                    .as_ref()
                    .and_then(|pending| pending.optional_tool_item.as_ref()),
                change.optional_tool_item.as_ref(),
            ],
            request.refetch.as_deref(),
        ) {
            Ok(item) => item,
            Err(reply) => return Ok(reply),
        };
        let (mut names, mut definitions) = offered(&request.plan);
        if let Some(item) = &optional_tool_item {
            names.extend(
                item.definitions()
                    .iter()
                    .map(|definition| definition.name.clone()),
            );
            definitions.extend_from_slice(item.definitions());
        }
        let outside = if defects.host_set_by_name_only {
            let host: Vec<String> = host_tools().into_iter().map(|tool| tool.name).collect();
            names
                .iter()
                .filter(|name| !host.contains(name))
                .cloned()
                .collect()
        } else {
            outside_host_set(&host_tools(), &definitions)
        };
        if !outside.is_empty() && !self.world.serves(groups::REFRESH_RELAUNCH) {
            return Ok(refuse(
                errors::TOOL_OUTSIDE_HOST_SET,
                Some(json!(ToolOutsideHostSetDetail::new(outside))),
            ));
        }
        if !notes && !FAKE_RUNGS.contains(&request.policy.as_str()) {
            return Ok(refuse(
                errors::RUNG_UNSUPPORTED,
                Some(json!(RungUnsupportedDetail::new(
                    surfaces::TOOLS,
                    &request.policy
                ))),
            ));
        }
        let running = sess.runs.iter().any(|run| run.state == "active");
        let system_text = request.plan.get("system_text").and_then(Value::as_str);
        // The fake's rendered definitions are the registered host definitions.
        let surface_unchanged = names == sess.tools
            && outside.is_empty()
            && system_text == change.applied_system_text.as_deref();
        let applies = request.policy == rungs::IMMEDIATELY
            || (optional_tool_item.is_some() && surface_unchanged)
            || change.flush
            || defects.refresh_claims_next_run
            || (notes && change.notes_apply_next_run(surface_unchanged, defects));
        let answer = RefreshReply::new(
            PendingChange {
                generation: request.generation,
                policy: request.policy.clone(),
            },
            running && !defects.refresh_hides_running_run,
            applies,
        );
        let answer = serde_json::to_value(answer).unwrap();
        self.commit(
            session,
            json!({ "kind": "refresh", "generation": request.generation,
                    "selection": selection,
                    "compaction_item": next_item,
                    "policy": request.policy, "digest": digest, "tools": names,
                    "refetch": request.refetch, "optional_tool_item": optional_tool_item,
                    "senders": request.plan.get("senders").cloned().unwrap_or_else(|| json!([])),
                    "defer_senders": defects.refreshed_senders_wait_for_next_run,
                    "readers": request.plan.get("readers"),
                    "turn_end_word": request.plan.get("turn_end_word"),
                    "reply_method": request.plan.get("reply_method"),
                    "rich_ui": rich_ui,
                    "system_text": system_text, "surface_unchanged": surface_unchanged,
                    "system_note": system_note,
                    "store_note": notes && defects.plan_notes == Some("stored_entry"),
                    "answer": answer }),
        )?;
        if running && request.policy == rungs::IMMEDIATELY && defects.refresh_applies_mid_run {
            self.apply_change(session, "append")?;
        }
        if !running
            && (defects.apply_refresh_before_adoption
                || super::turn_end_stamp::fault(&self.world) == Some("apply_when_idle"))
        {
            self.apply_change(session, "append")?;
        }
        Ok(Reply::Response(answer))
    }

    fn refresh_policy(
        &self,
        session: &str,
        sess: &Sess,
        request: RefreshPolicyRequest,
    ) -> Result<Reply, Killed> {
        if let Err(field) = request.check_policy() {
            return Ok(invalid(field));
        }
        let change = &sess.change;
        if let Some((earlier, answer)) = change.policies.get(&request.send_id) {
            let earlier: RefreshPolicyRequest =
                serde_json::from_value(earlier.clone()).expect("stored requests decode");
            return Ok(match request.reused_field(&earlier) {
                Some(field) => refuse(errors::SEND_ID_REUSE, Some(json!({ "field": field }))),
                None => Reply::Response(answer.clone()),
            });
        }
        let pending = match &change.pending {
            Some(pending) if pending.generation == request.generation => pending,
            Some(pending) if request.generation < pending.generation => {
                return Ok(refuse(
                    errors::PENDING_SUPERSEDED,
                    Some(json!(PendingSupersededDetail::new(
                        request.generation,
                        pending.generation
                    ))),
                ))
            }
            _ if request.generation <= change.applied => {
                let applied_by = change
                    .effective
                    .as_ref()
                    .map(|(_, by, _)| by.clone())
                    .unwrap_or_default();
                return Ok(refuse(
                    errors::ALREADY_APPLIED,
                    Some(json!(AlreadyAppliedDetail::new(
                        request.generation,
                        applied_by
                    ))),
                ));
            }
            _ => return Ok(invalid("generation")),
        };
        if !FAKE_RUNGS.contains(&request.policy.as_str()) {
            return Ok(refuse(
                errors::RUNG_UNSUPPORTED,
                Some(json!(RungUnsupportedDetail::new(
                    surfaces::TOOLS,
                    &request.policy
                ))),
            ));
        }
        let answer = serde_json::to_value(RefreshPolicyReply::new(PendingChange {
            generation: pending.generation,
            policy: request.policy.clone(),
        }))
        .unwrap();
        self.commit(
            session,
            json!({ "kind": "refresh_policy", "send_id": request.send_id, "request": request,
                    "policy": request.policy, "answer": answer }),
        )?;
        Ok(Reply::Response(answer))
    }

    fn flush_prefix(
        &self,
        session: &str,
        sess: &Sess,
        request: FlushPrefixRequest,
    ) -> Result<Reply, Killed> {
        if let Some(answer) = sess.change.flushes.get(&request.send_id) {
            return Ok(Reply::Response(answer.clone()));
        }
        let answer = serde_json::to_value(FlushPrefixReply::new(
            sess.change
                .pending
                .as_ref()
                .map(|pending| pending.generation),
        ))
        .unwrap();
        self.commit(
            session,
            json!({ "kind": "flush", "send_id": request.send_id, "answer": answer }),
        )?;
        let running = sess.runs.iter().any(|run| run.state == "active");
        if running && self.world.defects.flush_applies_mid_run {
            self.commit(
                session,
                json!({ "kind": "change_applied", "applied_by": "fold" }),
            )?;
        }
        Ok(Reply::Response(answer))
    }

    /// At the start of a run, apply the pending change if it is due: its
    /// rung is `immediately`, or a flush is waiting. Never called inside a
    /// running run, so no step sees a change its run did not start with.
    pub(super) fn apply_due_change(&self, session: &str) -> Result<(), Killed> {
        if !self.world.serves(groups::SESSION_CHANGE) {
            return Ok(());
        }
        let Some(change) = self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .map(|sess| sess.change.clone())
        else {
            return Ok(());
        };
        let defects = &self.world.defects;
        let flush = change.flush && !defects.flush_ignored;
        let immediate = change.pending.as_ref().is_some_and(|pending| {
            pending.policy == rungs::IMMEDIATELY && !defects.immediately_waits_for_rebuild
                || pending.optional_tool_item.is_some() && pending.surface_unchanged
                || pending.policy == NOTES_UNTIL_REBUILD
                    && (defects.plan_notes == Some("early_apply")
                        || change.notes_apply_next_run(pending.surface_unchanged, defects))
        });
        if flush || immediate {
            let applied_by = if flush { "fold" } else { "append" };
            self.apply_change(session, applied_by)?;
        }
        Ok(())
    }

    pub(super) fn observe_plan_notes(
        &self,
        observation: &mut cortexkit_role_llm_runner_conformance::ModelRequestObservation,
        sess: &Sess,
        run_id: &str,
        turn_index: usize,
    ) -> Result<(), Killed> {
        let change = &sess.change;
        let defects = &self.world.defects;
        let mut notes = Vec::new();
        if let Some(pending) = change
            .pending
            .as_ref()
            .filter(|pending| pending.policy == NOTES_UNTIL_REBUILD && !pending.notes_delivered)
        {
            let is_first_request =
                !self
                    .world
                    .model_calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(session, run, index)| {
                        session == &sess.name && run == run_id && *index != turn_index
                    });
            if is_first_request {
                let mut noted_tools = change.noted_tools.as_ref().unwrap_or(&sess.tools).clone();
                // Without a callable native addition form, the fake only notes removals.
                noted_tools.retain(|tool| {
                    let still_offered = pending.tools.contains(tool);
                    if !still_offered {
                        notes.push(tool_removal(tool));
                    }
                    still_offered
                });
                if let Some(note) = &pending.system_note {
                    notes.push(if defects.plan_notes == Some("full_system_text") {
                        pending
                            .system_text
                            .clone()
                            .expect("fixture changes system text")
                    } else {
                        note.clone()
                    });
                }
                if !notes.is_empty() {
                    self.commit(&sess.name, json!({ "kind": "plan_notes_delivered", "notes": &notes, "noted_tools": noted_tools }))?;
                }
            }
        }
        for text in change.delivered_notes.iter().chain(&notes) {
            observation.rendered.push(text.clone());
            observation
                .system_text
                .get_or_insert_with(Vec::new)
                .push(text.clone());
            if defects.cleared_ride == Some("plan_note") {
                observation
                    .cleared_system_text
                    .get_or_insert_with(Vec::new)
                    .push(text.clone());
            }
        }
        Ok(())
    }

    pub(super) fn apply_change(&self, session: &str, applied_by: &str) -> Result<(), Killed> {
        let relaunch = self.world.serves(groups::REFRESH_RELAUNCH);
        self.commit(
            session,
            json!({
                "kind": "change_applied", "applied_by": applied_by,
                "keep_old_tools": relaunch && self.world.defects.relaunch_keeps_old_tools,
                "rewrite_history": relaunch && self.world.defects.relaunch_rewrites_history
            }),
        )
    }

    /// Record the mid-run apply before sending the model request that follows
    /// the held tool result, so the record controls later steps on replay.
    pub(super) fn apply_mid_run_change(&self, sess: &Sess, run_id: &str) -> Result<bool, Killed> {
        let stamp_fault = super::turn_end_stamp::fault(&self.world);
        if super::reply_method::fault(self) == Some("no_riding_point")
            || stamp_fault == Some("no_riding_point")
        {
            return Ok(false);
        }
        let change = &sess.change;
        let Some(pending) = change
            .pending
            .as_ref()
            .filter(|pending| change.mid_run_apply && pending.policy == rungs::IMMEDIATELY)
        else {
            return Ok(false);
        };
        self.commit(
            &sess.name,
            json!({
                "kind": "change_applied", "applied_by": "append", "mid_run": run_id,
                "reply_method": pending.reply_method,
                "reply_method_changed": pending.reply_method != change.applied_reply_method
                    && super::reply_method::fault(self) != Some("omit_change"),
                "turn_end_word": pending.turn_end_word,
                "turn_end_word_changed": self.world.serves(groups::TURN_END_STAMP)
                    && pending.turn_end_word != change.applied_turn_end_word
                    && stamp_fault != Some("omit_change"),
                "rich_ui": pending.rich_ui,
                "rich_ui_changed": pending.rich_ui != sess.rich_ui,
            }),
        )?;
        Ok(true)
    }

    /// `base` with the session's change state: the rungs it supports, the
    /// accepted and applied generations, the pending change and the
    /// effective one. Unchanged on a runner without the group.
    pub(super) fn change_baseline(&self, session: &str, base: Baseline) -> Baseline {
        if !self.world.serves(groups::SESSION_CHANGE) {
            return base;
        }
        let mut baseline = base.with_rungs(fake_rungs(&self.world.defects));
        let sessions = self.sessions.lock().unwrap();
        let Some(sess) = sessions.get(session) else {
            return baseline;
        };
        let change = &sess.change;
        if let Some(item) = &change.prefix_optional_tool_item {
            item.baseline(&mut baseline);
            baseline.tool_names = sess.tools.clone();
        }
        if change.mid_run_apply {
            baseline
                .session_capabilities
                .insert(groups::session::MID_RUN_APPLY.into(), json!(true));
        }
        baseline = baseline.with_generations(change.accepted, change.applied);
        if let Some(pending) = &change.pending {
            baseline = baseline.with_pending(PendingChange {
                generation: pending.generation,
                policy: pending.policy.clone(),
            });
        }
        if let Some((generation, applied_by, digest)) = &change.effective {
            baseline.tool_names = sess.tools.clone();
            let absent_items = change
                .optional_tool_item
                .iter()
                .filter_map(kept_items::Item::absence)
                .collect();
            baseline = baseline.with_effective(
                EffectiveBaseline::new(*generation, applied_by, digest)
                    .with_absent_items(absent_items),
            );
        }
        baseline
    }
}

impl ChangeState {
    pub(super) fn pending_digest(&self) -> Option<&str> {
        self.pending.as_ref().map(|pending| pending.digest.as_str())
    }

    fn notes_apply_next_run(&self, surface_unchanged: bool, defects: &Defects) -> bool {
        surface_unchanged
            && (self.delivered_notes.is_empty() || defects.plan_notes == Some("applied_plan_notes"))
    }
}

pub fn notes_fixture() -> cortexkit_role_llm_runner_conformance::PlanNotesFixture {
    let mut plan = refresh_plan(RefreshVariant::ChangedTools).unwrap().plan;
    plan.insert("tools".into(), json!([EXTRA_TOOL]));
    plan.insert(
        "system_text".into(),
        json!("Replacement system text with detailed instructions, not a change note."),
    );
    cortexkit_role_llm_runner_conformance::PlanNotesFixture::new(
        plan,
        "Use the updated response style.",
        "Replacement system text with detailed instructions, not a change note.",
        SCRIPTED_TOOL,
    )
    .with_restoration(
        Map::from_iter([("tools".into(), json!([SCRIPTED_TOOL]))]),
        "Return to the original response style.",
    )
}

pub fn removed_tool_message(sess: &Sess, tool_call_id: &str, defects: &Defects) -> Option<String> {
    let pending = sess
        .change
        .pending
        .as_ref()
        .filter(|p| p.policy == NOTES_UNTIL_REBUILD)?;
    let tool = sess
        .messages
        .iter()
        .flat_map(|message| message.body["parts"].as_array().into_iter().flatten())
        .find(|part| part["id"] == tool_call_id)?["tool"]
        .as_str()?;
    if (pending.tools.iter().any(|name| name == tool)
        && sess
            .change
            .noted_tools
            .as_ref()
            .is_none_or(|tools| tools.iter().any(|name| name == tool)))
        || defects.plan_notes == Some("removed_dispatched")
    {
        return None;
    }
    Some(if defects.plan_notes == Some("removal_message") {
        "tool not selected".into()
    } else {
        tool_removal(tool)
    })
}

/// The adapter's refresh plans: one adding [`EXTRA_TOOL`], one naming a
/// tool the host never registered, and one changing the scripted tool's
/// description and input schema under its kept name.
pub fn refresh_plan(variant: RefreshVariant) -> Option<RefreshPlan> {
    let mut plan = Map::new();
    let tools = match variant {
        RefreshVariant::ChangedTools => {
            plan.insert("tools".into(), json!([SCRIPTED_TOOL, EXTRA_TOOL]));
            vec![SCRIPTED_TOOL.to_owned(), EXTRA_TOOL.to_owned()]
        }
        RefreshVariant::OutsideHostSet => {
            plan.insert("tools".into(), json!([SCRIPTED_TOOL, UNREGISTERED_TOOL]));
            vec![UNREGISTERED_TOOL.to_owned()]
        }
        RefreshVariant::ChangedDefinition => {
            plan.insert("tools".into(), json!([SCRIPTED_TOOL]));
            plan.insert(
                "definitions".into(),
                json!({ (SCRIPTED_TOOL): {"description": "Echo, described anew.",
                                        "input_schema": {"type": "object", "required": ["marker"]}} }),
            );
            vec![SCRIPTED_TOOL.to_owned()]
        }
        _ => return None,
    };
    Some(RefreshPlan::new(plan, tools))
}
