//! Read the same transcript with and without preferring the seal.

use super::cases::{Case, Ending, Session};
use super::drive::{call, expect_code, expect_error, expect_ok, head, MAX_PAGES};
use super::send_helpers::send_and_wait;
use super::session_outline::two_runs;
use super::{LlmRunnerSubject, RunnerRoute, Script, ScriptedPart, ScriptedTurn};
use cortexkit_role_llm_runner::read::HeadMeta;
use cortexkit_role_llm_runner::sealed::{row_shapes, FreezeRequest, SealedPart};
use cortexkit_role_llm_runner::{capabilities as groups, errors, ops};
use serde_json::{json, Map, Value};

type Check<T> = Result<T, String>;

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let describe = case.checked_describe().await?;
    if !describe.declares(groups::SEALED_FIRST) {
        return Ok(Ending::Inapplicable(
            "runner does not declare sealed_first".into(),
        ));
    }
    let own = &describe
        .sealed_history
        .as_ref()
        .ok_or("sealed_first requires sealed_history")?
        .store;
    let display = describe.declares(groups::HISTORY_DISPLAY);
    let history = display || describe.declares(groups::HOST_HISTORY);
    let (rule, result) = match name {
        "sealed_first_through" => (
            "sealed_first.request / sealed_first.through",
            no_seal(case, display, history).await,
        ),
        "sealed_first_rows_pages" => (
            "sealed_first.rows / sealed_first.pages / sealed_first.version",
            rows_pages(
                case,
                own,
                display,
                history,
                describe.declares(groups::SESSION_OUTLINE),
            )
            .await,
        ),
        "sealed_first_fallback" => ("sealed_first.fallback", fallback(case).await),
        _ => return Err(format!("unknown sealed-first case: {name}")),
    };
    result.map_err(|e| format!("{rule}: {e}"))
}

async fn page<R: RunnerRoute>(route: &R, op: &str, params: Value) -> Check<Value> {
    expect_ok(op, call(route, op, params).await?)
}

fn through(page: &Value, want: u64) -> Check<()> {
    if page["sealed_through"].as_u64() != Some(want) {
        return Err(format!("expected sealed_through {want}, got {page}"));
    }
    Ok(())
}

fn same_pair(page: &Value, head: &HeadMeta) -> Check<()> {
    if page["history_version"].as_u64() != Some(head.history_version)
        || page["incarnation"].as_str() != Some(head.incarnation.as_str())
    {
        return Err(format!(
            "sealed_first.version: page disagrees with the head's history pair: {page}"
        ));
    }
    Ok(())
}

fn shape(page: &Value) -> Option<&str> {
    page.get("row_shape")
        .map(|shape| shape.as_str().unwrap_or("invalid row_shape"))
}

async fn no_seal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    display: bool,
    history: bool,
) -> Check<Ending> {
    let session = two_runs(case, "sealed_first_through").await?;
    let route = &session.route;
    through(&page(route, ops::SESSION_HEAD, json!({})).await?, 0)?;
    let mut reads = vec![(ops::SESSION_READ, json!({"from_ordinal":1}))];
    if history {
        reads.push((ops::SESSION_HISTORY, json!({})));
    }
    if display {
        reads.push((ops::SESSION_HISTORY, json!({"form":"display"})));
    }
    for (op, params) in reads {
        let plain = page(route, op, params.clone()).await?;
        if plain.get("sealed_through").is_some() {
            return Err(format!("{op} without sealed_first carries sealed_through"));
        }
        for extra in [false, true] {
            let mut first = params.clone();
            first["sealed_first"] = json!(true);
            if extra {
                first["include_sealed"] = json!(true);
            }
            let first = page(route, op, first).await?;
            through(&first, 0)?;
            if messages(&first)? != messages(&plain)?
                || shape(&first) != shape(&plain)
                || first["incarnation"] != plain["incarnation"]
                || first["history_version"] != plain["history_version"]
                || first["next_from_ordinal"] != plain["next_from_ordinal"]
                || ["older", "newer"]
                    .into_iter()
                    .any(|field| first.get(field).is_some() != plain.get(field).is_some())
            {
                return Err(format!(
                    "{op} changed a page of unsealed rows: {plain} -> {first}"
                ));
            }
        }
    }
    Ok(Ending::Passed)
}

async fn seal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Check<Option<Vec<SealedPart>>> {
    if !case
        .checked_describe()
        .await?
        .declares(groups::HARNESS_MOVE)
    {
        return Ok(None);
    }
    let Some(to) = case
        .subject
        .prepare_sealed_move(case.handle.inner(), &session.name)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let move_id = case.mint.next("sealed-first-move");
    let mut request = FreezeRequest::new(&move_id, case.mint.next("freeze"));
    request.sealed = Some(to);
    let frozen = super::sealed_formats::freeze(case, &session.route, &request).await;
    let aborted = page(
        &session.route,
        ops::HARNESS_MOVE_ABORT,
        json!({"move_id":move_id,"request_key":case.mint.next("abort")}),
    )
    .await;
    let parts = frozen?.parts;
    aborted?;
    cortexkit_role_llm_runner::sealed::check_parts(&parts)
        .map_err(|e| format!("bad fixture seal: {e}"))?;
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(parts))
}

fn gap() -> Ending {
    Ending::Inapplicable(
        "adapter could not arrange a nonempty seal with prepare_sealed_move".into(),
    )
}

fn messages(page: &Value) -> Check<&[Value]> {
    page["messages"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("page has no messages: {page}"))
}

async fn mixed_chat<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Check<Session<S::Route>> {
    let tool = case.mint.call(&case.mint.next("sealed-call"));
    let mut session = case
        .open(
            "display-sealed-first",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool)]),
                    ScriptedTurn::new(vec![case.mint.text("sealed-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("open-answer").0]),
                ],
            },
        )
        .await?;
    send_and_wait(
        case,
        &mut session,
        None,
        "A tool call in the older turn",
        &Map::new(),
    )
    .await?;
    send_and_wait(
        case,
        &mut session,
        None,
        "A separate, newer turn",
        &Map::new(),
    )
    .await?;
    Ok(session)
}

fn ordinal(row: &Value) -> Check<u64> {
    row["ordinal"]
        .as_u64()
        .ok_or_else(|| format!("missing ordinal: {row}"))
}

fn display_content(page: &Value) -> Check<Vec<Value>> {
    Ok(messages(page)?
        .iter()
        .map(|message| {
            let row = &message["row"];
            let parts: Vec<_> = row["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| match part["type"].as_str() {
                    Some("text") => Some(json!(["text", part["text"]])),
                    Some("tool_call") => Some(json!(["tool_call", part["tool_call_id"]])),
                    Some("tool_result") => Some(json!([
                        "tool_result",
                        part["tool_call_id"],
                        part["content"]
                    ])),
                    _ => None,
                })
                .collect();
            json!([
                message["ordinal"],
                message["mid"],
                row["role"],
                row["text"],
                parts
            ])
        })
        .collect())
}

fn call_ids(row: &Value) -> Vec<(&Value, &Value)> {
    row["tool_times"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|call| (&call["tool_call_id"], &call["call_key"]))
        .collect()
}

fn words_and_calls(message: &Value) -> Option<(Vec<&str>, Vec<&str>)> {
    if let Some(text) = message["content"].as_str() {
        return Some((vec![text], Vec::new()));
    }
    let parts = message["content"]
        .as_array()
        .or_else(|| message["parts"].as_array())?;
    let mut words = Vec::new();
    let mut calls = Vec::new();
    for part in parts {
        match part["type"].as_str() {
            Some("text") => words.push(part["text"].as_str()?),
            Some("tool_use") => calls.push(part["id"].as_str()?),
            Some("tool_call") => calls.push(
                part["tool_call_id"]
                    .as_str()
                    .or_else(|| part["id"].as_str())?,
            ),
            Some("tool_result") => calls.push(
                part["tool_call_id"]
                    .as_str()
                    .or_else(|| part["tool_use_id"].as_str())?,
            ),
            _ => {}
        }
    }
    (!parts.is_empty() && (!words.is_empty() || !calls.is_empty())).then_some((words, calls))
}

async fn rows_pages<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    own: &str,
    display: bool,
    history: bool,
    exact: bool,
) -> Check<Ending> {
    let session = mixed_chat(case).await?;
    let route = &session.route;
    let before = head(route).await?;
    let ordinary_params = json!({"from_ordinal":1,"include_sealed":true});
    let ordinary_before = page(route, ops::SESSION_READ, ordinary_params.clone()).await?;
    let (_, raw) = super::read_display_facts::read_values(route, false).await?;
    let ordinary_display = if display {
        Some(
            page(
                route,
                ops::SESSION_HISTORY,
                json!({"from_ordinal":1,"form":"display"}),
            )
            .await?,
        )
    } else {
        None
    };
    let Some(parts) = seal(case, &session).await? else {
        return Ok(gap());
    };
    let border = parts.last().expect("seal is nonempty").through.ordinal;
    let last = before.last_ordinal.ok_or("fixture has no transcript")?;
    if border >= last {
        return Ok(Ending::Inapplicable(
            "prepare_sealed_move left no ordinary tail for a mixed transcript".into(),
        ));
    }
    let state = head(route).await?;
    if state.sealed_through != Some(border) {
        return Err(format!(
            "sealed_first.through: head did not report border {border}: {state:?}"
        ));
    }
    let ordinary_after = page(route, ops::SESSION_READ, ordinary_params).await?;
    if ordinary_after.get("sealed_through").is_some() {
        return Err("sealed_first.request: ordinary read reported sealed_through".into());
    }
    same_pair(&ordinary_after, &state)?;
    let unchanged = shape(&ordinary_after) == shape(&ordinary_before)
        && messages(&ordinary_after)? == messages(&ordinary_before)?;
    if unchanged
        && (before.history_version, &before.incarnation)
            != (state.history_version, &state.incarnation)
    {
        return Err("sealed_first.version: sealing alone changed the history pair on unchanged ordinary rows".into());
    }
    let closed = |ordinal| {
        parts.iter().any(|part| {
            (part.first..=part.through.ordinal).contains(&ordinal)
                && !(own == row_shapes::BROCA && part.store == own)
        })
    };
    let mut from = 1;
    let mut expected = raw.iter();
    for _ in 0..MAX_PAGES {
        let first = page(
            route,
            ops::SESSION_READ,
            json!({"from_ordinal":from,"sealed_first":true}),
        )
        .await?;
        through(&first, border)?;
        same_pair(&first, &state)?;
        let rows = messages(&first)?;
        if rows.is_empty() {
            return Err(format!("no rows from ordinal {from} before end {last}"));
        }
        for row in rows {
            let ordinal = ordinal(row)?;
            let old = expected
                .next()
                .ok_or("more sealed-first rows than ordinary reads")?;
            if row["ordinal"] != old["ordinal"]
                || row["mid"] != old["mid"]
                || (old.get("tool_times").is_some() && call_ids(row) != call_ids(old))
            {
                return Err(format!(
                    "message ID, call IDs or number changed: {old} -> {row}"
                ));
            }
            let want_shape = closed(ordinal).then_some(row_shapes::BROCA);
            if shape(&first) != want_shape {
                return Err(format!("ordinal {ordinal} expected row_shape {want_shape:?}; only a native part read by its own native store may keep its own shape: {first}"));
            }
            if let Some(expected) = words_and_calls(&old["message"]) {
                if words_and_calls(&row["message"]).as_ref() != Some(&expected) {
                    return Err(format!("sealed_first.version: words or tool call IDs changed at ordinal {ordinal}: {old} -> {row}"));
                }
            }
            if want_shape.is_some()
                && row["part_keys"].as_array().is_some_and(|keys| {
                    keys.iter().enumerate().any(|(index, key)| {
                        key.as_str() != Some(&format!("m{}#{index}", ordinal - 1))
                    })
                })
            {
                return Err(format!(
                    "sealed_history.part_ids: closed row uses noncanonical part keys: {row}"
                ));
            }
        }
        let last = ordinal(rows.last().expect("nonempty page"))?;
        match first["next_from_ordinal"].as_u64() {
            Some(next) if next > last => from = next,
            None if expected.len() == 0 => break,
            _ => return Err(format!("wrong raw continuation after {last}: {first}")),
        }
    }
    if expected.len() != 0 {
        return Err("sealed-first raw walk did not finish".into());
    }
    let lo = ordinal(raw.first().ok_or("fixture has no raw rows")?)?;
    if history {
        for from in [lo, last] {
            let raw = page(
                route,
                ops::SESSION_HISTORY,
                json!({"from_ordinal":from,"sealed_first":true}),
            )
            .await?;
            through(&raw, border)?;
            same_pair(&raw, &state)?;
            if messages(&raw)?.first().map(|row| row["ordinal"].as_u64()) != Some(Some(from)) {
                return Err(format!(
                    "raw history skipped requested ordinal {from}: {raw}"
                ));
            }
            for row in messages(&raw)? {
                if shape(&raw) != closed(ordinal(row)?).then_some(row_shapes::BROCA) {
                    return Err(format!(
                        "raw history crossed a row shape or used the wrong shape: {raw}"
                    ));
                }
            }
        }
    }
    if exact {
        let lo = raw
            .iter()
            .filter_map(|row| row["ordinal"].as_u64())
            .find(|n| closed(*n))
            .unwrap_or(lo);
        let exact = page(
            route,
            ops::SESSION_READ,
            json!({"ordinals":[lo,last],"sealed_first":true}),
        )
        .await?;
        through(&exact, border)?;
        same_pair(&exact, &state)?;
        let actual = messages(&exact)?
            .iter()
            .map(ordinal)
            .collect::<Check<Vec<_>>>()?;
        let (want, next) = if closed(lo) {
            (vec![lo], Some(last))
        } else {
            (vec![lo, last], None)
        };
        if actual != want
            || exact["next_ordinal"].as_u64() != next
            || exact.get("next_from_ordinal").is_some()
        {
            return Err(format!("session_outline.ordinals: exact sealed-first read returned the wrong prefix or next_ordinal: {exact}"));
        }
    }
    if let Some(ordinary) = ordinary_display {
        let first = page(
            route,
            ops::SESSION_HISTORY,
            json!({"from_ordinal":1,"form":"display","sealed_first":true}),
        )
        .await?;
        through(&first, border)?;
        same_pair(&first, &state)?;
        if first.get("row_shape").is_some()
            || display_content(&first)? != display_content(&ordinary)?
            || !messages(&first)?.iter().any(|row| {
                row["ordinal"]
                    .as_u64()
                    .is_some_and(|ordinal| ordinal > border)
            })
        {
            return Err(format!(
                "display page did not cross the seal with its original rows: {ordinary} -> {first}"
            ));
        }
    } else {
        return Ok(Ending::PassedWithInapplicableRule(
            "sealed_first.pages: runner does not declare display history".into(),
        ));
    }
    if !exact {
        return Ok(Ending::PassedWithInapplicableRule(
            "sealed_first.pages: exact read at the shape boundary needs session_outline".into(),
        ));
    }
    if !unchanged && own != row_shapes::BROCA {
        return Ok(Ending::PassedWithInapplicableRule(
            "sealed_first.rows: fixture did not retain the same ordinary hosted rows after sealing"
                .into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn fallback<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>) -> Check<Ending> {
    let mut missing = Vec::new();
    for keep in [true, false] {
        let session = two_runs(case, "sealed_first_fallback").await?;
        let route = &session.route;
        let original = page(
            route,
            ops::SESSION_READ,
            json!({"from_ordinal":1, "limit":1}),
        )
        .await?;
        let Some(parts) = seal(case, &session).await? else {
            return Ok(gap());
        };
        let part = &parts[0];
        if !case
            .subject
            .damage_sealed_part(case.handle.inner(), &session.name, part, keep)
            .await
            .map_err(|e| e.to_string())?
        {
            missing.push(if keep {
                "with independent own rows"
            } else {
                "without own rows"
            });
            continue;
        }
        let reply = call(
            route,
            ops::SESSION_READ,
            json!({"from_ordinal":part.first,"limit":1,"sealed_first":true}),
        )
        .await?;
        if keep {
            let body = expect_ok("fallback to own rows", reply)?;
            through(&body, part.first - 1)?;
            if body.get("row_shape").is_some() || messages(&body)? != messages(&original)? {
                return Err(format!("did not serve the original own row: {body}"));
            }
        } else {
            let error = expect_error("unreadable seal without own rows", reply)?;
            expect_code(
                "unreadable seal without own rows",
                &error,
                errors::SEALED_PART_UNREADABLE,
            )?;
        }
    }
    match missing.len() {
        0 => Ok(Ending::Passed),
        2 => Ok(Ending::Inapplicable(
            "damage_sealed_part supports neither fallback setup".into(),
        )),
        _ => Ok(Ending::PassedWithInapplicableRule(format!(
            "damage_sealed_part cannot make the part unreadable {}",
            missing[0]
        ))),
    }
}
