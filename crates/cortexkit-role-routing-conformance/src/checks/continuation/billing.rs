use super::*;
use crate::{checks::spend_check::only_causes, ContinueCredential};
use cortexkit_role_routing::{
    errors::SPEND_CHECK_UNAVAILABLE, ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPEND_CHECK_WAIT_CONSUMER,
};

const BILLING: &str = "billing_exhausted";
const HELD_ACCOUNT: &str = "account-6";
const SPEND_WORDS: &[&str] = &[SPEND_CHECK_WAIT_CONSUMER, ACCOUNT_FINAL_ON_RESUME_CONSUMER];

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn continue_billing_check(
        &self,
        name: &str,
        consumer: &S::Route,
        describe: &RoleDescribe,
        mut request: ContinueRequest,
    ) -> Result<Ending, String> {
        let all = fixture::billing_continue_credentials();
        let credentials: Vec<_> = match name {
            "continue_billing" => all
                .iter()
                .filter(|c| c.account.account_id != "account-7")
                .cloned()
                .collect(),
            "continue_billing_chain" => all[..3].to_vec(),
            "continue_billing_never_returns" | "continue_billing_asks_for_the_new_key" => {
                all[..2].to_vec()
            }
            "continue_billing_without_another_key" => vec![all[0].clone(), all[3].clone()],
            _ => return Err(format!("unknown billing continuation check {name}")),
        };
        let spending = name == "continue_billing_asks_for_the_new_key";
        let words = if spending { SPEND_WORDS } else { &[] };
        let Some(runner) = self
            .billing_start(consumer, describe, &credentials, words, &mut request)
            .await?
        else {
            return Ok(Ending::NotApplicable(
                "adapter cannot set consumer_capabilities".into(),
            ));
        };
        if spending {
            return self
                .billing_spending(&runner, describe, request, &credentials)
                .await;
        }

        let (reply, first) = billing_reply(&runner, &request).await?;
        if name == "continue_billing_without_another_key" {
            match reply {
                ContinueAnswer::Hold(_) if first.get("until_ms").is_none() => {}
                ContinueAnswer::Refuse(_) => {}
                other => return Err(format!(
                    "billing with only a subscription sign-in left must hold without until_ms or refuse, got {other:?}"
                )),
            }
            return Ok(Ending::Passed);
        }
        let offer = billing_offer(reply, &request, &credentials)?;
        match name {
            "continue_billing" => {
                same_id_replays(&runner, &json!(request), &first, "billing offer").await?;
            }
            "continue_billing_chain" => {
                let mut second = request.clone();
                billing_switch(&runner, describe, &mut second, offer).await?;
                let (reply, _) = billing_reply(&runner, &second).await?;
                let third = billing_offer(reply, &second, &credentials)?;
                if third.credential_id == request.exhausted.credential_id
                    || third.decision_id == request.previous_decision_id
                {
                    return Err(
                        "second billing continuation reused the first key or decision".into(),
                    );
                }

                // Start a separate run with two keys. The first run already got
                // an offer for this pause, so it has no reason to ask again.
                self.fresh().await?;
                let consumer = self.route_as(CONSUMER).await?;
                let pair = &credentials[..2];
                let runner = self
                    .billing_start(&consumer, describe, pair, &[], &mut request)
                    .await?
                    .ok_or("adapter could not open the continuation route")?;
                let (reply, _) = billing_reply(&runner, &request).await?;
                let offer = billing_offer(reply, &request, pair)?;
                billing_switch(&runner, describe, &mut request, offer).await?;
                let (reply, _) = billing_reply(&runner, &request).await?;
                if matches!(reply, ContinueAnswer::Offer(_)) {
                    return Err(format!("second billing continuation offered a key after both keys ran empty: {reply:?}"));
                }
            }
            "continue_billing_never_returns" => {
                let first_key = request.exhausted.credential_id.clone();
                billing_switch(&runner, describe, &mut request, offer).await?;
                if !self
                    .subject
                    .restore_continue_billing_credit(&first_key)
                    .await?
                {
                    return Ok(Ending::NotApplicable(
                        "adapter cannot restore billing credit".into(),
                    ));
                }
                let (reply, _) = billing_reply(&runner, &request).await?;
                if matches!(reply, ContinueAnswer::Offer(_)) {
                    return Err(format!("the run got an offer after its previously refused key regained credit: {reply:?}"));
                }
            }
            _ => unreachable!("handled above"),
        }
        Ok(Ending::Passed)
    }

    async fn billing_start(
        &self,
        consumer: &S::Route,
        describe: &RoleDescribe,
        credentials: &[ContinueCredential],
        words: &[&str],
        request: &mut ContinueRequest,
    ) -> Result<Option<S::Route>, String> {
        let catalog = fixture::billing_continue_catalog(credentials);
        let Some(runner) = self
            .prepare_continuation(consumer, catalog, &credentials[0], words, request)
            .await?
        else {
            return Ok(None);
        };
        self.subject
            .configure_continue_credentials(credentials)
            .await?;
        if credentials
            .iter()
            .any(|c| c.account.account_id == HELD_ACCOUNT)
        {
            self.subject
                .block_account(HELD_ACCOUNT, Some(now_ms() + 300_000))
                .await?;
        }
        record_billing_refusal(&runner, describe, request, "billing-first-refusal").await?;
        Ok(Some(runner))
    }

    async fn billing_spending(
        &self,
        runner: &S::Route,
        describe: &RoleDescribe,
        mut request: ContinueRequest,
        credentials: &[ContinueCredential],
    ) -> Result<Ending, String> {
        let Some(before) = self.subject.spending_unsettled_checks().await? else {
            return Ok(Ending::NotApplicable(
                "adapter cannot observe budget questions".into(),
            ));
        };
        if !self.subject.configure_spend_check_denial(true).await? {
            return Ok(Ending::NotApplicable(
                "adapter cannot deny a budget extension".into(),
            ));
        }
        let (reply, first) = billing_reply(runner, &request).await?;
        if matches!(reply, ContinueAnswer::Offer(_)) {
            return Err("billing continuation offered a key after a spending denial".into());
        }
        let spare = &credentials[1].account.credential_id;
        self.billing_spending_question(&before, spare).await?;
        if !self.subject.configure_spend_check_denial(false).await? {
            return Err("adapter cannot restore the allowing budget answer".into());
        }
        let denied_questions = self.subject.spending_unsettled_checks().await?;
        same_id_replays(runner, &json!(request), &first, "billing denial").await?;
        if self.subject.spending_unsettled_checks().await? != denied_questions {
            return Err("a stored billing denial asked the budget owner again".into());
        }

        // An unanswered question is not a stored answer. Use a separate run
        // so replaying the recorded denial cannot mask the outage.
        self.fresh().await?;
        let consumer = self.route_as(CONSUMER).await?;
        let runner = self
            .billing_start(&consumer, describe, credentials, SPEND_WORDS, &mut request)
            .await?
            .ok_or("adapter stopped opening capability-stamped routes")?;
        let before = self
            .subject
            .spending_unsettled_checks()
            .await?
            .ok_or("budget observations disappeared")?;
        if !self.subject.configure_spend_check_outage(true).await? {
            return Ok(Ending::NotApplicable(
                "adapter cannot leave a budget question unanswered".into(),
            ));
        }
        let params = json!(request);
        let reply = runner
            .request(ops::ROUTE_ACCOUNT_FOR, &params)
            .await
            .map_err(|e| e.message)?;
        if !matches!(&reply, Reply::Error(error) if error.code == SPEND_CHECK_UNAVAILABLE && only_causes(error.detail.as_ref()))
        {
            return Err(format!("unanswered billing spending question must not offer or record an answer: {reply:?}"));
        }
        self.billing_spending_question(&before, spare).await?;
        if !self.subject.configure_spend_check_outage(false).await? {
            return Err("adapter cannot restore the budget owner after arming the outage".into());
        }
        let before = self
            .subject
            .spending_unsettled_checks()
            .await?
            .ok_or("budget observations disappeared")?;
        let (reply, _) = billing_reply(&runner, &request).await?;
        billing_offer(reply, &request, credentials)?;
        self.billing_spending_question(&before, spare).await?;
        Ok(Ending::Passed)
    }

    async fn billing_spending_question(
        &self,
        before: &[crate::SpendingQuestion],
        spare: &str,
    ) -> Check {
        let after = self
            .subject
            .spending_unsettled_checks()
            .await?
            .ok_or("budget observations disappeared")?;
        let asked = after
            .strip_prefix(before)
            .ok_or("budget observations changed")?;
        if asked.is_empty() || asked.iter().any(|question| question.credential_id != spare) {
            return Err(format!(
                "billing spending question must name the new key {spare}, got {asked:?}"
            ));
        }
        Ok(())
    }
}

async fn billing_switch<R: RoutingRoute>(
    runner: &R,
    describe: &RoleDescribe,
    request: &mut ContinueRequest,
    offer: ContinueOffer,
) -> Check {
    request.previous_decision_id = offer.decision_id;
    request.selection_id = "billing-second-selection".into();
    request.exhausted =
        ExhaustedAccount::new(offer.credential_id, offer.account, BILLING, now_ms());
    observe_continue_started(runner, request, "billing-switched").await?;
    record_billing_refusal(runner, describe, request, "billing-second-refusal").await
}

async fn record_billing_refusal<R: RoutingRoute>(
    runner: &R,
    describe: &RoleDescribe,
    request: &mut ContinueRequest,
    event_id: &str,
) -> Check {
    request.exhausted.observed_at_ms = now_ms();
    if describe.serves(capabilities::OBSERVE_CREDENTIAL_REFUSED) {
        let _: AccountObserveAnswer = answer(
            runner,
            ops::ROUTE_ACCOUNT_OBSERVE,
            &json!({
                "event_id":event_id, "kind":"credential_refused", "provider_code":"billing_exhausted",
                "admission_id":request.admission_id, "run_id":request.run_id,
                "served_account_id":request.exhausted.account, "credential_id":request.exhausted.credential_id,
                "observed_at_ms":request.exhausted.observed_at_ms
            }),
            "empty key observation",
        )
        .await?;
    }
    Ok(())
}

async fn billing_reply<R: RoutingRoute>(
    runner: &R,
    request: &ContinueRequest,
) -> Result<(ContinueAnswer, Value), String> {
    let raw: Value = answer(
        runner,
        ops::ROUTE_ACCOUNT_FOR,
        &json!(request),
        "billing continuation",
    )
    .await?;
    let reply =
        serde_json::from_value(raw.clone()).map_err(|e| format!("invalid billing answer: {e}"))?;
    Ok((reply, raw))
}

fn billing_offer(
    reply: ContinueAnswer,
    request: &ContinueRequest,
    credentials: &[ContinueCredential],
) -> Result<ContinueOffer, String> {
    let ContinueAnswer::Offer(offer) = reply else {
        return Err(format!(
            "a compatible key exists, expected a billing offer, got {reply:?}"
        ));
    };
    if offer.credential_id == request.exhausted.credential_id
        || offer.account == request.exhausted.account
    {
        return Err("billing offer names the empty key".into());
    }
    let offered = offer_credential(&offer, credentials)?;
    let original = &credentials[0];
    if offer.account == HELD_ACCOUNT {
        return Err("billing offer names a key under a known hold".into());
    }
    if offered.account.provider != original.account.provider
        || offered.account.method != "apikey"
        || !offered.models.contains(&original.models[0])
    {
        return Err("billing offer changes provider, auth method or model eligibility".into());
    }
    if offer.decision_id.is_empty()
        || offer.decision_id == request.previous_decision_id
        || offer.valid_until_ms <= now_ms()
    {
        return Err("billing offer must name a new decision and future deadline".into());
    }
    Ok(offer)
}
