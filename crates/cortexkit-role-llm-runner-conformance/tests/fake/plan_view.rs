use super::*;

fn fault(module: &Module) -> Option<&'static str> {
    module.world.defects.plan_view.and_then(|(case, fault)| {
        (*module.world.current_case.lock().unwrap() == Some(case)).then_some(fault)
    })
}

pub(super) fn admit(module: &Module, params: &Value) -> Option<Reply> {
    if params.get("plan").is_none() {
        match fault(module) {
            Some("require_plan") => return Some(invalid("plan")),
            Some("refuse_other") => return Some(invalid("other")),
            _ => {}
        }
    }
    admit_turn_end_word(module, params.get("plan")?.as_object()?)
}

fn turn_end_word_fault(module: &Module) -> Option<&'static str> {
    module
        .world
        .defects
        .turn_end_word
        .and_then(|(case, fault)| {
            (*module.world.current_case.lock().unwrap() == Some(case)).then_some(fault)
        })
}

pub(super) fn admit_turn_end_word(module: &Module, plan: &Map<String, Value>) -> Option<Reply> {
    if matches!(
        turn_end_word_fault(module),
        Some("accept_undeclared" | "accept_invalid")
    ) {
        return None;
    }
    cortexkit_role_llm_runner::turn_end_word::check_plan(plan, &module.world.groups)
        .err()
        .map(invalid)
}

pub(super) fn leak_turn_end_word(module: &Module, sess: &Sess, body: &mut Value) {
    if turn_end_word_fault(module) == Some("model_leak") {
        body["turn_end_word"] = json!(sess.change.applied_turn_end_word);
    }
}

pub(super) fn read(module: &Module, session: &str, params: &Value) -> Reply {
    use cortexkit_role_llm_runner::plan_view::{
        PlanView, PlanViewRequest, System, SystemItem, Tool,
    };

    if serde_json::from_value::<PlanViewRequest>(params.clone()).is_err() {
        return invalid("params");
    }
    let sessions = module.sessions.lock().unwrap();
    let Some(session) = sessions.get(session) else {
        return refuse(errors::UNKNOWN_SESSION, None);
    };
    if session.plan_digest.is_none() && fault(module) != Some("placeholder") {
        return refuse(errors::NO_PLAN, None);
    }
    let view = PlanView::new(
        session.change.applied,
        match session.change.applied_system_text.as_deref() {
            Some(system) => System::new(system),
            None => System::new("é\nplan").with_items(vec![
                SystemItem::new("first", 0, 2),
                SystemItem::new("second", 3, 7),
            ]),
        },
        session
            .tools
            .iter()
            .map(|name| Tool::new(name, "fixture tool", json!({}), "fixture-tools"))
            .collect(),
    );
    let view = match session.change.plan_view_pending() {
        Some(pending) => view.with_pending(pending),
        None => view,
    };
    let applied = session.change.applied_turn_end_word.as_deref();
    let word = match turn_end_word_fault(module) {
        Some("serve_pending_early") => session.change.pending_turn_end_word().or(applied),
        Some("omit_applied") => None,
        _ => applied,
    };
    let view = match word {
        Some(word) => view.with_turn_end_word(word).unwrap(),
        None => view,
    };
    let view = if super::reply_method::fault(module) == Some("omit_plan_view") {
        view
    } else if let Some(method) = session.change.applied_reply_method {
        view.with_reply_method(method)
    } else {
        view
    };
    let mut value = serde_json::to_value(view).unwrap();
    match fault(module) {
        Some("not_planned") => value["as_planned"] = json!(false),
        Some("null_notes") => value["pending"] = json!({"generation": 1, "notes": null}),
        Some("empty_notes") => value["pending"] = json!({"generation": 1, "notes": []}),
        Some("empty_note") => value["pending"] = json!({"generation": 1, "notes": ["ok", ""]}),
        Some("legacy_note") => value["pending"] = json!({"generation": 1, "note": "old"}),
        Some("empty_range") => value["system"]["items"][0]["end"] = json!(0),
        Some("split_utf8") => value["system"]["items"][0]["end"] = json!(1),
        Some("outside_text") => value["system"]["items"][1]["end"] = json!(8),
        Some("overlap") => value["system"]["items"][1]["start"] = json!(0),
        Some("unordered") => value["system"]["items"].as_array_mut().unwrap().reverse(),
        _ => {}
    }
    respond(value)
}
