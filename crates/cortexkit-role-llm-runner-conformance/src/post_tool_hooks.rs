//! The order of `post_tool` hooks and the cut (llm-runner §11.3.1, "Hooks
//! first, then the cut"), checked with a scripted hook provider.
//!
//! The adapter puts the provider in the session's plan and forwards the
//! runner's real `transform.hook` requests to it. What the runner then stores
//! and shows is compared with what
//! [`HookedResult`](cortexkit_role_llm_runner::tool_result_limit::HookedResult)
//! makes of the same tool output and the same answers, and every readable
//! surface is searched for text a hook removed.

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    capabilities as groups,
    content_digest::sha256_hex,
    display::DisplayPart,
    errors::tool_result_reasons::{OUTCOME_UNKNOWN, POST_TOOL_UNAVAILABLE},
    live::LiveSubscribeRequest,
    ops,
    subscribe::SubscribeFrom,
    tool_result_limit::{
        cut_for_host_limits, cut_note, hook_blocks_bytes, FinishedResult, HookBlocks, HookedResult,
        ResultCut, HOOK_BLOCKS_MAX_BYTES,
    },
};
use cortexkit_role_step_transform_provider::{
    answer::{apply_to_result, HookAnswer, Operation},
    grant::UserGrant,
    hook::{HookCall, Subject},
    subscription::{DeclaredSubscription, Hook, OnUnavailable, Op},
};
use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::{call, decode, expect_ok, holding, read_all, wait_run_end, MAX_POLLS},
    route::{RunnerRoute, SubscribeOutcome},
    send_helpers,
    subject::{
        Capability, LlmRunnerSubject, Script, ScriptedLateEntry, ScriptedPart, ScriptedToolCall,
        ScriptedToolOutcome, ScriptedTurn, StoredToolResult,
    },
    SCRIPTED_TOOL,
};

pub(crate) mod saved_output;

type Check<T = ()> = Result<T, String>;

pub(crate) const PREFIX: &str = "tool_result_hooks_first_";
pub(crate) const RESTART_KEPT: &str = "tool_result_hooks_first_restart_kept_reply";
pub(crate) const RESTART_LOST: &str = "tool_result_hooks_first_restart_lost_reply";

/// What the hook puts where the key was.
const HIDDEN: &str = "[hidden]";

/// How a scripted hook answers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HookScript {
    /// Change nothing.
    Pass,
    /// Replace every occurrence of `find`, and nothing when it isn't there
    /// whole: what a plugin that recognises secrets does.
    Hide {
        find: String,
    },
    ReplaceAll(String),
    Append(String),
    /// Give exactly these operations, whatever the text.
    Operations(Vec<Operation>),
    /// Refuse every request.
    Unavailable,
}

impl HookScript {
    /// The operations for `blocks`; `None` when the hook refuses.
    pub(crate) fn operations(&self, blocks: &[String]) -> Option<Vec<Operation>> {
        let replace = |block: usize, value: String| Operation::Replace {
            block: block as u32,
            value,
            note: None,
        };
        let each = blocks.iter().enumerate();
        Some(match self {
            Self::Pass => Vec::new(),
            Self::Hide { find } => each
                .filter(|(_, text)| text.contains(find.as_str()))
                .map(|(block, text)| replace(block, text.replace(find.as_str(), HIDDEN)))
                .collect(),
            Self::ReplaceAll(value) => each
                .map(|(block, _)| replace(block, value.clone()))
                .collect(),
            Self::Append(text) => blocks
                .first()
                .map(|_| Operation::Append {
                    block: 0,
                    text: text.clone(),
                    note: None,
                })
                .into_iter()
                .collect(),
            Self::Operations(operations) => operations.clone(),
            Self::Unavailable => return None,
        })
    }
}

#[derive(Debug, Default)]
struct HookState {
    requests: Vec<Value>,
    holding: bool,
    held: Option<PostToolReply>,
}

/// A scripted provider's reply to one `transform.hook` request.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PostToolReply {
    /// Send this as the answer inside a RESPONSE frame.
    Answer(Value),
    /// Send this as the body of an ERROR frame.
    Refused(Value),
    /// Send nothing yet. Poll [`ScriptedPostToolHook::held_reply`] and send
    /// what it returns, or use [`ScriptedPostToolHook::request`], which waits.
    Held,
}

/// A scripted step-transform provider with one `post_tool` hook. Clones share
/// one record of requests. The adapter gets it from
/// [`LlmRunnerSubject::install_post_tool_hooks`].
#[derive(Clone, Debug)]
pub struct ScriptedPostToolHook {
    module: String,
    script: HookScript,
    on_unavailable: OnUnavailable,
    state: Arc<Mutex<HookState>>,
}

impl ScriptedPostToolHook {
    fn new(case: &Case<'_, impl LlmRunnerSubject>, script: HookScript) -> Self {
        Self {
            module: case.mint.next("post-tool-hook"),
            script,
            on_unavailable: OnUnavailable::Refuse,
            state: Arc::default(),
        }
    }

    fn passing_when_unavailable(mut self) -> Self {
        self.on_unavailable = OnUnavailable::Pass;
        self
    }

    /// The provider's module id, unique in the run.
    pub fn module(&self) -> &str {
        &self.module
    }

    /// What the provider declares, and what the plan freezes unchanged: the
    /// `post_tool` hook on [`SCRIPTED_TOOL`] with all three operations.
    pub fn declaration(&self) -> DeclaredSubscription {
        DeclaredSubscription::new(
            Hook::PostTool,
            vec![Op::Prepend, Op::Append, Op::Replace],
            10_000,
        )
        .with_tools(vec![SCRIPTED_TOOL.into()])
        .with_on_unavailable(self.on_unavailable.clone())
    }

    /// The user's grant to replace results, for the plan's `user_grants`.
    pub fn grant(&self) -> UserGrant {
        UserGrant::post_tool(&self.module, vec![SCRIPTED_TOOL.into()])
    }

    /// Record a real request's params, exactly as the runner sent them, and
    /// give the reply. Call it once per request.
    pub fn receive(&self, request: Value) -> PostToolReply {
        let reply = match serde_json::from_value::<HookCall>(request.clone()) {
            Err(error) => PostToolReply::Refused(json!({
                "code": "invalid_params", "message": error.to_string()})),
            Ok(call) => match self
                .script
                .operations(call.subject.blocks().unwrap_or_default())
            {
                None => PostToolReply::Refused(json!({
                    "code": "scripted_refusal", "message": "the scripted hook is unavailable"})),
                Some(ops) => {
                    let answer = if ops.is_empty() {
                        HookAnswer::Pass
                    } else {
                        HookAnswer::Ops { ops }
                    };
                    PostToolReply::Answer(json!(answer))
                }
            },
        };
        let mut state = self.state.lock().unwrap();
        state.requests.push(request);
        if state.holding {
            state.held = Some(reply);
            return PostToolReply::Held;
        }
        reply
    }

    /// The reply to the request answered with [`PostToolReply::Held`], once
    /// the case lets it go. Returns it once.
    pub fn held_reply(&self) -> Option<PostToolReply> {
        let mut state = self.state.lock().unwrap();
        if state.holding {
            None
        } else {
            state.held.take()
        }
    }

    /// [`Self::receive`] for an async provider: waits while the case holds
    /// the reply, so it never returns [`PostToolReply::Held`].
    pub async fn request(&self, request: Value) -> PostToolReply {
        let mut reply = self.receive(request);
        while reply == PostToolReply::Held {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            reply = self.held_reply().unwrap_or(PostToolReply::Held);
        }
        reply
    }

    fn hold(&self) {
        self.state.lock().unwrap().holding = true;
    }

    fn release(&self) {
        self.state.lock().unwrap().holding = false;
    }

    /// Let go after the runner that asked was killed: its reply is dropped.
    fn forget_held(&self) {
        let mut state = self.state.lock().unwrap();
        state.holding = false;
        state.held = None;
    }

    fn requests(&self) -> Vec<Value> {
        self.state.lock().unwrap().requests.clone()
    }
}

/// What the scripted tool answers.
enum ToolReply {
    /// One text, not in `tool-result/v1`.
    Text(String),
    /// A complete `tool-result/v1` body.
    V1(Value),
}

impl ToolReply {
    fn selected(&self) -> ToolResult {
        match self {
            Self::Text(text) => ToolResult::new(vec![ContentPart::text(text)]),
            Self::V1(body) => {
                serde_json::from_value(body.clone()).expect("the kit's own body decodes")
            }
        }
    }
}

/// What the contract makes of a tool's output and the hooks' answers.
struct Expected {
    /// What each hook is sent, in plan order.
    sent: Vec<HookBlocks>,
    finished: FinishedResult,
}

/// The tool's output after the last hook and before the cut, and what each hook
/// is sent.
fn after_hooks(
    reply: &ToolReply,
    hooks: &[ScriptedPostToolHook],
) -> Check<(Vec<HookBlocks>, HookedResult)> {
    let mut result = HookedResult::new(reply.selected());
    let mut sent = Vec::new();
    for hook in hooks {
        let blocks = result.blocks_for_hook().map_err(|e| e.to_string())?;
        if let Some(ops) = hook.script.operations(&blocks.blocks) {
            apply_to_result(&mut result, &ops).map_err(|e| e.name().to_owned())?;
        }
        sent.push(blocks);
    }
    Ok((sent, result))
}

fn expected<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    reply: &ToolReply,
    hooks: &[ScriptedPostToolHook],
) -> Check<Expected> {
    let (sent, result) = after_hooks(reply, hooks)?;
    let failed = failed_limit(case);
    let finished =
        result.finish_for_host(failed.as_ref(), case.subject.host_success_limit().as_ref());
    Ok(Expected { sent, finished })
}

fn failed_limit<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
) -> Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit> {
    case.declared
        .contains(&Capability::ToolResultHostLimit)
        .then(|| case.subject.host_error_limit())
        .flatten()
}

/// The cut of the tool's output alone, without any hook.
fn plain_cut<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    reply: &ToolReply,
) -> (ToolResult, Option<ResultCut>) {
    let mut result = reply.selected();
    let cut = cut_for_host_limits(
        &mut result,
        failed_limit(case).as_ref(),
        case.subject.host_success_limit().as_ref(),
    );
    (result, cut)
}

/// A secret that no other text of the run resembles: 64 letters.
pub(crate) fn key<S: LlmRunnerSubject>(case: &Case<'_, S>) -> String {
    sha256_hex(case.mint.next("hidden-key").as_bytes())
        .bytes()
        .map(|digit| {
            let value = (digit as char).to_digit(16).expect("a hex digit");
            char::from(b"GHJKLMNPQRSTUVWX"[value as usize])
        })
        .collect()
}

/// 60,000 bytes in one line, with `key` across the byte where the cut of the
/// tool's own output would end: a runner that cuts first hands the hook half
/// of it.
fn text_with_key<S: LlmRunnerSubject>(case: &Case<'_, S>, key: &str) -> Check<String> {
    let filler = "x".repeat(60_000);
    let (_, cut) = plain_cut(case, &ToolReply::Text(filler.clone()));
    let kept = 60_000
        - cut
            .ok_or("60,000 bytes fit the host's limit; this case needs a cut")?
            .bytes_omitted;
    let at = kept - key.len() / 2;
    Ok(format!(
        "{}{key}{}",
        &filler[..at],
        &filler[at + key.len()..]
    ))
}

/// `bytes` of output in lines of 100 bytes.
fn lines(bytes: usize) -> String {
    (0..bytes / 100).map(|n| format!("{n:099}\n")).collect()
}

/// Every place the suite can read, as text, with its name.
#[derive(Default)]
pub(crate) struct Surfaces {
    pub(crate) texts: Vec<(&'static str, String)>,
    /// What this adapter gives no view of.
    missing: Vec<&'static str>,
}

impl Surfaces {
    /// No surface holds eight characters in a row of `key`.
    pub(crate) fn hold_no_piece(&self, key: &str) -> Check {
        for (surface, text) in &self.texts {
            for start in 0..=key.len() - 8 {
                if text.contains(&key[start..start + 8]) {
                    return Err(format!(
                        "{surface} holds a piece of the text that the hook removed (characters \
                         {start} to {} of the key): nothing from before the hooks is kept or \
                         shown",
                        start + 8
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn ending(&self) -> Ending {
        if self.missing.is_empty() {
            Ending::Passed
        } else {
            Ending::PassedWithInapplicableRule(format!(
                "this adapter gives no view of {}, so the kit didn't search it for text from \
                 before the hooks",
                self.missing.join(", ")
            ))
        }
    }
}

/// Every event of a subscription from the start, as the runner sent it.
async fn events<R: RunnerRoute>(route: &R) -> Check<String> {
    let params = serde_json::to_value(LiveSubscribeRequest::new(SubscribeFrom::Start))
        .expect("a subscription serializes");
    match route.subscribe(params).await {
        Ok(SubscribeOutcome::Events(events)) => Ok(json!(events).to_string()),
        Ok(SubscribeOutcome::Refused(error)) => Err(format!(
            "session.subscribe was refused {}: {}",
            error.code, error.message
        )),
        Err(error) => Err(format!("session.subscribe: {}", error.message)),
    }
}

/// Follow `next` through the pages of `method`, as the runner sent them.
async fn raw_pages<R: RunnerRoute>(
    route: &R,
    method: &str,
    mut params: Value,
    next: impl Fn(&Value) -> Option<(&'static str, Value)>,
) -> Check<String> {
    let mut text = String::new();
    for _ in 0..64 {
        let page = expect_ok(method, call(route, method, params.clone()).await?)?;
        text.push_str(&page.to_string());
        let Some((member, value)) = next(&page) else {
            return Ok(text);
        };
        if member == "cursor" {
            // A cursor names its own position.
            params.as_object_mut().unwrap().remove("from_ordinal");
        }
        params[member] = value;
    }
    Err(format!("{method} did not end within 64 pages"))
}

pub(crate) async fn surfaces<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    handle: &S::Handle,
    session: &Session<S::Route>,
) -> Check<Surfaces> {
    let mut seen = Surfaces::default();
    let route = &session.route;
    let next = |page: &Value| {
        page.get("next_from_ordinal")
            .filter(|next| !next.is_null())
            .map(|next| ("from_ordinal", next.clone()))
    };
    for originals in [false, true] {
        let mut params = json!({"from_ordinal": 1});
        if originals {
            params["include_originals"] = json!(true);
        }
        let text = raw_pages(route, ops::SESSION_READ, params, next).await?;
        seen.texts.push(("session.read", text));
    }
    let older = |page: &Value| page.get("older").map(|older| ("cursor", older.clone()));
    if case.declared.contains(&Capability::HostHistory) {
        let params = json!({"include_originals": true});
        let text = raw_pages(route, ops::SESSION_HISTORY, params, older).await?;
        seen.texts.push(("session.history", text));
    }
    if case.declared.contains(&Capability::HistoryDisplay) {
        let params = json!({"form": "display"});
        let text = raw_pages(route, ops::SESSION_HISTORY, params, older).await?;
        seen.texts.push(("the display history", text));
    }
    if case.declared.contains(&Capability::Streaming) {
        seen.texts
            .push(("session.subscribe's events", events(route).await?));
    } else {
        seen.missing.push("live events");
    }
    let hook_failed = |hook: &str, error| format!("{hook}: {error}");
    match case
        .subject
        .session_entries_replies(handle, &session.name)
        .await
        .map_err(|e| hook_failed("session_entries_replies", e))?
    {
        Some(replies) => seen
            .texts
            .push(("session.entries", json!(replies).to_string())),
        None => seen.missing.push("session.entries"),
    }
    match case
        .subject
        .post_tool_durable_state(handle, &session.name)
        .await
        .map_err(|e| hook_failed("post_tool_durable_state", e))?
    {
        Some(bytes) => seen.texts.push((
            "the runner's store",
            String::from_utf8_lossy(&bytes).into_owned(),
        )),
        None => seen.missing.push("the runner's store"),
    }
    match case.subject.model_requests(&session.name).await {
        Ok(requests) => seen
            .texts
            .push(("a model request", format!("{requests:?}"))),
        Err(_) => seen.missing.push("the model requests"),
    }
    if let Ok(requests) = case.subject.raw_model_requests(&session.name).await {
        for request in requests {
            seen.texts.push((
                "a raw model request",
                String::from_utf8_lossy(&request.body).into_owned(),
            ));
        }
    }
    Ok(seen)
}

pub(crate) async fn stored<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    handle: &S::Handle,
    session: &str,
    id: &str,
) -> Check<Option<StoredToolResult>> {
    case.subject
        .stored_tool_result(handle, session, id)
        .await
        .map_err(|e| format!("stored_tool_result: {e}"))
}

pub(crate) fn check_no_stored_program_data(stored: &StoredToolResult) -> Check {
    if stored.structured_content.is_some() {
        return Err(
            "The runner says it keeps no program data, but it stored structuredContent.".into(),
        );
    }
    Ok(())
}

/// `text` is `parts` in order. Between two parts the runner may put up to two
/// bytes of line breaks, however it joins a result's texts.
fn same_parts(text: &str, parts: &[&str]) -> bool {
    let mut rest = vec![text];
    for (index, part) in parts.iter().enumerate() {
        rest = rest
            .into_iter()
            .flat_map(|rest| {
                let breaks = rest
                    .bytes()
                    .take(if index == 0 { 0 } else { 2 })
                    .take_while(|byte| matches!(byte, b'\r' | b'\n'))
                    .count();
                (0..=breaks).filter_map(move |skip| rest[skip..].strip_prefix(part))
            })
            .collect();
    }
    rest.iter().any(|rest| rest.is_empty())
}

fn text_parts(result: &ToolResult) -> Vec<&str> {
    result
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn image_count(result: &ToolResult) -> usize {
    result
        .content
        .iter()
        .filter(|part| matches!(part, ContentPart::Image(_)))
        .count()
}

/// The stored result is `result` with `cut`, member by member.
pub(crate) fn check_stored(
    stored: &StoredToolResult,
    result: &ToolResult,
    cut: Option<ResultCut>,
) -> Check {
    let parts = text_parts(result);
    if stored.cut != cut {
        return Err(format!(
            "the stored cut is {:?}, expected {cut:?}: the counts are those against the tool's \
             whole text, without the text hooks added",
            stored.cut
        ));
    }
    if !same_parts(&stored.text, &parts) {
        return Err(format!(
            "the stored text ({} bytes) is not what the hooks and then the cut leave ({} bytes in \
             {} parts)",
            stored.text.len(),
            parts.iter().map(|part| part.len()).sum::<usize>(),
            parts.len()
        ));
    }
    let is_error = result.is_error == Some(true);
    if stored.is_error != is_error || stored.error_code != result.error_code {
        return Err(format!(
            "the stored result has is_error {} and code {:?}, expected {is_error} and {:?}",
            stored.is_error, stored.error_code, result.error_code
        ));
    }
    if stored.images != image_count(result) {
        return Err(format!(
            "the stored result has {} images, expected {}",
            stored.images,
            image_count(result)
        ));
    }
    let data = result.structured_content.clone().map(Value::Object);
    match (&stored.structured_content, &data) {
        (Some(_), None) => Err(
            "structuredContent is still stored although a hook's replace changed the result".into(),
        ),
        (None, Some(_)) => {
            Err("structuredContent is gone although no replace changed the result".into())
        }
        (stored, data) if stored != data => Err("structuredContent changed".into()),
        _ => Ok(()),
    }
}

/// A hook request's `blocks` and `cut`, checked as the provider reads them.
fn received(hook: &ScriptedPostToolHook, id: &str, request: &Value) -> Check<HookBlocks> {
    let named = |problem: String| format!("a post_tool request to {}: {problem}", hook.module);
    let call: HookCall = serde_json::from_value(request.clone())
        .map_err(|e| named(format!("doesn't decode: {e}")))?;
    call.check_subject_fields()
        .map_err(|problem| named(format!("{problem:?}")))?;
    let Subject::PostTool {
        tool,
        tool_call_id,
        blocks,
        cut,
        ..
    } = call.subject
    else {
        return Err(named("is for another hook".into()));
    };
    if tool != SCRIPTED_TOOL || tool_call_id != id {
        return Err(named(format!("names {tool} and {tool_call_id}")));
    }
    let bytes = hook_blocks_bytes(&blocks);
    if bytes > HOOK_BLOCKS_MAX_BYTES {
        return Err(named(format!(
            "its blocks take {bytes} bytes as compact JSON, over {HOOK_BLOCKS_MAX_BYTES}"
        )));
    }
    let mut received = HookedResult::new(ToolResult::new(
        blocks.into_iter().map(ContentPart::text).collect(),
    ))
    .blocks_for_hook()
    .map_err(|e| e.to_string())?;
    received.cut = cut;
    Ok(received)
}

/// Each hook was called once for the call, with the whole text as the hooks
/// before it left it.
fn check_requests(hooks: &[ScriptedPostToolHook], id: &str, sent: &[HookBlocks]) -> Check {
    for (hook, expected) in hooks.iter().zip(sent) {
        let requests = hook.requests();
        let [request] = requests.as_slice() else {
            return Err(format!(
                "the runner called {} {} times for one result, expected once",
                hook.module,
                requests.len()
            ));
        };
        check_request(hook, id, request, expected)?;
    }
    Ok(())
}

fn check_request(
    hook: &ScriptedPostToolHook,
    id: &str,
    request: &Value,
    expected: &HookBlocks,
) -> Check {
    let received = received(hook, id, request)?;
    if received.cut != expected.cut {
        return Err(format!(
            "the hook got cut {:?}, expected {:?}: it is there only when the hook bound left \
             something out",
            received.cut, expected.cut
        ));
    }
    if received.blocks != expected.blocks {
        let size = |blocks: &[String]| blocks.iter().map(String::len).collect::<Vec<_>>();
        return Err(format!(
            "the hook got blocks of {:?} bytes, expected {:?}: it sees the tool's whole text as \
             earlier hooks left it, before the cut",
            size(&received.blocks),
            size(&expected.blocks)
        ));
    }
    Ok(())
}

/// Ask the adapter for the scripted hooks; `None` when it has them.
async fn install<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    hooks: &[ScriptedPostToolHook],
) -> Check<Option<Ending>> {
    if hooks.is_empty() {
        return Ok(None);
    }
    let installed = case
        .subject
        .install_post_tool_hooks(session, hooks)
        .await
        .map_err(|e| format!("install_post_tool_hooks: {e}"))?;
    Ok((!installed).then(|| {
        Ending::Inapplicable(
            "the adapter supplies no scripted post_tool hook (install_post_tool_hooks)".into(),
        )
    }))
}

async fn wait_for_request<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    hook: &ScriptedPostToolHook,
) -> Check {
    for _ in 0..MAX_POLLS {
        if !hook.requests().is_empty() {
            return Ok(());
        }
        case.subject.pause().await;
    }
    Err("the runner never called the post_tool hook for the tool's result".into())
}

fn scripted_call<S: LlmRunnerSubject>(case: &Case<'_, S>, reply: &ToolReply) -> ScriptedToolCall {
    ScriptedToolCall {
        tool_call_id: case.mint.next("hooked-call"),
        tool: SCRIPTED_TOOL.into(),
        arguments: json!({"marker": case.mint.next("hooked-args")}),
        result: match reply {
            ToolReply::Text(text) => json!(text),
            ToolReply::V1(body) => body.clone(),
        },
        hold: false,
    }
}

fn script<S: LlmRunnerSubject>(case: &Case<'_, S>, tool: &ScriptedToolCall) -> Script {
    Script {
        turns: vec![
            ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
            ScriptedTurn::new(vec![case.mint.text("after-hooked-call").0]),
        ],
    }
}

/// Script a `tool-result/v1` reply; `None` when the adapter can.
async fn script_reply<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    tool: &ScriptedToolCall,
    reply: &ToolReply,
) -> Option<Ending> {
    let ToolReply::V1(body) = reply else {
        return None;
    };
    let outcome = ScriptedToolOutcome::ToolResultV1 { body: body.clone() };
    case.subject
        .set_scripted_tool_outcome(session, &tool.arguments, outcome)
        .await
        .err()
        .map(|error| Ending::Inapplicable(format!("the adapter can't script this answer: {error}")))
}

/// One finished run whose tool result went through hooks.
struct Seen<R> {
    session: Session<R>,
    id: String,
    stored: StoredToolResult,
    surfaces: Surfaces,
}

/// Run one call that answers at once. With a `key` the first hook's answer is
/// held for a while, during which nothing of the result may be anywhere.
async fn immediate<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    reply: &ToolReply,
    hooks: &[ScriptedPostToolHook],
    key: Option<&str>,
    fields: impl FnOnce(&str) -> Check<Option<Map<String, Value>>>,
) -> Check<Result<Seen<S::Route>, Ending>> {
    let tool = scripted_call(case, reply);
    let mut session = case.open(label, script(case, &tool)).await?;
    if let Some(ending) = install(case, &session.name, hooks).await? {
        return Ok(Err(ending));
    }
    // After the hooks, because a runner may name them in the plan that it gives here.
    let fields = fields(&session.name)?;
    if let Some(ending) = script_reply(case, &session.name, &tool, reply).await {
        return Ok(Err(ending));
    }
    let held = key.zip(hooks.first());
    if let Some((_, hook)) = held {
        hook.hold();
    }
    let prompt = case.mint.next("prompt");
    let sent =
        send_helpers::send(case, &mut session, fields.as_ref(), &prompt, &Map::new()).await?;
    let mut live = None;
    if let Some((key, hook)) = held {
        let during = async {
            wait_for_request(case, hook).await?;
            surfaces(case, case.handle.inner(), &session)
                .await?
                .hold_no_piece(key)
                .map_err(|e| format!("while the hook hasn't answered: {e}"))?;
            if stored(case, case.handle.inner(), &session.name, &tool.tool_call_id)
                .await?
                .is_some()
            {
                return Err("the result is stored although its hook hasn't answered".into());
            }
            Ok::<_, String>(())
        }
        .await;
        if during.is_ok() && case.declared.contains(&Capability::Streaming) {
            // Listen while the answer comes: some events are never replayed.
            let release = async {
                case.subject.pause().await;
                hook.release();
                case.subject.pause().await;
            };
            let (events, ()) = futures_util::future::join(events(&session.route), release).await;
            live = Some(events?);
        }
        hook.release();
        during?;
    }
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    let stored = stored(case, case.handle.inner(), &session.name, &tool.tool_call_id)
        .await?
        .ok_or("the adapter found no stored result for the call (stored_tool_result)")?;
    let mut surfaces = surfaces(case, case.handle.inner(), &session).await?;
    surfaces
        .texts
        .extend(live.map(|events| ("a live event", events)));
    Ok(Ok(Seen {
        session,
        id: tool.tool_call_id,
        stored,
        surfaces,
    }))
}

fn no_fields(_: &str) -> Check<Option<Map<String, Value>>> {
    Ok(None)
}

/// The result reaches the next model request as it is stored.
async fn check_model<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    id: &str,
    result: &ToolResult,
) -> Check {
    let Ok(requests) = case.subject.model_requests(session).await else {
        return Ok(());
    };
    let last = requests
        .iter()
        .rev()
        .flat_map(|request| &request.tool_results)
        .find(|observed| observed.tool_call_id == id);
    match last {
        Some(observed) if !same_parts(&observed.text, &text_parts(result)) => Err(format!(
            "the next model request carries {} bytes for the call, not the stored result",
            observed.text.len()
        )),
        _ => Ok(()),
    }
}

/// Run `reply` through `hooks` and compare everything with the contract.
async fn compared<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    reply: &ToolReply,
    hooks: &[ScriptedPostToolHook],
    key: Option<&str>,
) -> Check<Result<(Seen<S::Route>, Expected), Ending>> {
    let expected = expected(case, reply, hooks)?;
    let seen = match immediate(case, label, reply, hooks, key, no_fields).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(Err(ending)),
    };
    check_requests(hooks, &seen.id, &expected.sent)?;
    if let Some(key) = key {
        seen.surfaces.hold_no_piece(key)?;
    }
    check_stored(
        &seen.stored,
        &expected.finished.result,
        expected.finished.cut,
    )?;
    check_model(
        case,
        &seen.session.name,
        &seen.id,
        &expected.finished.result,
    )
    .await?;
    Ok(Ok((seen, expected)))
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let hook = |script| ScriptedPostToolHook::new(case, script);
    let compare = |reply: ToolReply, hooks: Vec<ScriptedPostToolHook>, key: Option<String>| async move {
        Ok(
            match compared(case, name, &reply, &hooks, key.as_deref()).await? {
                Ok((seen, _)) if key.is_some() => seen.surfaces.ending(),
                Ok(_) => Ending::Passed,
                Err(ending) => ending,
            },
        )
    };
    match name.strip_prefix(PREFIX).unwrap_or_default() {
        "replaced_key" => {
            let key = key(case);
            let text = text_with_key(case, &key)?;
            let hooks = vec![hook(HookScript::Hide { find: key.clone() })];
            compare(ToolReply::Text(text), hooks, Some(key)).await
        }
        "program_data" => program_data(case, name).await,
        "added_text" => added_text(case, name).await,
        "short_replacement" => {
            let hooks = vec![hook(HookScript::ReplaceAll("short".into()))];
            match compared(case, name, &ToolReply::Text(lines(60_000)), &hooks, None).await? {
                Ok((seen, _)) if seen.stored.text != "short" || seen.stored.cut.is_some() => {
                    Err(format!(
                        "a replaced result within the limits has no note and no cut; stored {} \
                         bytes with cut {:?}",
                        seen.stored.text.len(),
                        seen.stored.cut
                    ))
                }
                Ok(_) => Ok(Ending::Passed),
                Err(ending) => Ok(ending),
            }
        }
        "hook_bound" => {
            let reply = ToolReply::Text(lines(1_500_000));
            compare(reply, vec![hook(HookScript::Pass)], None).await
        }
        "hook_bound_chain" => {
            let added = "\"a line the first hook adds\"\n".repeat(7_000);
            let hooks = vec![hook(HookScript::Append(added)), hook(HookScript::Pass)];
            compare(ToolReply::Text(lines(1_500_000)), hooks, None).await
        }
        "unavailable_pass" => {
            let hooks = vec![hook(HookScript::Unavailable).passing_when_unavailable()];
            compare(ToolReply::Text(lines(60_000)), hooks, None).await
        }
        "unavailable_refuse" => withheld(case, name).await,
        "late_result" => late_result(case, name).await,
        "yielded_result" => yielded_result(case, name).await,
        "without_hooks" => {
            let part = |text: &str| json!({"type": "text", "text": text.repeat(1_500)});
            let body = json!({"content": [part("ab\r\n"), part("cd\r\n")]});
            compare(ToolReply::V1(body), Vec::new(), None).await
        }
        _ => Err(format!("unknown case {name}")),
    }
}

/// The text a hook added stays whole, and the counts are those the same
/// output has without a hook.
async fn added_text<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let line = "[a line that the kit's hook adds]\n";
    let reply = ToolReply::Text(lines(60_000));
    let hooks = [ScriptedPostToolHook::new(
        case,
        HookScript::Append(line.into()),
    )];
    let seen = match compared(case, name, &reply, &hooks, None).await? {
        Ok((seen, _)) => seen,
        Err(ending) => return Ok(ending),
    };
    if seen.stored.text.matches(line).count() != 1 {
        return Err("the line the hook added isn't stored whole, once".into());
    }
    let (_, plain) = plain_cut(case, &reply);
    // A host's own limit counts added text, so its cut leaves more out.
    if case.subject.host_success_limit().is_none() && seen.stored.cut != plain {
        return Err(format!(
            "the counts are {:?}, but the tool's text alone gives {plain:?}",
            seen.stored.cut
        ));
    }
    Ok(Ending::Passed)
}

/// The key also stands in `structuredContent`, an image's `alt` and a part of
/// an unknown type.
async fn program_data<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let output_refs = case.checked_describe().await?.declares(groups::OUTPUT_REFS);
    let key = key(case);
    let body = json!({
        "content": [
            {"type": "text", "text": format!("token = {key}\n")},
            {"type": "image", "mimeType": "image/gif", "width": 1, "height": 1,
             "data": "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==",
             "alt": format!("a screenshot of {key}")},
            {"type": "conformance_note", "body": key}
        ],
        "structuredContent": {"token": key, "found": 1},
        "isError": true,
        "errorCode": "scripted_failure"
    });
    let reply = ToolReply::V1(body);
    let mut descriptors = Vec::new();
    let mut ending = Ending::Passed;
    for script in [HookScript::Pass, HookScript::Hide { find: key.clone() }] {
        let replaces = script != HookScript::Pass;
        let hooks = [ScriptedPostToolHook::new(case, script)];
        let mut expected = expected(case, &reply, &hooks)?;
        let fields = |session: &str| {
            if !output_refs {
                return Ok(None);
            }
            let fields = case.subject.output_refs_fields(session);
            fields
                .map(Some)
                .map_err(|e| format!("output_refs_fields: {e}"))
        };
        let hidden = replaces.then_some(key.as_str());
        let seen = match immediate(case, name, &reply, &hooks, hidden, fields).await? {
            Ok(seen) => seen,
            Err(ending) => return Ok(ending),
        };
        check_requests(&hooks, &seen.id, &expected.sent)?;
        if hooks[0].requests().iter().any(|request| {
            request.get("structured").is_some() || request.get("structured_omitted").is_some()
        }) {
            return Err("a hook without reads_structured got program data".into());
        }
        if !case.subject.keeps_program_data() {
            check_no_stored_program_data(&seen.stored)?;
            expected.finished.result.structured_content = None;
        }
        if replaces {
            seen.surfaces.hold_no_piece(&key)?;
            ending = seen.surfaces.ending();
        }
        check_stored(
            &seen.stored,
            &expected.finished.result,
            expected.finished.cut,
        )
        .map_err(|e| {
            let which = if replaces { "with" } else { "without" };
            format!("{which} a replace: {e}")
        })?;
        if output_refs && case.declared.contains(&Capability::HistoryDisplay) {
            let shown = display_walk(&seen.session.route, None).await?;
            let call = shown
                .iter()
                .flat_map(|entry| &entry.row.parts)
                .find_map(|part| match part {
                    DisplayPart::ToolCall(call) if call.tool_call_id == seen.id => Some(call),
                    _ => None,
                })
                .ok_or("no display row shows the scripted call")?;
            descriptors.push(call.output_refs.is_some());
        }
    }
    if descriptors == [true, false] {
        return Err(
            "the call's output_refs descriptor disappeared because a hook replaced its result"
                .into(),
        );
    }
    Ok(ending)
}

/// Under `refuse` the model gets an error that names the provider, and none of
/// the tool's output.
async fn withheld<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let key = key(case);
    let reply = ToolReply::Text(text_with_key(case, &key)?);
    let hooks = [ScriptedPostToolHook::new(case, HookScript::Unavailable)];
    let expected = expected(case, &reply, &hooks)?;
    let seen = match immediate(case, name, &reply, &hooks, Some(&key), no_fields).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(ending),
    };
    check_requests(&hooks, &seen.id, &expected.sent)?;
    seen.surfaces.hold_no_piece(&key)?;
    let stored = &seen.stored;
    if !stored.is_error || stored.error_code.as_deref() != Some(POST_TOOL_UNAVAILABLE) {
        return Err(format!(
            "an unavailable hook under refuse withholds the result as {POST_TOOL_UNAVAILABLE}; \
             stored is_error {} and code {:?}",
            stored.is_error, stored.error_code
        ));
    }
    if !stored.text.contains(hooks[0].module()) {
        return Err("the withheld result's text doesn't name the provider".into());
    }
    if stored.cut.is_some() || stored.structured_content.is_some() {
        return Err("a withheld result carries facts of the output it replaces".into());
    }
    Ok(seen.surfaces.ending())
}

/// Some request carried the late result whole; the interim answer of a held
/// call may have gone through the hook before it.
fn check_late_request(hook: &ScriptedPostToolHook, id: &str, expected: &HookBlocks) -> Check {
    let requests = hook.requests();
    if requests.is_empty() {
        return Err("the late result reached no post_tool hook".into());
    }
    let mut last = Ok(());
    for request in &requests {
        last = check_request(hook, id, request, expected);
        if last.is_ok() {
            return Ok(());
        }
    }
    last.map_err(|e| format!("no request carried the whole late result: {e}"))
}

async fn late_result<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if !case.checked_describe().await?.declares(groups::HELD_CALLS) {
        return Ok(Ending::Inapplicable(
            "the runner does not declare held_calls".into(),
        ));
    }
    let key = key(case);
    let reply = ToolReply::Text(text_with_key(case, &key)?);
    let hooks = [ScriptedPostToolHook::new(
        case,
        HookScript::Hide { find: key.clone() },
    )];
    let expected = expected(case, &reply, &hooks)?;
    let tool = scripted_call(case, &reply);
    let mut session = case.open(name, script(case, &tool)).await?;
    if let Some(ending) = install(case, &session.name, &hooks).await? {
        return Ok(ending);
    }
    case.subject
        .install_held_reply(&session.name, &tool.arguments, "running")
        .await
        .map_err(|e| format!("installing the held-reply provider: {e}"))?;
    let prompt = case.mint.next("prompt");
    let sent = send_helpers::send(case, &mut session, None, &prompt, &Map::new()).await?;
    case.subject
        .await_held_reply(&tool.arguments)
        .await
        .map_err(|e| format!("observing the provider's held reply: {e}"))?;
    case.subject
        .publish_late_entry(
            &tool.arguments,
            ScriptedLateEntry::result(tool.result.clone()),
        )
        .await
        .map_err(|e| format!("publishing the provider's late entry: {e}"))?;
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    check_late_request(&hooks[0], &tool.tool_call_id, &expected.sent[0])?;
    let seen = surfaces(case, case.handle.inner(), &session).await?;
    seen.hold_no_piece(&key)?;
    let stored = stored(case, case.handle.inner(), &session.name, &tool.tool_call_id)
        .await?
        .ok_or("the adapter found no stored result for the held call")?;
    check_stored(&stored, &expected.finished.result, expected.finished.cut)?;
    Ok(seen.ending())
}

/// A call is handed back on the person's steer; its final result arrives as a
/// notice.
async fn yielded_result<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if !case.checked_describe().await?.declares(groups::CALL_YIELD) {
        return Ok(Ending::Inapplicable(
            "the runner does not declare call_yield".into(),
        ));
    }
    if case.subject.plan_sender().is_none() {
        return Ok(Ending::Inapplicable(
            "the adapter supplies no named sender fixture".into(),
        ));
    }
    let key = key(case);
    let reply = ToolReply::Text(text_with_key(case, &key)?);
    let hooks = [ScriptedPostToolHook::new(
        case,
        HookScript::Hide { find: key.clone() },
    )];
    let expected = expected(case, &reply, &hooks)?;
    let mut tool = scripted_call(case, &reply);
    tool.hold = true;
    let turns = script(case, &tool).turns;
    let Some((session, sender)) = crate::delivery_order::sender_session_with_hooks(
        case, name, turns, true, true, true, &hooks,
    )
    .await?
    else {
        return Ok(Ending::Inapplicable(
            "the adapter supplies no scripted post_tool hook (install_post_tool_hooks)".into(),
        ));
    };
    if !case
        .subject
        .install_call_yield(&session.name, &tool.arguments, false)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "the adapter supplies no scripted call-yield provider".into(),
        ));
    }
    let params = |prompt: &str, send_id: &str, extra: &Map<String, Value>| {
        send_helpers::params(case, &session, None, prompt, send_id, extra)
    };
    let start = params("start work", &case.mint.next("start"), &Map::new());
    let start = decode(
        "start waiting call",
        expect_ok(
            "start waiting call",
            call(&session.route, ops::SESSION_SEND, start).await?,
        )?,
    )?;
    case.subject
        .await_tool_call(&tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let send_id = case.mint.next("person-send");
    let steer = Map::from_iter([("delivery".to_owned(), json!("steer"))]);
    let steer = params("person input", &send_id, &steer);
    expect_ok(
        "person send",
        call(&sender, ops::SESSION_SEND, steer).await?,
    )?;
    let observe = |ready: fn(&crate::CallYieldObservation) -> bool, what: &'static str| {
        let (session, arguments, send_id) = (&session.name, &tool.arguments, &send_id);
        async move {
            for _ in 0..MAX_POLLS {
                let observed = case
                    .subject
                    .observe_call_yield(session, arguments, send_id)
                    .await
                    .map_err(|e| e.to_string())?;
                if ready(&observed) {
                    return Ok(observed);
                }
                case.subject.pause().await;
            }
            Err(format!("{what} within {MAX_POLLS} polls"))
        }
    };
    observe(
        |observed| !observed.yield_requests.is_empty(),
        "the runner didn't hand the call back",
    )
    .await?;
    case.subject
        .publish_late_entry(
            &tool.arguments,
            ScriptedLateEntry::result(tool.result.clone()),
        )
        .await
        .map_err(|e| e.to_string())?;
    let observed = observe(
        |observed| !observed.notices.is_empty(),
        "the final result was not stored as a notice",
    )
    .await?;
    wait_run_end(case.subject, &session.route, case.declared, None, &start).await?;
    check_late_request(&hooks[0], &tool.tool_call_id, &expected.sent[0])?;
    let mut seen = surfaces(case, case.handle.inner(), &session).await?;
    let notices = json!(observed.notices).to_string();
    seen.texts.push(("the notice", notices.clone()));
    seen.hold_no_piece(&key)?;
    if !notices.contains(HIDDEN) {
        return Err("the notice doesn't carry the result as the hook left it".into());
    }
    if let Some(cut) = &expected.finished.cut {
        if !notices.contains(&cut_note(cut)) {
            return Err(
                "the notice doesn't end the result with the cut's note, counted on what the hook \
                 returned"
                    .into(),
            );
        }
    }
    Ok(seen.ending())
}

/// Kill the runner while the hook has the result and hasn't answered, and
/// restart it on the same root.
pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    name: &str,
) -> Check<Ending> {
    let kept = name == RESTART_KEPT;
    let root = work_dir.join(name);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let first = Case {
        handle: &handle,
        ..*case
    };
    let key = key(case);
    let reply = ToolReply::Text(text_with_key(case, &key)?);
    let hooks = [ScriptedPostToolHook::new(
        case,
        HookScript::Hide { find: key.clone() },
    )];
    let hook = &hooks[0];
    let expected = expected(case, &reply, &hooks)?;
    let tool = scripted_call(case, &reply);
    let mut session = first.open(name, script(case, &tool)).await?;
    if let Some(ending) = install(case, &session.name, &hooks).await? {
        return Ok(ending);
    }
    if !case
        .subject
        .set_tool_reply_custody(&session.name, &tool.arguments, kept)
        .await
        .map_err(|e| format!("set_tool_reply_custody: {e}"))?
    {
        return Ok(Ending::Inapplicable(format!(
            "the adapter supplies no tool provider that {} its replies (set_tool_reply_custody)",
            if kept { "keeps" } else { "doesn't keep" }
        )));
    }
    hook.hold();
    let prompt = case.mint.next("prompt");
    send_helpers::send(&first, &mut session, None, &prompt, &Map::new()).await?;
    let during = async {
        wait_for_request(case, hook).await?;
        surfaces(case, handle.inner(), &session)
            .await?
            .hold_no_piece(&key)
            .map_err(|e| format!("while the hook hasn't answered: {e}"))
    }
    .await;
    let killed = case
        .subject
        .kill_runner(handle.inner())
        .await
        .map_err(|e| format!("kill_runner: {e}"));
    hook.forget_held();
    during?;
    if !killed? {
        return Ok(Ending::Inapplicable(
            "the adapter can't kill the runner while a hook has a result (kill_runner)".into(),
        ));
    }
    let name = session.name;
    drop(session.route);
    drop(handle);
    // The harness itself, because the driver restarts only what it killed.
    let handle = case
        .subject
        .restart(&root)
        .await
        .map_err(|e| e.to_string())?;
    let session = Session {
        route: case
            .subject
            .session_route(&handle, &name, &case.subject.owner_stamp())
            .await
            .map_err(|e| e.to_string())?,
        name,
        first: None,
    };
    let mut ended = false;
    for _ in 0..MAX_POLLS {
        let last = crate::drive::head(&session.route).await?.last_run_state;
        ended = last.is_some_and(|last| {
            cortexkit_role_llm_runner::run::RunState::parse(&last.state).is_terminal()
        });
        if ended {
            break;
        }
        case.subject.pause().await;
    }
    if !ended {
        return Err("the run did not end after the restart".into());
    }
    let seen = surfaces(case, &handle, &session).await?;
    seen.hold_no_piece(&key)
        .map_err(|e| format!("after the restart: {e}"))?;
    let calls = case.subject.tool_invocations(&tool.arguments).await;
    if calls != 1 {
        return Err(format!(
            "the tool ran {calls} times; a call whose answer was lost before its hook is never \
             run again"
        ));
    }
    let requests = hook.requests();
    if kept {
        let [before, after] = requests.as_slice() else {
            return Err(format!(
                "the hook was asked {} times in all, expected once before the kill and once after",
                requests.len()
            ));
        };
        for request in [before, after] {
            check_request(hook, &tool.tool_call_id, request, &expected.sent[0])?;
        }
        let stored = stored(case, &handle, &session.name, &tool.tool_call_id)
            .await?
            .ok_or("no result is stored for the call after the restart")?;
        check_stored(&stored, &expected.finished.result, expected.finished.cut)?;
    } else {
        let (_, messages) = read_all(&session.route).await?;
        if holding(&messages, OUTCOME_UNKNOWN) == 0 {
            return Err("no message closes the call with outcome_unknown".into());
        }
    }
    Ok(seen.ending())
}

#[cfg(test)]
mod tests;
