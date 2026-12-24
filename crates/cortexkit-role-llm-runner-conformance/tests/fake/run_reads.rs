//! Read admission of one run's answers, and the account in `awaits.person.on`.

use super::*;
use cortexkit_role_llm_runner::app_readers::{admit, sees_awaited_account, ReadAdmission};

/// The label that a wait names once `prepare_awaited_account` ran.
pub(super) const ACCOUNT: &str = "ada@example.com";

fn admission_plan(sess: &Sess) -> Map<String, Value> {
    let mut plan = Map::new();
    plan.insert("senders".into(), json!(sess.senders));
    if let Some(readers) = &sess.readers {
        plan.insert("readers".into(), json!(readers));
    }
    plan
}

/// Refuse `run.result` or `run.tool_calls` under the plan's `readers`, before
/// the run is looked up.
pub(super) fn refused(
    module: &Module,
    stamp: &RouteStamp,
    session: &str,
    method: &str,
    params: &Value,
) -> Option<Reply> {
    let sessions = module.sessions.lock().unwrap();
    let sess = sessions.get(session)?;
    let readers = sess.readers.as_ref()?;
    let run_id = params["run_id"].as_str().unwrap_or_default();
    let of_caller = |delivered_as: &str| {
        sess.ordered.values().any(|queued| {
            queued.sender == stamp.principal
                && queued.delivery.as_ref().is_some_and(|delivery| {
                    delivery.run_id == run_id && delivery.r#as == delivered_as
                })
        })
    };
    let caller = sender_module(&stamp.principal);
    let mut admitted = admit(
        &admission_plan(sess),
        None,
        caller,
        sender_module(&sess.owner),
        method,
        ReadAdmission::new(true).with_opened_run(of_caller(delivered_as::TURN)),
    )
    .expect("the plan was checked at admission");
    match module.world.defects.run_reads {
        Some("every_caller") => admitted = true,
        Some("tool_calls_open") if method == ops::RUN_TOOL_CALLS => admitted = true,
        Some("listed_refused") if readers.iter().any(|reader| reader == caller) => admitted = false,
        Some("opener_refused") => admitted &= !of_caller(delivered_as::TURN),
        Some("steerer_admitted") => admitted |= of_caller(delivered_as::STEP),
        Some("every_sender") => admitted |= sess.senders.iter().any(|s| s.module == caller),
        Some("unknown_run_first") => admitted |= sess.run(run_id).is_none(),
        _ => {}
    }
    (!admitted).then(|| refuse(errors::SCOPE_OWNER_MISMATCH, None))
}

/// Hide the account from a caller who may not see it, wherever `body` carries
/// a wait.
pub(super) fn hide_account(
    module: &Module,
    stamp: &RouteStamp,
    session: &str,
    op: &str,
    body: &mut Value,
) {
    let Some(fault) = module.world.defects.awaited_account else {
        return;
    };
    let sees = {
        let sessions = module.sessions.lock().unwrap();
        let Some(sess) = sessions.get(session) else {
            return;
        };
        let caller = sender_module(&stamp.principal);
        let sees = sees_awaited_account(
            &admission_plan(sess),
            None,
            caller,
            sender_module(&sess.owner),
            ReadAdmission::new(true),
        )
        .expect("the plan was checked at admission");
        sees && !(fault == "hidden_from_listed" && stamp.principal != sess.owner)
    };
    if !sees && fault != op {
        strip(body, fault);
    }
}

fn strip(value: &mut Value, fault: &str) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| strip(item, fault)),
        Value::Object(members) => {
            for (name, member) in members {
                if name == "awaits" && member.is_object() {
                    let wait: RunAwaits = serde_json::from_value(member.clone()).unwrap();
                    *member = json!(wait.without_account());
                    if fault == "empty" && member["person"].is_object() {
                        member["person"]["on"] = json!("");
                    }
                    if fault == "person_dropped" {
                        member.as_object_mut().unwrap().remove("person");
                    }
                } else {
                    strip(member, fault);
                }
            }
        }
        _ => {}
    }
}

/// The first run ends because the person has to sign in again.
pub(super) async fn prepare(
    subject: &FakeSubject,
    session: &str,
) -> Result<Option<String>, HarnessError> {
    use cortexkit_role_llm_runner_conformance::ScriptedTurn;
    if subject.defects.awaited_account.is_none() {
        return Ok(None);
    }
    let error = cortexkit_role_llm_runner::run::RunError::new(
        "auth_required",
        "The sign-in expired.",
        "auth_required",
    );
    subject
        .install_script(
            session,
            Script {
                turns: vec![ScriptedTurn::new(vec![]).with_model_failure(error)],
            },
        )
        .await?;
    subject
        .world()
        .awaited_accounts
        .lock()
        .unwrap()
        .insert(session.to_owned());
    Ok(Some(ACCOUNT.into()))
}
