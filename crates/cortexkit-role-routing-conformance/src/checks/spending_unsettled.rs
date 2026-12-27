use super::*;
use crate::subject::Catalog;
use cortexkit_role_routing::{
    account_continue::ContinueAnswer,
    errors::{SpendingUnsettled, SPENDING_UNSETTLED},
    ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPENDING_UNSETTLED_CONSUMER, SPEND_CHECK_WAIT_CONSUMER,
};

const RETRY_AFTER_MS: i64 = 1_731;

async fn refused<R: RoutingRoute>(
    route: &R,
    request: &Value,
    delay: i64,
) -> Result<SpendingUnsettled, String> {
    let reply = route
        .request(ops::ROUTE_ACCOUNT_FOR, request)
        .await
        .map_err(|e| e.message)?;
    let Reply::Error(error) = reply else {
        return Err("a spending wait granted or recorded an account answer".into());
    };
    if error.code != SPENDING_UNSETTLED {
        return Err(format!("expected spending_unsettled, got {}", error.code));
    }
    let detail = error.detail.ok_or("missing spending_unsettled detail")?;
    if detail.as_object().map(|object| object.len()) != Some(2)
        || detail["retry_after_ms"].as_i64() != Some(delay)
    {
        return Err("spending_unsettled did not forward the expected delay and choice".into());
    }
    serde_json::from_value(detail).map_err(|e| format!("invalid spending_unsettled detail: {e}"))
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn spending_unsettled(
        &self,
        name: &str,
        runner: &S::Route,
        stamp: &RouteStamp,
        mut request: Value,
        mut catalog: Catalog,
    ) -> Result<Ending, String> {
        let Some(before) = self.subject.spend_check_effects().await? else {
            return Ok(Ending::NotApplicable(
                "adapter cannot observe records and placements".into(),
            ));
        };
        let Some(checks) = self.subject.spending_unsettled_checks().await? else {
            return Ok(Ending::NotApplicable(
                "adapter cannot observe budget questions".into(),
            ));
        };
        if !self
            .subject
            .configure_spending_unsettled(Some(RETRY_AFTER_MS))
            .await?
        {
            return Ok(Ending::NotApplicable(
                "adapter cannot set up a spending wait".into(),
            ));
        }
        let first = refused(runner, &request, RETRY_AFTER_MS).await?;
        if self.subject.spend_check_effects().await? != Some(before) {
            return Err("spending_unsettled recorded an answer or placed work".into());
        }
        let after = self
            .subject
            .spending_unsettled_checks()
            .await?
            .ok_or("budget observations disappeared")?;
        let [checked] = after.strip_prefix(checks.as_slice()).unwrap_or_default() else {
            return Err("router did not stop after the first budget question".into());
        };
        if !checked.accepts_wait {
            return Err(
                "the budget route omitted spending-unsettled/v1 for an opted-in caller".into(),
            );
        }

        if name == "spending_unsettled_opt_in" {
            let too_few = [
                vec![],
                vec![SPEND_CHECK_WAIT_CONSUMER, ACCOUNT_FINAL_ON_RESUME_CONSUMER],
                vec![SPENDING_UNSETTLED_CONSUMER],
                vec![SPENDING_UNSETTLED_CONSUMER, SPEND_CHECK_WAIT_CONSUMER],
            ];
            for (index, words) in too_few.iter().enumerate() {
                let route = self
                    .subject
                    .route_with_consumer_capabilities(stamp, words)
                    .await?
                    .ok_or("adapter stopped opening capability-stamped routes")?;
                let mut repeat = request.clone();
                repeat["choice"] = json!(first.choice);
                match route
                    .request(ops::ROUTE_ACCOUNT_FOR, &repeat)
                    .await
                    .map_err(|e| e.message)?
                {
                    Reply::Error(error)
                        if error.code == "invalid_request"
                            && error
                                .detail
                                .as_ref()
                                .is_some_and(|detail| detail["field"] == "choice") => {}
                    _ => return Err(
                        "a route without all three consumer words did not refuse choice by name"
                            .into(),
                    ),
                }
                let _: AccountForAnswer = answer(
                    &route,
                    ops::ROUTE_ACCOUNT_FOR,
                    &request,
                    "a route without all three words must still be admitted",
                )
                .await?;
                // Use a fresh question so a grant on one route cannot mask an opt-in bug on the next.
                request["admission_id"] = json!(format!("paid-admission-{index}"));
                request["conversation_key"] = request["admission_id"].clone();
            }
            let all = self
                .subject
                .spending_unsettled_checks()
                .await?
                .ok_or("budget observations disappeared")?;
            let legacy_checks = all
                .strip_prefix(after.as_slice())
                .ok_or("budget observations changed")?;
            if legacy_checks.len() != too_few.len()
                || legacy_checks.iter().any(|question| question.accepts_wait)
            {
                return Err(
                    "router asked for wait without all three caller words, or checked a refused choice"
                        .into(),
                );
            }
            return Ok(Ending::Passed);
        }

        request["choice"] = json!(first.choice);
        if !self.subject.configure_spending_unsettled(None).await? {
            return Err("adapter cannot restore the allowing budget answer".into());
        }
        if name == "spending_unsettled_changed_choice" {
            catalog
                .accounts
                .retain(|account| account.credential_id != checked.credential_id);
            self.subject.configure_catalog(&catalog).await?;
        }
        if name == "spending_unsettled_unanswered_choice"
            && !self.subject.configure_spend_check_outage(true).await?
        {
            return Ok(Ending::NotApplicable(
                "adapter cannot silence the budget owner".into(),
            ));
        }
        if matches!(
            name,
            "spending_unsettled_changed_choice" | "spending_unsettled_unanswered_choice"
        ) {
            let again = refused(runner, &request, 1_000).await?;
            if again.choice != first.choice
                || self.subject.spend_check_effects().await? != Some(before)
            {
                return Err(
                    "refusal of the retry lost the original choice or recorded a decision".into(),
                );
            }
            if name == "spending_unsettled_changed_choice"
                && self.subject.spending_unsettled_checks().await?.as_ref() != Some(&after)
            {
                return Err("router asked the budget owner about a different choice".into());
            }
            return Ok(Ending::Passed);
        }

        let granted: Value = answer(
            runner,
            ops::ROUTE_ACCOUNT_FOR,
            &request,
            "same choice and id after allow",
        )
        .await?;
        if name == "spending_unsettled_continuation" {
            if !matches!(
                serde_json::from_value::<ContinueAnswer>(granted.clone()),
                Ok(ContinueAnswer::Offer(_))
            ) {
                return Err(
                    "the same continuation selection did not offer an account after allow".into(),
                );
            }
        } else if granted["admission"]["id"] != request["admission_id"] {
            return Err("the same admission id was not granted after allow".into());
        }
        // The metadata on a replay does not change the recorded question.
        request.as_object_mut().unwrap().remove("choice");
        let asked = self.subject.spending_unsettled_checks().await?;
        let replay: Value = answer(
            runner,
            ops::ROUTE_ACCOUNT_FOR,
            &request,
            "recorded grant replay",
        )
        .await?;
        // A second grant can look like the first one, but it asks for the money again.
        if replay != granted || self.subject.spending_unsettled_checks().await? != asked {
            return Err("the recorded grant wasn't repeated when the replay omitted choice".into());
        }
        Ok(Ending::Passed)
    }
}
