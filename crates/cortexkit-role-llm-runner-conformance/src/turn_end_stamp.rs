//! The end-of-turn word stored with each reply, and what the head says about
//! the plan in force.
//!
//! A word, `null` and an absent member are three answers: the plan had this
//! word, the plan had none, and nobody knows. A declaring runner that wrote
//! the reply itself always knows, so an absent member fails here.

use cortexkit_role_llm_runner::{
    capabilities as groups, ops,
    reply_method::{ReplyMethod, PLAN_REPLY_METHOD},
    rungs,
    send::SendReply,
    session_change::RefreshReply,
    turn_end_stamp::PlanReply,
    turn_end_word::PLAN_TURN_END_WORD,
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::{call, decode, expect_ok, head, wait_run_end},
    reply_method::{
        check_read, check_read_refused, check_rows, check_run_started, mid_run, needs_relaunch,
        no_plan, Stamp, PROMPT,
    },
    session_change::{baseline, refresh, run_once},
    subject::{LlmRunnerSubject, Script, ScriptedTurn},
    RunnerRoute,
};

const STAMP: Stamp = Stamp::TurnEndWord;
const WORD: &str = "sent";
const OTHER_WORD: &str = "finished";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    let declared = describe.declares(groups::TURN_END_STAMP);
    if (name == "turn_end_stamp_read_undeclared_refused") == declared {
        return Ok(Ending::Inapplicable(if declared {
            "runner declares turn_end_stamp".into()
        } else {
            "runner does not declare turn_end_stamp".into()
        }));
    }
    match name {
        "turn_end_stamp_read_undeclared_refused" => {
            let session = case.open("turn-end-stamp", script(case, 1)).await?;
            check_read_refused(&session, STAMP).await
        }
        "turn_end_stamp_no_word" => no_word(case).await,
        "turn_end_stamp_head_plan_reply" => head_plan_reply(case).await,
        "turn_end_stamp_mid_run_apply" => match needs_relaunch(&describe) {
            Some(ending) => Ok(ending),
            None => mid_run(case, STAMP, [json!(WORD), json!(OTHER_WORD)]).await,
        },
        "turn_end_stamp_read_opt_in"
        | "turn_end_stamp_display_row"
        | "turn_end_stamp_run_started" => {
            let members = [(PLAN_TURN_END_WORD, json!(WORD))];
            let Some(finished) = finished_run(case, 1, members).await? else {
                return Ok(no_plan());
            };
            let session = &finished.session;
            match name {
                "turn_end_stamp_read_opt_in" => {
                    check_read(session, STAMP, |_| json!(WORD)).await?;
                }
                "turn_end_stamp_display_row" => {
                    let rows = display_walk(&session.route, None).await?;
                    check_rows(STAMP, &rows, |_| Some(json!(WORD)))?;
                }
                _ => check_run_started(session, &finished.run_id, STAMP, &json!(WORD)).await?,
            }
            Ok(Ending::Passed)
        }
        _ => Err(format!("unknown turn_end_stamp case {name}")),
    }
}

fn script<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>, turns: usize) -> Script {
    Script {
        turns: (0..turns)
            .map(|_| ScriptedTurn::new(vec![case.mint.text("turn-end-stamp-answer").0]))
            .collect(),
    }
}

struct Finished<R> {
    session: Session<R>,
    run_id: String,
    plan: Map<String, Value>,
}

/// The adapter's plan with only `members` said about replies.
fn with_members<const N: usize>(
    mut plan: Map<String, Value>,
    members: [(&str, Value); N],
) -> Map<String, Value> {
    plan.remove(PLAN_REPLY_METHOD);
    plan.remove(PLAN_TURN_END_WORD);
    plan.extend(members.map(|(member, value)| (member.to_owned(), value)));
    plan
}

/// A session with one finished run under a plan with `members`, or `None` when
/// the adapter supplies no plan.
async fn finished_run<S: LlmRunnerSubject<Route: RunnerRoute>, const N: usize>(
    case: &Case<'_, S>,
    turns: usize,
    members: [(&str, Value); N],
) -> Result<Option<Finished<S::Route>>, String> {
    let mut session = case.open("turn-end-stamp", script(case, turns)).await?;
    let send_id = case.mint.next("turn-end-stamp-send");
    let mut params = case.params(&session, PROMPT, &send_id, None);
    let Some(plan) = params["plan"].as_object().cloned() else {
        return Ok(None);
    };
    let plan = with_members(plan, members);
    params["plan"] = json!(plan);
    let send: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    session.first = Some((send_id, PROMPT.into()));
    let run_id = wait_run_end(case.subject, &session.route, case.declared, None, &send)
        .await?
        .run_id;
    Ok(Some(Finished {
        session,
        run_id,
        plan,
    }))
}

/// The head says what `plan`, the plan in force, says about replies.
async fn check_plan_reply<R: RunnerRoute>(
    route: &R,
    plan: &Map<String, Value>,
    when: &str,
) -> Result<(), String> {
    let expected = PlanReply::of_plan(plan).map_err(|field| format!("the kit's plan: {field}"))?;
    let served = head(route).await?.plan_reply;
    if served.as_ref() != Some(&expected) {
        return Err(format!(
            "session.head {when}: plan_reply was {}, expected {}",
            served.map_or("absent".into(), |reply| json!(reply).to_string()),
            json!(expected)
        ));
    }
    Ok(())
}

/// The plan says nothing about replies. The reply and the head both have to
/// say `null`, because a reader takes an absent member as "not known".
async fn no_word<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let Some(finished) = finished_run(case, 1, []).await? else {
        return Ok(no_plan());
    };
    check_read(&finished.session, STAMP, |_| Value::Null).await?;
    check_plan_reply(
        &finished.session.route,
        &finished.plan,
        "under a plan without a word",
    )
    .await?;
    Ok(Ending::Passed)
}

async fn head_plan_reply<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let members = [
        (PLAN_TURN_END_WORD, json!(WORD)),
        (PLAN_REPLY_METHOD, json!(ReplyMethod::Say)),
    ];
    let Some(Finished {
        mut session,
        run_id,
        plan,
    }) = finished_run(case, 2, members).await?
    else {
        return Ok(no_plan());
    };
    check_plan_reply(&session.route, &plan, "after the first run").await?;
    let first = check_read(&session, STAMP, |_| json!(WORD)).await?;

    // Change only what the plan says about replies, not its system text or tools.
    let changed = with_members(
        plan.clone(),
        [
            (PLAN_TURN_END_WORD, json!(OTHER_WORD)),
            (PLAN_REPLY_METHOD, json!(ReplyMethod::Text)),
        ],
    );
    let generation = baseline(&session.route).await?.accepted_generation + 1;
    let answer: RefreshReply = decode(
        "session.refresh",
        expect_ok(
            "session.refresh",
            refresh(&session.route, &changed, rungs::IMMEDIATELY, generation).await?,
        )?,
    )?;
    if answer.accepted_generation != generation {
        return Err(format!(
            "refresh did not accept generation {generation}: {answer:?}"
        ));
    }
    // Whether an idle session may apply the plan now is for other cases to
    // check. This one asks only that the head follows the plan in force.
    if baseline(&session.route).await?.applied_generation == generation {
        check_plan_reply(&session.route, &changed, "after the refresh applied").await?;
    } else {
        check_plan_reply(&session.route, &plan, "while the refresh is pending").await?;
    }

    run_once(case, &mut session, Some(&run_id)).await?;
    if baseline(&session.route).await?.applied_generation != generation {
        return Err(format!(
            "the next run did not apply the accepted generation {generation}"
        ));
    }
    check_plan_reply(&session.route, &changed, "after the next run").await?;
    let replies = check_read(&session, STAMP, |mid| {
        json!(if first.iter().any(|earlier| earlier == mid) {
            WORD
        } else {
            OTHER_WORD
        })
    })
    .await?;
    if !replies.starts_with(&first) || replies.len() == first.len() {
        return Err("the next run did not add its reply after the first one".into());
    }
    Ok(Ending::Passed)
}
