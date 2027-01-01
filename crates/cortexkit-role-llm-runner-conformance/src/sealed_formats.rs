//! A runner names the formats of its sealed parts before a move (contract
//! §9.31.1, `sealed_history.formats`).

use std::collections::{BTreeMap, BTreeSet};

use cortexkit_role_llm_runner::{
    capabilities as groups, ops,
    sealed::{
        check_formats, check_parts, Formats, FreezeAnswer, FreezeRequest, FreezeSealedAnswer,
    },
};
use serde_json::{json, Map};

use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_ok, head, MAX_POLLS},
    route::RunnerRoute,
    send_helpers::send_and_wait,
    subject::{LlmRunnerSubject, Script, ScriptedTurn},
};

pub const DESCRIBE: &str = "sealed_history_formats_cover_reads";
pub const MOVE: &str = "sealed_history_head_and_freeze_formats_agree";
pub const CASES: &[&str] = &[DESCRIBE, MOVE];

pub async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    // This also refuses a `formats` that doesn't cover `reads` exactly.
    let describe = case.checked_describe().await?;
    if !describe.declares(groups::SEALED_HISTORY) {
        return Ok(Ending::Inapplicable(
            "runner does not declare sealed_history".into(),
        ));
    }
    let member = describe
        .sealed_history
        .as_ref()
        .ok_or("check_describe accepted sealed_history without its member")?;
    if name == DESCRIBE {
        return match &member.formats {
            Some(_) => Ok(Ending::Passed),
            None => Err(
                "role.describe.sealed_history has no formats, so nobody can offer this runner for a move with sealed parts".into(),
            ),
        };
    }
    if !describe.declares(groups::HARNESS_MOVE) {
        return Ok(Ending::Inapplicable(
            "runner does not declare harness_move".into(),
        ));
    }
    let script = Script {
        turns: vec![ScriptedTurn::new(vec![
            case.mint.text("sealed-formats-answer").0,
        ])],
    };
    let mut session = case.open("sealed-formats", script).await?;
    send_and_wait(
        case,
        &mut session,
        None,
        "a chat that will move",
        &Map::new(),
    )
    .await?;
    let Some(sealed) = case
        .subject
        .prepare_sealed_move(case.handle.inner(), &session.name)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(Ending::Inapplicable(
            "adapter prepares no chat for a sealed move (prepare_sealed_move)".into(),
        ));
    };
    let named = head(&session.route)
        .await?
        .sealed_formats
        .ok_or("session.head has no sealed_formats for a chat that the runner can seal")?;

    let move_id = case.mint.next("move");
    let mut request = FreezeRequest::new(&move_id, case.mint.next("freeze"));
    request.sealed = Some(sealed);
    let frozen = freeze(case, &session.route, &request).await;
    // Abort the move also when the freeze failed. Otherwise the session would
    // keep refusing sends for a move that nobody finishes.
    let aborted = call(
        &session.route,
        ops::HARNESS_MOVE_ABORT,
        json!({"move_id": move_id, "request_key": case.mint.next("abort")}),
    )
    .await
    .and_then(|reply| expect_ok("harness_move.abort", reply));
    let frozen = frozen?;
    aborted?;
    agree(&member.store, &named, &frozen)?;
    Ok(Ending::Passed)
}

pub(crate) async fn freeze<S>(
    case: &Case<'_, S>,
    route: &S::Route,
    request: &FreezeRequest,
) -> Result<FreezeSealedAnswer, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    for _ in 0..MAX_POLLS {
        let answer: FreezeAnswer = decode(
            "harness_move.freeze",
            expect_ok(
                "harness_move.freeze",
                call(route, ops::HARNESS_MOVE_FREEZE, json!(request)).await?,
            )?,
        )?;
        if answer.idle {
            return answer.sealed.ok_or_else(|| {
                "the idle freeze of a chat that can be sealed has no sealed".into()
            });
        }
        case.subject.pause().await;
    }
    Err(format!(
        "harness_move.freeze wasn't idle within {MAX_POLLS} polls"
    ))
}

/// Nothing changed the runner between the two answers, so they name the same
/// formats. The order of the names means nothing.
fn agree(own: &str, named: &Formats, frozen: &FreezeSealedAnswer) -> Result<(), String> {
    let again = frozen
        .formats
        .as_ref()
        .ok_or("harness_move.freeze answered sealed without formats")?;
    check_formats(again).map_err(|e| format!("harness_move.freeze sealed: {e}"))?;
    check_parts(&frozen.parts).map_err(|e| format!("harness_move.freeze: {e}"))?;
    for store in frozen
        .parts
        .iter()
        .map(|part| part.store.as_str())
        .chain([own])
    {
        if !again.contains_key(store) {
            return Err(format!(
                "harness_move.freeze sealed.formats has no list for the store {store:?}"
            ));
        }
    }
    let sets = |formats: &Formats| -> BTreeMap<String, BTreeSet<String>> {
        formats
            .iter()
            .map(|(store, names)| (store.clone(), names.iter().cloned().collect()))
            .collect()
    };
    if sets(named) != sets(again) {
        return Err(format!(
            "session.head names the formats {named:?}, and harness_move.freeze {again:?}"
        ));
    }
    Ok(())
}
