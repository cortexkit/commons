use super::*;
use crate::{PoolResetFixture, PoolResetOutcome, PoolResetSignIn};
use cortexkit_role_routing::{
    account_continue::{ContinueRequest, ExhaustedAccount},
    observe::ResetsAtSource,
    pool_reset::{BlockingWindow, PoolReset},
};

fn sign_in(account_id: &'static str, credential_id: &'static str, at: u64) -> PoolResetSignIn {
    PoolResetSignIn {
        account_id,
        credential_id,
        usable: true,
        blocking_windows: vec![BlockingWindow::new(
            "five_hour",
            Some(at),
            Some(ResetsAtSource::Header),
        )],
    }
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn pool_reset_check(&self, name: &str) -> Result<Ending, String> {
        use PoolResetOutcome::{ConcurrencyRefusal, ContinuationHold, QuotaRefusal};
        let short = now_ms() + 300_000;
        let long = short + 300_000;
        let mut fixture = PoolResetFixture {
            outcome: QuotaRefusal,
            provider: fixture::SUBSCRIPTION_PROVIDER,
            model: "model-c",
            sign_ins: vec![sign_in("account-1", "credential-1", long)],
            count_known: true,
        };
        let expected = match name {
            "pool_reset_distinct_accounts" => {
                fixture
                    .sign_ins
                    .push(sign_in("account-1", "credential-2", long));
                Some((1, Some(long), Some("five_hour")))
            }
            "pool_reset_working_sign_ins" => {
                let mut unusable = sign_in("account-2", "credential-2", short);
                unusable.usable = false;
                fixture.sign_ins.push(unusable);
                Some((1, Some(long), Some("five_hour")))
            }
            "pool_reset_earliest_account" | "pool_reset_hold_keeps_recheck" => {
                fixture.outcome = ContinuationHold;
                fixture
                    .sign_ins
                    .push(sign_in("account-2", "credential-2", short));
                Some((2, Some(short), Some("five_hour")))
            }
            "pool_reset_last_window" => {
                fixture.sign_ins[0].blocking_windows[0].resets_at_ms = Some(short);
                fixture.sign_ins[0]
                    .blocking_windows
                    .push(BlockingWindow::new(
                        "seven_day",
                        Some(long),
                        Some(ResetsAtSource::Body),
                    ));
                Some((1, Some(long), Some("seven_day")))
            }
            "pool_reset_provider_time_only" => {
                fixture.sign_ins[0].blocking_windows[0].resets_at_source =
                    Some(ResetsAtSource::RetryAfter);
                let mut unsourced = sign_in("account-2", "credential-2", short);
                unsourced.blocking_windows[0].resets_at_source = None;
                fixture.sign_ins.push(unsourced);
                Some((2, None, None))
            }
            "pool_reset_unknown_count" => {
                fixture.count_known = false;
                None
            }
            "pool_reset_quota_only" => {
                fixture.outcome = ConcurrencyRefusal;
                fixture.sign_ins[0].blocking_windows.clear();
                None
            }
            "pool_reset_time_needs_window" | "pool_reset_refusal_keeps_recheck" => {
                Some((1, Some(long), Some("five_hour")))
            }
            _ => return Err(format!("unknown pool reset check {name}")),
        };

        let runner = self.route_as(fixture::RUNNER_ONE).await?;
        let admission = Self::account_for(
            "pool-reset-admission",
            "pool-reset-conversation",
            fixture.model,
        );
        let continue_request = if fixture.outcome == ContinuationHold {
            let describe: RoleDescribe =
                answer(&runner, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
            if !describe.serves(capabilities::ACCOUNT_CONTINUE) {
                return Ok(Ending::NotApplicable(
                    "role.describe does not declare account_continue".into(),
                ));
            }
            let mut catalog = fixture::hold_catalog();
            catalog
                .accounts
                .retain(|account| account.account_id == "account-1");
            self.subject.configure_catalog(&catalog).await?;
            let admitted: AccountForAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_FOR,
                &admission,
                "original admission",
            )
            .await?;
            let request = ContinueRequest::new(
                "pool-reset-run",
                "pool-reset-admission",
                "pool-reset-conversation",
                &admitted.reason.decision_id,
                ExhaustedAccount::new(
                    &admitted.account.credential_id,
                    &admitted.account.account_id,
                    "five_hour",
                    now_ms(),
                )
                .with_resets_at_ms(long),
                "pool-reset-selection",
            );
            let _: AccountObserveAnswer = answer(&runner, ops::ROUTE_ACCOUNT_OBSERVE, &json!({
                "event_id":"pool-reset-started", "kind":"admission_started", "admission_id":request.admission_id,
                "run_id":request.run_id, "served_account_id":admitted.account.account_id,
                "credential_id":admitted.account.credential_id, "observed_at_ms":now_ms()
            }), "original run started").await?;
            Some(serde_json::to_value(request).unwrap())
        } else {
            None
        };
        let Some(baseline) = self.subject.prepare_pool_reset(&fixture).await? else {
            return Ok(Ending::NotApplicable(
                "adapter cannot prepare the pool reset facts".into(),
            ));
        };

        let (snapshot, time, time_name) = match fixture.outcome {
            ContinuationHold => {
                let hold: Value = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &continue_request.unwrap(),
                    "continuation hold",
                )
                .await?;
                if hold["kind"] != "hold" || hold["routing_code"] != "account_pool_exhausted" {
                    return Err(format!("expected a quota continuation hold, got {hold}"));
                }
                if hold["detail"].get("pool_reset").is_some() {
                    return Err(
                        "a continuation hold carries pool_reset beside until_ms, not in detail"
                            .into(),
                    );
                }
                (
                    hold.get("pool_reset").cloned(),
                    hold.get("until_ms").cloned(),
                    "until_ms",
                )
            }
            QuotaRefusal | ConcurrencyRefusal => {
                let code = if fixture.outcome == QuotaRefusal {
                    RefusalCode::AccountPoolExhausted
                } else {
                    RefusalCode::NoRoute
                };
                let refusal = refused(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &admission,
                    code,
                    "account admission",
                )
                .await?;
                if fixture.outcome == ConcurrencyRefusal
                    && refusal.detail.get("reason") != Some(&json!("concurrency_full"))
                {
                    return Err(format!(
                        "expected a concurrency refusal, got {:?}",
                        refusal.detail
                    ));
                }
                (
                    refusal.detail.get("pool_reset").cloned(),
                    refusal.detail.get("reset_at_ms").cloned(),
                    "reset_at_ms",
                )
            }
        };

        if time != baseline.recheck_at_ms.map(|ms| json!(ms)) {
            return Err(format!(
                "{time_name} changed: expected {:?}, got {time:?}",
                baseline.recheck_at_ms
            ));
        }
        match (expected, snapshot) {
            (None, None) => {}
            (Some(wanted), Some(value)) => {
                let decoded: PoolReset = serde_json::from_value(value.clone())
                    .map_err(|e| format!("malformed pool_reset {value}: {e}"))?;
                let actual = (
                    decoded.accounts().get(),
                    decoded.resets_at_ms(),
                    decoded.limit_window(),
                );
                if actual != wanted {
                    return Err(format!("pool_reset {actual:?} does not match {wanted:?}"));
                }
            }
            (Some(wanted), None) => return Err(format!("missing pool_reset {wanted:?}")),
            (None, Some(value)) => return Err(format!("unexpected pool_reset {value}")),
        }
        Ok(Ending::Passed)
    }
}

#[cfg(test)]
mod tests;
