//! Who may read one run's answers, and who may see the account that a wait is
//! about (contract §9.19, `app_readers.run_reads` and
//! `app_readers.awaited_account`).
//!
//! The first rule also covers `run.admission`. That is a runner's own
//! operation whose request the contract doesn't define, so these cases can't
//! send it and never check it.

use cortexkit_role_llm_runner::{
    awaits::RunAwaits,
    capabilities as groups,
    delivery_order::{Mode, PlanSender},
    describe::RoleDescribe,
    errors, ops,
    send::SendReply,
    subscribe::{SubscribeFrom, SubscribeRequest},
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_code, expect_error, expect_ok, head, holding, read_all, wait_run_end,
        MAX_POLLS,
    },
    route::{Reply, RunnerRoute, SubscribeOutcome},
    send_helpers::{send, send_and_wait},
    subject::{
        Capability, LlmRunnerSubject, PlanSenderIdentity, Script, ScriptedPart, ScriptedTurn,
    },
};

pub const LISTED: &str = "app_readers_listed_reader_gets_run_answers";
pub const UNLISTED: &str = "app_readers_unlisted_reader_refused_run_answers";
pub const SENDER: &str = "app_readers_sender_gets_only_runs_it_opened";
pub const ACCOUNT: &str = "app_readers_awaited_account_hidden";
pub const CASES: &[&str] = &[LISTED, UNLISTED, SENDER, ACCOUNT];

pub async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let describe = case.checked_describe().await?;
    let mut required = vec![groups::APP_READERS, groups::QUEUE, groups::TRANSCRIPT_READS];
    match name {
        SENDER => required.push(groups::DELIVERY_ORDER),
        ACCOUNT => required.push(groups::RUN_AWAITS),
        _ => {}
    }
    for group in required {
        if !describe.declares(group) {
            return Ok(Ending::Inapplicable(format!(
                "runner does not declare {group}"
            )));
        }
    }
    let Some([a, b]) = case.subject.head_sender_identities() else {
        return Ok(Ending::Inapplicable(
            "adapter supplies no named-principal routes".into(),
        ));
    };
    let ops = run_ops(&describe);
    if name != ACCOUNT && ops.is_empty() {
        return Ok(Ending::Inapplicable(
            "runner does not declare run_ops or run_tool_calls".into(),
        ));
    }
    match name {
        LISTED | UNLISTED => readers(case, name, &ops, &a, &b).await,
        SENDER => sender(case, &describe, &ops, &b).await,
        ACCOUNT => account(case, &describe, &a, &b).await,
        _ => Err(format!("unknown run read case {name}")),
    }
}

/// The run answers that the runner serves and whose request the contract
/// defines.
fn run_ops(describe: &RoleDescribe) -> Vec<&'static str> {
    [
        (groups::RUN_OPS, ops::RUN_RESULT),
        (groups::RUN_TOOL_CALLS, ops::RUN_TOOL_CALLS),
    ]
    .into_iter()
    .filter(|(group, _)| describe.declares(group))
    .map(|(_, op)| op)
    .collect()
}

async fn route<S>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    identity: &PlanSenderIdentity,
) -> Result<S::Route, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    case.subject
        .session_route(case.handle.inner(), &session.name, &identity.stamp)
        .await
        .map_err(|e| e.to_string())
}

fn plan_fields<S>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    members: Value,
) -> Result<Map<String, Value>, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    case.subject
        .send_fields_with_plan(&session.name, true, members.as_object().unwrap())
        .ok_or_else(|| "adapter supplies identities but no plan carrying readers".into())
}

/// `route` gets every answer about `run_id`, and the same one as the owner.
async fn answered<R: RunnerRoute>(
    who: &str,
    ops: &[&str],
    owner: &R,
    route: &R,
    run_id: &str,
) -> Result<(), String> {
    for op in ops {
        let params = json!({ "run_id": run_id });
        let expected = expect_ok(op, call(owner, op, params.clone()).await?)?;
        let what = format!("{who}'s {op}");
        let answer = expect_ok(&what, call(route, op, params).await?)?;
        if answer != expected {
            return Err(format!("{what} answered {answer}, the owner's {expected}"));
        }
    }
    Ok(())
}

async fn refused<R: RunnerRoute>(
    who: &str,
    ops: &[&str],
    route: &R,
    run_id: &str,
) -> Result<(), String> {
    for op in ops {
        let what = format!("{who}'s {op}");
        expect_code(
            &what,
            &expect_error(&what, call(route, op, json!({ "run_id": run_id })).await?)?,
            errors::SCOPE_OWNER_MISMATCH,
        )?;
    }
    Ok(())
}

async fn readers<S>(
    case: &Case<'_, S>,
    name: &str,
    ops: &[&str],
    a: &PlanSenderIdentity,
    b: &PlanSenderIdentity,
) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let script = Script {
        turns: vec![
            ScriptedTurn::new(vec![ScriptedPart::ToolCall(case.mint.call("run-reads"))]),
            ScriptedTurn::new(vec![case.mint.text("run-reads-answer").0]),
        ],
    };
    let mut session = case.open("run-reads", script).await?;
    let fields = plan_fields(case, &session, json!({"readers": [a.module]}))?;
    let run_id = send_and_wait(
        case,
        &mut session,
        Some(&fields),
        "open a session with a reader",
        &Map::new(),
    )
    .await?;
    if name == LISTED {
        let reader = route(case, &session, a).await?;
        answered("the listed reader", ops, &session.route, &reader, &run_id).await?;
    } else {
        let stranger = route(case, &session, b).await?;
        refused("the unlisted caller", ops, &stranger, &run_id).await?;
        // Admission comes before the run is looked up. Another refusal would
        // tell a stranger which run ids exist.
        let unknown = case.mint.next("unknown-run");
        refused("the unlisted caller", ops, &stranger, &unknown)
            .await
            .map_err(|e| format!("for a run that doesn't exist: {e}"))?;
    }
    Ok(Ending::Passed)
}

async fn sender_send<S>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    sender: &S::Route,
    prompt: &str,
    mode: Mode,
) -> Result<SendReply, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut params = case.subject.send_fields(&session.name, false);
    params.insert("prompt".into(), json!(prompt));
    params.insert("send_id".into(), json!(case.mint.next("run-reads-send")));
    params.insert("delivery".into(), json!([mode.as_str()]));
    let what = format!("the named sender's {} send", mode.as_str());
    decode(
        &what,
        expect_ok(
            &what,
            call(sender, ops::SESSION_SEND, Value::Object(params)).await?,
        )?,
    )
}

async fn sender<S>(
    case: &Case<'_, S>,
    describe: &RoleDescribe,
    ops: &[&str],
    b: &PlanSenderIdentity,
) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    if !Mode::IdleStart.is_declared_by(describe) {
        return Ok(Ending::Inapplicable(
            "runner does not declare the idle_start list mode".into(),
        ));
    }
    let steers =
        Mode::Steer.is_declared_by(describe) && case.declared.contains(&Capability::HoldToolCalls);
    let mut held = case.mint.call("run-reads-held");
    held.hold = true;
    let mut turns = vec![
        ScriptedTurn::new(vec![case.mint.text("owner-run").0]),
        ScriptedTurn::new(vec![case.mint.text("sender-run").0]),
    ];
    if steers {
        turns.push(ScriptedTurn::new(vec![ScriptedPart::ToolCall(
            held.clone(),
        )]));
        turns.push(ScriptedTurn::new(vec![case.mint.text("steered-run").0]));
    }
    let mut session = case.open("run-reads-sender", Script { turns }).await?;
    // An empty list restricts reads too, so the sender's only right to a run
    // is that its own send opened it.
    let fields = plan_fields(
        case,
        &session,
        json!({"readers": [], "senders": [PlanSender::new(&b.module).with_idle_start()]}),
    )?;
    let owners = send_and_wait(
        case,
        &mut session,
        Some(&fields),
        "open a session with a named sender",
        &Map::new(),
    )
    .await?;
    let sender = route(case, &session, b).await?;
    refused("the sender, for the owner's run,", ops, &sender, &owners).await?;

    let prompt = case.mint.next("sender-opens");
    let reply = sender_send(case, &session, &sender, &prompt, Mode::IdleStart).await?;
    let own = wait_run_end(
        case.subject,
        &session.route,
        case.declared,
        Some(&owners),
        &reply,
    )
    .await?
    .run_id;
    answered(
        "the sender, for the run that its send opened,",
        ops,
        &session.route,
        &sender,
        &own,
    )
    .await?;
    if !steers {
        return Ok(Ending::PassedWithInapplicableRule(
            "app_readers.run_reads for a steered run: a run can't be held open and steered".into(),
        ));
    }

    let opening = send(case, &mut session, None, "a run to steer", &Map::new()).await?;
    case.subject
        .await_tool_call(&held.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let steer = case.mint.next("sender-steers");
    let sent = sender_send(case, &session, &sender, &steer, Mode::Steer).await;
    // Release the call also when the send was refused, so that the run ends.
    let released = case
        .subject
        .release_tool_call(&held.arguments)
        .await
        .map_err(|e| e.to_string());
    sent?;
    released?;
    let steered = wait_run_end(
        case.subject,
        &session.route,
        case.declared,
        Some(&own),
        &opening,
    )
    .await?
    .run_id;
    let (_, messages) = read_all(&session.route).await?;
    if holding(&messages, &steer) == 0 {
        return Err("the sender's steer didn't reach the run it was sent into".into());
    }
    refused(
        "the sender, for a run that it only steered,",
        ops,
        &sender,
        &steered,
    )
    .await?;
    Ok(Ending::Passed)
}

/// What a caller was answered, for each operation that can carry `awaits`.
type Answers = Vec<(&'static str, Result<Value, String>)>;

/// Read everything that can carry `awaits`. A `scope_owner_mismatch` is an
/// answer here, because a runner may admit no unlisted reader at all.
async fn waits<S>(
    case: &Case<'_, S>,
    describe: &RoleDescribe,
    route: &S::Route,
    run_id: &str,
) -> Result<Answers, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut asks = vec![(ops::SESSION_HEAD, json!({}))];
    if describe.declares(groups::RUN_STATUS) {
        asks.push((ops::RUN_STATUS, json!({ "run_id": run_id })));
    }
    if describe.declares(groups::RUN_OPS) {
        asks.push((ops::RUN_RESULT, json!({ "run_id": run_id })));
    }
    let mut answers = Vec::new();
    for (op, params) in asks {
        let answer = match call(route, op, params).await? {
            Reply::Response(body) => Ok(body),
            Reply::Error(error) if error.code == errors::SCOPE_OWNER_MISMATCH => Err(error.code),
            Reply::Error(error) => return Err(format!("{op} was refused {}", error.code)),
        };
        answers.push((op, answer));
    }
    if case.declared.contains(&Capability::Streaming) {
        let params = json!(SubscribeRequest::new(SubscribeFrom::Start));
        let answer = match route.subscribe(params).await.map_err(|e| e.message)? {
            SubscribeOutcome::Events(events) => Ok(Value::Array(events)),
            SubscribeOutcome::Refused(error) if error.code == errors::SCOPE_OWNER_MISMATCH => {
                Err(error.code)
            }
            SubscribeOutcome::Refused(error) => {
                return Err(format!("session.subscribe was refused {}", error.code))
            }
        };
        answers.push((ops::SESSION_SUBSCRIBE, answer));
    }
    Ok(answers)
}

/// The wait in an answer about one run. `None` for a stream, which can carry
/// several.
fn wait_of(op: &str, answer: &Value) -> Result<Option<Option<RunAwaits>>, String> {
    let wait = match op {
        ops::SESSION_HEAD => &answer["last_run_state"]["awaits"],
        ops::SESSION_SUBSCRIBE => return Ok(None),
        _ => &answer["awaits"],
    };
    let mut wait: Option<RunAwaits> = decode(op, wait.clone())?;
    // A runner drops `next_ms` once it is past, which can happen between two
    // reads of the same wait.
    if let Some(wait) = &mut wait {
        wait.next_ms = None;
    }
    Ok(Some(wait))
}

/// Whether any `awaits` in `value`, at any depth, has `person.on`. It looks at
/// the bytes as served, so an empty string counts too.
fn names_account(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(names_account),
        Value::Object(members) => members.iter().any(|(name, member)| {
            (name == "awaits" && member.pointer("/person/on").is_some()) || names_account(member)
        }),
        _ => false,
    }
}

async fn account<S>(
    case: &Case<'_, S>,
    describe: &RoleDescribe,
    a: &PlanSenderIdentity,
    b: &PlanSenderIdentity,
) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut stranger_admitted = false;
    for listed in [true, false] {
        let mut session = case.open("awaited-account", Script::default()).await?;
        let Some(label) = case
            .subject
            .prepare_awaited_account(&session.name)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Ok(Ending::Inapplicable(
                "adapter prepares no wait for a person's account (prepare_awaited_account)".into(),
            ));
        };
        let fields = if listed {
            plan_fields(case, &session, json!({"readers": [a.module]}))?
        } else {
            case.subject.send_fields(&session.name, true)
        };
        send(
            case,
            &mut session,
            Some(&fields),
            "wait for a person",
            &Map::new(),
        )
        .await?;
        let run_id = named_wait(case, &session.route, &label).await?;
        let owners = waits(case, describe, &session.route, &run_id).await?;
        let caller = route(case, &session, if listed { a } else { b }).await?;
        let callers = waits(case, describe, &caller, &run_id).await?;
        for ((op, owner), (_, answer)) in owners.iter().zip(&callers) {
            let owner = owner
                .as_ref()
                .map_err(|code| format!("the owner's {op} was refused {code}"))?;
            let answer = match answer {
                Ok(answer) => answer,
                Err(code) if listed => {
                    return Err(format!("the listed reader's {op} was refused {code}"))
                }
                Err(_) => continue,
            };
            if !listed {
                stranger_admitted = true;
                if names_account(answer) {
                    return Err(format!(
                        "an unlisted caller's {op} carries awaits.person.on: {answer}"
                    ));
                }
            }
            if let (Some(owner), Some(served)) = (wait_of(op, owner)?, wait_of(op, answer)?) {
                let expected = if listed {
                    owner
                } else {
                    owner.map(RunAwaits::without_account)
                };
                if served != expected {
                    let who = if listed {
                        "the listed reader"
                    } else {
                        "an unlisted caller"
                    };
                    return Err(format!(
                        "{who}'s {op} carries awaits {served:?}, expected {expected:?}"
                    ));
                }
            }
        }
    }
    if stranger_admitted {
        Ok(Ending::Passed)
    } else {
        Ok(Ending::PassedWithInapplicableRule(
            "app_readers.awaited_account for unlisted callers: without readers this runner admits none of them to any answer with awaits".into(),
        ))
    }
}

/// Wait until the owner's head names `label` as the account, and return the
/// run that waits.
async fn named_wait<S>(case: &Case<'_, S>, owner: &S::Route, label: &str) -> Result<String, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    for _ in 0..MAX_POLLS {
        if let Some(last) = head(owner).await?.last_run_state {
            if let Some(on) = last
                .awaits
                .and_then(|wait| wait.person)
                .and_then(|person| person.on)
            {
                return if on == label {
                    Ok(last.run_id)
                } else {
                    Err(format!(
                        "the owner's head names the account {on:?}, not {label:?}"
                    ))
                };
            }
        }
        case.subject.pause().await;
    }
    Err(format!(
        "the owner's session.head never carried awaits.person.on {label:?}"
    ))
}
