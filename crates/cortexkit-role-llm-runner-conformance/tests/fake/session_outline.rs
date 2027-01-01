use super::*;
use cortexkit_role_llm_runner::display::{DisplayPage, DisplayPart};
use cortexkit_role_llm_runner::outline::{self, CallEnd, Covered, Entry, Fact, OutlineRequest};

pub(super) fn outline(module: &Module, session: &str, params: Value) -> Reply {
    let defect = module.world.defects.session_outline;
    let mut params = params;
    if defect == Some("accept_bad_limit") && params["limit"] == 1001 {
        params["limit"] = json!(1000);
    }
    let request: OutlineRequest = match serde_json::from_value(params.clone()) {
        Ok(request) => request,
        Err(_) => {
            let Some(fields) = params.as_object() else {
                return invalid("params");
            };
            let field = fields.keys().find(|field| {
                ![
                    "from_ordinal",
                    "before_ordinal",
                    "select",
                    "stretches",
                    "limit",
                ]
                .contains(&field.as_str())
            });
            return invalid(field.map_or("select", String::as_str));
        }
    };
    if let Err(field) = request.check() {
        return invalid(field);
    }
    let Reply::Response(raw) = module.read(
        session,
        &json!({"from_ordinal":0,"limit":1000,"include_display_facts":true}),
    ) else {
        panic!("reference read failed")
    };
    let Reply::Response(shown) = module.history(session, &json!({"form":"display","limit":1000}))
    else {
        panic!("reference display failed")
    };
    let raw: ReadPage = serde_json::from_value(raw).unwrap();
    let shown: DisplayPage = serde_json::from_value(shown).unwrap();
    let anchor = request.from_ordinal.or(request.before_ordinal);
    if anchor.is_some_and(|ordinal| !raw.messages.iter().any(|row| row.ordinal == ordinal)) {
        return refuse(errors::UNKNOWN_ORDINAL, None);
    }
    let bounds = raw
        .messages
        .first()
        .zip(raw.messages.last())
        .map(|(first, last)| Covered::new(first.ordinal, last.ordinal));
    let mut facts = Vec::new();
    for (index, row) in shown.messages.iter().enumerate() {
        if request.from_ordinal.is_some_and(|from| row.ordinal < from)
            || request
                .before_ordinal
                .is_some_and(|before| row.ordinal >= before)
        {
            continue;
        }
        let raw = raw
            .messages
            .iter()
            .find(|raw| raw.ordinal == row.ordinal)
            .unwrap();
        let mut message = outline::message(row, raw.into(), |call| {
            shown.messages[index + 1..]
                .iter()
                .flat_map(|entry| &entry.row.parts)
                .find_map(|part| {
                    if let DisplayPart::ToolResult(part) = part {
                        if part.tool_call_id == call.tool_call_id {
                            return Some(if part.is_error {
                                CallEnd::Failed
                            } else {
                                CallEnd::Answered
                            });
                        }
                    }
                    None
                })
        });
        if defect == Some("bad_text_bytes") && request == OutlineRequest::newest() {
            message.text_bytes += 1;
        }
        if defect == Some("completion_rewrites_fact")
            && !message.calls.is_empty()
            && raw.run.as_ref().is_some_and(|run| {
                shown.messages.last().is_some_and(|last| {
                    last.ordinal > row.ordinal
                        && module.sessions.lock().unwrap()[session]
                            .run(&run.run_id)
                            .is_some_and(|run| run.state == "completed")
                })
            })
        {
            message.text_bytes += 1;
        }
        if defect == Some("restart_loses_facts") && module.replayed.load(Ordering::SeqCst) {
            message.run_mark = None;
        }
        facts.push(Fact::from(message));
    }
    if request.from_ordinal.is_none() {
        facts.reverse();
    }
    let budget = if request.select.is_some() {
        1
    } else {
        usize::MAX
    };
    let mut page = outline::page(
        facts,
        &request,
        bounds,
        budget,
        raw.history_version,
        raw.incarnation,
    )
    .unwrap();
    if defect == Some("wrong_edge") && request.limit == Some(1) && request.select.is_none() {
        page.older = false;
    }
    if defect == Some("bad_stretch_sum") {
        for entry in &mut page.entries {
            if let Entry::Stretch(stretch) = entry {
                stretch.messages += 1;
            }
        }
    }
    respond(page)
}

pub(super) fn exact_rows<'a>(entries: &[&'a Msg], ordinals: &[u64]) -> Option<Vec<&'a Msg>> {
    ordinals
        .iter()
        .map(|ordinal| {
            entries
                .iter()
                .copied()
                .find(|entry| entry.ordinal == *ordinal)
        })
        .collect()
}
