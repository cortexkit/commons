use super::*;
use cortexkit_role_routing_conformance::{
    wire::{
        observe::ResetsAtSource,
        pool_reset::{build_pool_reset, EligibleAccount},
    },
    PoolResetFixture, PoolResetOutcome,
};

pub(super) fn baseline(fixture: &PoolResetFixture) -> Option<u64> {
    let quota_time = fixture
        .sign_ins
        .iter()
        .filter(|sign_in| sign_in.usable)
        .flat_map(|sign_in| &sign_in.blocking_windows)
        .any(|window| {
            window
                .resets_at_source
                .is_some_and(ResetsAtSource::is_stated_reset)
        });
    (quota_time || fixture.outcome == PoolResetOutcome::ConcurrencyRefusal)
        .then(|| now_ms() + 5_000)
}

impl FakeRoute {
    pub(super) fn pool_reset_reply(
        &self,
        fixture: &PoolResetFixture,
        time: Option<u64>,
    ) -> Result<Value, Refusal> {
        let mut sign_ins = fixture.sign_ins.clone();
        if self.fault("pool_reset_counts_sign_ins") {
            sign_ins[1].account_id = "duplicate";
        }
        if self.fault("pool_reset_takes_first_window") {
            sign_ins[0].blocking_windows.truncate(1);
        }
        if self.fault("pool_reset_uses_retry_after") {
            sign_ins[0].blocking_windows[0].resets_at_source = Some(ResetsAtSource::Body);
        }
        if self.fault("pool_reset_uses_unsourced_time") {
            sign_ins[1].blocking_windows[0].resets_at_source = Some(ResetsAtSource::Header);
        }
        let eligible: Vec<_> = sign_ins
            .iter()
            .filter(|sign_in| sign_in.usable || self.fault("pool_reset_counts_broken_sign_in"))
            .map(|sign_in| EligibleAccount::new(sign_in.account_id, &sign_in.blocking_windows))
            .collect();
        let mut snapshot = build_pool_reset(fixture.count_known.then_some(eligible.as_slice()))
            .map(|value| serde_json::to_value(value).unwrap());
        if self.fault("pool_reset_uses_failed_account") {
            snapshot.as_mut().unwrap()["resets_at_ms"] =
                json!(sign_ins[0].blocking_windows[0].resets_at_ms);
        }
        if self.fault("pool_reset_time_without_window") {
            snapshot
                .as_mut()
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("limit_window");
        }
        if self.fault("pool_reset_guesses_one") {
            snapshot = Some(json!({"accounts":1}));
        }
        let time = if self.fault("pool_reset_changes_reset_at_ms")
            || self.fault("pool_reset_changes_until_ms")
        {
            snapshot
                .as_ref()
                .and_then(|value| value["resets_at_ms"].as_u64())
        } else {
            time
        };

        if fixture.outcome == PoolResetOutcome::ContinuationHold {
            let mut hold =
                json!({"kind":"hold","routing_code":"account_pool_exhausted","detail":{}});
            if let Some(time) = time {
                hold["until_ms"] = json!(time);
            }
            if let Some(snapshot) = snapshot {
                hold["pool_reset"] = snapshot;
            }
            return Ok(hold);
        }
        let concurrency = fixture.outcome == PoolResetOutcome::ConcurrencyRefusal;
        let mut refusal = if concurrency {
            Refusal::no_route(NoRouteReason::ConcurrencyFull, time)
        } else {
            Refusal::account_pool_exhausted(time)
        };
        if !concurrency || self.fault("pool_reset_on_concurrency") {
            if let Some(snapshot) = snapshot {
                refusal.detail.insert("pool_reset".into(), snapshot);
            }
        }
        Err(refusal)
    }
}
