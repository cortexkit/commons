//! Initial host-history intake, observed while the adapter holds its progress.

use cortexkit_role_llm_runner::{
    capabilities,
    history::HistoryPage,
    live::event_types,
    ops,
    read::{ReadMessage, ReadRequest},
    subscribe::{kinds, SubscribeEvent, SubscribeFrom, SubscribeRequest, HISTORY_INTAKE_ENDED},
    PROVIDES,
};
use serde_json::{json, Map};

use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_ok, head, read, read_all, wait_run_end},
    route::SubscribeOutcome,
    send_helpers::send,
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
    Capability, RunnerRoute,
};

async fn snapshot<R: RunnerRoute>(
    route: &R,
    version: u64,
    history: bool,
) -> Result<Vec<ReadMessage>, String> {
    let (pages, messages) = read_all(route).await?;
    if pages.iter().any(|page| page.history_version != version)
        || head(route).await?.history_version != version
    {
        return Err("history_version changed during append-only history intake".into());
    }
    if history {
        let mut params = json!({"from_ordinal":1,"limit":100});
        let mut entries = Vec::new();
        for _ in 0..64 {
            let page: HistoryPage = decode(
                "intake history",
                expect_ok(
                    "intake history",
                    call(route, ops::SESSION_HISTORY, params).await?,
                )?,
            )?;
            if page.history_version != version {
                return Err("raw history_version changed during intake".into());
            }
            entries.extend(page.messages);
            if let Some(cursor) = page.newer {
                params = json!({"cursor":cursor});
            } else {
                break;
            }
        }
        if entries.len() != messages.len()
            || entries.iter().zip(&messages).any(|(entry, message)| {
                entry.mid != message.mid
                    || entry.ordinal != message.ordinal
                    || entry.message != message.message
            })
        {
            return Err(
                "raw history does not expose the same growing intake prefix as reads".into(),
            );
        }
    }
    Ok(messages)
}

fn extends(before: &[ReadMessage], after: &[ReadMessage]) -> Result<(), String> {
    if after.len() <= before.len()
        || before
            .iter()
            .zip(after)
            .any(|(a, b)| a.mid != b.mid || a.ordinal != b.ordinal || a.message != b.message)
    {
        return Err("history intake did not grow an append-only prefix".into());
    }
    Ok(())
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let describe = case.checked_describe().await?;
    if !describe.declares(capabilities::HISTORY_INTAKE) {
        return Ok(Ending::Inapplicable(
            "history_intake is not declared".into(),
        ));
    }
    let check_event = name == "history_intake_ended_event";
    let serves = |op: &str| {
        describe
            .major(PROVIDES)
            .is_some_and(|major| major.ops.iter().any(|served| served == op))
    };
    if check_event {
        if !serves(ops::SESSION_SUBSCRIBE) {
            return Ok(Ending::Inapplicable(
                "history intake completion needs session.subscribe".into(),
            ));
        }
        if case.subject.history_intake_predates_ended_event() {
            return Ok(Ending::Inapplicable(
                "adapter reports a runner from before 0.10.95".into(),
            ));
        }
    } else if ![
        Capability::TranscriptReads,
        Capability::Queue,
        Capability::RunOps,
    ]
    .iter()
    .all(|need| case.declared.contains(need))
    {
        return Ok(Ending::Inapplicable(
            "history intake fixture requires transcript_reads, queue and run_ops".into(),
        ));
    }
    let mut session = case
        .open(
            name,
            Script {
                turns: vec![ScriptedTurn::new(vec![ScriptedPart::Text(
                    "intake answer".into(),
                )])],
            },
        )
        .await?;
    let texts: Vec<String> = (0..3).map(|_| case.mint.next("imported-history")).collect();
    if !case
        .subject
        .begin_history_intake(&session.name, &texts)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no history-intake fixture".into(),
        ));
    }
    let first_head = head(&session.route).await?;
    if first_head.history_intake.as_deref() != Some("running") {
        return Err("history_intake is missing while the seeded intake is running".into());
    }
    if check_event {
        return ended_event(
            case.subject,
            &session.name,
            &session.route,
            describe.declares(capabilities::LIVE_EVENTS),
            serves(ops::SESSION_READ),
        )
        .await;
    }
    let history = case.declared.contains(&Capability::HostHistory);
    let first = snapshot(&session.route, first_head.history_version, history).await?;
    if !serde_json::to_string(&first).unwrap().contains(&texts[0]) {
        return Err("initial intake prefix omits its seeded entry".into());
    }
    let prompt = case.mint.next("queued-during-intake");
    let receipt = if name == "history_intake_send_waits_for_history" {
        let receipt = send(case, &mut session, None, &prompt, &Map::new()).await?;
        if case
            .subject
            .model_invocations(&session.name)
            .await
            .map_err(|e| e.to_string())?
            != 0
        {
            return Err("send started a model request before imported history was complete".into());
        }
        Some(receipt)
    } else {
        None
    };
    if !case
        .subject
        .advance_history_intake(&session.name)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err("intake fixture cannot advance after beginning".into());
    }
    let next_head = head(&session.route).await?;
    if next_head.history_intake.as_deref() != Some("running") {
        return Err("history_intake was dropped before the whole import was stored".into());
    }
    let next = snapshot(&session.route, first_head.history_version, history).await?;
    extends(&first, &next)?;
    if !serde_json::to_string(&next).unwrap().contains(&texts[1]) {
        return Err("advanced intake prefix omits its next seeded entry".into());
    }
    if receipt.is_some()
        && case
            .subject
            .model_invocations(&session.name)
            .await
            .map_err(|e| e.to_string())?
            != 0
    {
        return Err("queued run started while intake was still running".into());
    }
    if !case
        .subject
        .finish_history_intake(&session.name)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err("intake fixture cannot finish after beginning".into());
    }
    if let Some(receipt) = receipt {
        wait_run_end(case.subject, &session.route, case.declared, None, &receipt).await?;
        let requests = case
            .subject
            .model_requests(&session.name)
            .await
            .map_err(|e| e.to_string())?;
        let rendered = requests
            .first()
            .ok_or("queued send never reached the model after intake")?
            .rendered
            .join("\n");
        let mut offset = 0;
        for text in texts.iter().chain(std::iter::once(&prompt)) {
            let position = rendered[offset..]
                .find(text)
                .ok_or("queued run did not receive all imported history before its user turn")?;
            offset += position + text.len();
        }
    }
    if head(&session.route).await?.history_intake.is_some() {
        return Err("history_intake remained present after the import completed".into());
    }
    let complete = snapshot(&session.route, first_head.history_version, history).await?;
    extends(&next, &complete)?;
    if !serde_json::to_string(&complete)
        .unwrap()
        .contains(&texts[2])
    {
        return Err("completed intake omits its final seeded entry".into());
    }
    Ok(Ending::Passed)
}

async fn replay<R: RunnerRoute>(
    route: &R,
    from: SubscribeFrom,
) -> Result<Vec<SubscribeEvent>, String> {
    let params =
        serde_json::to_value(SubscribeRequest::new(from)).expect("subscribe request serializes");
    match route
        .subscribe(params)
        .await
        .map_err(|error| error.message)?
    {
        SubscribeOutcome::Refused(error) => {
            Err(format!("intake subscription was refused: {error:?}"))
        }
        SubscribeOutcome::Events(events) => events
            .into_iter()
            .map(|event| decode("intake event", event))
            .collect(),
    }
}

fn is_completion(event: &SubscribeEvent) -> bool {
    event
        .body
        .get("runner_event")
        .and_then(|value| value.as_str())
        == Some(HISTORY_INTAKE_ENDED)
}

async fn ended_event<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    session: &str,
    route: &S::Route,
    typed: bool,
    reads: bool,
) -> Result<Ending, String> {
    if !subject
        .advance_history_intake(session)
        .await
        .map_err(|error| error.to_string())?
    {
        return Err("intake fixture cannot advance after beginning".into());
    }
    let prefix = replay(route, SubscribeFrom::Start).await?;
    if prefix.iter().any(is_completion) {
        return Err("history_intake_ended appeared while the final import was still held".into());
    }
    let cursor = prefix
        .into_iter()
        .rev()
        .find(|event| event.kind == kinds::CONTROL)
        .and_then(|event| event.cursor)
        .ok_or("the held import prefix has no durable event cursor")?;
    if !subject
        .finish_history_intake(session)
        .await
        .map_err(|error| error.to_string())?
    {
        return Err("intake fixture cannot finish after beginning".into());
    }
    // At this cursor only the final imported entry is still held. Plain
    // streaming leaves its message control's native members unspecified.
    let events = replay(route, SubscribeFrom::After(cursor)).await?;
    let mut completions = events
        .iter()
        .enumerate()
        .filter(|(_, event)| is_completion(event));
    let (end, event) = completions
        .next()
        .ok_or("no history_intake_ended event was replayed")?;
    if completions.next().is_some() || event.kind != kinds::CONTROL || event.cursor.is_none() {
        return Err(
            "expected exactly one durable history_intake_ended control with a cursor".into(),
        );
    }

    let last_mid = if typed && reads {
        Some(
            read(route, &ReadRequest::tail())
                .await?
                .messages
                .pop()
                .ok_or("the completed intake has no last imported message")?
                .mid,
        )
    } else {
        None
    };
    let durable = |event: &SubscribeEvent| event.kind == kinds::CONTROL && event.cursor.is_some();
    let ordered = if typed {
        events
            .iter()
            .rposition(|event| {
                let Some(payload) = event.body.get("event") else {
                    return false;
                };
                durable(event)
                    && payload["type"] == event_types::MESSAGE_FINISHED
                    && payload["mid"].as_str().is_some_and(|mid| {
                        !mid.is_empty() && last_mid.as_ref().is_none_or(|last| mid == last)
                    })
            })
            .is_some_and(|message| message < end)
    } else {
        events[..end].iter().any(durable)
    };
    if !ordered {
        return Err(
            "history_intake_ended did not follow the final imported message's control".into(),
        );
    }
    let head = expect_ok(
        ops::SESSION_HEAD,
        call(route, ops::SESSION_HEAD, json!({})).await?,
    )?;
    if head.get("history_intake").is_some() {
        return Err(
            "head still carried history_intake after the history_intake_ended event".into(),
        );
    }
    Ok(Ending::Passed)
}
