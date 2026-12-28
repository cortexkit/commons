use super::*;
use cortexkit_role_routing_conformance::wire::account_continue::{
    parse_continue_request_with_consumers, ContinueAnswer, ContinueHold, ContinueOffer,
    ContinueRefusal,
};

impl FakeRoute {
    pub(super) fn account_continue(
        &self,
        state: &mut State,
        params: &Value,
    ) -> Result<Value, Refusal> {
        if !self.is_runner(state) {
            return Err(Refusal::new(
                RefusalCode::AccountNotAuthorized,
                "only runners continue",
            ));
        }
        if let Some((fixture, time)) = &state.pool_reset {
            return self.pool_reset_reply(fixture, *time);
        }
        let mut describe: RoleDescribe = serde_json::from_value(self.describe(state)?).unwrap();
        if self.defects.continue_undeclared {
            describe = describe.with_capability("account_continue");
        }
        if self.defects.continue_signed_out_undeclared {
            describe = describe.with_capability("account_continue_signed_out");
        }
        if self.fault("continue_billing_undeclared_refuses_window") {
            describe = describe.with_capability("account_continue_billing");
        }
        if self.fault("continue_credit_window_refused")
            && params["exhausted"]["limit_window"] == "credit"
        {
            return to_value(ContinueAnswer::Hold(ContinueHold::new(
                "account_pool_exhausted",
                json!({}),
            )));
        }
        let request =
            parse_continue_request_with_consumers(params, &describe, &self.spend_consumer_words())?;
        let signed_out = request.exhausted.limit_window == "signed_out";
        let billing = request.exhausted.limit_window == "billing_exhausted";
        if billing && !self.billing_control {
            return to_value(ContinueAnswer::Hold(ContinueHold::new(
                "account_pool_exhausted",
                json!({}),
            )));
        }
        if signed_out && !self.signed_out_control && self.defects.continue_signed_out_undeclared {
            return to_value(ContinueAnswer::Hold(ContinueHold::new(
                "account_pool_exhausted",
                json!({}),
            )));
        }
        if !self.continue_control && self.defects.continue_undeclared {
            return to_value(ContinueAnswer::Hold(ContinueHold::new(
                "account_pool_exhausted",
                json!({}),
            )));
        }
        let key = (self.principal().into(), request.selection_id.clone());
        if let Some((first_request, first_answer)) = state.continue_answers.get(&key) {
            if !first_request.same_question(&request) && !self.defects.continue_changed_question {
                return Err(Refusal::invalid_request(
                    "selection_id",
                    "the selection id was used with a different question",
                ));
            }
            let replace_offer = billing
                && matches!(first_answer, ContinueAnswer::Offer(_))
                && self.fault("continue_billing");
            if !(replace_offer || !billing && self.defects.continue_retry) {
                return to_value(first_answer);
            }
        }
        let admission_key = (self.principal().into(), request.admission_id.clone());
        let Some((admission, admitted)) = state.admissions.get(&admission_key) else {
            return to_value(ContinueAnswer::Refuse(ContinueRefusal::new(
                "unknown_decision",
                json!({}),
            )));
        };
        let Some(previous) = state.decisions.get(&request.previous_decision_id) else {
            return to_value(ContinueAnswer::Refuse(ContinueRefusal::new(
                "unknown_decision",
                json!({}),
            )));
        };
        let same_admission = match state.account_decisions.get(&request.previous_decision_id) {
            Some(owner) => {
                (billing || !self.defects.continue_select_decisions_only)
                    && !(self.defects.continue_offered_decision_unknown
                        && !billing
                        && state
                            .decision_predecessors
                            .contains_key(&request.previous_decision_id))
                    && (owner == &admission_key || self.defects.continue_foreign_account_decision)
            }
            None => admission.decision_id.as_deref() == Some(&request.previous_decision_id),
        };
        if previous.runner != self.principal()
            || !same_admission
            || admission.conversation_key != request.conversation_key
        {
            return to_value(ContinueAnswer::Refuse(ContinueRefusal::new(
                "unknown_decision",
                json!({}),
            )));
        }
        let route = previous.route.clone();
        let principal = previous.principal.clone();
        let hold_cap = previous.hold_cap;
        let method = admitted.account.method.clone();
        let reopened = !signed_out
            && !billing
            && state
                .usage_readings
                .get(&request.exhausted.account)
                .is_some_and(|(window, used_percent, read_at)| {
                    let later = *read_at > request.exhausted.observed_at_ms;
                    let reset = *used_percent <= 50;
                    let trusts_old = self.fault("usage_reset_trusts_older_reading");
                    let trusts_near_limit = self.fault("usage_reset_trusts_near_limit");
                    *window == request.exhausted.limit_window
                        && (self.uses_saved_resets && later && reset
                            || trusts_old && reset
                            || trusts_near_limit && later)
                });
        let run = (self.principal().to_owned(), request.run_id.clone());
        if billing {
            state
                .billing_empty
                .insert(request.exhausted.credential_id.clone());
            state
                .billing_refusals
                .entry(run.clone())
                .or_default()
                .insert(request.exhausted.credential_id.clone());
        } else if reopened {
            state.blocks.remove(&request.exhausted.account);
        } else if signed_out {
            state
                .signed_out_credentials
                .push(request.exhausted.credential_id.clone());
        } else {
            state.blocks.insert(
                request.exhausted.account.clone(),
                request.exhausted.resets_at_ms,
            );
        }
        let forced = if billing {
            None
        } else if signed_out {
            self.defects
                .continue_signed_out_offer
                .then_some(request.exhausted.account.as_str())
        } else if self.defects.continue_exhausted {
            Some(request.exhausted.account.as_str())
        } else if self.defects.continue_provider {
            Some("account-3")
        } else if self.defects.continue_auth {
            Some("account-4")
        } else if self.defects.continue_model {
            Some("account-5")
        } else if self.defects.continue_held {
            Some("account-6")
        } else {
            None
        };
        let mut account = state
            .continue_credentials
            .iter()
            .find(|c| {
                (reopened || c.account.account_id != request.exhausted.account)
                    && c.account.provider == route.provider
                    && c.account.method == method
                    && c.models.contains(&route.model)
                    && (!billing
                        || (!state.billing_empty.contains(&c.account.credential_id)
                            && (self.fault("continue_billing_never_returns")
                                || !state.billing_refusals[&run]
                                    .contains(&c.account.credential_id))))
                    && !state
                        .signed_out_credentials
                        .contains(&c.account.credential_id)
                    && !state
                        .blocks
                        .get(&c.account.account_id)
                        .is_some_and(|reset| reset.is_none_or(|r| r > now_ms()))
            })
            .map(|eligible| {
                forced
                    .and_then(|id| {
                        state
                            .continue_credentials
                            .iter()
                            .find(|c| c.account.account_id == id)
                    })
                    .unwrap_or(eligible)
                    .account
                    .clone()
            });
        if billing
            && self.fault("continue_billing_chain")
            && account.is_some()
            && state
                .decision_predecessors
                .contains_key(&request.previous_decision_id)
        {
            account = state
                .continue_credentials
                .iter()
                .find(|c| c.account.credential_id == admitted.account.credential_id)
                .map(|c| c.account.clone());
        }
        if signed_out && self.defects.continue_signed_out_no_spare && account.is_none() {
            account = state
                .continue_credentials
                .first()
                .map(|c| c.account.clone());
        }
        let mut billing_hold = None;
        if let Some(selected) = account.as_ref().filter(|_| billing) {
            let credential = if self.fault("continue_billing_asks_for_the_new_key") {
                &request.exhausted.credential_id
            } else {
                &selected.credential_id
            };
            state
                .unsettled_checks
                .push(cortexkit_role_routing_conformance::SpendingQuestion::new(
                    credential, false,
                ));
            if self.spend_check_unavailable(state, &route.provider) {
                return Err(Self::spend_check_refusal());
            }
            if state.spend_check_denied {
                let until = now_ms() + 300_000;
                billing_hold = Some(ContinueHold::new("spend_limit_reached", json!({
                    "limit": {"scope":"sign_in", "id":credential, "period":"day",
                        "limit_nanos":1000, "spent_nanos":1000, "resets_at_ms":until, "reason":"limit_reached"}
                })).with_until_ms(until));
            }
        }
        if account.is_some()
            && !billing
            && request.choice.is_none()
            && self.spend_check_unavailable(state, &route.provider)
        {
            if self.fault("spend_check_records_continuation") {
                state.continue_answers.insert(
                    key,
                    (
                        request,
                        ContinueAnswer::Hold(ContinueHold::new(
                            "spend_check_unavailable",
                            json!({}),
                        )),
                    ),
                );
            }
            return Err(Self::spend_check_refusal());
        }
        if let Some(selected) = account.as_ref().filter(|_| {
            !billing
                && route.provider == cortexkit_role_routing_conformance::fixture::PRICED_PROVIDER
        }) {
            if let Err(refusal) = self.check_unsettled(
                state,
                &selected.credential_id,
                &route.model,
                request.choice.as_ref(),
            ) {
                if self.fault("unsettled_records_continuation") {
                    state.continue_answers.insert(
                        key,
                        (
                            request,
                            ContinueAnswer::Hold(ContinueHold::new(
                                "spending_unsettled",
                                json!({}),
                            )),
                        ),
                    );
                }
                return Err(refusal);
            }
        }
        let answer = if let Some(hold) = billing_hold {
            ContinueAnswer::Hold(hold)
        } else if let Some(account) = account {
            let decision_id = state.next("continue-decision");
            state
                .account_decisions
                .insert(decision_id.clone(), admission_key);
            state
                .decision_predecessors
                .insert(decision_id.clone(), request.previous_decision_id.clone());
            state.decisions.insert(
                decision_id.clone(),
                Decision {
                    principal,
                    route,
                    runner: self.principal().into(),
                    hold_cap,
                },
            );
            ContinueAnswer::Offer(ContinueOffer::new(
                account.credential_id,
                account.account_id,
                decision_id,
                now_ms() + 60_000,
            ))
        } else {
            // With a reading but no proof of a reset, this router is using a saved one.
            let mut hold = if !billing
                && self.uses_saved_resets
                && state
                    .usage_readings
                    .contains_key(&request.exhausted.account)
            {
                ContinueHold::saved_reset(now_ms() + 5_000)
            } else {
                ContinueHold::new("account_pool_exhausted", json!({}))
            };
            if (!billing && self.defects.continue_unknown_now)
                || (billing
                    && self.fault("continue_billing_without_another_key")
                    && state
                        .continue_credentials
                        .iter()
                        .any(|c| c.account.method == "oauth"))
            {
                hold.until_ms = Some(now_ms());
            }
            ContinueAnswer::Hold(hold)
        };
        state
            .continue_answers
            .insert(key, (request, answer.clone()));
        to_value(answer)
    }
}
