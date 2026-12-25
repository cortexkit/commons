//! `post_tool` hooks in the fake runner: it holds a result in memory until the
//! last hook answered, and commits only what `HookedResult` leaves of it.
//! [`HookFault`] breaks one rule at a time, in one case's sessions.

use super::*;
use cortexkit_role_llm_runner::tool_result_limit::{
    cut, cut_note, FinishedResult, HookBlocks, HookedResult, ResultCut,
};
use cortexkit_role_llm_runner_conformance::{
    step_transform::{
        answer::{apply_ops, apply_to_result, HookAnswer, Operation},
        hook::{HookCall, Subject},
        subscription::OnUnavailable,
    },
    PostToolReply, ScriptedLateEntry, ScriptedPostToolHook, StoredToolResult,
};
use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};

/// One rule of the hooks' order that a deliberately incorrect runner breaks.
#[allow(dead_code, reason = "constructed by the library's own hook tests")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HookFault {
    /// Cuts the tool's output, then shows the hook what is left.
    CutsFirst,
    /// Writes the reply to its log before it calls the hook.
    LogsRawReply,
    /// Keeps `structuredContent` after a `replace` or in a mode that drops it.
    KeepsProgramData,
    /// Drops `structuredContent` whenever a hook was called.
    AlwaysDropsProgramData,
    /// Drops the call's `output_refs` descriptor with a replaced result.
    DropsDescriptor,
    /// Treats text a hook added as the tool's own.
    CutsAddedText,
    /// Decides about the note before the hook answers.
    NotesBeforeHook,
    /// Sends a hook the program data that it didn't ask for.
    SendsDataUnasked,
    /// Sends a hook the whole text, however long.
    NoBound,
    /// Counts from the text the hook was sent, not from the tool's.
    CountsFromBound,
    /// Applies the bound only before the first hook of a chain.
    BoundsFirstOnly,
    /// Withholds a result under `pass`.
    WithholdsUnderPass,
    /// Lets a result through under `refuse`.
    PassesUnderRefuse,
    /// Doesn't call hooks for a late result, or for a handed-back call's.
    LateSkipsHooks,
    /// Runs the tool again after a restart.
    RunsToolAgain,
    /// Doesn't ask a provider that keeps its replies.
    ForgetsKeptReply,
    /// Joins a result's text parts into one before the cut.
    JoinsParts,
}

/// A result on its way through a session's hooks.
struct Passing {
    session: String,
    run_id: String,
    key: String,
    raw: ToolResult,
    result: HookedResult,
    /// The blocks as the last hook left them, never cut again.
    view: Vec<String>,
    next: usize,
    /// What a cut before the hooks left out, for [`HookFault::CutsFirst`].
    early: Option<ResultCut>,
}

pub(super) struct State {
    fault: Option<(HookFault, &'static str)>,
    keeps_program_data: bool,
    hooks: Mutex<BTreeMap<String, Vec<ScriptedPostToolHook>>>,
    /// Sessions whose plan with saved outputs the suite has taken already.
    planned: Mutex<BTreeSet<String>>,
    waiting: Mutex<Vec<Passing>>,
    /// Whether the provider keeps its reply to a call, by the arguments.
    custody: Mutex<BTreeMap<String, bool>>,
}

impl State {
    pub(super) fn new(fault: Option<(HookFault, &'static str)>, keeps_program_data: bool) -> Self {
        Self {
            fault,
            keeps_program_data,
            hooks: Mutex::default(),
            planned: Mutex::default(),
            waiting: Mutex::default(),
            custody: Mutex::default(),
        }
    }

    /// The suite names a session after its case, followed by `-` and a number.
    fn breaks(&self, session: &str, fault: HookFault) -> bool {
        self.fault
            .is_some_and(|(broken, case)| broken == fault && session.contains(&format!("_{case}-")))
    }

    pub(super) fn plan_is_given(&self, session: &str) {
        self.planned.lock().unwrap().insert(session.into());
    }

    fn of(&self, session: &str) -> Vec<ScriptedPostToolHook> {
        let hooks = self.hooks.lock().unwrap();
        hooks.get(session).cloned().unwrap_or_default()
    }
}

/// What became of a tool's answer.
pub(super) enum Intake {
    /// No hook concerns it: the fake goes on as without them.
    Untouched(Result<Option<Value>, ScriptedToolOutcome>),
    Committed,
    /// A hook hasn't answered yet.
    Waiting,
}

fn texts(result: &ToolResult) -> Vec<String> {
    result
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn of_texts(texts: Vec<String>) -> ToolResult {
    ToolResult::new(texts.into_iter().map(ContentPart::text).collect())
}

pub(super) fn intake(
    module: &Module,
    session: &str,
    run_id: &str,
    key: &str,
    answer: Result<Option<Value>, ScriptedToolOutcome>,
) -> Result<Intake, Killed> {
    // A result that may be saved goes through `begin` even without a hook,
    // because the file is written where the hooks are done.
    let hooked = !module.world.post_tool_hooks.of(session).is_empty()
        || module.world.serves(groups::SAVED_OUTPUT);
    let raw = match &answer {
        Err(ScriptedToolOutcome::ToolResultV1 { body }) => {
            serde_json::from_value(body.clone()).expect("a scripted tool-result/v1 body decodes")
        }
        Ok(Some(Value::String(text))) if hooked => of_texts(vec![text.clone()]),
        _ => return Ok(Intake::Untouched(answer)),
    };
    begin(module, session, run_id, key, raw)
}

fn begin(
    module: &Module,
    session: &str,
    run_id: &str,
    key: &str,
    raw: ToolResult,
) -> Result<Intake, Killed> {
    let state = &module.world.post_tool_hooks;
    if state.breaks(session, HookFault::LogsRawReply) {
        module.commit(
            session,
            json!({"kind": "raw_reply", "call_key": key, "reply": raw}),
        )?;
    }
    let mut own = raw.clone();
    let mut early = None;
    if state.breaks(session, HookFault::CutsFirst) {
        early = cut(&mut own);
        own.content.truncate(1);
    }
    advance(
        module,
        Passing {
            session: session.into(),
            run_id: run_id.into(),
            key: key.into(),
            view: texts(&raw),
            raw,
            result: HookedResult::new(own),
            next: 0,
            early,
        },
        None,
    )
}

/// Call the hooks from `passing.next` on. `reply` is the answer that the first
/// of them gave late.
fn advance(
    module: &Module,
    mut passing: Passing,
    mut reply: Option<PostToolReply>,
) -> Result<Intake, Killed> {
    let state = &module.world.post_tool_hooks;
    let session = passing.session.clone();
    let breaks = |fault| state.breaks(&session, fault);
    let hooks = state.of(&session);
    while let Some(hook) = hooks.get(passing.next) {
        let answer = match reply.take() {
            Some(reply) => reply,
            None => {
                let sent = match passing.result.blocks_for_hook() {
                    Ok(sent) => sent,
                    Err(error) => panic!("the kit never scripts this much added text: {error}"),
                };
                let HookBlocks { blocks, cut, .. } = sent;
                let unbounded = breaks(HookFault::NoBound)
                    || (passing.next > 0 && breaks(HookFault::BoundsFirstOnly));
                let request = if unbounded {
                    passing.view.clone()
                } else {
                    blocks
                };
                passing.view.clone_from(&request);
                let id = module.sessions.lock().unwrap()[&session].calls[&passing.key]
                    .tool_call_id
                    .clone();
                let is_error = passing.raw.is_error == Some(true);
                let subject = Subject::post_tool("step", SCRIPTED_TOOL, id, request, is_error)
                    .with_call_key(&passing.key)
                    .with_cut(cut);
                let mut call = json!(HookCall::new(subject));
                if breaks(HookFault::SendsDataUnasked) {
                    call["structured"] = json!(passing.raw.structured_content);
                }
                hook.receive(call)
            }
        };
        let answer = match answer {
            PostToolReply::Held => {
                state.waiting.lock().unwrap().push(passing);
                return Ok(Intake::Waiting);
            }
            PostToolReply::Answer(answer) => Some(answer),
            _ => None,
        };
        match answer {
            Some(answer) => {
                let answer: HookAnswer = serde_json::from_value(answer).unwrap();
                let ops: Vec<Operation> = match answer {
                    HookAnswer::Ops { ops } => ops,
                    _ => Vec::new(),
                };
                apply_to_result(&mut passing.result, &ops).unwrap();
                passing.view = apply_ops(&passing.view, &ops).unwrap();
            }
            None => {
                let refuse = hook.declaration().effective_on_unavailable() == OnUnavailable::Refuse;
                let withhold = if refuse {
                    !breaks(HookFault::PassesUnderRefuse)
                } else {
                    breaks(HookFault::WithholdsUnderPass)
                };
                if withhold {
                    let code = errors::tool_result_reasons::POST_TOOL_UNAVAILABLE;
                    let message = format!(
                        "The tool ran, but {} didn't check its output, which is withheld.",
                        hook.module()
                    );
                    let withheld = of_texts(vec![message]).with_error(code);
                    write(module, &passing, &withheld, None, false)?;
                    return Ok(Intake::Committed);
                }
            }
        }
        passing.next += 1;
    }
    let (result, cut, replaced) = finish(module, &passing);
    write(module, &passing, &result, cut, replaced)?;
    Ok(Intake::Committed)
}

/// The result the fake stores after the last hook: `HookedResult`'s, unless
/// this session's fault makes another of it.
fn finish(module: &Module, passing: &Passing) -> (ToolResult, Option<ResultCut>, bool) {
    let breaks = |fault| module.world.post_tool_hooks.breaks(&passing.session, fault);
    let FinishedResult {
        mut result,
        cut: mut omitted,
        replaced,
        ..
    } = saved_output::finish(
        module,
        &passing.session,
        &passing.key,
        &passing.raw,
        passing.result.clone(),
    );
    if breaks(HookFault::CutsAddedText) || breaks(HookFault::CountsFromBound) {
        result = of_texts(passing.view.clone());
        omitted = cut(&mut result);
    }
    if breaks(HookFault::NotesBeforeHook) {
        omitted = cut(&mut passing.raw.clone());
        let note = cut_note(&omitted.expect("the case's output is over the limits"));
        result.content.push(ContentPart::text(format!("\n{note}")));
    }
    if breaks(HookFault::CutsFirst) {
        omitted = passing.early;
        let note = cut_note(&omitted.expect("the case's output is over the limits"));
        result.content.push(ContentPart::text(format!("\n{note}")));
    }
    if breaks(HookFault::JoinsParts) {
        result = of_texts(vec![texts(&passing.raw).join("\n")]);
        omitted = cut(&mut result);
    }
    if breaks(HookFault::KeepsProgramData) {
        result
            .structured_content
            .clone_from(&passing.raw.structured_content);
    }
    if breaks(HookFault::AlwaysDropsProgramData)
        || (!module.world.post_tool_hooks.keeps_program_data
            && !breaks(HookFault::KeepsProgramData))
    {
        result.structured_content = None;
    }
    (result, omitted, replaced)
}

fn write(
    module: &Module,
    passing: &Passing,
    result: &ToolResult,
    cut: Option<ResultCut>,
    replaced: bool,
) -> Result<(), Killed> {
    let text = texts(result).join("\n");
    let mut record = json!({"kind": "result", "call_key": passing.key, "hooked": true,
        "stored_result": result});
    record["content"] = if result.is_error == Some(true) {
        json!({"error": {"code": result.error_code, "message": text}})
    } else {
        json!(text)
    };
    if let Some(cut) = cut {
        record["cut"] = json!(cut);
    }
    let state = &module.world.post_tool_hooks;
    if replaced && state.breaks(&passing.session, HookFault::DropsDescriptor) {
        record["drops_descriptor"] = json!(true);
    }
    module.commit(&passing.session, record)
}

/// The late result of a held call. `false`: no hook concerns it.
pub(super) fn late(
    module: &Module,
    session: &str,
    run_id: &str,
    key: &str,
    content: &Value,
) -> Result<bool, Killed> {
    let state = &module.world.post_tool_hooks;
    if state.breaks(session, HookFault::LateSkipsHooks) {
        return Ok(false);
    }
    let taken = intake(module, session, run_id, key, Ok(Some(content.clone())))?;
    Ok(!matches!(taken, Intake::Untouched(_)))
}

/// After a restart, ask the provider again for each open call's kept reply and
/// call its hooks. Returns the calls that stay open.
pub(super) fn recover(
    module: &Module,
    session: &str,
    run_id: &str,
    open: Vec<String>,
) -> Result<Vec<String>, Killed> {
    let state = &module.world.post_tool_hooks;
    let mut lost = Vec::new();
    for key in open {
        let arguments = module.sessions.lock().unwrap()[session].calls[&key]
            .arguments
            .clone();
        let kept = state
            .custody
            .lock()
            .unwrap()
            .get(&large::encoded(&arguments))
            .copied();
        let again = state.breaks(session, HookFault::RunsToolAgain);
        if again {
            module.world.invoke(&arguments);
        }
        if again || (kept == Some(true) && !state.breaks(session, HookFault::ForgetsKeptReply)) {
            let reply = module.world.result_of(&arguments);
            intake(module, session, run_id, &key, Ok(Some(reply)))?;
        } else {
            lost.push(key);
        }
    }
    Ok(lost)
}

impl FakeSubject {
    pub(super) fn install_hooks(&self, session: &str, hooks: &[ScriptedPostToolHook]) -> bool {
        let declared = self
            .capabilities
            .contains(&Capability::ToolResultHooksFirst);
        if declared {
            let world = self.world();
            let state = &world.post_tool_hooks;
            // The hooks are part of a session's plan. A plan given before has none.
            if !state.planned.lock().unwrap().contains(session) {
                let mut installed = state.hooks.lock().unwrap();
                installed.insert(session.into(), hooks.to_vec());
            }
        }
        declared
    }

    pub(super) fn keep_replies(&self, arguments: &Value, keeps: bool) {
        let world = self.world();
        let mut custody = world.post_tool_hooks.custody.lock().unwrap();
        custody.insert(large::encoded(arguments), keeps);
    }

    /// Go on with every result whose hook has answered since.
    pub(super) fn poll_hooks(&self) {
        let world = self.world();
        let state = &world.post_tool_hooks;
        let mut answered = Vec::new();
        state.waiting.lock().unwrap().retain_mut(|passing| {
            let hooks = state.of(&passing.session);
            let Some(reply) = hooks[passing.next].held_reply() else {
                return true;
            };
            let empty = Passing {
                session: String::new(),
                run_id: String::new(),
                key: String::new(),
                raw: of_texts(Vec::new()),
                result: HookedResult::new(of_texts(Vec::new())),
                view: Vec::new(),
                next: 0,
                early: None,
            };
            answered.push((std::mem::replace(passing, empty), reply));
            false
        });
        for (passing, reply) in answered {
            let (session, run_id) = (passing.session.clone(), passing.run_id.clone());
            let modules = self.modules.lock().unwrap().clone();
            let module = modules
                .iter()
                .find(|module| module.alive.load(Ordering::SeqCst))
                .expect("a killed runner drops the results it holds");
            // A kill hook that fires here ends the run as it would in `drive`.
            if advance(module, passing, Some(reply)).is_ok() {
                let _ = module.drive(&session, &run_id);
            }
        }
    }

    /// End the runner without another write, and with it the results it held.
    pub(super) fn kill_now(&self, handle: &FakeHandle) {
        handle.0.alive.store(false, Ordering::SeqCst);
        let world = self.world();
        world.post_tool_hooks.waiting.lock().unwrap().clear();
    }

    pub(super) fn stored_result(
        handle: &FakeHandle,
        session: &str,
        tool_call_id: &str,
    ) -> Option<StoredToolResult> {
        let sessions = handle.0.sessions.lock().unwrap();
        let body = sessions
            .get(session)?
            .messages
            .iter()
            .map(|message| &message.body)
            .find(|body| body["role"] == "tool" && body["tool_call_id"] == tool_call_id)?;
        let error = &body["content"]["error"];
        let mut stored = StoredToolResult::new(
            error["message"]
                .as_str()
                .map_or_else(|| result_text(&body["content"]), str::to_owned),
        );
        if !error.is_null() {
            stored = stored.with_error(error["code"].as_str().map(str::to_owned));
        }
        let result = &body["stored_result"];
        let images = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "image")
            .count();
        stored = stored.with_images(images);
        if let Some(data) = result.get("structuredContent") {
            stored = stored.with_structured_content(data.clone());
        }
        if let Some(cut) = body.get("cut") {
            stored = stored.with_cut(serde_json::from_value(cut.clone()).unwrap());
        }
        Some(stored)
    }

    /// The lines of the runner's log that concern `session`.
    pub(super) fn log_of(handle: &FakeHandle, session: &str) -> Vec<u8> {
        log::all_records(&handle.0.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(session))
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    }

    /// The final result of a call that was handed back: close the call, take
    /// the result through its hooks and store it as the provider's notice.
    /// `false` when no such call waits for `arguments`.
    pub(super) fn publish_yielded(
        &self,
        arguments: &Value,
        entry: &ScriptedLateEntry,
    ) -> Result<bool, HarnessError> {
        let world = self.world();
        let Some(session) = world.call_yield.handed_back(arguments) else {
            return Ok(false);
        };
        if world.post_tool_hooks.of(&session).is_empty() {
            return Ok(false);
        }
        let killed = |Killed| HarnessError::new("runner killed during intake");
        let modules = self.modules.lock().unwrap().clone();
        let module = modules
            .iter()
            .find(|module| module.alive.load(Ordering::SeqCst))
            .ok_or_else(|| HarnessError::new("no live fake module"))?;
        let (key, run_id) = module.sessions.lock().unwrap()[&session]
            .calls
            .iter()
            .find(|(_, call)| &call.arguments == arguments)
            .map(|(key, call)| (key.clone(), call.run_id.clone()))
            .ok_or_else(|| HarnessError::new("the handed-back call is unknown"))?;
        let Some(Value::String(text)) = entry.result_body().cloned() else {
            return Err(HarnessError::new("the fake hands back text results only"));
        };
        let mut result = of_texts(vec![text.clone()]);
        let omitted;
        if world
            .post_tool_hooks
            .breaks(&session, HookFault::LateSkipsHooks)
        {
            omitted = cut(&mut result);
        } else {
            let mut hooked = HookedResult::new(result);
            for hook in world.post_tool_hooks.of(&session) {
                let sent = hooked.blocks_for_hook().unwrap();
                let id = module.sessions.lock().unwrap()[&session].calls[&key]
                    .tool_call_id
                    .clone();
                let subject = Subject::post_tool("step", SCRIPTED_TOOL, id, sent.blocks, false)
                    .with_call_key(&key)
                    .with_cut(sent.cut);
                if let PostToolReply::Answer(answer) = hook.receive(json!(HookCall::new(subject))) {
                    if let HookAnswer::Ops { ops } = serde_json::from_value(answer).unwrap() {
                        apply_to_result(&mut hooked, &ops).unwrap();
                    }
                }
            }
            let finished = hooked.finish();
            result = finished.result;
            omitted = finished.cut;
        }
        let notice = format!("The call {key} finished:\n{}", texts(&result).join("\n"));
        module
            .commit(
                &session,
                json!({"kind": "result", "call_key": key, "hooked": true,
                    "content": "The call was handed back; its result will arrive later."}),
            )
            .map_err(killed)?;
        module
            .commit(
                &session,
                json!({"kind": "yield_notice", "run_id": run_id, "text": notice, "cut": omitted}),
            )
            .map_err(killed)?;
        world.call_yield.note(
            &session,
            json!({"sender": TOOL_MODULE, "notice": true, "text": notice}),
        );
        module.drive(&session, &run_id).map_err(killed)?;
        Ok(true)
    }
}
