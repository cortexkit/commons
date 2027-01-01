//! Compare the facts-only read with the same runner's ordinary transcript.

use super::cases::{Case, Ending, Session};
use super::drive::{
    call, decode, expect_code, expect_error, expect_ok, head, wait_run_end, wait_send_run,
    MAX_PAGES,
};
use super::read_display_facts::read_values;
use super::send_helpers::{params, send, send_and_wait};
use super::{
    Capability, LlmRunnerSubject, RunnerRoute, Script, ScriptedPart, ScriptedToolOutcome,
    ScriptedTurn,
};
use cortexkit_role_llm_runner::delivery_order::{DeliveryOrder, Mode};
use cortexkit_role_llm_runner::display::{DisplayEntry, DisplayPage, DisplayPart};
use cortexkit_role_llm_runner::outline::{
    self, CallEnd, Covered, Entry, Fact, OutlinePage, OutlineRequest,
};
use cortexkit_role_llm_runner::read::{ReadMessage, ReadRequest};
use cortexkit_role_llm_runner::send::SendReply;
use cortexkit_role_llm_runner::{capabilities as groups, errors, ops};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

type Check<T> = Result<T, String>;
pub(crate) const RESTART: &str = "session_outline_restart";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if !case
        .checked_describe()
        .await?
        .declares(groups::SESSION_OUTLINE)
    {
        return Ok(Ending::Inapplicable(
            "runner does not declare session_outline".into(),
        ));
    }
    let rule = match name {
        "session_outline_message" => "session_outline.message",
        "session_outline_page" => "session_outline.page / session_outline.early_end",
        "session_outline_select_stretches" => "session_outline.select / session_outline.stretches",
        "session_outline_request" => "session_outline.request",
        "session_outline_ordinals" => "session_outline.ordinals",
        "session_outline_stability" => "session_outline.stability",
        _ => return Err(format!("unknown outline case: {name}")),
    };
    compare(case, name)
        .await
        .map_err(|e| format!("{rule}: {e}"))
}

pub(crate) async fn two_runs<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Session<S::Route>> {
    let mut session = case
        .open(
            name,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("outline-first").0]),
                    ScriptedTurn::new(vec![case.mint.text("outline-second").0]),
                ],
            },
        )
        .await?;
    send_and_wait(
        case,
        &mut session,
        None,
        "A person's first question: café?",
        &Map::new(),
    )
    .await?;
    send_and_wait(
        case,
        &mut session,
        None,
        "And a second question.",
        &Map::new(),
    )
    .await?;
    Ok(session)
}

async fn compare<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if name == "session_outline_stability" {
        return stability(case).await;
    }
    let session = two_runs(case, name).await?;
    let route = &session.route;
    match name {
        "session_outline_message" => {
            let snapshot = Snapshot::read(route).await?;
            let pages = walk(route, &snapshot, OutlineRequest::newest(), false).await?;
            snapshot.check_whole(&OutlineRequest::newest(), pages)?;
            return rich_messages(case).await;
        }
        "session_outline_page" => {
            let snapshot = Snapshot::read(route).await?;
            for forward in [true, false] {
                let request = OutlineRequest::newest().with_limit(1);
                let entries = walk(route, &snapshot, request, forward).await?;
                snapshot.check_whole(&OutlineRequest::newest(), entries)?;
            }
            let empty =
                outline_page(route, &OutlineRequest::before_ordinal(snapshot.bounds.from)).await?;
            if empty.covered.is_some() || !empty.entries.is_empty() || empty.older || empty.newer {
                return Err(format!(
                    "before the first ordinal did not return an empty page: {empty:?}"
                ));
            }
        }
        "session_outline_select_stretches" => select(route, &Snapshot::read(route).await?).await?,
        "session_outline_request" => return request(case, &session).await,
        "session_outline_ordinals" => ordinals(route).await?,
        _ => return Err(format!("unknown outline case: {name}")),
    }
    Ok(Ending::Passed)
}

async fn response<R: RunnerRoute>(route: &R, op: &str, params: Value) -> Check<Value> {
    expect_ok(op, call(route, op, params).await?)
}

async fn history<R: RunnerRoute>(route: &R, params: Value) -> Check<DisplayPage> {
    decode(
        "session.history (display)",
        response(route, ops::SESSION_HISTORY, params).await?,
    )
}

async fn display_rows<R: RunnerRoute>(route: &R) -> Check<Vec<DisplayEntry>> {
    let mut request = json!({"form":"display"});
    let mut pages = Vec::new();
    for _ in 0..MAX_PAGES {
        let page = history(route, request).await?;
        pages.push(page.messages);
        let Some(cursor) = page.older else {
            return Ok(pages.into_iter().rev().flatten().collect());
        };
        request = json!({"form":"display", "cursor":cursor});
    }
    Err("display history did not finish".into())
}

struct Snapshot {
    bounds: Covered,
    facts: Vec<Fact>,
    version: u64,
    incarnation: String,
}

impl Snapshot {
    async fn read<R: RunnerRoute>(route: &R) -> Check<Self> {
        let state = head(route).await?;
        let (version, raw) = read_values(route, true).await?;
        let raw: BTreeMap<_, _> = raw
            .into_iter()
            .map(|value| {
                let row: ReadMessage = decode("session.read entry with display facts", value)?;
                Ok(((row.ordinal, row.mid.clone()), row))
            })
            .collect::<Check<_>>()?;
        let display = display_rows(route).await?;
        let mut messages = BTreeMap::new();
        for (index, row) in display.iter().enumerate() {
            let facts = raw.get(&(row.ordinal, row.mid.clone())).ok_or_else(|| {
                format!(
                    "display entry {} ({}) missing from session.read",
                    row.ordinal, row.mid
                )
            })?;
            let message = outline::message(row, facts.into(), |call| {
                // A later tool result belongs to this call only until that id
                // is used by another call. Scan locally; ids can be reused.
                for later in &display[index + 1..] {
                    for part in &later.row.parts {
                        match part {
                            DisplayPart::ToolCall(new) if new.tool_call_id == call.tool_call_id => {
                                return None
                            }
                            DisplayPart::ToolResult(end)
                                if end.tool_call_id == call.tool_call_id =>
                            {
                                return Some(if end.is_error {
                                    CallEnd::Failed
                                } else {
                                    CallEnd::Answered
                                });
                            }
                            _ => {}
                        }
                    }
                }
                None
            });
            if messages.insert(row.ordinal, Fact::from(message)).is_some() {
                return Err(format!(
                    "display history serves ordinal {} twice",
                    row.ordinal
                ));
            }
        }
        let last = state.last_ordinal.ok_or("fixture has no transcript")?;
        if messages.is_empty() || last > 1_000 || version != state.history_version {
            return Err("transcript fixture is empty or changed while collecting facts".into());
        }
        Ok(Self {
            bounds: Covered::new(1, last),
            facts: (1..=last)
                .map(|n| messages.remove(&n).unwrap_or(Fact::Unlisted(n)))
                .collect(),
            version,
            incarnation: state.incarnation,
        })
    }

    fn expected(&self, request: &OutlineRequest, covered: &Covered) -> Check<OutlinePage> {
        let mut facts: Vec<_> = self
            .facts
            .iter()
            .filter(|fact| (covered.from..=covered.through).contains(&fact.ordinal()))
            .cloned()
            .collect();
        if request.from_ordinal.is_none() {
            facts.reverse();
        }
        outline::page(
            facts,
            request,
            Some(self.bounds),
            usize::MAX,
            self.version,
            &self.incarnation,
        )
        .map_err(str::to_owned)
    }

    fn check_whole(&self, request: &OutlineRequest, entries: Vec<Entry>) -> Check<()> {
        let expected = self.expected(request, &self.bounds)?;
        if entries != expected.entries {
            return Err(format!(
                "whole chat differs from ordinary reads:\nexpected {:?}\nactual {entries:?}",
                expected.entries
            ));
        }
        Ok(())
    }
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut cortexkit_role_harness::CrashDriver<'_, S>,
    work_dir: &std::path::Path,
    declared: &std::collections::BTreeSet<Capability>,
    mint: &super::drive::Mint,
) -> Check<Ending> {
    if !subject.supports_session_hold_restart() {
        return Ok(Ending::Inapplicable(
            "session_outline.index: adapter does not support an orderly restart".into(),
        ));
    }
    let root = work_dir.join(RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    if !case
        .checked_describe()
        .await?
        .declares(groups::SESSION_OUTLINE)
    {
        return Ok(Ending::Inapplicable(
            "runner does not declare session_outline".into(),
        ));
    }
    let Session { name, route, .. } = two_runs(&case, RESTART).await?;
    let snapshot = Snapshot::read(&route).await?;
    let request = OutlineRequest::newest();
    let before = walk(&route, &snapshot, request.clone(), false).await?;
    drop(route);
    drop(handle);
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let after = walk(&route, &snapshot, request, false)
        .await
        .map_err(|e| format!("session_outline.index: after restart: {e}"))?;
    if before != after {
        return Err("session_outline.index: facts changed after restart".into());
    }
    Ok(Ending::Passed)
}

async fn rich_messages<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Check<Ending> {
    let describe = case.checked_describe().await?;
    let mut missing = Vec::new();
    let tools = tool_messages(case, &mut missing).await?;
    check_ingredient(
        &tools.route,
        &mut missing,
        "multiple calls on one message",
        |m| m.calls.iter().map(|c| c.count).sum::<u64>() >= 2,
    )
    .await?;
    let snapshot = Snapshot::read(&tools.route).await?;
    let request: OutlineRequest = decode(
        "select request",
        json!({"select":{"any":[{"roles":["user"]}]},"stretches":true}),
    )?;
    snapshot.check_whole(
        &request,
        walk(&tools.route, &snapshot, request.clone().with_limit(1), true).await?,
    )?;
    if describe.declares(groups::TURN_END_STAMP) {
        if let Some(session) = closing_line(case).await? {
            check_ingredient(&session.route, &mut missing, "stamped closing line", |m| {
                m.closing_only
            })
            .await?;
        } else {
            missing.push("stamped closing line (plan fixture)");
        }
    } else {
        missing.push("stamped closing line (turn_end_stamp)");
    }
    if describe.declares(groups::MEDIA_ONLY_SEND) {
        if let Some(s) = picture(case).await? {
            check_ingredient(&s.route, &mut missing, "picture without words", |m| {
                m.files > 0 && m.text_bytes == 0
            })
            .await?;
        } else {
            missing.push("picture without words (attachment_model_fields)");
        }
    } else {
        missing.push("picture without words (media_only_send)");
    }
    let can_send =
        case.subject.plan_sender().is_some() && describe.declares(groups::DELIVERY_ORDER);
    if can_send && describe.declares(groups::MESSAGE_SENDERS) {
        let session = module_messages(case, false).await?;
        check_ingredient(&session.route, &mut missing, "module's own message", |m| {
            m.sender.is_some()
        })
        .await?;
    } else {
        missing.push("module's own message (message_senders and sender fixture)");
    }
    if can_send
        && describe.declares(groups::NOTICES)
        && case.declared.contains(&Capability::HoldToolCalls)
        && Mode::ToolResult.is_declared_by(&describe)
    {
        let session = module_messages(case, true).await?;
        check_ingredient(
            &session.route,
            &mut missing,
            "notice riding on tool result",
            |m| !m.notices.is_empty(),
        )
        .await?;
    } else {
        missing
            .push("notice riding on tool result (notices, tool_result delivery and a held call)");
    }
    if missing.is_empty() {
        Ok(Ending::Passed)
    } else {
        Ok(Ending::PassedWithInapplicableRule(format!(
            "session_outline.message: unchecked ingredients: {}",
            missing.join("; ")
        )))
    }
}

async fn check_ingredient<R: RunnerRoute>(
    route: &R,
    missing: &mut Vec<&'static str>,
    name: &'static str,
    present: impl Fn(&outline::Message) -> bool,
) -> Check<()> {
    let snapshot = Snapshot::read(route).await?;
    if !snapshot
        .facts
        .iter()
        .any(|fact| matches!(fact, Fact::Message(m) if present(m)))
    {
        missing.push(name);
    }
    let request = OutlineRequest::newest();
    snapshot.check_whole(
        &request,
        walk(route, &snapshot, request.clone(), false).await?,
    )?;
    let matches: Vec<_> = snapshot
        .facts
        .iter()
        .filter_map(|fact| match fact {
            Fact::Message(m) if present(m) => Some(m),
            _ => None,
        })
        .collect();
    for m in matches {
        let patterns = [
            m.sender.as_ref().map(|sender| json!({"sender":[sender]})),
            m.calls.first().map(|call| json!({"calls":[call.name]})),
            m.notices
                .first()
                .map(|notice| json!({"notices":[notice.sender]})),
            (m.files > 0).then(|| json!({"files":true,"text":false})),
            m.reply_method
                .map(|method| json!({"reply_methods":[method],"text":false})),
        ];
        for pattern in patterns.into_iter().flatten() {
            let request: OutlineRequest = decode(
                "select request",
                json!({"select":{"any":[pattern]}, "stretches":true}),
            )?;
            snapshot.check_whole(
                &request,
                walk(route, &snapshot, request.clone().with_limit(1), true).await?,
            )?;
        }
    }
    Ok(())
}

async fn tool_messages<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    missing: &mut Vec<&'static str>,
) -> Check<Session<S::Route>> {
    let failed = case.mint.call(&case.mint.next("outline-failed-call"));
    let mut unanswered = case.mint.call(&case.mint.next("outline-unanswered-call"));
    unanswered.hold = case.declared.contains(&Capability::HoldToolCalls)
        && case.declared.contains(&Capability::RunOps);
    let ok = case.mint.call(&case.mint.next("outline-successful-call"));
    let mut session = case
        .open(
            "display-outline-tools",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![
                        ScriptedPart::ToolCall(failed.clone()),
                        ScriptedPart::ToolCall(unanswered.clone()),
                        ScriptedPart::ToolCall(ok),
                    ]),
                    ScriptedTurn::new(vec![case.mint.text("outline-after-tools").0]),
                ],
            },
        )
        .await?;
    let has_failure = case
        .subject
        .set_scripted_tool_outcome(
            &session.name,
            &failed.arguments,
            ScriptedToolOutcome::ProviderError {
                message: "scripted failure".into(),
            },
        )
        .await
        .is_ok();
    if unanswered.hold {
        let sent = send(case, &mut session, None, "Try three tools", &Map::new()).await?;
        case.subject
            .await_tool_call(&unanswered.arguments)
            .await
            .map_err(|e| e.to_string())?;
        let cancelled = async {
            let send_id = session.first.as_ref().map_or("", |first| first.0.as_str());
            let run =
                wait_send_run(case.subject, &session.route, case.declared, send_id, &sent).await?;
            response(&session.route, ops::RUN_CANCEL, json!({"run_id":run})).await
        }
        .await;
        // A cancelled runner may have already dropped the held provider call.
        let _ = case.subject.release_tool_call(&unanswered.arguments).await;
        cancelled?;
        wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
        check_ingredient(&session.route, missing, "unanswered call", |m| {
            m.calls.iter().any(|c| c.unanswered > 0)
        })
        .await?;
    } else {
        send_and_wait(case, &mut session, None, "Try three tools", &Map::new()).await?;
        missing.push("unanswered call (held tool fixture and run.cancel)");
    }
    if has_failure {
        check_ingredient(&session.route, missing, "failed answer", |m| {
            m.calls.iter().any(|c| c.failed > 0)
        })
        .await?;
    } else {
        missing.push("failed answer (set_scripted_tool_outcome)");
    }
    Ok(session)
}

async fn closing_line<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Check<Option<Session<S::Route>>> {
    let mut session = case
        .open(
            "display-outline-closing",
            Script {
                turns: vec![ScriptedTurn::new(vec![ScriptedPart::Text("SENT.".into())])],
            },
        )
        .await?;
    let Some(fields) = case.subject.send_fields_with_plan(
        &session.name,
        true,
        json!({"turn_end_word":"sent", "reply_method":"text"})
            .as_object()
            .expect("plan members"),
    ) else {
        return Ok(None);
    };
    send_and_wait(
        case,
        &mut session,
        Some(&fields),
        "Close this turn",
        &Map::new(),
    )
    .await?;
    Ok(Some(session))
}

async fn picture<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Check<Option<Session<S::Route>>> {
    let mut session = case
        .open(
            "display-outline-picture",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("outline-camera").0]),
                    ScriptedTurn::new(vec![case.mint.text("outline-photo-seen").0]),
                ],
            },
        )
        .await?;
    let Some(fields) = case.subject.attachment_model_fields(&session.name, true) else {
        return Ok(None);
    };
    let before = send_and_wait(
        case,
        &mut session,
        Some(&fields),
        "Open upload session",
        &Map::new(),
    )
    .await?;
    let id = super::attachments::upload(&session.route, &super::attachments::png()).await?;
    let mut params = case.params(&session, "", &case.mint.next("outline-picture"), None);
    params
        .as_object_mut()
        .expect("send params")
        .remove("prompt");
    params["content"] = json!([{"type":"upload", "upload_id":id}]);
    let sent: SendReply = decode(
        "picture-only send",
        response(&session.route, ops::SESSION_SEND, params).await?,
    )?;
    wait_run_end(
        case.subject,
        &session.route,
        case.declared,
        Some(&before),
        &sent,
    )
    .await?;
    Ok(Some(session))
}

async fn module_messages<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    ride: bool,
) -> Check<Session<S::Route>> {
    let mut tool = case.mint.call(&case.mint.next("outline-carrier"));
    tool.hold = true;
    let mut turns = vec![ScriptedTurn::new(vec![
        case.mint.text("outline-module-answer").0,
    ])];
    if ride {
        turns.insert(
            0,
            ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
        );
    }
    let (mut session, module) =
        super::delivery_order::sender_session(case, "display-outline-module", turns, !ride, false)
            .await?;
    let prior = head(&session.route)
        .await?
        .last_run_state
        .map(|last| last.run_id);
    if ride {
        let started = send(
            case,
            &mut session,
            None,
            "Start the carrier tool",
            &Map::new(),
        )
        .await?;
        case.subject
            .await_tool_call(&tool.arguments)
            .await
            .map_err(|e| e.to_string())?;
        let id = case.mint.next("outline-ride-send");
        let order = DeliveryOrder::new(vec![Mode::ToolResult]);
        let sent = response(
            &module,
            ops::SESSION_SEND,
            params(
                case,
                &session,
                None,
                "Notice: déjà prêt",
                &id,
                &order.to_send_members(),
            ),
        )
        .await;
        let staged = if sent.is_ok() {
            case.subject
                .send_staged(&session.name, &id)
                .await
                .map_err(|e| e.to_string())
        } else {
            Ok(())
        };
        let released = case.subject.release_tool_call(&tool.arguments).await;
        sent?;
        staged?;
        released.map_err(|e| e.to_string())?;
        wait_run_end(
            case.subject,
            &session.route,
            case.declared,
            prior.as_deref(),
            &started,
        )
        .await?;
    } else {
        let id = case.mint.next("outline-module-send");
        let order = DeliveryOrder::new(vec![Mode::IdleStart]);
        let reply = response(
            &module,
            ops::SESSION_SEND,
            params(
                case,
                &session,
                None,
                "A module's message",
                &id,
                &order.to_send_members(),
            ),
        )
        .await?;
        let sent: SendReply = decode("module message", reply)?;
        wait_run_end(
            case.subject,
            &session.route,
            case.declared,
            prior.as_deref(),
            &sent,
        )
        .await?;
    }
    Ok(session)
}

async fn outline_page<R: RunnerRoute>(route: &R, request: &OutlineRequest) -> Check<OutlinePage> {
    let body = response(route, ops::SESSION_OUTLINE, json!(request)).await?;
    let page: OutlinePage = decode("session.outline", body)?;
    page.check(request)
        .map_err(|field| format!("invalid page at {field}: {page:?}"))?;
    Ok(page)
}

async fn walk<R: RunnerRoute>(
    route: &R,
    snapshot: &Snapshot,
    mut request: OutlineRequest,
    forward: bool,
) -> Check<Vec<Entry>> {
    if forward {
        request.from_ordinal = Some(snapshot.bounds.from);
    }
    let mut pages = Vec::new();
    for _ in 0..MAX_PAGES {
        let page = outline_page(route, &request).await?;
        let covered = page
            .covered
            .as_ref()
            .ok_or("page failed to advance in nonempty history")?;
        let expected = snapshot.expected(&request, covered)?;
        if page != expected {
            return Err(format!("page differs from ordinary reads for {request:?}:\nexpected {expected:?}\nactual {page:?}"));
        }
        if pages.is_empty()
            && if forward {
                covered.from != snapshot.bounds.from
            } else {
                covered.through != snapshot.bounds.through
            }
        {
            return Err(format!(
                "first page began away from the requested end: {page:?}"
            ));
        }
        pages.push(page.entries);
        if forward && page.newer {
            request.from_ordinal = covered.through.checked_add(1);
        } else if !forward && page.older {
            request.before_ordinal = Some(covered.from);
        } else {
            if !forward {
                pages.reverse();
            }
            return Ok(join_stretches(pages.into_iter().flatten()));
        }
    }
    Err("outline walk did not finish".into())
}

fn join_stretches(entries: impl IntoIterator<Item = Entry>) -> Vec<Entry> {
    let mut joined = Vec::new();
    for entry in entries {
        match (joined.last_mut(), entry) {
            (Some(Entry::Stretch(previous)), Entry::Stretch(next)) => {
                *previous = previous.clone().join(next);
            }
            (_, entry) => joined.push(entry),
        }
    }
    joined
}

async fn select<R: RunnerRoute>(route: &R, snapshot: &Snapshot) -> Check<()> {
    for pattern in [
        json!({"roles":["user"]}),
        json!({"sender":"none"}),
        json!({"sender":"any"}),
        json!({"sender":["no-such-module"]}),
        json!({"notice":true}),
        json!({"notice":false}),
        json!({"files":true}),
        json!({"files":false}),
        json!({"text":true}),
        json!({"text":false}),
        json!({"reply_methods":["text"]}),
        json!({"reply_methods":["say"]}),
        json!({"reply_methods":["none"]}),
        json!({"calls":["no-such-tool"]}),
        json!({"notices":"any"}),
        json!({"notices":["no-such-module"]}),
        json!({"roles":["user"],"text":false}),
    ] {
        let request: OutlineRequest = decode(
            "select request",
            json!({
                "select": {"any":[pattern, {"roles":["system"]}]}, "stretches": true,
            }),
        )?;
        for forward in [true, false] {
            let entries = walk(route, snapshot, request.clone().with_limit(1), forward).await?;
            snapshot.check_whole(&request, entries)?;
        }
    }
    Ok(())
}

async fn refuse<R: RunnerRoute>(
    route: &R,
    op: &str,
    params: Value,
    code: &str,
    field: Option<&str>,
) -> Check<()> {
    let what = format!("{op} {params}");
    let error = expect_error(&what, call(route, op, params).await?)?;
    expect_code(&what, &error, code)?;
    if let Some(field) = field {
        if error.detail.as_ref().and_then(|d| d["field"].as_str()) != Some(field) {
            return Err(format!(
                "{what}: expected detail.field {field}, got {:?}",
                error.detail
            ));
        }
    }
    Ok(())
}

async fn request<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Check<Ending> {
    let route = &session.route;
    let last = head(route)
        .await?
        .last_ordinal
        .ok_or("fixture has no transcript")?;
    for (params, field) in [
        (
            json!({"from_ordinal":1,"before_ordinal":last}),
            "before_ordinal",
        ),
        (json!({"select":{"any":[{}]}}), "select"),
        (json!({"select":{"any":[]}}), "select"),
        (
            json!({"select":{"any":vec![json!({"text":true});17]}}),
            "select",
        ),
        (json!({"limit":0}), "limit"),
        (json!({"limit":1001}), "limit"),
        (json!({"stretch":true}), "stretch"),
    ] {
        refuse(
            route,
            ops::SESSION_OUTLINE,
            params,
            errors::INVALID_PARAMS,
            Some(field),
        )
        .await?;
    }
    refuse(
        route,
        ops::SESSION_OUTLINE,
        json!({"from_ordinal":last + 1}),
        errors::UNKNOWN_ORDINAL,
        None,
    )
    .await?;
    let known = outline_page(route, &OutlineRequest::from_ordinal(last)).await?;
    if known.covered.as_ref().map(|covered| covered.from) != Some(last) {
        return Err(format!(
            "fixture ordinal {last} was not served before reverting"
        ));
    }
    if !case
        .subject
        .rewind_session_usage(&session.name)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::PassedWithInapplicableRule("session_outline.request: cannot remove a previously served ordinal (rewind_session_usage)".into()));
    }
    refuse(
        route,
        ops::SESSION_OUTLINE,
        json!({"before_ordinal":last}),
        errors::UNKNOWN_ORDINAL,
        None,
    )
    .await?;
    Ok(Ending::Passed)
}

async fn ordinals<R: RunnerRoute>(route: &R) -> Check<()> {
    let (version, rows) = read_values(route, true).await?;
    let first = rows.first().ok_or("fixture has no raw history")?;
    let last = rows.last().ok_or("fixture has no raw history")?;
    let lo = first["ordinal"]
        .as_u64()
        .ok_or("fixture has no first ordinal")?;
    let hi = last["ordinal"]
        .as_u64()
        .filter(|n| *n > lo + 1)
        .ok_or("fixture needs a gap between requested ordinals")?;
    let numbers = [lo, hi];
    let exact = ReadRequest::exactly(numbers.to_vec()).with_include_display_facts(true);
    let body = response(route, ops::SESSION_READ, json!(exact)).await?;
    for field in ["next_from_ordinal", "next_ordinal"] {
        if body.get(field).is_some() {
            return Err(format!("complete ordinal page carries {field}: {body}"));
        }
    }
    if body["messages"]
        .as_array()
        .is_none_or(|rows| rows != &[first.clone(), last.clone()])
        || body["history_version"] != version
    {
        return Err(format!(
            "ordinals {numbers:?} did not return exactly the two requested raw rows with their display facts: {body}"
        ));
    }
    let short = response(route, ops::SESSION_READ, json!(exact.with_max_bytes(1))).await?;
    if short["messages"]
        .as_array()
        .is_none_or(|rows| rows.as_slice() != std::slice::from_ref(first))
        || short["next_ordinal"].as_u64() != Some(hi)
        || short.get("next_from_ordinal").is_some()
    {
        return Err(format!("byte-limited page must serve the first row and name the first omitted ordinal: {short:?}"));
    }
    for params in [
        json!({"ordinals":numbers, "from_ordinal":lo}),
        json!({"ordinals":numbers, "after_mid":first["mid"], "history_version":version}),
        json!({"ordinals":numbers, "view":"raw"}),
        json!({"ordinals":numbers, "limit":2}),
        json!({"ordinals":[hi,lo]}),
        json!({"ordinals":[lo,lo]}),
        json!({"ordinals":[]}),
        json!({"ordinals":(1..=201).collect::<Vec<_>>()}),
    ] {
        refuse(
            route,
            ops::SESSION_READ,
            params,
            errors::INVALID_PARAMS,
            Some("ordinals"),
        )
        .await?;
    }
    refuse(
        route,
        ops::SESSION_HISTORY,
        json!({"form":"display", "ordinals":numbers}),
        errors::INVALID_PARAMS,
        Some("ordinals"),
    )
    .await?;
    refuse(
        route,
        ops::SESSION_READ,
        json!({"ordinals":[lo, hi + 1], "max_bytes":1}),
        errors::UNKNOWN_ORDINAL,
        None,
    )
    .await
}

async fn stability<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>) -> Check<Ending> {
    if !case.declared.contains(&Capability::HoldToolCalls) {
        return Ok(Ending::Inapplicable(
            "session_outline.stability: adapter cannot hold a tool call".into(),
        ));
    }
    let mut tool = case.mint.call(&case.mint.next("stability-call"));
    tool.hold = true;
    let mut session = case
        .open(
            "session_outline_stability",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("outline-completed").0]),
                ],
            },
        )
        .await?;
    let sent = send(
        case,
        &mut session,
        None,
        "A question with a held call",
        &Map::new(),
    )
    .await?;
    case.subject
        .await_tool_call(&tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let request = OutlineRequest::newest();
    let before = async {
        let snapshot = Snapshot::read(&session.route).await?;
        let entries = walk(&session.route, &snapshot, request.clone(), false).await?;
        Ok::<_, String>((snapshot, entries))
    }
    .await;
    let released = case.subject.release_tool_call(&tool.arguments).await;
    let (before, entries) = before?;
    released.map_err(|e| e.to_string())?;
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    for item in entries {
        let Entry::Message(old) = item else { continue };
        let later = outline_page(
            &session.route,
            &OutlineRequest::from_ordinal(old.ordinal).with_limit(1),
        )
        .await?;
        if (before.version, &before.incarnation) != (later.history_version, &later.incarnation) {
            return Err("finishing a run changed the history (version, incarnation) pair".into());
        }
        let mut new = later
            .entries
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Message(message) if message.ordinal == old.ordinal => Some(message),
                _ => None,
            })
            .ok_or_else(|| format!("previously served message {} is gone", old.ordinal))?;
        if old.done_at.is_none() {
            new.done_at = None;
        }
        if !old.is_final {
            new.is_final = false;
        }
        // The host can report creation time after the write.
        new.at = old.at;
        for (now, then) in new.calls.iter_mut().zip(&old.calls) {
            if now.failed >= then.failed {
                now.failed = then.failed;
            }
            if now.unanswered >= then.unanswered {
                now.unanswered = then.unanswered;
            }
        }
        if new != old {
            return Err(format!(
                "run completion rewrote a previously served entry: {old:?} -> {new:?}"
            ));
        }
    }
    Ok(Ending::Passed)
}
