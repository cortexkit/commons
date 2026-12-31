use super::*;
use cortexkit_role_llm_runner_conformance::CardWithdrawalBudgetPeer;
use futures_util::FutureExt;

fn fault(world: &World, session: &str) -> bool {
    world
        .defects
        .spend_declined
        .is_some_and(|case| session.starts_with(&format!("cf-{case}-")))
}

fn receipt_case(session: &str) -> bool {
    session.starts_with("cf-spend_declined_receipt-")
}

pub(super) fn hold_before_chat(world: &World, session: &str) -> bool {
    receipt_case(session) && !world.defects.declined_words_in_chat
}

pub(super) fn blocks_queue(sess: &Sess, session: &str) -> bool {
    session.starts_with("cf-spend_declined_next_send-")
        && sess.runs.iter().any(|run| run.state == "paused")
}

fn ask(peer: &CardWithdrawalBudgetPeer, id: &str) -> Value {
    peer.request("budget.verdict", json!({"kind":"model", "request_id":id}))
        .now_or_never()
        .expect("the decline fixture answers each verdict immediately")
        .expect("valid model spending request")["result"]
        .clone()
}

fn question(run_id: &str, step: usize) -> String {
    format!("{run_id}-step-{step}")
}

pub(super) fn before_step(
    module: &Module,
    session: &str,
    run_id: &str,
    step: usize,
) -> Result<bool, Killed> {
    let peer = module
        .world
        .decline_budget_peers
        .lock()
        .unwrap()
        .get(session)
        .cloned();
    let Some(peer) = peer else { return Ok(false) };
    let answer = ask(&peer, &question(run_id, step));
    if answer["decision"] == "allow" {
        return Ok(false);
    }
    assert_eq!(answer["decision"], "pending");
    module.commit(
        session,
        json!({
            "kind":"spend_limit_pause", "run_id":run_id,
            "limit":answer["limit"], "card_id":answer["card_id"],
        }),
    )?;
    Ok(true)
}

pub(super) fn recheck(module: &Module) {
    if !module.alive.load(Ordering::SeqCst) {
        return;
    }
    let peers = module.world.decline_budget_peers.lock().unwrap().clone();
    for (session, peer) in peers {
        let Some(sess) = module.sessions.lock().unwrap().get(&session).cloned() else {
            continue;
        };
        let Some(run) = sess
            .runs
            .iter()
            .find(|run| run.state == "paused" && run.reason.as_deref() == Some("spend_limit"))
        else {
            continue;
        };
        let step = sess
            .events
            .iter()
            .filter(|kind| kind.as_str() == "step")
            .count();
        let id = question(&run.run_id, step);
        let answer = ask(&peer, &id);
        if answer["decision"] != "refuse" || answer["limit"]["reason"] != "declined" {
            continue;
        }
        let broken = fault(&module.world, &session);
        if broken && session.starts_with("cf-spend_declined_first_step-") {
            // Asking again under a fresh request ID can obtain permission the person never gave.
            ask(&peer, &format!("{id}-retry"));
        }
        let mut record = json!({
            "kind":"terminal", "run_id":run.run_id, "state":"error", "declined_card":true,
            "error":{
                "class":"permanent", "message":"The person did not allow this cost.",
                "provider_code":errors::SPEND_LIMIT_REACHED, "detail":{"limit":answer["limit"]},
            },
        });
        if let Some((send_id, _)) = sess
            .sends
            .iter()
            .find(|(_, send)| send.run_id == run.run_id && send.row_id.is_empty())
        {
            record["send_id"] = json!(send_id);
            record["not_delivered_reason"] =
                json!(cortexkit_role_llm_runner::send::REASON_SPEND_LIMIT_REACHED);
        } else if step == 0 && !(broken && receipt_case(&session)) {
            record["error"]["nothing_ran"] = json!(true);
        }
        if module.commit(&session, record).is_ok()
            && !(broken && session.starts_with("cf-spend_declined_next_send-"))
        {
            let _ = module.deliver_idle(&session);
        }
    }
}

pub(super) fn receipt_detail(
    module: &Module,
    session: &str,
    send: &SendRec,
    reply: &mut SendReply,
) {
    if !receipt_case(session)
        || fault(&module.world, session) && module.replayed.load(Ordering::SeqCst)
    {
        return;
    }
    reply.detail = module.sessions.lock().unwrap()[session]
        .run(&send.run_id)
        .and_then(|run| run.error.as_ref())
        .and_then(|error| error.get("detail"))
        .cloned();
}

pub(super) fn report_usage(world: &World, session: &str, run: &RunRec) -> bool {
    if run
        .error
        .as_ref()
        .is_some_and(|error| error["detail"]["limit"]["reason"] == "declined")
    {
        return run.usage.steps > 0 && !fault(world, session);
    }
    true
}
