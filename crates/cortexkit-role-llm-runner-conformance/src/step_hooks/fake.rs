//! A small runner for the hook and stopped-reply cases. It does what the
//! contract says with the shared libraries, and a [`Fault`] breaks one rule in
//! the sessions of one case. Everything runs inside the request that causes it;
//! only a held model answer or tool call leaves a run open.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use async_trait::async_trait;
use base64::Engine as _;
use cortexkit_role_harness::{
    Harness, HarnessError, KillPoint, KillReport, PointDeclaration, RouteStamp, Trigger,
};
use cortexkit_role_llm_runner::{
    baseline::BaselineReply,
    capabilities as groups,
    content_digest::content_digest,
    display::{self, DisplayPage, ProjectionFacts},
    errors::{self, tool_result_reasons},
    history::{HistoryEntry, HistoryPage},
    hooked_message::HookedMessage,
    ops,
    read::{role, Original, ReadMessage, ReadPage},
    send::SendReply,
    session_change::{hook_plan, hooks_in_force, HookPlan},
    tool_result_limit::HookedResult,
    PROVIDES,
};
use cortexkit_role_step_transform_provider::{
    answer::{
        apply_to_message, apply_to_result, check_answer, check_post_tool_grant,
        check_pre_user_grant, HookAnswer, Operation,
    },
    errors::runner_codes,
    grant::{is_granted, plan_user_grants, UserGrant},
    hook::{HookCall, Subject},
    subscription::{check_item, hook_order, Hook, OnUnavailable, Subscription},
};
use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};
use serde_json::{json, Map, Value};
use subc_protocol::ErrorBody;

use super::{HookRefreshPlan, ScriptedHookProvider};
use crate::{
    post_tool_hooks::PostToolReply, Capability, LlmRunnerSubject, ModelRequestObservation,
    RawModelRequestObservation, Reply, RouteFailure, RunnerRoute, Script, ScriptedPart,
    ScriptedToolCall, ScriptedToolOutcome, StoredToolResult, SubscribeOutcome, SCRIPTED_TOOL,
};

const PROFILE: &str = "anthropic-messages";
const OWNER: &str = "reserved:hook-owner";
/// The scripted tool's description in the first plan and in a refreshed one.
const DESCRIPTIONS: [&str; 2] = ["Echoes its marker.", "Says its marker again."];

/// One rule that a deliberately incorrect runner breaks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fault {
    /// Writes a message to its log before it asks the providers.
    LogsMessage,
    /// Serves the text from before a granted provider as `originals`.
    KeepsOriginals,
    /// Leaves `changed_by` out of reads, or out of the live events.
    ReadsOmitChangedBy,
    EventsOmitChangedBy,
    /// Keeps a waiting message as it was sent beside the changed one.
    QueueKeepsText,
    /// Doesn't ask the providers about a steer.
    SteerSkipsHooks,
    /// Asks the providers about a waiting message again after a restart.
    AsksAgain,
    /// Calls providers in the plan's order, whoever has a grant.
    PlanOrder,
    /// Admits a `replace` that nobody granted.
    AdmitsUngranted,
    /// Applies an answer that the provider may not give.
    AppliesUngranted,
    /// Takes a message whose provider was unavailable under `refuse`.
    PassesUnderRefuse,
    /// Rebuilds a changed message from its texts.
    DropsPicture,
    /// Takes the hooks of new messages and runs from the applied plan.
    AppliedPlansHooks,
    /// Applies the whole refresh with its hooks.
    AppliesWholePlan,
    /// Sends the accepted plan's identity as `plan_id`.
    AcceptedPlanId,
    /// Asks the hooks a run started with until its end.
    KeepsRunHooks,
    /// Goes by the grants a run started with until its end.
    KeepsRunGrants,
    /// Finds the module in the accepted plan and ignores its `tools`.
    IgnoresNarrowerTools,
    /// Goes by the operations a run started with until its end.
    KeepsRunOps,
    /// Asks the accepted plan's hooks in a run that is going on.
    AsksAddedInRun,
    /// Sends a hook the structured data whether or not it reads it.
    SendsDataUnasked,
    /// Leaves the structured data out of a request to a hook that reads it.
    WithholdsHookData,
    /// Keeps the tool's structured data beside a replaced one.
    KeepsToolsData,
    /// Stores the program data even in the mode that drops it.
    StoresDiscardedData,
    /// Applies a hook's replacement of program data but not of text.
    IgnoresTextReplacement,
    /// Substitutes the program data for the tool's text.
    UsesDataAsText,
    /// Takes any JSON as structured data.
    TakesAnyData,
    /// Stores what a stopped step had streamed.
    KeepsStopped,
    /// Tells the model that a person stopped the reply.
    TellsModel,
    /// Drops a stopped reply although its tool had run.
    DropsRanReply,
}

#[derive(Clone, Debug)]
struct Stored {
    mid: String,
    role: &'static str,
    content: Vec<Value>,
    changed_by: Vec<String>,
    originals: Vec<Original>,
}

/// A message that its hooks have seen, on its way into a run.
#[derive(Clone, Debug)]
struct Waiting {
    content: Vec<Value>,
    changed_by: Vec<String>,
    originals: Vec<Original>,
    steer: bool,
}

#[derive(Clone, Debug)]
struct Run {
    id: String,
    state: &'static str,
    /// The plan whose hooks the run started with.
    plan: Map<String, Value>,
}

/// A session as it is on disk.
#[derive(Clone, Debug)]
struct Sess {
    root: PathBuf,
    applied: Map<String, Value>,
    pending: Option<(u64, String, Map<String, Value>)>,
    messages: Vec<Stored>,
    waiting: Vec<Waiting>,
    runs: Vec<Run>,
    dispatched: BTreeSet<String>,
    /// The structured data stored for programs, by call.
    data: BTreeMap<String, Value>,
    events: Vec<Value>,
    turn: usize,
    /// What a faulty runner writes beside the session.
    log: Vec<String>,
    /// What a faulty runner tells the model.
    notice: Option<String>,
}

#[derive(Debug, Default)]
struct World {
    sessions: BTreeMap<String, Sess>,
    dead: BTreeSet<PathBuf>,
    scripts: BTreeMap<String, Script>,
    /// The providers of each session's next plan.
    installed: BTreeMap<String, Vec<ScriptedHookProvider>>,
    /// Every provider by module. One that a later plan leaves out stays up, so
    /// that a faulty runner that still asks it gets an answer.
    served: BTreeMap<String, ScriptedHookProvider>,
    invocations: BTreeMap<String, usize>,
    /// Complete `tool-result/v1` answers, by the call's arguments.
    outcomes: BTreeMap<String, Value>,
    released: BTreeSet<String>,
    /// Sessions whose next model answer waits, after this many parts.
    holds: BTreeMap<String, usize>,
    /// What a held answer has streamed, with the results of its tools.
    streaming: BTreeMap<String, (Vec<Value>, Vec<Value>)>,
    asked: BTreeSet<(String, usize)>,
    requests: BTreeMap<String, Vec<(Vec<String>, Value)>>,
}

#[derive(Clone)]
pub(crate) struct HookRunner {
    world: Arc<Mutex<World>>,
    fault: Option<(Fault, &'static str)>,
    /// Starts a tool while the reply is still arriving.
    pub(crate) streams_tools: bool,
    /// Whether the adapter supplies the fixtures of these cases.
    pub(crate) fixtures: bool,
    pub(crate) keeps_program_data: bool,
}

pub(crate) struct Handle {
    runner: HookRunner,
    root: PathBuf,
}

pub(crate) struct Route {
    runner: HookRunner,
    root: PathBuf,
    session: String,
    owner: bool,
}

fn refuse(code: &str, detail: Option<Value>) -> Reply {
    Reply::Error(ErrorBody {
        code: code.into(),
        message: "refused by the hook runner".into(),
        detail,
    })
}

fn text_part(text: impl Into<String>) -> Value {
    json!({"type": "text", "text": text.into()})
}

fn text_of(part: &mut Value) -> Option<&mut String> {
    if part["type"] != "text" {
        return None;
    }
    match part.get_mut("text") {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

fn texts(content: &[Value]) -> Vec<String> {
    let mut content = content.to_vec();
    let texts = content.iter_mut().filter_map(text_of);
    texts.map(|text| text.clone()).collect()
}

fn items(plan: &Map<String, Value>) -> Vec<(String, Vec<Subscription>)> {
    let items = plan.get("step_transform_items").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .map(|item| {
            let module = item["provider"].as_str().unwrap().to_owned();
            let planned = serde_json::from_value(item["subscriptions"].clone()).unwrap();
            (module, planned)
        })
        .collect()
}

impl HookRunner {
    pub(crate) fn new(fault: Option<(Fault, &'static str)>) -> Self {
        Self {
            world: Arc::default(),
            fault,
            streams_tools: true,
            fixtures: true,
            keeps_program_data: true,
        }
    }

    /// The suite names a session after its case, followed by `-` and a number.
    fn breaks(&self, session: &str, fault: Fault) -> bool {
        self.fault
            .is_some_and(|(broken, case)| broken == fault && session.contains(&format!("{case}-")))
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Ask one provider. `Err` is a hook that is unavailable for this call.
    fn ask(
        &self,
        world: &World,
        session: &str,
        module: &str,
        planned: &Subscription,
        call: HookCall,
        may: impl Fn(&HookAnswer) -> bool,
    ) -> Result<Vec<Operation>, ()> {
        let provider = &world.served[module];
        let subject = call.subject.clone();
        let mut request = json!(call);
        if self.breaks(session, Fault::WithholdsHookData) {
            // The request encoder drops the data; answer validation still sees it.
            request.as_object_mut().unwrap().remove("structured");
        }
        let PostToolReply::Answer(answer) = provider.receive(request) else {
            return Err(());
        };
        let answer: HookAnswer = serde_json::from_value(answer).unwrap();
        let allowed = check_answer(&subject, &planned.ops, None, &answer).is_ok() && may(&answer);
        let applies = self.breaks(session, Fault::AppliesUngranted)
            || self.breaks(session, Fault::AdmitsUngranted);
        if !allowed && !applies {
            return Err(());
        }
        Ok(match answer {
            HookAnswer::Ops { ops } => ops,
            _ => Vec::new(),
        })
    }

    fn plans<'a>(&self, session: &str, sess: &'a Sess) -> HookPlan<'a> {
        let pending = sess.pending.as_ref().map(|(_, _, plan)| plan);
        let pending = pending.filter(|_| !self.breaks(session, Fault::AppliedPlansHooks));
        hook_plan(&sess.applied, pending)
    }

    fn plan_id(&self, session: &str, sess: &Sess) -> String {
        let accepted = sess.pending.as_ref().map(|(_, _, plan)| plan);
        match accepted.filter(|_| self.breaks(session, Fault::AcceptedPlanId)) {
            Some(plan) => content_digest(&Value::Object(plan.clone())),
            None => self.plans(session, sess).plan_id(),
        }
    }

    /// Take a message through its `pre_user` hooks. `Err`: a hook was
    /// unavailable under `refuse`, and nothing is written.
    fn take_in(
        &self,
        world: &mut World,
        session: &str,
        content: Vec<Value>,
        steer: bool,
    ) -> Result<Waiting, ()> {
        let sess = world.sessions[session].clone();
        if self.breaks(session, Fault::LogsMessage) {
            let line = json!(content).to_string();
            world.sessions.get_mut(session).unwrap().log.push(line);
        }
        let sent = content.clone();
        let plans = self.plans(session, &sess);
        let grants = plan_user_grants(plans.hooks).unwrap();
        let owner = plans.reduction_owner();
        let items = items(plans.hooks);
        let names: Vec<&str> = items.iter().map(|(module, _)| module.as_str()).collect();
        let mut order = hook_order(&names, &Hook::PreUser, None, &grants);
        if self.breaks(session, Fault::PlanOrder) {
            order.sort_unstable();
        }
        let skips = steer && self.breaks(session, Fault::SteerSkipsHooks);
        let mut held = HookedMessage::new(content, text_of, owner);
        let mut originals = Vec::new();
        for index in order.into_iter().filter(|_| !skips) {
            let (module, planned) = &items[index];
            let Some(planned) = planned.iter().find(|p| p.hook == Hook::PreUser) else {
                continue;
            };
            let blocks = held.blocks_for_hook();
            let call = HookCall::new(Subject::PreUser {
                blocks: blocks.clone(),
                mark: None,
                delivery: steer.then(|| "steer".into()),
                at_ms: None,
            })
            .with_plan_id(self.plan_id(session, &sess));
            let subject = call.subject.clone();
            let ops = self.ask(world, session, module, planned, call, |answer| {
                check_pre_user_grant(&subject, module, owner, &grants, answer).is_ok()
            });
            let ops = match ops {
                Ok(ops) => ops,
                Err(())
                    if planned.on_unavailable == OnUnavailable::Refuse
                        && !self.breaks(session, Fault::PassesUnderRefuse) =>
                {
                    return Err(())
                }
                Err(()) => Vec::new(),
            };
            if ops.is_empty() {
                continue;
            }
            apply_to_message(&mut held, module, &ops).unwrap();
            let granted = is_granted(&grants, module, &Hook::PreUser, None);
            if !granted || self.breaks(session, Fault::KeepsOriginals) {
                originals.push(Original {
                    field: "content".into(),
                    value: json!(blocks),
                    provider: module.clone(),
                });
            }
        }
        let finished = held.finish();
        let mut content = finished.parts;
        if finished.replaced && self.breaks(session, Fault::DropsPicture) {
            content.retain(|part| part["type"] == "text");
        }
        let sess = world.sessions.get_mut(session).unwrap();
        if self.breaks(session, Fault::QueueKeepsText) {
            sess.log.push(json!(sent).to_string());
        }
        Ok(Waiting {
            content,
            changed_by: finished.changed_by,
            originals,
            steer,
        })
    }

    fn write(&self, sess: &mut Sess, session: &str, role: &'static str, content: Vec<Value>) {
        self.write_message(
            sess,
            session,
            role,
            Waiting {
                content,
                changed_by: Vec::new(),
                originals: Vec::new(),
                steer: false,
            },
        );
    }

    fn write_message(&self, sess: &mut Sess, session: &str, role: &'static str, message: Waiting) {
        let mid = format!("{session}.m{}", sess.messages.len() + 1);
        for kind in ["message_started", "message_finished"] {
            let mut event = json!({"type": kind, "mid": mid});
            if !message.changed_by.is_empty() && !self.breaks(session, Fault::EventsOmitChangedBy) {
                event["changed_by"] = json!(message.changed_by);
            }
            sess.events.push(event);
        }
        sess.messages.push(Stored {
            mid,
            role,
            content: message.content,
            changed_by: message.changed_by,
            originals: message.originals,
        });
    }

    fn start_run(&self, sess: &mut Sess, session: &str, message: Waiting) -> String {
        if self.breaks(session, Fault::AppliesWholePlan) {
            if let Some((_, _, plan)) = sess.pending.take() {
                sess.applied = plan;
            }
        }
        let id = format!("{session}.r{}", sess.runs.len() + 1);
        let plan = self.plans(session, sess).hooks.clone();
        self.write_message(sess, session, role::USER, message);
        sess.runs.push(Run {
            id: id.clone(),
            state: "running",
            plan,
        });
        id
    }

    /// Go on until every run has ended or something is held.
    fn drive(&self, session: &str) {
        let mut guard = self.world();
        let world = &mut *guard;
        loop {
            let Some(sess) = world.sessions.get(session).cloned() else {
                return;
            };
            if world.dead.contains(&sess.root) {
                return;
            }
            let running = sess.runs.last().is_some_and(|run| run.state == "running");
            if !running {
                if sess.waiting.is_empty() {
                    return;
                }
                let sess = world.sessions.get_mut(session).unwrap();
                let message = sess.waiting.remove(0);
                self.start_run(sess, session, message);
                continue;
            }
            if world.streaming.contains_key(session) {
                return;
            }
            if let Some(call) = open_call(&sess) {
                let id = call["id"].as_str().unwrap().to_owned();
                let scripted = scripted_call(world, session, &id);
                let arguments = scripted.arguments.to_string();
                let sess = world.sessions.get_mut(session).unwrap();
                if sess.dispatched.insert(id.clone()) {
                    *world.invocations.entry(arguments.clone()).or_default() += 1;
                }
                if scripted.hold && !world.released.contains(&arguments) {
                    return;
                }
                let result = self.result(world, session, &id, &scripted.result);
                let sess = world.sessions.get_mut(session).unwrap();
                self.write(sess, session, role::TOOL, vec![result]);
                continue;
            }
            let answered = sess
                .messages
                .last()
                .is_some_and(|m| m.role == role::ASSISTANT);
            if answered {
                let sess = world.sessions.get_mut(session).unwrap();
                sess.runs.last_mut().unwrap().state = "completed";
                continue;
            }
            self.step(world, session);
        }
    }

    /// One model request, and its answer unless that is held.
    fn step(&self, world: &mut World, session: &str) {
        let sess = world.sessions.get_mut(session).unwrap();
        while let Some(index) = sess.waiting.iter().position(|message| message.steer) {
            let message = sess.waiting.remove(index);
            self.write_message(sess, session, role::USER, message);
        }
        let turn = sess.turn;
        if world.asked.insert((session.into(), turn)) {
            let mut messages: Vec<Value> = sess.messages.iter().map(body).collect();
            messages.extend(
                sess.notice
                    .iter()
                    .map(|notice| json!({"role": "user", "content": [text_part(notice)]})),
            );
            let rendered = messages
                .iter()
                .flat_map(|body| texts(body["content"].as_array().unwrap()))
                .collect();
            let description = &sess.applied["tool_items"][0]["description"];
            let request = json!({"messages": messages,
                "tools": [{"name": SCRIPTED_TOOL, "description": description}]});
            let requests = world.requests.entry(session.into()).or_default();
            requests.push((rendered, request));
        }
        let scripted = world.scripts[session].turns[turn].parts.clone();
        let streamed = world.holds.get(session).copied();
        let parts: Vec<Value> = scripted[..streamed.unwrap_or(scripted.len()).min(scripted.len())]
            .iter()
            .map(|part| match part {
                ScriptedPart::Text(text) | ScriptedPart::Reasoning(text) => text_part(text),
                ScriptedPart::ToolCall(call) => json!({"type": "tool_use", "id": call.tool_call_id,
                    "name": call.tool, "input": call.arguments}),
            })
            .collect();
        if streamed.is_none() {
            let sess = world.sessions.get_mut(session).unwrap();
            sess.turn += 1;
            self.write(sess, session, role::ASSISTANT, parts);
            return;
        }
        let calls = parts.iter().filter(|part| part["type"] == "tool_use");
        let ids: Vec<String> = calls
            .map(|part| part["id"].as_str().unwrap().into())
            .collect();
        let mut results = Vec::new();
        for id in ids.into_iter().filter(|_| self.streams_tools) {
            let scripted = scripted_call(world, session, &id);
            let arguments = scripted.arguments.to_string();
            *world.invocations.entry(arguments).or_default() += 1;
            results.push(self.result(world, session, &id, &scripted.result));
        }
        world.streaming.insert(session.into(), (parts, results));
    }

    /// A tool's answer after the hooks that may be asked about it.
    fn result(&self, world: &mut World, session: &str, id: &str, raw: &Value) -> Value {
        let sess = world.sessions[session].clone();
        let arguments = scripted_call(world, session, id).arguments.to_string();
        let own: ToolResult = match world.outcomes.get(&arguments) {
            Some(body) => serde_json::from_value(body.clone()).unwrap(),
            None => {
                let raw = raw.as_str().map_or_else(|| raw.to_string(), str::to_owned);
                ToolResult::new(vec![ContentPart::text(raw)])
            }
        };
        let tools_data = own.structured_content.clone();
        let mut held = HookedResult::new(own);
        let mut any_data = None;
        let run_plan = &sess.runs.last().unwrap().plan;
        let accepted = sess
            .pending
            .as_ref()
            .map_or(&sess.applied, |(_, _, plan)| plan);
        let accepted = if self.breaks(session, Fault::AppliedPlansHooks) {
            &sess.applied
        } else {
            accepted
        };
        let run_plan = if self.breaks(session, Fault::AsksAddedInRun) {
            accepted
        } else {
            run_plan
        };
        let mut in_force = hooks_in_force(run_plan, accepted);
        let mut accepted_everywhere = accepted.clone();
        if self.breaks(session, Fault::KeepsRunHooks) {
            in_force = hooks_in_force(run_plan, run_plan);
        }
        if self.breaks(session, Fault::IgnoresNarrowerTools) {
            for item in accepted_everywhere["step_transform_items"]
                .as_array_mut()
                .unwrap()
            {
                for planned in item["subscriptions"].as_array_mut().unwrap() {
                    planned.as_object_mut().unwrap().remove("tools");
                }
            }
            in_force = hooks_in_force(run_plan, &accepted_everywhere);
        }
        let grants: Vec<UserGrant> = if self.breaks(session, Fault::KeepsRunGrants) {
            plan_user_grants(run_plan).unwrap()
        } else {
            plan_user_grants(&in_force.grants()).unwrap()
        };
        let items = items(run_plan);
        let names: Vec<&str> = items.iter().map(|(module, _)| module.as_str()).collect();
        let run_grants = plan_user_grants(run_plan).unwrap();
        let mut order = hook_order(&names, &Hook::PostTool, Some(SCRIPTED_TOOL), &run_grants);
        if self.breaks(session, Fault::PlanOrder) {
            order.sort_unstable();
        }
        let asked = in_force.asked("post_tool", None, Some(SCRIPTED_TOOL));
        for index in order {
            for hook in asked.iter().filter(|hook| hook.item_index == index) {
                let module = names[index];
                let mut planned: Subscription =
                    serde_json::from_value(hook.subscription.clone()).unwrap();
                if !self.breaks(session, Fault::KeepsRunOps) {
                    planned.ops = serde_json::from_value(json!(hook.ops)).unwrap();
                }
                let reads = hook.reads_structured || self.breaks(session, Fault::SendsDataUnasked);
                let sent = if reads {
                    held.request_with_data().unwrap()
                } else {
                    held.blocks_for_hook().unwrap()
                };
                let subject = Subject::post_tool("step", SCRIPTED_TOOL, id, sent.blocks, false)
                    .with_cut(sent.cut)
                    .with_structured(sent.structured, sent.structured_omitted);
                let call =
                    HookCall::new(subject.clone()).with_plan_id(self.plan_id(session, &sess));
                if self.breaks(session, Fault::TakesAnyData) {
                    let PostToolReply::Answer(answer) = world.served[module].receive(json!(call))
                    else {
                        panic!("no case makes this hook refuse");
                    };
                    any_data = Some(answer["ops"][1]["value"].clone());
                    let append = serde_json::from_value(answer["ops"][0].clone()).unwrap();
                    apply_to_result(&mut held, &[append]).unwrap();
                    continue;
                }
                let ops = self.ask(world, session, module, &planned, call, |answer| {
                    check_post_tool_grant(&subject, module, &grants, answer).is_ok()
                });
                match ops {
                    Ok(mut ops) => {
                        if self.breaks(session, Fault::IgnoresTextReplacement) {
                            ops.retain(|op| !matches!(op, Operation::Replace { .. }));
                        }
                        apply_to_result(&mut held, &ops).unwrap();
                    }
                    Err(()) if planned.on_unavailable == OnUnavailable::Pass => {
                        held.hook_unavailable()
                    }
                    Err(()) => panic!("no case makes a result's hook refuse"),
                }
            }
        }
        let finished = held.finish().result;
        let mut data = finished.structured_content.clone().map(Value::Object);
        if self.breaks(session, Fault::KeepsToolsData) {
            data = tools_data.map(Value::Object);
        }
        let data = any_data.or(data);
        let text = if self.breaks(session, Fault::UsesDataAsText) {
            data.as_ref().unwrap()["word"].as_str().unwrap().to_owned()
        } else {
            match &finished.content[..] {
                [ContentPart::Text { text }] => text.clone(),
                other => panic!("one text stays one text: {other:?}"),
            }
        };
        if self.keeps_program_data || self.breaks(session, Fault::StoresDiscardedData) {
            let sess = world.sessions.get_mut(session).unwrap();
            sess.data.extend(data.map(|data| (id.to_owned(), data)));
        }
        json!({"type": "tool_result", "tool_use_id": id, "content": text})
    }

    fn admit(&self, world: &World, session: &str, plan: &Map<String, Value>) -> Option<Reply> {
        let grants = match plan_user_grants(plan) {
            Ok(grants) => grants,
            Err(_) => {
                let field = json!({"field": runner_codes::PLAN_USER_GRANTS});
                return Some(refuse(errors::INVALID_PARAMS, Some(field)));
            }
        };
        let owner = plan
            .get("compaction_item")
            .and_then(|item| item["provider"].as_str());
        for (index, (module, planned)) in items(plan).iter().enumerate() {
            let provider = world.installed[session]
                .iter()
                .find(|p| p.module() == module);
            let declaration = provider.unwrap().declaration();
            let checked = check_item(
                index,
                module,
                "default",
                Some(&declaration),
                planned,
                owner,
                &grants,
            );
            if let Err(refusal) = checked {
                if self.breaks(session, Fault::AdmitsUngranted) {
                    continue;
                }
                let body = refusal.refusal_body();
                return Some(refuse(
                    body["code"].as_str().unwrap(),
                    Some(body["detail"].clone()),
                ));
            }
        }
        None
    }

    fn send(&self, route: &Route, params: &Value) -> Reply {
        let session = &route.session;
        let mut world = self.world();
        if !world.sessions.contains_key(session) {
            let plan = params["plan"].as_object().unwrap().clone();
            if let Some(refusal) = self.admit(&world, session, &plan) {
                return refusal;
            }
            let sess = Sess {
                root: route.root.clone(),
                applied: plan,
                pending: None,
                messages: Vec::new(),
                waiting: Vec::new(),
                runs: Vec::new(),
                dispatched: BTreeSet::new(),
                data: BTreeMap::new(),
                events: Vec::new(),
                turn: 0,
                log: Vec::new(),
                notice: None,
            };
            world.sessions.insert(session.clone(), sess);
        }
        let running = world.sessions[session].runs.last();
        let busy = running.is_some_and(|run| run.state == "running");
        let content = vec![text_part(params["prompt"].as_str().unwrap())];
        let steer = busy && params["delivery"] == "steer";
        let Ok(message) = self.take_in(&mut world, session, content, steer) else {
            if world.sessions[session].runs.is_empty() {
                world.sessions.remove(session);
            }
            return refuse(runner_codes::PRE_USER_UNAVAILABLE, None);
        };
        let sess = world.sessions.get_mut(session).unwrap();
        let reply = if busy {
            sess.waiting.push(message);
            SendReply::new("pending").with_submission_id(params["send_id"].as_str().unwrap())
        } else {
            let run_id = self.start_run(sess, session, message);
            SendReply::new("turn").with_run_id(run_id)
        };
        drop(world);
        self.drive(session);
        Reply::Response(json!(reply))
    }

    fn rows(&self, session: &str, sess: &Sess, originals: bool) -> Vec<ReadMessage> {
        let numbered = sess.messages.iter().zip(1..);
        numbered
            .map(|(message, ordinal)| {
                let mut row = ReadMessage::new(ordinal, &message.mid, body(message))
                    .with_role(message.role)
                    .with_written_at(ordinal);
                if !self.breaks(session, Fault::ReadsOmitChangedBy) {
                    row = row.with_changed_by(message.changed_by.clone());
                }
                if originals && !message.originals.is_empty() {
                    row = row.with_originals(message.originals.clone());
                }
                row
            })
            .collect()
    }

    fn read(&self, session: &str, params: &Value) -> Reply {
        let world = self.world();
        let Some(sess) = world.sessions.get(session) else {
            return Reply::Response(json!(ReadPage::new(1, "hooks", Vec::new())));
        };
        let from = params["from_ordinal"].as_u64().unwrap_or(1);
        let mut rows = self.rows(session, sess, params["include_originals"] == true);
        rows.retain(|row| row.ordinal >= from);
        Reply::Response(json!(ReadPage::new(1, "hooks", rows)))
    }

    fn history(&self, session: &str, params: &Value) -> Reply {
        let world = self.world();
        let rows = self.rows(
            session,
            &world.sessions[session],
            params["include_originals"] == true,
        );
        let entries = rows
            .into_iter()
            .map(|row| HistoryEntry::from_read(row).unwrap());
        let page = HistoryPage::new(1, "hooks", entries.collect());
        if params["form"] != "display" {
            return Reply::Response(json!(page));
        }
        let page = DisplayPage::from_history(&page, |entry| {
            let facts = ProjectionFacts::default().with_changed_by(&entry.changed_by);
            display::project_with_facts(PROFILE, &entry.message, None, &facts)
        });
        Reply::Response(json!(page.expect("the fake's own bodies project")))
    }

    fn head(&self, session: &str) -> Reply {
        let world = self.world();
        let mut head = json!({"history_version": 1, "incarnation": "hooks"});
        if let Some(sess) = world.sessions.get(session) {
            head["first_ordinal"] = json!(1);
            head["last_ordinal"] = json!(sess.messages.len());
            head["updated_at"] = json!(1);
            if let Some(run) = sess.runs.last() {
                head["last_run_state"] = json!({"run_id": run.id, "state": run.state, "at": 1});
            }
        }
        Reply::Response(head)
    }

    fn baseline(&self, session: &str) -> Reply {
        let world = self.world();
        let sess = &world.sessions[session];
        let mut baseline = json!({"items": [], "composition_digest": "0".repeat(64),
            "tool_names": [SCRIPTED_TOOL], "accepted_generation": 0, "applied_generation": 0,
            "rungs": {"tools": ["on_prefix_rebuild"], "system_text": ["on_prefix_rebuild"]}});
        if let Some((generation, policy, _)) = &sess.pending {
            baseline["accepted_generation"] = json!(generation);
            baseline["pending"] = json!({"generation": generation, "policy": policy});
        }
        let baseline = serde_json::from_value(baseline).expect("the fake's own baseline decodes");
        Reply::Response(json!(BaselineReply::ready(baseline)))
    }

    fn refresh(&self, session: &str, params: &Value) -> Reply {
        let mut world = self.world();
        let plan = params["plan"].as_object().unwrap().clone();
        if let Some(refusal) = self.admit(&world, session, &plan) {
            return refusal;
        }
        let generation = params["generation"].as_u64().unwrap();
        let policy = params["policy"].as_str().unwrap().to_owned();
        let sess = world.sessions.get_mut(session).unwrap();
        let running = sess.runs.last().is_some_and(|run| run.state == "running");
        sess.pending = Some((generation, policy.clone(), plan));
        Reply::Response(json!({"accepted_generation": generation,
            "pending": {"generation": generation, "policy": policy},
            "run_in_progress": running, "applies_from_next_run": false}))
    }

    fn cancel(&self, session: &str) -> Reply {
        let mut guard = self.world();
        let world = &mut *guard;
        world.holds.remove(session);
        let (parts, results) = world
            .streaming
            .remove(session)
            .expect("a held answer to stop");
        let sess = world.sessions.get_mut(session).unwrap();
        sess.turn += 1;
        let ran = !results.is_empty() && !self.breaks(session, Fault::DropsRanReply);
        if ran || self.breaks(session, Fault::KeepsStopped) {
            self.write(sess, session, role::ASSISTANT, parts);
        }
        if ran {
            self.write(sess, session, role::TOOL, results);
        }
        if self.breaks(session, Fault::TellsModel) {
            sess.notice = Some("[The person stopped your reply.]".into());
        }
        let run = sess.runs.last_mut().unwrap();
        run.state = "cancelled";
        Reply::Response(json!({"run_id": run.id, "state": "cancelled"}))
    }

    /// Recover the sessions on a root the runner is started on again.
    fn recover(&self, root: &Path) {
        let mut guard = self.world();
        let world = &mut *guard;
        world.dead.remove(root);
        let names: Vec<String> = world
            .sessions
            .iter()
            .filter(|(_, sess)| sess.root == root)
            .map(|(name, _)| name.clone())
            .collect();
        for name in &names {
            let sess = world.sessions.get_mut(name).unwrap();
            if let Some(call) =
                open_call(sess).filter(|c| sess.dispatched.contains(c["id"].as_str().unwrap()))
            {
                let lost = json!({"type": "tool_result", "tool_use_id": call["id"], "is_error": true,
                    "content": tool_result_reasons::OUTCOME_UNKNOWN});
                self.write(sess, name, role::TOOL, vec![lost]);
            }
            if self.breaks(name, Fault::AsksAgain) {
                for message in std::mem::take(&mut world.sessions.get_mut(name).unwrap().waiting) {
                    let again = self.take_in(world, name, message.content, message.steer);
                    let mut again = again.unwrap();
                    again.changed_by = message.changed_by;
                    world.sessions.get_mut(name).unwrap().waiting.push(again);
                }
            }
        }
        drop(guard);
        for name in names {
            self.drive(&name);
        }
    }

    fn plan(&self, session: &str, description: &str) -> Map<String, Value> {
        let world = self.world();
        let providers = world.installed.get(session).cloned().unwrap_or_default();
        let mut plan = json!({
            "tool_items": [{"provider": "echo", "description": description}],
            "step_transform_items": providers.iter().map(|provider| json!({
                "provider": provider.module(), "preset": "default", "params": {},
                "subscriptions": provider.subscriptions()})).collect::<Vec<_>>(),
            "user_grants": providers.iter().flat_map(|p| p.grants()).collect::<Vec<_>>(),
        });
        if let Some(owner) = providers
            .iter()
            .find(|provider| provider.is_reduction_owner())
        {
            plan["compaction_item"] =
                json!({"provider": owner.module(), "preset": "head", "params": {}});
        }
        plan.as_object().unwrap().clone()
    }
}

fn body(message: &Stored) -> Value {
    let role = if message.role == role::ASSISTANT {
        "assistant"
    } else {
        "user"
    };
    json!({"role": role, "content": message.content})
}

/// The first tool call of the newest reply that has no result.
fn open_call(sess: &Sess) -> Option<Value> {
    let reply = sess
        .messages
        .iter()
        .rposition(|m| m.role == role::ASSISTANT)?;
    let answered = |id: &Value| {
        let results = sess.messages[reply + 1..].iter().flat_map(|m| &m.content);
        results.clone().any(|part| part["tool_use_id"] == *id)
    };
    let calls = sess.messages[reply].content.iter();
    calls
        .filter(|part| part["type"] == "tool_use")
        .find(|part| !answered(&part["id"]))
        .cloned()
}

fn scripted_call(world: &World, session: &str, id: &str) -> ScriptedToolCall {
    let parts = world.scripts[session]
        .turns
        .iter()
        .flat_map(|turn| &turn.parts);
    parts
        .filter_map(|part| match part {
            ScriptedPart::ToolCall(call) if call.tool_call_id == id => Some(call.clone()),
            _ => None,
        })
        .next()
        .expect("only scripted calls are made")
}

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure> {
        let runner = &self.runner;
        if runner.world().dead.contains(&self.root) {
            return Err(RouteFailure::new("the runner is gone"));
        }
        let session = &self.session;
        if !self.owner && method != ops::ROLE_DESCRIBE {
            return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
        }
        Ok(match method {
            ops::ROLE_DESCRIBE => Reply::Response(runner.describe()),
            ops::SESSION_SEND => runner.send(self, &params),
            ops::SESSION_READ => runner.read(session, &params),
            ops::SESSION_HISTORY => runner.history(session, &params),
            ops::SESSION_HEAD => runner.head(session),
            ops::SESSION_BASELINE => runner.baseline(session),
            ops::SESSION_REFRESH => runner.refresh(session, &params),
            ops::RUN_CANCEL => runner.cancel(session),
            other => refuse("unknown_method", Some(json!({"method": other}))),
        })
    }

    async fn subscribe(&self, _params: Value) -> Result<SubscribeOutcome, RouteFailure> {
        let world = self.runner.world();
        let events = world.sessions[&self.session].events.iter().zip(1..);
        let frames = events
            .map(|(event, seq)| json!({"kind": "control", "cursor": {"seq": seq}, "event": event}));
        Ok(SubscribeOutcome::Events(frames.collect()))
    }
}

impl HookRunner {
    fn describe(&self) -> Value {
        let declared: Vec<&str> = self
            .capabilities()
            .into_iter()
            .filter_map(Capability::group)
            .chain([groups::HOOK_PLAN_ID])
            .collect();
        json!({
            "majors": [{"version": PROVIDES, "stability": "alpha", "ops": [
                ops::ROLE_DESCRIBE, ops::SESSION_BASELINE, ops::SESSION_SEND, ops::SESSION_READ,
                ops::SESSION_HEAD, ops::SESSION_HISTORY, ops::SESSION_SUBSCRIBE,
                ops::SESSION_REFRESH, ops::SESSION_REFRESH_POLICY, ops::SESSION_FLUSH_PREFIX,
                ops::RUN_CANCEL]}],
            "implementation_version": "hook-runner",
            "capabilities": declared,
            "max_bytes": {"default": 65_536, "maximum": 1_048_576},
            "run_cancel": {"at": ["now"]},
            "session_capabilities_from": "baseline",
            "step_hooks": ["pre_user", "post_tool"],
        })
    }
}

#[async_trait]
impl Harness for HookRunner {
    type Handle = Handle;
    type Route = Route;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        Vec::new()
    }

    async fn spawn(&self, state_root: &Path) -> Result<Handle, HarnessError> {
        Ok(Handle {
            runner: self.clone(),
            root: state_root.into(),
        })
    }

    async fn route(&self, handle: &Handle, stamp: &RouteStamp) -> Result<Route, HarnessError> {
        self.session_route(handle, "", stamp).await
    }

    async fn kill_at(
        &self,
        _handle: Handle,
        _point: &KillPoint,
        _trigger: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        Err(HarnessError::new("the hook runner declares no kill point"))
    }

    async fn restart(&self, state_root: &Path) -> Result<Handle, HarnessError> {
        self.recover(state_root);
        self.spawn(state_root).await
    }
}

#[async_trait]
impl LlmRunnerSubject for HookRunner {
    fn runner_id(&self) -> &str {
        "hook-runner"
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        BTreeSet::from([
            Capability::PreUserReplace,
            Capability::HooksAtAcceptance,
            Capability::HookStructured,
            Capability::StoppedReply,
            Capability::ToolResultHooksFirst,
            Capability::HoldToolCalls,
            Capability::RenderedModelInput,
            Capability::TranscriptReads,
            Capability::HostHistory,
            Capability::HistoryDisplay,
            Capability::LiveEvents,
            Capability::Streaming,
            Capability::Queue,
            Capability::Steer,
            Capability::Plans,
            Capability::SessionChange,
            Capability::PlanNotes,
            Capability::RunCancel,
        ])
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: OWNER.into(),
            scope: None,
        }
    }

    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:hook-stranger".into(),
            scope: None,
        }
    }

    async fn session_route(
        &self,
        handle: &Handle,
        session: &str,
        stamp: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        Ok(Route {
            runner: handle.runner.clone(),
            root: handle.root.clone(),
            session: session.into(),
            owner: stamp.principal == OWNER,
        })
    }

    fn send_fields(&self, session: &str, first: bool) -> Map<String, Value> {
        let mut fields = Map::new();
        if first {
            fields.insert("plan".into(), json!(self.plan(session, DESCRIPTIONS[0])));
        }
        fields
    }

    fn tool_provider_module(&self) -> String {
        "echo".into()
    }

    async fn install_script(&self, session: &str, script: Script) -> Result<(), HarnessError> {
        self.world().scripts.insert(session.into(), script);
        Ok(())
    }

    async fn tool_invocations(&self, arguments: &Value) -> usize {
        let world = self.world();
        let count = world.invocations.get(&arguments.to_string());
        count.copied().unwrap_or_default()
    }

    async fn set_scripted_tool_outcome(
        &self,
        _session: &str,
        arguments: &Value,
        outcome: ScriptedToolOutcome,
    ) -> Result<(), HarnessError> {
        let ScriptedToolOutcome::ToolResultV1 { body } = outcome else {
            return Err(HarnessError::new(
                "the hook runner scripts tool-result/v1 alone",
            ));
        };
        let mut world = self.world();
        world.outcomes.insert(arguments.to_string(), body);
        Ok(())
    }

    async fn await_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        match self.tool_invocations(arguments).await {
            0 => Err(HarnessError::new("the call never reached the tool")),
            _ => Ok(()),
        }
    }

    async fn release_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        self.world().released.insert(arguments.to_string());
        let names: Vec<String> = self.world().sessions.keys().cloned().collect();
        for name in names {
            self.drive(&name);
        }
        Ok(())
    }

    async fn pause(&self) {
        tokio::task::yield_now().await;
    }

    async fn hold_next_model_step(&self, session: &str) -> Result<(), HarnessError> {
        self.world().holds.insert(session.into(), 0);
        Ok(())
    }

    async fn hold_next_model_stream(
        &self,
        session: &str,
        parts: usize,
    ) -> Result<(), HarnessError> {
        if !self.fixtures {
            return Err(HarnessError::new("no fixture"));
        }
        self.world().holds.insert(session.into(), parts);
        Ok(())
    }

    async fn await_model_step(&self, session: &str) -> Result<(), HarnessError> {
        if self.world().streaming.contains_key(session) {
            Ok(())
        } else {
            Err(HarnessError::new("the model got no held request"))
        }
    }

    async fn release_model_step(&self, session: &str) -> Result<(), HarnessError> {
        let mut world = self.world();
        world.holds.remove(session);
        world.streaming.remove(session);
        drop(world);
        self.drive(session);
        Ok(())
    }

    async fn model_requests(
        &self,
        session: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        let world = self.world();
        let requests = world.requests.get(session).into_iter().flatten();
        let observed = requests.map(|(rendered, _)| {
            ModelRequestObservation::new(vec![SCRIPTED_TOOL.into()]).with_rendered(rendered.clone())
        });
        Ok(observed.collect())
    }

    async fn raw_model_requests(
        &self,
        session: &str,
    ) -> Result<Vec<RawModelRequestObservation>, HarnessError> {
        let world = self.world();
        let requests = world.requests.get(session).into_iter().flatten();
        let raw = requests.map(|(_, body)| {
            RawModelRequestObservation::new(None, serde_json::to_vec(body).unwrap())
        });
        Ok(raw.collect())
    }

    async fn install_step_hooks(
        &self,
        session: &str,
        providers: &[ScriptedHookProvider],
    ) -> Result<bool, HarnessError> {
        let mut world = self.world();
        world.installed.insert(session.into(), providers.to_vec());
        for provider in providers {
            let module = provider.module().to_owned();
            world.served.insert(module, provider.clone());
        }
        Ok(self.fixtures)
    }

    fn step_hooks_refresh_plan(&self, session: &str) -> Option<HookRefreshPlan> {
        let [old, new] = DESCRIPTIONS;
        Some(HookRefreshPlan::new(self.plan(session, new), old, new))
    }

    async fn submit_picture_message(
        &self,
        _handle: &Handle,
        session: &str,
        texts: &[String; 2],
        picture: &[u8],
    ) -> Result<bool, HarnessError> {
        let data = base64::engine::general_purpose::STANDARD.encode(picture);
        let content = vec![
            text_part(&texts[0]),
            json!({"type": "image", "source":
                {"type": "base64", "media_type": "image/png", "data": data}}),
            text_part(&texts[1]),
        ];
        let mut world = self.world();
        let message = self.take_in(&mut world, session, content, false).unwrap();
        self.start_run(world.sessions.get_mut(session).unwrap(), session, message);
        drop(world);
        self.drive(session);
        Ok(true)
    }

    fn keeps_program_data(&self) -> bool {
        self.keeps_program_data
    }

    async fn stored_tool_result(
        &self,
        _handle: &Handle,
        session: &str,
        tool_call_id: &str,
    ) -> Result<Option<StoredToolResult>, HarnessError> {
        let world = self.world();
        let mut parts = world.sessions[session]
            .messages
            .iter()
            .flat_map(|m| &m.content);
        let result = parts.find(|part| part["tool_use_id"] == tool_call_id);
        Ok(result.map(|part| {
            let stored = StoredToolResult::new(part["content"].as_str().unwrap());
            match world.sessions[session].data.get(tool_call_id) {
                Some(data) => stored.with_structured_content(data.clone()),
                None => stored,
            }
        }))
    }

    async fn post_tool_durable_state(
        &self,
        _handle: &Handle,
        session: &str,
    ) -> Result<Option<Vec<u8>>, HarnessError> {
        Ok(Some(
            format!("{:?}", self.world().sessions[session]).into_bytes(),
        ))
    }

    async fn session_entries_replies(
        &self,
        _handle: &Handle,
        _session: &str,
    ) -> Result<Option<Vec<Value>>, HarnessError> {
        Ok(Some(Vec::new()))
    }

    async fn kill_runner(&self, handle: &Handle) -> Result<bool, HarnessError> {
        let mut world = self.world();
        world.dead.insert(handle.root.clone());
        world.streaming.clear();
        world.asked.clear();
        Ok(self.fixtures)
    }
}
