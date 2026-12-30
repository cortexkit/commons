use super::*;
use cortexkit_role_routing::{
    account_continue::{ContinueAnswer, ContinueRequest, ExhaustedAccount},
    errors::SPEND_CHECK_UNAVAILABLE,
    ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPENDING_UNSETTLED_CONSUMER, SPEND_CHECK_WAIT_CONSUMER,
};

const OPT_IN: &str = "spend_check_only_opted_in";
const ADMISSION: &str = "spend_check_admission_not_recorded";
const CONTINUATION: &str = "spend_check_continuation_not_recorded";

async fn unavailable<R: RoutingRoute>(route: &R, params: &Value) -> Check {
    match route
        .request(ops::ROUTE_ACCOUNT_FOR, params)
        .await
        .map_err(|e| e.message)?
    {
        Reply::Error(error)
            if error.code == SPEND_CHECK_UNAVAILABLE && only_causes(error.detail.as_ref()) =>
        {
            Ok(())
        }
        other => Err(format!(
            "expected spend_check_unavailable error with nothing but causes in its detail: {other:?}"
        )),
    }
}

/// The refusal is no decision, so it says nothing more than why nobody can answer.
pub(super) fn only_causes(detail: Option<&Value>) -> bool {
    detail.is_none_or(|detail| {
        detail
            .as_object()
            .is_some_and(|detail| detail.keys().all(|member| member == "causes"))
    })
}

#[test]
fn a_refusal_that_is_no_decision_may_only_say_why() {
    assert!(only_causes(None));
    assert!(only_causes(Some(
        &json!({"causes": [{"code": "database_damaged"}]})
    )));
    assert!(!only_causes(Some(
        &json!({"causes": [], "retry_after_ms": 5})
    )));
    assert!(!only_causes(Some(&json!("later"))));
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn spend_check(&self, name: &str) -> Result<Ending, String> {
        let consumer = self.route_as(CONSUMER).await?;
        let unsettled = name.starts_with("spending_unsettled_");
        let continuation = name == CONTINUATION || name == "spending_unsettled_continuation";
        if continuation {
            let describe: RoleDescribe =
                answer(&consumer, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
            if !describe.serves(capabilities::ACCOUNT_CONTINUE) {
                return Ok(Ending::NotApplicable(
                    "router does not declare account_continue".into(),
                ));
            }
        } else if !unsettled && !matches!(name, ADMISSION | OPT_IN) {
            return Err(format!("unknown spending check {name}"));
        }
        let mut catalog = fixture::catalog();
        for account in &mut catalog.accounts {
            account.provider = fixture::PRICED_PROVIDER.to_owned();
            account.serves = vec![account.provider.clone()];
            account.method = "apikey".into();
        }
        let credentials: Vec<_> = catalog
            .accounts
            .iter()
            .cloned()
            .map(|account| crate::ContinueCredential::new(account, vec!["model-a".into()]))
            .collect();
        if continuation {
            catalog.accounts.truncate(1);
        }
        self.subject.configure_catalog(&catalog).await?;
        let selected = select(
            &consumer,
            &with(
                base(),
                "pin",
                json!(format!("{}/model-a", fixture::PRICED_PROVIDER)),
            ),
            "paid selection",
        )
        .await?;
        let stamp = RouteStamp::unscoped(&selected.runner.module);
        let words: &[&str] = if unsettled {
            &[
                SPENDING_UNSETTLED_CONSUMER,
                SPEND_CHECK_WAIT_CONSUMER,
                ACCOUNT_FINAL_ON_RESUME_CONSUMER,
            ]
        } else {
            &[SPEND_CHECK_WAIT_CONSUMER, ACCOUNT_FINAL_ON_RESUME_CONSUMER]
        };
        let Some(runner) = self
            .subject
            .route_with_consumer_capabilities(&stamp, words)
            .await?
        else {
            return Ok(Ending::NotApplicable(
                "adapter cannot set consumer_capabilities".into(),
            ));
        };
        let admission = json!({
            "admission_id":"paid-admission", "conversation_key":"paid-conversation",
            "decision_id":selected.decision_id, "provider":fixture::PRICED_PROVIDER, "model":"model-a"
        });
        let request = if continuation {
            let original: AccountForAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_FOR,
                &admission,
                "original admission",
            )
            .await?;
            let _: AccountObserveAnswer = answer(&runner, ops::ROUTE_ACCOUNT_OBSERVE, &json!({
                "event_id":"paid-run-started", "kind":"admission_started", "admission_id":"paid-admission",
                "run_id":"paid-run", "served_account_id":original.account.account_id,
                "credential_id":original.account.credential_id, "observed_at_ms":now_ms()
            }), "started run").await?;
            self.subject
                .configure_continue_credentials(&credentials)
                .await?;
            serde_json::to_value(ContinueRequest::new(
                "paid-run",
                "paid-admission",
                "paid-conversation",
                &selected.decision_id,
                ExhaustedAccount::new(
                    &original.account.credential_id,
                    &original.account.account_id,
                    "five_hour",
                    now_ms(),
                )
                .with_resets_at_ms(now_ms() + 300_000),
                "paid-selection",
            ))
            .unwrap()
        } else {
            admission.clone()
        };
        if unsettled {
            return self
                .spending_unsettled(name, &runner, &stamp, request, catalog)
                .await;
        }
        let before = self.subject.spend_check_effects().await?;
        if before.is_none() && name != OPT_IN {
            return Ok(Ending::NotApplicable(
                "adapter cannot observe records and placements".into(),
            ));
        }
        if !self.subject.configure_spend_check_outage(true).await? {
            return Ok(Ending::NotApplicable(
                "adapter cannot make a spending check unavailable".into(),
            ));
        }
        unavailable(&runner, &request).await?;
        if name == OPT_IN {
            // Each with an admission of its own: the router repeats a recorded answer.
            for (admission_id, words, whose) in [
                ("paid-older", vec![], "a route that names nothing"),
                (
                    "paid-one-word",
                    vec![SPEND_CHECK_WAIT_CONSUMER],
                    "a route that names spend-check-wait/v1 without account-final-on-resume/v1",
                ),
            ] {
                let mut request = request.clone();
                request["admission_id"] = json!(admission_id);
                request["conversation_key"] = json!(admission_id);
                let older = self
                    .subject
                    .route_with_consumer_capabilities(&stamp, &words)
                    .await?
                    .ok_or("adapter stopped opening capability-stamped routes")?;
                let _: AccountForAnswer = answer(
                    &older,
                    ops::ROUTE_ACCOUNT_FOR,
                    &request,
                    &format!("{whose} must still be admitted"),
                )
                .await?;
            }
        } else {
            let after = self.subject.spend_check_effects().await?;
            if before != after {
                return Err(format!(
                    "unanswered spending check recorded or placed work: {before:?} -> {after:?}"
                ));
            }
            if !self.subject.configure_spend_check_outage(false).await? {
                return Err(
                    "adapter cannot restore the budget owner after arming the outage".into(),
                );
            }
            if continuation {
                let retry: ContinueAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &request,
                    "retry of the same selection id",
                )
                .await?;
                if !matches!(retry, ContinueAnswer::Offer(_)) {
                    return Err(format!("same selection id was not judged anew: {retry:?}"));
                }
            } else {
                let retry: AccountForAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &request,
                    "retry of the same admission id",
                )
                .await?;
                if retry.admission.id != "paid-admission" {
                    return Err(format!(
                        "admission retry returned a different id: {retry:?}"
                    ));
                }
            }
        }
        Ok(Ending::Passed)
    }
}
