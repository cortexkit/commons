use super::*;
use cortexkit_role_llm_runner::live::tool_outcomes;

#[derive(Clone, Debug)]
pub(super) struct Finish {
    pub(super) at: u64,
    pub(super) outcome: &'static str,
    pub(super) bytes: u64,
    pub(super) unanswered: Option<&'static str>,
}

pub(super) fn outcome(record: &Value) -> &'static str {
    if record["denied"] == true {
        tool_outcomes::DENIED
    } else if record["content"].get("error").is_some() || record["content"]["is_error"] == true {
        tool_outcomes::ERROR
    } else {
        tool_outcomes::OK
    }
}

pub(super) fn record(sess: &mut Sess, key: &str, record: &Value) {
    if record["call_outcomes"] == true {
        sess.call_outcomes.insert(
            key.into(),
            Finish {
                at: record["at"].as_u64().unwrap(),
                outcome: outcome(record),
                bytes: display::result_text(&record["content"]).len() as u64,
                unanswered: (record["denied"] == true).then_some("denied"),
            },
        );
    }
}

/// In the shared history profile, the fake writes parallel results as one message.
/// Each call's finish facts are already in the log while that message waits.
pub(super) fn batch(
    sess: &mut Sess,
    key: &str,
    body: &Value,
    run_id: &str,
    defects: &Defects,
) -> bool {
    let Some(keys) = sess
        .messages
        .iter()
        .find(|row| row.calls.len() > 1 && row.calls.iter().any(|k| k == key))
        .map(|row| row.calls.clone())
    else {
        return false;
    };
    sess.pending_call_results
        .insert(key.into(), body["content"][0].clone());
    if keys
        .iter()
        .all(|key| sess.pending_call_results.contains_key(key))
    {
        let parts: Vec<_> = keys
            .iter()
            .map(|key| sess.pending_call_results.remove(key).unwrap())
            .collect();
        sess.push(
            json!({"role": "user", "content": parts}),
            run_id,
            Vec::new(),
        );
    } else if defects.call_outcomes == Some("history_version") {
        sess.history_version += 1;
    }
    true
}

impl Module {
    pub(super) fn shown_finish(&self, sess: &Sess, key: &str) -> Option<Finish> {
        let mut finish = sess.call_outcomes.get(key)?.clone();
        let pending = sess.pending_call_results.contains_key(key);
        match self.world.defects.call_outcomes {
            Some("withheld") if pending => return None,
            Some("early_event") if pending && self.world.serves(groups::LIVE_EVENTS) => {
                // The first read races the finish notification and sees the old
                // state. Later reads catch up, so a polling check would miss it.
                if self
                    .call_outcomes_stale_seen
                    .lock()
                    .unwrap()
                    .insert((sess.name.clone(), key.into()))
                {
                    return None;
                }
            }
            Some("different_value") if pending => finish.bytes += 1,
            Some("withdrawn") if !pending => return None,
            Some("lost_on_restart") if self.replayed.load(Ordering::SeqCst) => return None,
            _ => {}
        }
        Some(finish)
    }
}
