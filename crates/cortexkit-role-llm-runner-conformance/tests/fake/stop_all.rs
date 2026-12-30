//! `session.stop_all` of the fake, with the ordered log that an adapter keeps outside the
//! runner: provider requests, the turn's end, the stored reply and later turn starts.
use super::*;
use cortexkit_role_llm_runner::run::cancel_reason::PERSON_STOPPED;
use cortexkit_role_llm_runner::stop_all::{
    check_request, outcomes, ProviderStop, RunnerStop, StopAllReply,
};
use cortexkit_role_llm_runner_conformance::{StopAllObservation, StopAllTarget};

#[derive(Default)]
pub(super) struct Log {
    sequence: u64,
    withheld: bool,
    one_fails: bool,
    targets: Vec<StopAllTarget>,
    replies: BTreeMap<String, Value>,
    observation: StopAllObservation,
    /// How many runs the session had when the request ended its turn.
    runs_before: usize,
}

impl Log {
    fn tick(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn ask(&mut self, request_id: &str, fault: &str) -> StopAllReply {
        let mut entries = Vec::new();
        for (index, target) in self.targets.clone().into_iter().enumerate() {
            let mut request = json!({"provider": target.provider, "request_id": request_id,
                "sequence": self.tick()});
            let mut row = json!({"provider": target.provider});
            let mut entry = ProviderStop::new(&target.provider, outcomes::ANSWERED);
            if let Some(peer) = &target.peer {
                request["peer"] = json!(peer);
                row["peer"] = json!(peer);
                entry = entry.with_peer(peer);
            }
            self.observation.requests.push(request);
            if self.one_fails && index == 1 {
                entry.outcome = outcomes::NO_ANSWER.into();
            } else {
                let items = vec![json!({"kind": "command", "label": format!("Work {index}")})];
                row["reply"] = json!({"items": items});
                self.observation.provider_replies.push(row);
                entry = entry.with_items(items);
            }
            if target.peer.is_none() || fault != "one_entry_per_provider" {
                entries.push(entry);
            }
        }
        StopAllReply::new(entries, RunnerStop::new(vec![]))
    }
}

pub(super) fn handle(
    module: &Module,
    stamp: &RouteStamp,
    session: &str,
    params: &Value,
) -> Result<Reply, Killed> {
    let fault = module.world.defects.stop_all.unwrap_or_default();
    let request = match check_request(params.as_object().unwrap()) {
        Ok(request) => request,
        Err(field) => return Ok(invalid(&field)),
    };
    let sess = module.sessions.lock().unwrap()[session].clone();
    let granted = sess
        .senders
        .iter()
        .any(|sender| sender.module == sender_module(&stamp.principal) && sender.interrupt);
    if stamp.principal != sess.owner && !granted && fault != "ungranted" {
        return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
    }
    let active = sess.runs.iter().find(|run| run.state == "active");
    let id = request.request_id;
    {
        let mut logs = module.world.stop_all.lock().unwrap();
        let log = logs.entry(session.into()).or_default();
        if let Some(reply) = log.replies.get(&id).cloned() {
            if fault == "asks_again" {
                log.ask(&id, fault);
            }
            let mut reply = reply;
            if fault == "changes_the_reply" {
                reply["runner"]["items"] = json!([{"kind": "consult"}]);
            }
            return Ok(respond(reply));
        }
        if log.withheld {
            if fault == "asks_before_the_end" {
                log.ask(&id, fault);
            }
            return Ok(refuse(
                if fault == "refuses_for_good" {
                    errors::RUN_PAUSED
                } else {
                    errors::STOP_ALL_TURN_NOT_ENDED
                },
                None,
            ));
        }
        log.runs_before = sess.runs.len();
    }
    if let Some(run) = active {
        let reason = (!module.world.defects.cancel_predates_person_stopped
            && module.world.defects.cancel_withdraw
                != Some(CancelWithdrawBehavior::StopAllWithoutReason))
        .then_some(PERSON_STOPPED);
        module.withdraw_cancelled_calls(session, &sess, &run.run_id, reason);
        module.commit(
            session,
            json!({"kind": "terminal", "run_id": run.run_id, "state": "cancelled"}),
        )?;
    }
    let mut logs = module.world.stop_all.lock().unwrap();
    let log = logs.get_mut(session).unwrap();
    log.observation.turn_end_sequence = Some(log.tick());
    let reply = serde_json::to_value(log.ask(&id, fault)).unwrap();
    log.observation.reply_sequence = Some(log.tick());
    log.observation.stored_reply = Some(reply.clone());
    log.replies.insert(id, reply.clone());
    Ok(respond(reply))
}

impl FakeSubject {
    pub(super) fn stop_all_targets(&self, session: &str, targets: &[StopAllTarget], fails: bool) {
        let world = self.world();
        let mut logs = world.stop_all.lock().unwrap();
        let log = logs.entry(session.into()).or_default();
        log.targets = targets.to_vec();
        log.one_fails = fails;
        let local = targets.iter().all(|target| target.peer.is_none());
        let names: BTreeSet<_> = targets.iter().map(|t| t.provider.clone()).collect();
        log.observation.applied_providers = names.into_iter().collect();
        log.observation.targets = if local { vec![] } else { targets.to_vec() };
    }

    pub(super) fn withhold_stop_all_end(&self, session: &str, withheld: bool) {
        let world = self.world();
        let mut logs = world.stop_all.lock().unwrap();
        logs.entry(session.into()).or_default().withheld = withheld;
    }

    pub(super) fn stop_all_observation(&self, session: &str) -> StopAllObservation {
        let world = self.world();
        let logs = world.stop_all.lock().unwrap();
        let log = &logs[session];
        let mut observation = log.observation.clone();
        let runs = self
            .modules
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|module| {
                let sessions = module.sessions.lock().unwrap();
                sessions.get(session).map(|sess| sess.runs.len())
            })
            .unwrap_or_default();
        let early = world.defects.stop_all == Some("starts_the_queued_send");
        // The fake starts a queued turn only once the held model step is released, which
        // is after the reply; the defect claims a start before it.
        let start = if early { 0 } else { log.sequence + 1 };
        observation.later_turn_starts = vec![start; runs.saturating_sub(log.runs_before.max(1))];
        observation
    }
}
