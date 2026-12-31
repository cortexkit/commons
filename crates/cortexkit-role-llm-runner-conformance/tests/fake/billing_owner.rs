//! A scripted scope service, budget peer, and provider journal for paid steps.

use super::{
    errors, json, ops, refuse, respond, FakeRoute, Killed, Module, Reply, RouteFailure, RunRec,
    Sess, Value, World,
};
use cortexkit_role_llm_runner_conformance::{
    wire::{run::RunState, BillingOwner},
    BillingBudgetQuestion, BillingHoldRelease, BillingOwnerActivity, BillingProviderRequest,
    BillingScope, CardWithdrawalBudgetPeer,
};
use futures_util::FutureExt;
use std::{collections::BTreeMap, sync::atomic::Ordering};

pub(super) const PARENT_PRINCIPAL: &str = "reserved:payer-agent";

pub(super) struct Fixture {
    scope: BillingScope,
    holds: BTreeMap<String, String>,
    activity: BillingOwnerActivity,
    peer: Option<CardWithdrawalBudgetPeer>,
}

pub(super) fn arrange(world: &World, session: &str, scope: BillingScope) {
    world
        .billing_route_generation
        .fetch_add(1, Ordering::SeqCst);
    if matches!((self::scope(world, session), &scope),
        (Some(BillingScope::Live { owner: old, .. }), BillingScope::Live { owner: new, .. })
        if !BillingOwner::stays(Some(&old), new, true))
    {
        // A service restart also cuts hanging tool calls, but not provider requests.
        world.held.lock().unwrap().clear();
    }
    world
        .billing_scopes
        .lock()
        .unwrap()
        .entry(session.into())
        .and_modify(|f| f.scope = scope.clone())
        .or_insert_with(|| Fixture {
            scope,
            holds: BTreeMap::new(),
            activity: BillingOwnerActivity::default(),
            peer: None,
        });
}

pub(super) fn has_scope(world: &World, session: &str) -> bool {
    world.billing_scopes.lock().unwrap().contains_key(session)
}

pub(super) fn install_peer(world: &World, session: &str, peer: CardWithdrawalBudgetPeer) -> bool {
    if world.defects.no_billing_spending_peer {
        return false;
    }
    world
        .billing_scopes
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .peer = Some(peer);
    true
}

pub(super) fn waiting_for_card(world: &World, session: &str, run: &RunRec) -> bool {
    run.state == "paused"
        && run.reason.as_deref() == Some("spend_limit")
        && world
            .billing_scopes
            .lock()
            .unwrap()
            .get(session)
            .is_some_and(|fixture| fixture.peer.is_some())
}

pub(super) fn activity(world: &World, session: &str) -> Option<BillingOwnerActivity> {
    Some(
        world
            .billing_scopes
            .lock()
            .unwrap()
            .get(session)?
            .activity
            .clone(),
    )
}

pub(super) fn now(world: &World) -> u64 {
    // The test observes the last millisecond before the deadline. Elapsed
    // wall time must not consume that millisecond while it reads the run.
    1_790_000_000_000 + world.retention_clock_advanced_ms.load(Ordering::SeqCst)
}

pub(super) fn fault(world: &World, session: &str) -> Option<&'static str> {
    let (case, fault) = world.defects.billing_owner?;
    session.starts_with(&format!("cf-{case}-")).then_some(fault)
}

fn scope(world: &World, session: &str) -> Option<BillingScope> {
    Some(
        world
            .billing_scopes
            .lock()
            .unwrap()
            .get(session)?
            .scope
            .clone(),
    )
}

pub(super) fn hold_before_chat(world: &World, session: &str) -> bool {
    matches!(
        scope(world, session),
        Some(BillingScope::ParentPending | BillingScope::ParentPendingDescribe)
    )
}

fn end(module: &Module, session: &str, id: &str, class: &str, code: &str) -> Result<(), Killed> {
    let mut record = json!({"kind":"terminal", "run_id":id,"state":"error",
        "error":{"class":class,"message":"The payer's scope cannot be used.","provider_code":code}});
    if code == errors::SCOPE_PARENT_PENDING {
        let sessions = module.sessions.lock().unwrap();
        if let Some((send_id, _)) = sessions[session]
            .sends
            .iter()
            .find(|(_, send)| send.run_id == id && send.row_id.is_empty())
        {
            record["send_id"] = json!(send_id);
            record["not_delivered_reason"] = json!(code);
        }
    }
    module.commit(session, record)
}

fn revoke(module: &Module, session: &str, sess: &Sess) -> Result<(), Killed> {
    let defect = fault(&module.world, session);
    module.commit(
        session,
        json!({"kind":"billing_refused", "rewrite":defect == Some("rewrites_finished_step")}),
    )?;
    for run in &sess.runs {
        if RunState::parse(&run.state).is_terminal() {
            continue;
        }
        if matches!(
            defect,
            Some("spends_under_new_payer" | "spends_under_old_payer")
        ) {
            spend_after_change(
                &module.world,
                session,
                &run.run_id,
                defect == Some("spends_under_new_payer"),
            );
        }
        end(
            module,
            session,
            &run.run_id,
            "permanent",
            errors::BILLING_OWNER_CHANGED,
        )?;
        let mut fixtures = module.world.billing_scopes.lock().unwrap();
        let f = fixtures.get_mut(session).unwrap();
        if defect != Some("keeps_original_hold") {
            if let Some(hold_id) = f.holds.remove(&run.run_id) {
                if let Some(peer) = &f.peer {
                    peer.request(
                        "budget.release",
                        json!({"hold_id":hold_id,"ended_run_id":run.run_id}),
                    )
                    .now_or_never()
                    .unwrap()
                    .unwrap();
                }
                f.activity
                    .releases
                    .push(BillingHoldRelease::new(hold_id, Some(run.run_id.clone())));
            }
        }
    }
    for (id, queued) in &sess.ordered {
        if queued.state == "pending" {
            let reason = if fault(&module.world, session) == Some("wrong_queued_reason") {
                "start_refused"
            } else {
                errors::BILLING_OWNER_CHANGED
            };
            module.commit(
                session,
                json!({"kind":"order_end","id":id,"state":"not_delivered","reason":reason}),
            )?;
        }
    }
    Ok(())
}

fn live_owner(
    module: &Module,
    session: &str,
    owner: &BillingOwner,
    for_payment: bool,
) -> Result<bool, Killed> {
    let Some(sess) = module.sessions.lock().unwrap().get(session).cloned() else {
        return Ok(false);
    };
    if sess.billing_refused {
        return Ok(true);
    }
    let defect = fault(&module.world, session);
    let skip = match defect {
        Some("ignores_agent_change" | "ignores_project_change" | "ignores_new_link") => true,
        Some("reuses_payer_on_restart") => for_payment && module.replayed.load(Ordering::SeqCst),
        _ => false,
    };
    if !skip
        && (!BillingOwner::stays(
            sess.billing_owner.as_ref(),
            owner,
            !sess.runs.is_empty() && !for_payment,
        ) || (defect == Some("freezes_unlinked_owner")
            && sess.billing_owner.as_ref().is_some_and(|old| old != owner)))
    {
        revoke(module, session, &sess)?;
        return Ok(true);
    }
    if sess.billing_owner.is_none() {
        module.commit(session, json!({"kind":"billing_owner","owner":owner}))?;
    }
    Ok(false)
}

pub(super) fn refuse_paid(route: &FakeRoute, method: &str) -> Result<bool, Killed> {
    let module = &route.module;
    let name = &route.session;
    let Some(scope) = scope(&module.world, name) else {
        return Ok(false);
    };
    let state = module.sessions.lock().unwrap().get(name).cloned();
    let owner_route = state
        .as_ref()
        .is_some_and(|sess| sess.owner == route.stamp.principal);
    let mut refused = state.is_some_and(|sess| sess.billing_refused);
    if owner_route {
        if let BillingScope::Live { owner, .. } = scope {
            refused |= live_owner(module, name, &owner, false)?;
        }
    }
    Ok(refused && matches!(method, ops::SESSION_SEND | ops::SESSION_FORK_ASK))
}

pub(super) fn unscoped(
    route: &FakeRoute,
    method: &str,
    params: &Value,
) -> Result<Option<Reply>, RouteFailure> {
    let module = &route.module;
    let name = &route.session;
    if !route.billing_without_scope
        || route.stamp.scope.is_some()
        || !matches!(scope(&module.world, name), Some(BillingScope::ParentEnded))
    {
        return Ok(None);
    }
    let sess = module.sessions.lock().unwrap()[name].clone();
    let owner = sess.owner == route.stamp.principal;
    let defect = fault(&module.world, name);
    let mismatch = || Some(refuse(errors::SCOPE_OWNER_MISMATCH, None));
    if !owner {
        let bypass = match defect {
            Some("admits_other_module") => route.stamp.principal != PARENT_PRINCIPAL,
            Some("admits_parent_owner") => route.stamp.principal == PARENT_PRINCIPAL,
            _ => false,
        };
        if bypass && method == ops::RUN_RESULT {
            let mut stamp = route.stamp.clone();
            stamp.principal = sess.owner;
            return module
                .handle(&stamp, name, method, params.clone())
                .map(Some);
        }
        return Ok(if method == ops::SESSION_SEND_STATUS {
            Some(refuse(errors::UNKNOWN_SEND, None))
        } else {
            mismatch()
        });
    }
    match method {
        ops::RUN_RESULT if defect == Some("refuses_owner_result") => Ok(mismatch()),
        ops::RUN_RESULT | ops::SESSION_SEND_STATUS => Ok(None),
        ops::SESSION_RELEASE if sess.deleted => Ok(Some(respond(json!({"state":"absent"})))),
        ops::SESSION_RELEASE => {
            module
                .commit(name, json!({"kind":"deleted"}))
                .map_err(|Killed| RouteFailure::new("the module was killed"))?;
            Ok(Some(respond(json!({"state":"deleted"}))))
        }
        ops::SESSION_FORK_ASK => Ok(Some(refuse(errors::UNKNOWN_FORK, None))),
        ops::SESSION_READ if defect == Some("opens_transcript") => Ok(None),
        ops::SESSION_SEND if defect == Some("lets_send_through") => Ok(None),
        _ => Ok(mismatch()),
    }
}

pub(super) fn recover(module: &Module, session: &str, run: &str) -> Result<bool, Killed> {
    let Some(BillingScope::Live { owner, .. }) = scope(&module.world, session) else {
        return Ok(false);
    };
    if live_owner(module, session, &owner, true)? {
        return Ok(true);
    }
    let paused = module.sessions.lock().unwrap()[session]
        .run(run)
        .is_some_and(|run| waiting_for_card(&module.world, session, run));
    if paused {
        resume_card(module, session, run)?;
        return Ok(true);
    }
    Ok(false)
}

fn budget_id(session: &str, run: &str, step: usize) -> String {
    format!("budget-{session}-{run}-{step}")
}

fn ask_card(peer: &CardWithdrawalBudgetPeer, question: &mut BillingBudgetQuestion) -> Value {
    let mut params = json!({"kind":"model","request_id":question.request_id,
        "run_id":question.run_id,"credential_id":question.credential_id});
    if let Some(hold) = &question.hold_id {
        params["hold_id"] = json!(hold);
    }
    let answer = peer
        .request("budget.verdict", params)
        .now_or_never()
        .unwrap()
        .unwrap()["result"]
        .clone();
    question.granted_hold_id = answer["hold_id"].as_str().map(str::to_owned);
    answer
}

fn spend_after_change(world: &World, session: &str, run: &str, new_payer: bool) {
    {
        let mut fixtures = world.billing_scopes.lock().unwrap();
        let fixture = fixtures.get_mut(session).unwrap();
        let mut question = fixture.activity.questions.last().unwrap().clone();
        if new_payer {
            let BillingScope::Live { owner, .. } = &fixture.scope else {
                unreachable!()
            };
            question.agent_id.clone_from(&owner.agent_id);
            question.project_id.clone_from(&owner.project_id);
        }
        let answer = ask_card(fixture.peer.as_ref().unwrap(), &mut question);
        assert_eq!(answer["decision"], "allow");
        fixture.activity.questions.push(question);
    }
    model_called(world, session, run, 1);
}

pub(super) fn before_step(
    module: &Module,
    session: &str,
    run: &str,
    step: usize,
) -> Result<bool, Killed> {
    let Some(scope) = scope(&module.world, session) else {
        return Ok(false);
    };
    let defect = fault(&module.world, session);
    let owner = match scope {
        BillingScope::Live { owner, .. } => {
            if live_owner(module, session, &owner, true)? {
                return Ok(true);
            }
            owner
        }
        state => {
            module
                .world
                .billing_scopes
                .lock()
                .unwrap()
                .get_mut(session)
                .unwrap()
                .activity
                .parent_wait_checks += 1;
            let sess = module.sessions.lock().unwrap()[session].clone();
            if defect == Some("compares_pending_as_unlinked")
                && state == BillingScope::ParentPendingDescribe
            {
                revoke(module, session, &sess)?;
                return Ok(true);
            }
            if defect == Some("spends_while_pending") {
                sess.billing_owner.unwrap_or_default()
            } else {
                let at = now(&module.world);
                let reason = if state == BillingScope::ParentEnded
                    && defect != Some("ended_treated_as_pending")
                {
                    errors::provider_codes::SCOPE_ENDED
                } else {
                    errors::SCOPE_PARENT_PENDING
                };
                module.commit(session, json!({"kind":"routing_pause","run_id":run,"state":"paused",
                    "reason":reason,"awaits":{"party":"runner","reason":reason,"since_ms":at,"deadline_ms":at+60_000}}))?;
                return Ok(true);
            }
        }
    };
    let mut fixtures = module.world.billing_scopes.lock().unwrap();
    let fixture = fixtures.get_mut(session).unwrap();
    let mut question = BillingBudgetQuestion::new(budget_id(session, run, step));
    question.run_id = Some(run.into());
    question.credential_id = Some("billing-credential".into());
    question.agent_id = owner.agent_id;
    question.project_id = owner.project_id;
    if defect == Some("uses_carrier_as_payer") {
        let sessions = module.sessions.lock().unwrap();
        let sess = &sessions[session];
        if sess.messages.iter().any(|message| {
            message.run_id == run
                && message
                    .sender
                    .as_ref()
                    .is_some_and(|sender| sender != &sess.owner)
        }) {
            question.agent_id = None;
            question.project_id = None;
        }
    }
    let hold = fixture.holds.get(run).cloned();
    if defect == Some("drops_allowance_on_epoch") && hold.is_some() {
        fixture.activity.questions.push(question);
        drop(fixtures);
        end(
            module,
            session,
            run,
            "permanent",
            errors::SPEND_LIMIT_REACHED,
        )?;
        return Ok(true);
    }
    question.hold_id = hold;
    if let Some(peer) = &fixture.peer {
        let answer = ask_card(peer, &mut question);
        if let Some(hold) = question.granted_hold_id.clone() {
            fixture.holds.entry(run.into()).or_insert(hold);
            fixture.activity.questions.push(question);
            return Ok(false);
        }
        assert_eq!(answer["decision"], "pending");
        fixture.activity.questions.push(question);
        drop(fixtures);
        module.commit(
            session,
            json!({"kind":"spend_limit_pause","run_id":run,
            "limit":answer["limit"],"card_id":answer["card_id"]}),
        )?;
        return Ok(true);
    }
    question.granted_hold_id = Some(
        fixture
            .holds
            .entry(run.into())
            .or_insert_with(|| format!("hold-{session}-{run}"))
            .clone(),
    );
    fixture.activity.questions.push(question);
    Ok(false)
}

pub(super) fn model_called(world: &World, session: &str, run: &str, step: usize) {
    let defect = fault(world, session);
    let mut fixtures = world.billing_scopes.lock().unwrap();
    let Some(fixture) = fixtures.get_mut(session) else {
        return;
    };
    let Some(question) = fixture.activity.questions.last() else {
        return;
    };
    let mut request = BillingProviderRequest::new(
        format!("provider-{session}-{run}-{step}"),
        run,
        &question.request_id,
    );
    request.agent_id.clone_from(&question.agent_id);
    request.project_id.clone_from(&question.project_id);
    if defect == Some("bills_under_an_ungranted_id") {
        request.budget_request_id.push_str("-other");
    }
    fixture.activity.provider_requests.push(request);
}

pub(super) fn report_usage(world: &World, session: &str, run: &str) {
    let mut fixtures = world.billing_scopes.lock().unwrap();
    let Some(fixture) = fixtures.get_mut(session) else {
        return;
    };
    let Some(mut request) = fixture
        .activity
        .provider_requests
        .iter()
        .rev()
        .find(|request| request.run_id == run)
        .cloned()
    else {
        return;
    };
    if fixture
        .activity
        .usage_reports
        .iter()
        .any(|prior| prior.request_id == request.request_id)
    {
        return;
    }
    if fault(world, session) == Some("reattributes_in_flight") {
        if let BillingScope::Live { owner, .. } = &fixture.scope {
            request.agent_id.clone_from(&owner.agent_id);
            request.project_id.clone_from(&owner.project_id);
        }
    }
    fixture.activity.usage_reports.push(request);
}

pub(super) fn tick(module: &Module, session: &str) -> Result<(), Killed> {
    let Some(scope) = scope(&module.world, session) else {
        return Ok(());
    };
    let Some(sess) = module.sessions.lock().unwrap().get(session).cloned() else {
        return Ok(());
    };
    for run in sess.runs.iter().filter(|run| run.state == "paused") {
        let Some(reason @ (errors::SCOPE_PARENT_PENDING | errors::provider_codes::SCOPE_ENDED)) =
            run.reason.as_deref()
        else {
            continue;
        };
        if matches!(scope, BillingScope::Live { .. }) {
            if let Some((id, _)) = sess
                .sends
                .iter()
                .find(|(_, send)| send.run_id == run.run_id && send.row_id.is_empty())
            {
                module.commit(
                    session,
                    json!({"kind":"billing_accept_prompt","send_id":id}),
                )?;
            }
            module.commit(
                session,
                json!({"kind":"routing_resume","state":"active","run_id":run.run_id}),
            )?;
            module.drive(session, &run.run_id)?;
        } else if run
            .awaits
            .as_ref()
            .and_then(|wait| wait.deadline_ms)
            .is_some_and(|end| now(&module.world) >= end)
        {
            let class = if reason == errors::provider_codes::SCOPE_ENDED
                || fault(&module.world, session) == Some("pending_timeout_permanent")
            {
                "permanent"
            } else {
                "transient"
            };
            end(module, session, &run.run_id, class, reason)?;
        }
    }
    Ok(())
}

fn resume_card(module: &Module, session: &str, run: &str) -> Result<(), Killed> {
    module.commit(
        session,
        json!({"kind":"routing_resume","state":"active","run_id":run}),
    )?;
    module.drive(session, run)
}

pub(super) fn recheck_cards(module: &Module) -> Result<(), Killed> {
    if !module.alive.load(Ordering::SeqCst) {
        return Ok(());
    }
    let waiting: Vec<_> = module
        .sessions
        .lock()
        .unwrap()
        .iter()
        .flat_map(|(session, sess)| {
            sess.runs
                .iter()
                .filter(|run| waiting_for_card(&module.world, session, run))
                .map(|run| (session.clone(), run.run_id.clone()))
        })
        .collect();
    for (session, run) in waiting {
        if let Some(BillingScope::Live { owner, .. }) = scope(&module.world, &session) {
            if !live_owner(module, &session, &owner, true)? {
                resume_card(module, &session, &run)?;
            }
        }
    }
    Ok(())
}
