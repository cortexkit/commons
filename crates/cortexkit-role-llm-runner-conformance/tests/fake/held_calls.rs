use super::*;
use cortexkit_role_llm_runner::run::HeldCall;
use cortexkit_role_llm_runner_conformance::ScriptedLateEntry;

pub(super) struct HeldReply {
    reason: String,
    call_key: Option<String>,
    at: u64,
    late: Option<ScriptedLateEntry>,
}

/// The held-release provider fixture for one session: the call it holds and
/// the `tool.yield` requests it received.
pub(super) struct HeldRelease {
    arguments: Value,
    yields: Vec<Value>,
}

impl World {
    pub(super) fn held_first_reply(&self, arguments: &Value, call_key: &str) -> bool {
        let mut replies = self.held_replies.lock().unwrap();
        let Some(reply) = replies.get_mut(&large::encoded(arguments)) else {
            return false;
        };
        reply.call_key = Some(call_key.into());
        reply.at = self.now();
        *self
            .invocations
            .lock()
            .unwrap()
            .entry(large::encoded(arguments))
            .or_default() += 1;
        true
    }
}

impl Module {
    pub(super) fn record_held_status(
        &self,
        session: &str,
        run_id: &str,
        mut held: Vec<HeldCall>,
    ) -> Result<(), Killed> {
        if !self.world.serves(groups::HELD_CALLS) {
            return Ok(());
        }
        let defects = &self.world.defects;
        if defects.held_calls_event_missing {
            held.clear();
        } else if defects.held_calls_event_wrong_key {
            held = held
                .iter()
                .map(|entry| {
                    HeldCall::new(
                        format!("{}-wrong", entry.call_key()),
                        entry.tool(),
                        entry.provider(),
                        entry.reason(),
                        entry.held_at_ms(),
                    )
                })
                .collect();
        }
        let wait = held.first().map(|held| {
            let mut wait = cortexkit_role_llm_runner::awaits::RunAwaits::new(
                cortexkit_role_llm_runner::awaits::AwaitParty::Runner,
                held.held_at_ms(),
            );
            wait.reason = Some(cortexkit_role_llm_runner::run::RunReason::ToolHeld);
            wait
        });
        let mut frame = cortexkit_role_llm_runner::subscribe::SubscribeEvent::new("control")
            .with_held_calls(held);
        if let Some(wait) = wait {
            frame = frame.with_awaits(wait);
            frame.body.insert("reason".into(), json!("tool_held"));
        }
        frame.body.insert("run_id".into(), json!(run_id));
        frame.body.insert("state".into(), json!("active"));
        if defects.held_calls_event_empty && !frame.body.contains_key("held_calls") {
            frame.body.insert("held_calls".into(), json!([]));
        }
        self.commit(session, json!({"kind":"held_status", "body":frame.body}))
    }

    pub(super) fn held_status(&self, session: &str, run_id: &str) -> Vec<HeldCall> {
        if self.world.defects.held_calls_never_listed {
            return vec![];
        }
        let sessions = self.sessions.lock().unwrap();
        let Some(sess) = sessions.get(session) else {
            return vec![];
        };
        let replies = self.world.held_replies.lock().unwrap();
        sess.calls
            .iter()
            .filter_map(|(key, call)| {
                if call.run_id != run_id || !call.intent {
                    return None;
                }
                let reply = replies.get(&large::encoded(&call.arguments))?;
                let stale = self.world.defects.held_calls_stale
                    && reply
                        .late
                        .as_ref()
                        .is_some_and(|entry| entry.kind() == "result");
                if call.result && !stale {
                    return None;
                }
                Some(HeldCall::new(
                    key,
                    SCRIPTED_TOOL,
                    TOOL_MODULE,
                    &reply.reason,
                    reply.at,
                ))
            })
            .collect()
    }

    fn pull_late_entry(&self, arguments: &Value) -> Result<(), Killed> {
        let entry = self
            .world
            .held_replies
            .lock()
            .unwrap()
            .get(&large::encoded(arguments))
            .and_then(|reply| reply.late.clone());
        let Some(entry) = entry else {
            return Ok(());
        };
        let found = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find_map(|(session, sess)| {
                sess.calls
                    .iter()
                    .find(|(_, call)| &call.arguments == arguments && call.intent && !call.result)
                    .map(|(key, call)| (session.clone(), key.clone(), call.run_id.clone()))
            });
        let Some((session, key, run_id)) = found else {
            return Ok(());
        };
        let content = match entry.kind() {
            "result" => entry.result_body().cloned().unwrap(),
            "not_started" => json!({"text": "The call never ran.", "reason": entry.reason()}),
            "expired" => json!({"text": "The call's answer expired."}),
            _ => return Ok(()),
        };
        let held = self.held_status(&session, &run_id);
        if !post_tool_hooks::late(self, &session, &run_id, &key, &content)? {
            self.commit(
                &session,
                json!({"kind":"result", "call_key":key, "content":content}),
            )?;
        }
        self.record_held_status(&session, &run_id, Vec::new())?;
        if self.world.defects.held_calls_event_stale {
            // Relist even after a clear, so stopping at the first omitted
            // list would hide this contract violation.
            self.record_held_status(&session, &run_id, held)?;
        }
        self.drive(&session, &run_id)
    }

    /// A person's steer stored while the run waits on a releasable hold: send
    /// the provider one release, let it record the call's scripted result as
    /// the terminal late entry, and continue the run as for any held result.
    /// The stored steer is then delivered at the continued run's first step
    /// boundary. A released call gets no notice.
    pub(super) fn release_held_on_steer(
        &self,
        session: &str,
        caller: &str,
        first_mode: Option<&Mode>,
    ) -> Result<(), Killed> {
        if !self.world.serves(groups::HELD_RELEASE) || first_mode != Some(&Mode::Steer) {
            return Ok(());
        }
        let person = self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .is_some_and(|sess| {
                sess.senders
                    .iter()
                    .any(|sender| sender.module == sender_module(caller) && sender.person)
            });
        if !person {
            return Ok(());
        }
        let mut releases = self.world.held_releases.lock().unwrap();
        let Some(release) = releases.get_mut(session) else {
            return Ok(());
        };
        if !release.yields.is_empty() {
            return Ok(());
        }
        let arguments = release.arguments.clone();
        let mut replies = self.world.held_replies.lock().unwrap();
        let Some(reply) = replies.get_mut(&large::encoded(&arguments)) else {
            return Ok(());
        };
        let Some(call_key) = reply.call_key.clone().filter(|_| reply.late.is_none()) else {
            return Ok(());
        };
        let Some(result) = self
            .world
            .scripts
            .lock()
            .unwrap()
            .get(session)
            .and_then(|script| {
                script
                    .tool_calls()
                    .find(|call| call.arguments == arguments)
                    .map(|call| call.result.clone())
            })
        else {
            return Ok(());
        };
        release.yields.push(json!({"name":"tool.yield","arguments":{
            "call_key": call_key, "reason": "person_message"
        }}));
        reply.late = Some(ScriptedLateEntry::result(result));
        drop(replies);
        drop(releases);
        self.pull_late_entry(&arguments)
    }
}

impl FakeSubject {
    pub(super) fn install_held(&self, arguments: &Value, reason: &str) {
        self.world().held_replies.lock().unwrap().insert(
            large::encoded(arguments),
            HeldReply {
                reason: reason.into(),
                call_key: None,
                at: 0,
                late: None,
            },
        );
    }

    pub(super) fn observed_held(&self, arguments: &Value) -> Result<String, HarnessError> {
        self.world()
            .held_replies
            .lock()
            .unwrap()
            .get(&large::encoded(arguments))
            .and_then(|reply| reply.call_key.clone())
            .ok_or_else(|| HarnessError::new("no held reply was sent"))
    }

    pub(super) fn install_release(&self, session: &str, arguments: &Value) {
        self.world().held_releases.lock().unwrap().insert(
            session.into(),
            HeldRelease {
                arguments: arguments.clone(),
                yields: Vec::new(),
            },
        );
    }

    /// The requests the simulated provider received. This fake never stores a
    /// notice for a released call, so it reports none.
    pub(super) fn observed_release(
        &self,
        session: &str,
        arguments: &Value,
    ) -> Result<cortexkit_role_llm_runner_conformance::HeldReleaseObservation, HarnessError> {
        let call_key = self.observed_held(arguments)?;
        let world = self.world();
        let releases = world.held_releases.lock().unwrap();
        let release = releases
            .get(session)
            .ok_or_else(|| HarnessError::new("no held-release fixture"))?;
        let mut observation =
            cortexkit_role_llm_runner_conformance::HeldReleaseObservation::default();
        // The shared fake is compiled inside and outside the library, so
        // fill the non-exhaustive observation through its open field pattern.
        let cortexkit_role_llm_runner_conformance::HeldReleaseObservation {
            call_key: observed_key,
            yield_requests,
            ..
        } = &mut observation;
        *observed_key = call_key;
        *yield_requests = release.yields.clone();
        Ok(observation)
    }

    pub(super) fn publish_late(
        &self,
        arguments: &Value,
        entry: ScriptedLateEntry,
    ) -> Result<(), HarnessError> {
        let world = self.world();
        let mut replies = world.held_replies.lock().unwrap();
        let reply = replies
            .get_mut(&large::encoded(arguments))
            .ok_or_else(|| HarnessError::new("no held call"))?;
        reply.late = Some(entry);
        drop(replies);
        for module in self.modules.lock().unwrap().clone() {
            if module.alive.load(Ordering::SeqCst) {
                module
                    .pull_late_entry(arguments)
                    .map_err(|_| HarnessError::new("runner killed during intake"))?;
            }
        }
        Ok(())
    }
}
