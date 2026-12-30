use super::*;
use crate::{KeySearchBudget, KeySearchReply};
use cortexkit_role_routing::errors::SpendLimitReached;

const WORD: &str = "spend-keys-exhausted/v1";

async fn budget_error<R: RoutingRoute>(
    route: &R,
    request: &Value,
    code: &str,
) -> Result<Value, String> {
    match route
        .request(ops::ROUTE_ACCOUNT_FOR, request)
        .await
        .map_err(|e| e.message)?
    {
        Reply::Error(error) if error.code == code => Ok(error.detail.unwrap_or_else(|| json!({}))),
        other => Err(format!("expected {code}, got {other:?}")),
    }
}

async fn admitted<R: RoutingRoute>(route: &R, request: &Value) -> Result<AccountForAnswer, String> {
    answer(route, ops::ROUTE_ACCOUNT_FOR, request, "account admission").await
}

async fn observe<R: RoutingRoute>(route: &R, grant: &AccountForAnswer, kind: &str) -> Check {
    let _: AccountObserveAnswer = answer(route, ops::ROUTE_ACCOUNT_OBSERVE, &json!({
        "event_id": format!("{}-{kind}", grant.admission.id), "kind": kind,
        "admission_id": grant.admission.id, "run_id": format!("run-{}", grant.admission.id),
        "served_account_id": grant.account.account_id, "credential_id": grant.account.credential_id,
        "observed_at_ms": now_ms(),
    }), kind).await?;
    Ok(())
}

fn assert_limit(detail: Value, id: &str, exhausted: bool) -> Check {
    let decoded: SpendLimitReached =
        serde_json::from_value(detail.clone()).map_err(|e| e.to_string())?;
    if decoded.limit.id.as_deref() != Some(id)
        || detail.get("keys_exhausted") != exhausted.then_some(&Value::Bool(true))
    {
        return Err(format!(
            "expected limit {id}, keys exhausted={exhausted}: {detail}"
        ));
    }
    Ok(())
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn key_search(&self, name: &str) -> Result<Ending, String> {
        use KeySearchReply::*;
        let consumer = self.route_as(CONSUMER).await?;
        let other_key = matches!(
            name,
            "key_search_provisional"
                | "key_search_unknown_or_foreign_admission"
                | "key_search_full_list"
                | "key_search_repeat_after_prior_end"
        );
        let describe: RoleDescribe =
            answer(&consumer, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
        if other_key && !describe.serves(capabilities::ACCOUNT_FOR_OTHER_KEY) {
            return Ok(Ending::NotApplicable(
                "router does not declare account_for_other_key".into(),
            ));
        }
        let no_card = describe.serves(capabilities::ACCOUNT_FOR_CARD);
        let mut catalog = fixture::catalog();
        let count = match name {
            "key_search_full_list" => 64,
            "key_search_wider_limit" | "key_search_provisional" => 3,
            _ => 2,
        };
        let template = catalog.accounts[0].clone();
        catalog.accounts = (0..count)
            .map(|i| {
                let mut account = template.clone();
                account.provider = fixture::PRICED_PROVIDER.into();
                account.serves = vec![account.provider.clone()];
                account.account_id = format!("search-account-{i}");
                account.credential_id = format!("search-key-{i}");
                account.method = "apikey".into();
                account
            })
            .collect();
        self.subject.configure_catalog(&catalog).await?;
        let select = select(
            &consumer,
            &with(
                base(),
                "pin",
                json!(format!("{}/model-a", fixture::PRICED_PROVIDER)),
            ),
            "paid route",
        )
        .await?;
        let stamp = RouteStamp::unscoped(&select.runner.module);
        let Some(mut runner) = self
            .subject
            .route_with_consumer_capabilities(
                &stamp,
                &[
                    WORD,
                    cortexkit_role_routing::SPEND_CHECK_WAIT_CONSUMER,
                    cortexkit_role_routing::ACCOUNT_FINAL_ON_RESUME_CONSUMER,
                ],
            )
            .await?
        else {
            return Ok(Ending::NotApplicable(
                "adapter cannot set consumer_capabilities".into(),
            ));
        };
        let a = "search-key-0";
        let b = "search-key-1";
        let scripted = match name {
            "key_search_exhaustion" | "key_search_raised_second" => {
                vec![(a, OwnLimit), (b, OwnLimit)]
            }
            "key_search_wider_limit" => vec![(a, OwnLimit), (b, ProjectLimit)],
            "key_search_another_key_limit" => vec![(a, OtherKeyLimit(b.into()))],
            "key_search_lost_answer" => vec![(a, OwnLimit), (b, NoAnswer)],
            _ if other_key => vec![],
            _ => vec![(a, OwnLimit)],
        };
        let mut budget = KeySearchBudget::new(
            name != "key_search_older_owner",
            scripted
                .into_iter()
                .map(|(key, reply)| (key.into(), reply))
                .collect(),
        );
        if !self.subject.configure_key_search_budget(&budget).await?
            || self.subject.key_search_budget_trace().await?.is_none()
        {
            return Ok(Ending::NotApplicable(
                "adapter cannot drive and observe the budget dependency".into(),
            ));
        }
        let admission_id = format!("{name}-first");
        let mut request = json!({"provider":fixture::PRICED_PROVIDER, "model":"model-a", "conversation_key":"key-search-chat", "admission_id":admission_id, "decision_id":select.decision_id});

        if other_key {
            return self.check_other_key(name, &runner, request, count).await;
        }
        match name {
            "key_search_admits_second" => {
                if admitted(&runner, &request).await?.account.credential_id != b {
                    return Err("the second key was not granted".into());
                }
            }
            "key_search_exhaustion" => assert_limit(
                budget_error(&runner, &request, "spend_limit_reached").await?,
                a,
                true,
            )?,
            "key_search_raised_second" => {
                assert_limit(
                    budget_error(&runner, &request, "spend_limit_reached").await?,
                    a,
                    true,
                )?;
                budget.replies.retain(|(key, _)| key == a);
                if !self.subject.configure_key_search_budget(&budget).await? {
                    return Err("could not raise the limit of the second key".into());
                }
                if admitted(&runner, &request).await?.account.credential_id != b {
                    return Err("the second key was not granted after its limit was raised".into());
                }
            }
            "key_search_wider_limit" | "key_search_another_key_limit" | "key_search_pinned" => {
                if no_card {
                    request["card"] = json!("never");
                }
                if name == "key_search_pinned" {
                    request["requested_account"] = json!({"credential_id":a});
                }
                let id = match name {
                    "key_search_wider_limit" => "key-search-project",
                    "key_search_another_key_limit" => b,
                    _ => a,
                };
                assert_limit(
                    budget_error(&runner, &request, "spend_limit_reached").await?,
                    id,
                    name == "key_search_pinned",
                )?;
            }
            "key_search_lost_answer" => {
                budget_error(&runner, &request, "spend_check_unavailable").await?;
                if !self.subject.restart_for_spending_limits().await? {
                    return Ok(Ending::NotApplicable(
                        "adapter cannot restart the router".into(),
                    ));
                }
                budget.replies.pop();
                if !self.subject.configure_key_search_budget(&budget).await? {
                    return Err("could not restore the answer".into());
                }
                runner = self
                    .subject
                    .route_with_consumer_capabilities(
                        &stamp,
                        &[
                            WORD,
                            cortexkit_role_routing::SPEND_CHECK_WAIT_CONSUMER,
                            cortexkit_role_routing::ACCOUNT_FINAL_ON_RESUME_CONSUMER,
                        ],
                    )
                    .await?
                    .ok_or("could not reopen the runner route")?;
                if admitted(&runner, &request).await?.account.credential_id != b {
                    return Err("the unanswered key was not granted after restart".into());
                }
            }
            "key_search_older_owner" => {
                budget_error(&runner, &request, "spend_limit_reached").await?;
            }
            _ => return Err(format!("unknown key search check {name}")),
        }
        let log = self
            .subject
            .key_search_budget_trace()
            .await?
            .ok_or("budget trace disappeared")?;
        let expected: &[(&str, bool, bool)] = match name {
            "key_search_wider_limit" if !no_card => {
                &[(a, true, true), (b, true, true), (b, false, true)]
            }
            "key_search_another_key_limit" if !no_card => &[(a, true, true), (a, false, true)],
            "key_search_admits_second" | "key_search_wider_limit" => {
                &[(a, true, true), (b, true, true)]
            }
            "key_search_exhaustion" => &[(a, true, true), (b, true, true), (a, false, true)],
            "key_search_raised_second" => &[
                (a, true, true),
                (b, true, true),
                (a, false, true),
                (a, false, true),
                (b, true, true),
            ],
            "key_search_lost_answer" => &[(a, true, true), (b, true, true), (b, true, true)],
            "key_search_older_owner" => &[(a, false, false)],
            _ => &[(a, true, true)],
        };
        let actual: Vec<_> = log
            .questions
            .iter()
            .map(|q| {
                (
                    q["credential_id"].as_str().unwrap_or_default(),
                    q["card"] == "never",
                    q["strict_placement"] == true,
                )
            })
            .collect();
        let expected_questions = if name == "key_search_pinned" {
            actual.len() == 1 && actual[0].0 == a && actual[0].1 == no_card
        } else {
            actual == expected
        };
        if !expected_questions
            || log
                .questions
                .iter()
                .any(|q| q["request_id"] != admission_id)
        {
            return Err(format!(
                "unexpected budget question order or terms: {:?}",
                log.questions
            ));
        }
        if name == "key_search_lost_answer" && log.questions[1] != log.questions[2] {
            return Err("restart did not repeat the very same budget question".into());
        }
        // The question without the member is asked twice there.
        let max_cards = usize::from(name == "key_search_raised_second") * 2
            + usize::from(
                matches!(name, "key_search_exhaustion" | "key_search_older_owner")
                    || (!no_card
                        && matches!(
                            name,
                            "key_search_pinned"
                                | "key_search_wider_limit"
                                | "key_search_another_key_limit"
                        )),
            );
        if log.cards_opened > max_cards {
            return Err(format!(
                "{} cards opened; expected at most {max_cards}",
                log.cards_opened
            ));
        }
        if matches!(name, "key_search_exhaustion" | "key_search_wider_limit") {
            let legacy = self.subject.route(&stamp).await?;
            request.as_object_mut().unwrap().remove("card");
            request["admission_id"] = json!(format!("{name}-final"));
            request["conversation_key"] = json!("key-search-final-chat");
            let (id, expected_last) = if name == "key_search_wider_limit" {
                ("key-search-project", b)
            } else {
                (a, a)
            };
            assert_limit(
                budget_error(&legacy, &request, "spend_limit_reached").await?,
                id,
                false,
            )?;
            let trace = self
                .subject
                .key_search_budget_trace()
                .await?
                .ok_or("budget trace disappeared")?;
            let final_questions = trace
                .questions
                .get(log.questions.len()..)
                .ok_or("budget trace was truncated")?;
            if final_questions.len() != 3
                || final_questions[2]["credential_id"] != expected_last
                || final_questions[2].get("card").is_some()
                || trace.cards_opened > log.cards_opened + 1
            {
                return Err(format!(
                    "wrong card question on a second admission: {final_questions:?}"
                ));
            }
        }
        Ok(Ending::Passed)
    }

    /// Moves the conversation's pin to a key that is neither the old one nor the
    /// provisional grant's; on one of those nobody could tell which pin counts.
    /// It is the only candidate, because a router may keep a pin whose account
    /// still works and is among the candidates.
    async fn pin_on_another_key<R: RoutingRoute>(
        &self,
        runner: &R,
        request: &Value,
        count: usize,
        old: &AccountForAnswer,
        provisional: &AccountForAnswer,
    ) -> Result<AccountForAnswer, String> {
        let used = [
            &old.account.credential_id,
            &provisional.account.credential_id,
        ];
        let free = (0..count)
            .find(|i| !used.contains(&&format!("search-key-{i}")))
            .ok_or("the check needs a third key")?;
        let mut request = request.clone();
        request["mode"] = json!("reassign");
        request["admission_id"] = json!("key-search-reassign");
        request["expected_pin"] = json!({"id":old.pin.id, "generation":old.pin.generation});
        request["candidates"] = json!({"view_digest":"key-search-reassign", "accounts":[
            {"account_id":format!("search-account-{free}"), "credential_id":format!("search-key-{free}")}
        ]});
        let moved = admitted(runner, &request).await?;
        if moved.account.credential_id != format!("search-key-{free}") {
            return Err(format!(
                "the reassignment answered {} instead of its only candidate search-key-{free}",
                moved.account.credential_id
            ));
        }
        Ok(moved)
    }

    /// Without another pin in between the granted key takes the conversation over
    /// when it starts, and not before. A renewal of the old key isn't another pin,
    /// whether or not the router counts its generation up.
    async fn provisional_takes_over<R: RoutingRoute>(
        &self,
        runner: &R,
        mut request: Value,
    ) -> Result<Ending, String> {
        request["conversation_key"] = json!("key-search-renewed-chat");
        request["admission_id"] = json!("key-search-renewed-first");
        let old = admitted(runner, &request).await?;
        observe(runner, &old, "admission_started").await?;
        let mut next = request.clone();
        next["admission_id"] = json!("key-search-renewed-other");
        next["other_key"] =
            json!({"admission_id":old.admission.id, "limited_keys":[old.account.credential_id]});
        let grant = admitted(runner, &next).await?;
        let mut renewal = request.clone();
        renewal["mode"] = json!("renew");
        renewal["admission_id"] = json!("key-search-renew");
        renewal["expected_pin"] = json!({"id":old.pin.id, "generation":old.pin.generation});
        if admitted(runner, &renewal).await?.account.credential_id != old.account.credential_id {
            return Err("the provisional grant moved the pin before admission_started".into());
        }
        observe(runner, &grant, "admission_started").await?;
        request["admission_id"] = json!("key-search-renewed-next");
        if admitted(runner, &request).await?.account.credential_id != grant.account.credential_id {
            return Err(
                "the started grant didn't take over from a pin that was only renewed".into(),
            );
        }
        Ok(Ending::Passed)
    }

    async fn check_other_key<R: RoutingRoute>(
        &self,
        name: &str,
        runner: &R,
        request: Value,
        count: usize,
    ) -> Result<Ending, String> {
        let old = admitted(runner, &request).await?;
        observe(runner, &old, "admission_started").await?;
        let mut next = request.clone();
        let mut request = request;
        next["admission_id"] = json!(format!("{name}-other"));
        next["other_key"] =
            json!({"admission_id":old.admission.id, "limited_keys":[old.account.credential_id]});
        let before = self
            .subject
            .key_search_budget_trace()
            .await?
            .ok_or("budget trace disappeared")?;
        match name {
            "key_search_full_list" => {
                next["other_key"]["limited_keys"] = json!((0..count)
                    .map(|i| format!("search-key-{i}"))
                    .collect::<Vec<_>>());
                let detail = budget_error(runner, &next, "no_other_key").await?;
                if detail != json!({"keys_exhausted":true}) {
                    return Err(format!("full list did not certify exhaustion: {detail}"));
                }
            }
            "key_search_unknown_or_foreign_admission" => {
                let mut unknown = next.clone();
                unknown["other_key"]["admission_id"] = json!("unknown-admission");
                let refusal = budget_error(runner, &unknown, "no_other_key").await?;
                if refusal.get("keys_exhausted").is_some() {
                    return Err(format!(
                        "unknown admission cannot certify exhaustion: {refusal}"
                    ));
                }
                next["admission_id"] = json!(format!("{name}-foreign"));
                next["conversation_key"] = json!("another-chat");
                let refusal = budget_error(runner, &next, "invalid_request").await?;
                if refusal["field"] != "other_key.admission_id" {
                    return Err(format!("wrong member for foreign admission: {refusal}"));
                }
            }
            "key_search_provisional" | "key_search_repeat_after_prior_end" => {
                let grant = admitted(runner, &next).await?;
                if grant.account.credential_id == old.account.credential_id {
                    return Err("the provisional grant reused the limited key".into());
                }
                let granted = self
                    .subject
                    .key_search_budget_trace()
                    .await?
                    .ok_or("budget trace disappeared")?;
                let questions = granted
                    .questions
                    .get(before.questions.len()..)
                    .ok_or("budget trace was truncated")?;
                if questions.len() != 1
                    || questions[0]["card"] != "never"
                    || questions[0]["credential_id"] != grant.account.credential_id
                    || granted.cards_opened != before.cards_opened
                {
                    return Err(format!(
                        "provisional grant must ask with no card: {questions:?}"
                    ));
                }
                if name == "key_search_repeat_after_prior_end" {
                    observe(runner, &old, "run_finished").await?;
                    if admitted(runner, &next).await? != grant {
                        return Err("a recorded grant changed after the old admission ended".into());
                    }
                    if self.subject.key_search_budget_trace().await? != Some(granted) {
                        return Err("replaying the grant asked the budget owner again".into());
                    }
                } else {
                    // Another pin comes in between: it stays when the granted key starts.
                    let moved = self
                        .pin_on_another_key(runner, &request, count, &old, &grant)
                        .await?;
                    observe(runner, &grant, "admission_started").await?;
                    request["admission_id"] = json!("key-search-after-newer-pin");
                    if admitted(runner, &request).await?.account.credential_id
                        != moved.account.credential_id
                    {
                        return Err("starting the provisional grant overwrote a newer pin".into());
                    }
                    return self.provisional_takes_over(runner, request).await;
                }
                return Ok(Ending::Passed);
            }
            _ => return Err(format!("unknown other_key check {name}")),
        }
        if self.subject.key_search_budget_trace().await? != Some(before) {
            return Err("a refused other_key request placed a hold or opened a card".into());
        }
        Ok(Ending::Passed)
    }
}
