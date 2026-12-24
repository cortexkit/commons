//! Hooks that a person allows and takes back: `replace` on the user's own
//! message (llm-runner §11.2, group `pre_user_replace`), the order of granted
//! providers, and which plan's hooks count after a refresh (§10.2, group
//! `hooks_at_acceptance`).
//!
//! The adapter puts scripted providers in the session's plan
//! ([`LlmRunnerSubject::install_step_hooks`]) and forwards the runner's real
//! `transform.hook` requests to them.

use std::sync::{Arc, Mutex};

use cortexkit_role_llm_runner::{
    baseline::Baseline,
    capabilities as groups,
    content_digest::content_digest,
    ops,
    plan_notes::NOTES_UNTIL_REBUILD,
    read::ReadMessage,
    run::RunState,
    rungs,
    session_change::{RefreshReply, RefreshRequest},
};
use cortexkit_role_step_transform_provider::{
    answer::HookAnswer,
    grant::{plan_user_grants, UserGrant},
    hook::{HookCall, Subject},
    subscription::{Declaration, DeclaredSubscription, Hook, OnUnavailable, Op, Subscription},
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_ok, head, read_all, MAX_POLLS},
    post_tool_hooks::{HookScript, PostToolReply, Surfaces},
    route::RunnerRoute,
    session_change::baseline,
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedTurn},
    SCRIPTED_TOOL,
};

mod acceptance;
#[cfg(test)]
pub(crate) mod fake;
mod messages;
mod structured;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use acceptance::{restart as acceptance_restart, RUN_REMOVED_RESTART};
pub(crate) use messages::{restart as message_restart, REPLACE_RESTART};

type Check<T = ()> = Result<T, String>;

/// Cases of the group `pre_user_replace`, and the order of granted providers.
pub(crate) const REPLACE: &str = "pre_user_replace_";
/// The case about the order on `post_tool`.
pub(crate) const RESULT_LAST: &str = "post_tool_replace_asked_last";
/// Cases of the group `hooks_at_acceptance`.
pub(crate) const ACCEPTANCE: &str = "hooks_at_acceptance_";

/// Cases of the group `hook_structured`.
pub(crate) const STRUCTURED: &str = "hook_structured_";

#[derive(Clone, Debug)]
struct ScriptedHook {
    subscription: Subscription,
    script: HookScript,
}

/// A scripted step-transform provider for the `pre_user_replace_`,
/// `post_tool_replace_` and `hooks_at_acceptance_` cases. Clones share one
/// record of requests. The adapter gets it from
/// [`LlmRunnerSubject::install_step_hooks`].
#[derive(Clone, Debug)]
pub struct ScriptedHookProvider {
    module: String,
    reduction_owner: bool,
    hooks: Vec<ScriptedHook>,
    grants: Vec<UserGrant>,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl ScriptedHookProvider {
    fn new(case: &Case<'_, impl LlmRunnerSubject>, what: &str) -> Self {
        Self {
            module: case.mint.next(what),
            reduction_owner: false,
            hooks: Vec::new(),
            grants: Vec::new(),
            requests: Arc::default(),
        }
    }

    fn on(mut self, hook: Hook, ops: Vec<Op>, script: HookScript) -> Self {
        let mut subscription = Subscription::new(hook, ops, OnUnavailable::Refuse, 10_000);
        if subscription.hook == Hook::PostTool {
            subscription = subscription.with_tools(vec![SCRIPTED_TOOL.into()]);
        }
        self.hooks.push(ScriptedHook {
            subscription,
            script,
        });
        self
    }

    /// Hide `find` in messages, with the user's grant.
    fn hiding_in_messages(self, find: &str) -> Self {
        let module = self.module.clone();
        self.on(Hook::PreUser, vec![Op::Replace], hide(find))
            .granted(UserGrant::pre_user(module))
    }

    /// Only read messages and results.
    fn reading(self) -> Self {
        self.on(Hook::PreUser, Vec::new(), HookScript::Pass).on(
            Hook::PostTool,
            Vec::new(),
            HookScript::Pass,
        )
    }

    /// Its `post_tool` hook also reads structured data.
    fn reading_data(mut self) -> Self {
        for hook in &mut self.hooks {
            hook.subscription.reads_structured = hook.subscription.hook == Hook::PostTool;
        }
        self
    }

    fn granted(mut self, grant: UserGrant) -> Self {
        self.grants.push(grant);
        self
    }

    fn passing_when_unavailable(mut self) -> Self {
        for hook in &mut self.hooks {
            hook.subscription.on_unavailable = OnUnavailable::Pass;
        }
        self
    }

    /// The provider's module id, unique in the run.
    pub fn module(&self) -> &str {
        &self.module
    }

    /// Whether the plan's `compaction_item` names this module, which makes it
    /// the session's reduction owner.
    pub fn is_reduction_owner(&self) -> bool {
        self.reduction_owner
    }

    /// What the plan freezes for the provider, unchanged. Some cases freeze a
    /// `replace` that admission must refuse.
    pub fn subscriptions(&self) -> Vec<Subscription> {
        self.hooks
            .iter()
            .map(|hook| hook.subscription.clone())
            .collect()
    }

    /// The provider's answer to `transform.declare`.
    pub fn declaration(&self) -> Declaration {
        Declaration::new(
            self.hooks
                .iter()
                .map(|hook| {
                    let planned = &hook.subscription;
                    let mut declared = DeclaredSubscription::new(
                        planned.hook.clone(),
                        planned.ops.clone(),
                        planned.budget_ms,
                    )
                    .with_on_unavailable(planned.on_unavailable.clone());
                    if let Some(tools) = &planned.tools {
                        declared = declared.with_tools(tools.clone());
                    }
                    if planned.reads_structured {
                        declared = declared.with_reads_structured();
                    }
                    declared
                })
                .collect(),
        )
    }

    /// The user's grants to the provider, for the plan's `user_grants`.
    pub fn grants(&self) -> &[UserGrant] {
        &self.grants
    }

    /// Record a real `transform.hook` request's params, exactly as the runner
    /// sent them, and give the reply. Call it once per request. It never
    /// returns [`PostToolReply::Held`].
    pub fn receive(&self, request: Value) -> PostToolReply {
        let refused = |code: &str, message: String| {
            PostToolReply::Refused(json!({"code": code, "message": message}))
        };
        let reply = match serde_json::from_value::<HookCall>(request.clone()) {
            Err(error) => refused("invalid_params", error.to_string()),
            Ok(call) => {
                let hook = call.subject.hook();
                let script = self.hooks.iter().find(|s| s.subscription.hook == hook);
                let blocks = call.subject.blocks().unwrap_or_default();
                match script.map(|hook| hook.script.operations(blocks)) {
                    None => refused("not_subscribed", format!("{hook:?} isn't declared")),
                    Some(None) => refused("scripted_refusal", "scripted".into()),
                    Some(Some(ops)) if ops.is_empty() => {
                        PostToolReply::Answer(json!(HookAnswer::Pass))
                    }
                    Some(Some(ops)) => PostToolReply::Answer(json!(HookAnswer::Ops { ops })),
                }
            }
        };
        self.requests.lock().unwrap().push(request);
        reply
    }

    /// The decoded requests for one hook, in order.
    fn calls(&self, hook: &Hook) -> Check<Vec<HookCall>> {
        let mut calls = Vec::new();
        for request in self.requests.lock().unwrap().iter() {
            let call: HookCall = serde_json::from_value(request.clone())
                .map_err(|e| format!("a request to {} doesn't decode: {e}", self.module))?;
            call.check_subject_fields()
                .map_err(|problem| format!("a request to {}: {problem:?}", self.module))?;
            if call.subject.hook() == *hook {
                calls.push(call);
            }
        }
        Ok(calls)
    }

    /// The `pre_user` requests about the message that holds `marker`.
    fn about(&self, marker: &str) -> Check<Vec<Vec<String>>> {
        Ok(self
            .calls(&Hook::PreUser)?
            .iter()
            .filter_map(|call| call.subject.blocks())
            .filter(|blocks| blocks.iter().any(|text| text.contains(marker)))
            .map(<[String]>::to_vec)
            .collect())
    }

    /// The `post_tool` requests for the calls of `tool`.
    fn results_of(&self, tool: &ScriptedToolCall) -> Check<Vec<HookCall>> {
        let mut calls = self.calls(&Hook::PostTool)?;
        calls.retain(|call| {
            matches!(&call.subject, Subject::PostTool { tool_call_id, .. }
                if *tool_call_id == tool.tool_call_id)
        });
        Ok(calls)
    }

    fn times(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

/// A plan for `session.refresh` that carries the providers installed last, from
/// [`LlmRunnerSubject::step_hooks_refresh_plan`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct HookRefreshPlan {
    /// The full fetch plan, as the request's `plan` carries it.
    pub plan: Map<String, Value>,
    /// [`SCRIPTED_TOOL`]'s description in the session's first plan, and in
    /// this one. They differ, so the plan waits until the prompt is rebuilt.
    /// Printable ASCII without quotes or backslashes, so that both can be found
    /// in a request's bytes.
    pub old_description: String,
    pub new_description: String,
}

impl HookRefreshPlan {
    pub fn new(
        plan: Map<String, Value>,
        old_description: impl Into<String>,
        new_description: impl Into<String>,
    ) -> Self {
        Self {
            plan,
            old_description: old_description.into(),
            new_description: new_description.into(),
        }
    }
}

fn hide(find: &str) -> HookScript {
    HookScript::Hide { find: find.into() }
}

fn no_providers() -> Ending {
    Ending::Inapplicable(
        "the adapter supplies no scripted step-transform providers (install_step_hooks)".into(),
    )
}

async fn install<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    hooks: &[ScriptedHookProvider],
) -> Check<bool> {
    case.subject
        .install_step_hooks(session, hooks)
        .await
        .map_err(|e| format!("install_step_hooks: {e}"))
}

/// The fixture's plan carries exactly the installed providers: otherwise a case
/// would grade the adapter's plan and not the runner.
fn check_plan(plan: &Map<String, Value>, hooks: &[ScriptedHookProvider]) -> Check {
    let member = |name: &str| {
        plan.get(name)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let items: Vec<Value> = member("step_transform_items")
        .iter()
        .map(|item| json!([item["provider"], item["subscriptions"]]))
        .collect();
    let expected: Vec<Value> = hooks
        .iter()
        .map(|hook| json!([hook.module, hook.subscriptions()]))
        .collect();
    if items != expected {
        return Err(format!(
            "the adapter's plan has step_transform_items {items:?}, expected {expected:?}"
        ));
    }
    let grants = plan_user_grants(plan).map_err(|e| format!("the adapter's user_grants: {e}"))?;
    let expected: Vec<UserGrant> = hooks.iter().flat_map(|hook| hook.grants.clone()).collect();
    if grants != expected {
        return Err(format!(
            "the adapter's plan has user_grants {grants:?}, expected {expected:?}"
        ));
    }
    Ok(())
}

/// A session with the providers in its first plan.
struct Opened<R> {
    session: Session<R>,
    fields: Map<String, Value>,
    plan: Map<String, Value>,
}

async fn open<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    turns: Vec<ScriptedTurn>,
    hooks: &[ScriptedHookProvider],
) -> Check<Result<Opened<S::Route>, Ending>> {
    let session = case.open(label, Script { turns }).await?;
    if !install(case, &session.name, hooks).await? {
        return Ok(Err(no_providers()));
    }
    let fields = case.subject.send_fields(&session.name, true);
    let plan = fields
        .get("plan")
        .and_then(Value::as_object)
        .cloned()
        .ok_or("send_fields has no plan although it takes step-transform providers")?;
    check_plan(&plan, hooks)?;
    Ok(Ok(Opened {
        session,
        fields,
        plan,
    }))
}

/// A word that names one message, and no other word starts with it.
fn marker(case: &Case<'_, impl LlmRunnerSubject>) -> String {
    format!("{}:", case.mint.next("message"))
}

fn text(case: &Case<'_, impl LlmRunnerSubject>) -> ScriptedTurn {
    ScriptedTurn::new(vec![case.mint.text("answer").0])
}

fn calling(tool: &ScriptedToolCall) -> ScriptedTurn {
    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())])
}

fn tool(case: &Case<'_, impl LlmRunnerSubject>, result: &str) -> ScriptedToolCall {
    let mut tool = case.mint.call(&case.mint.next("hooked-call"));
    tool.result = json!(result);
    tool
}

/// Poll until `session.read` lists the message that holds `marker`, and an
/// answer after it, and the last run has ended.
async fn settled<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    route: &S::Route,
    marker: &str,
) -> Check<ReadMessage> {
    for _ in 0..MAX_POLLS {
        let ended = head(route)
            .await?
            .last_run_state
            .is_some_and(|last| RunState::parse(&last.state).is_terminal());
        if ended {
            let (_, messages) = read_all(route).await?;
            // Without an answer behind it, the finished run is an earlier one.
            let last = messages.last().map_or(0, |message| message.ordinal);
            let found = messages
                .into_iter()
                .find(|message| message.message.to_string().contains(marker));
            if let Some(message) = found.filter(|message| message.ordinal < last) {
                return Ok(message);
            }
        }
        case.subject.pause().await;
    }
    Err(format!(
        "session.read never listed the message with {marker:?} after a finished run"
    ))
}

/// Every place the suite can read, `session.head` included.
async fn everywhere<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    handle: &S::Handle,
    session: &Session<S::Route>,
) -> Check<Surfaces> {
    let mut seen = crate::post_tool_hooks::surfaces(case, handle, session).await?;
    let head = expect_ok(
        "session.head",
        call(&session.route, ops::SESSION_HEAD, json!({})).await?,
    )?;
    seen.texts.push(("session.head", head.to_string()));
    Ok(seen)
}

/// An accepted refresh that still waits.
struct Refreshed {
    generation: u64,
    before: Baseline,
    old_description: String,
    new_description: String,
}

/// Have a refresh to a plan with `hooks` accepted, under a policy that waits
/// until the prompt is rebuilt.
async fn refresh<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    hooks: &[ScriptedHookProvider],
) -> Check<Result<Refreshed, Ending>> {
    if !install(case, &session.name, hooks).await? {
        return Ok(Err(no_providers()));
    }
    let Some(fixture) = case.subject.step_hooks_refresh_plan(&session.name) else {
        return Ok(Err(Ending::Inapplicable(
            "the adapter supplies no refresh plan for scripted providers \
             (step_hooks_refresh_plan)"
                .into(),
        )));
    };
    check_plan(&fixture.plan, hooks)?;
    if fixture.old_description == fixture.new_description {
        return Err("the refresh plan must change the scripted tool's description".into());
    }
    let policy = if case.checked_describe().await?.declares(groups::PLAN_NOTES) {
        NOTES_UNTIL_REBUILD
    } else {
        rungs::ON_PREFIX_REBUILD
    };
    let before = baseline(&session.route).await?;
    let generation = before.accepted_generation + 1;
    let request = RefreshRequest::new(fixture.plan, policy, generation);
    let reply: RefreshReply = decode(
        "session.refresh",
        expect_ok(
            "session.refresh",
            call(&session.route, ops::SESSION_REFRESH, json!(request)).await?,
        )?,
    )?;
    if reply.applies_from_next_run {
        return Err(format!(
            "session.refresh under {policy} says that the rest of the plan applies from the next \
             run, although it changes a tool's description"
        ));
    }
    Ok(Ok(Refreshed {
        generation,
        before,
        old_description: fixture.old_description,
        new_description: fixture.new_description,
    }))
}

/// The refresh still waits as a whole: hooks move neither the baseline nor the
/// tools of a request.
async fn still_waits<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    refreshed: &Refreshed,
) -> Check<Ending> {
    let now = baseline(&session.route).await?;
    if now.pending.as_ref().map(|pending| pending.generation) != Some(refreshed.generation)
        || now.applied_generation != refreshed.before.applied_generation
        || now.effective != refreshed.before.effective
    {
        return Err(format!(
            "the refresh's hooks count already, but pending, applied_generation and effective must \
             stay as they were: {} became {}",
            json!(refreshed.before),
            json!(now)
        ));
    }
    let Ok(requests) = case.subject.raw_model_requests(&session.name).await else {
        return Ok(Ending::PassedWithInapplicableRule(
            "the adapter gives no view of the model requests (raw_model_requests), so the kit \
             didn't check that they still carry the old tools"
                .into(),
        ));
    };
    let last = requests
        .iter()
        .rfind(|request| request.fork_id.is_none())
        .ok_or("the model got no request")?;
    let body = String::from_utf8_lossy(&last.body);
    if !body.contains(&refreshed.old_description) || body.contains(&refreshed.new_description) {
        return Err(
            "the newest model request doesn't carry the applied plan's tool description: the \
             refresh changes only the hooks until it applies"
                .into(),
        );
    }
    Ok(Ending::Passed)
}

/// Every request names the applied plan, on a runner that sends `plan_id`.
async fn check_plan_ids<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    provider: &ScriptedHookProvider,
    applied: &Map<String, Value>,
) -> Check {
    if !case
        .checked_describe()
        .await?
        .declares(groups::HOOK_PLAN_ID)
    {
        return Ok(());
    }
    let applied = content_digest(&Value::Object(applied.clone()));
    for request in provider.requests.lock().unwrap().iter() {
        if request["plan_id"] != applied {
            return Err(format!(
                "a hook call to the added module carries plan_id {}, expected {applied}: the plan \
                 whose tools the model sees",
                request["plan_id"]
            ));
        }
    }
    Ok(())
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if name.starts_with(ACCEPTANCE) {
        acceptance::run(case, name).await
    } else if name.starts_with(STRUCTURED) {
        structured::run(case, name).await
    } else {
        messages::run(case, name).await
    }
}
