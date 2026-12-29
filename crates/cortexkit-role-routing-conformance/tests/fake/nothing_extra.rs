use super::*;

impl FakeRoute {
    pub(super) fn nothing_extra_op(
        &self,
        state: &mut State,
        op: &str,
        params: &Value,
    ) -> Option<Result<Value, Refusal>> {
        let overage = state.paid_overage.clone()?;
        let explicit = params["cost"] == "nothing_extra";
        let inherited = params["decision_id"]
            .as_str()
            .is_some_and(|id| state.restricted_decisions.contains(id));
        let tagged = |field: &str, defect: &str| {
            params[field]
                .as_str()
                .is_some_and(|tag| tag.starts_with(defect))
                && self.fault(defect)
        };
        let mut unwrapped = params.clone();
        unwrapped.as_object_mut()?.remove("cost");
        match op {
            ops::ROUTE_SELECT | ops::ROUTE_SELECT_PANEL if explicit => {
                let mut covered = Self::catalog(state);
                covered.models.retain(|model| !model.priced_per_token);
                if op == ops::ROUTE_SELECT_PANEL && params["estimate"] == true {
                    let (size, top, extra) = state.panel_policy.unwrap();
                    let seats: Vec<_> = covered.models.iter().take(size as usize).enumerate().map(|(slot, model)| {
                        let route = json!({"provider":model.provider,"model":model.model});
                        json!({"slot":slot,"phase":if slot < top as usize { "top" } else { "extra" },"family":model.family,
                            "answer":{"route":route,"runner":{"module":covered.runners[0].module,"model":route},
                                "context_window":model.context_window,"max_output_tokens":model.max_output_tokens,
                                "expires_at_ms":1900000300000_u64,"explanation":"covered seat estimate","cost":"nothing_extra"}})
                    }).collect();
                    let mut reply = json!({"policy":{"size":size,"top":top,"extra":extra},"seats":seats,"cost":"nothing_extra"});
                    if seats.len() < size as usize {
                        reply["shortfall"] = json!({"code":"size_reduced"});
                    }
                    if self.fault("nothing_extra_panel") {
                        reply["seats"][0]["answer"]
                            .as_object_mut()
                            .unwrap()
                            .remove("cost");
                    }
                    return Some(Ok(reply));
                }
                if op == ops::ROUTE_SELECT
                    && params["pin"]
                        .as_str()
                        .is_some_and(|pin| !covered.models.iter().any(|m| m.route_key() == pin))
                    && !self.fault("nothing_extra_pinned")
                {
                    return Some(Err(Refusal::pin_unavailable(
                        params["pin"].as_str().unwrap(),
                        cortexkit_role_routing_conformance::wire::errors::PinUnavailableReason::CostsExtra,
                        None,
                    )));
                }
                let original = state.catalog.replace(covered);
                let result = if op == ops::ROUTE_SELECT {
                    self.select_pin_origin(state, &unwrapped)
                } else {
                    self.panel(state, &unwrapped)
                };
                state.catalog = original;
                Some(result.map(|mut reply| {
                    reply["cost"] = json!("nothing_extra");
                    if op == ops::ROUTE_SELECT {
                        if let Some(id) = reply["decision_id"].as_str() {
                            state.restricted_decisions.insert(id.into());
                        }
                        if tagged("affinity", "nothing_extra_select") {
                            reply["route"]["provider"] = json!("example-provider");
                        }
                    } else if let Some(seats) = reply["seats"].as_array_mut() {
                        for seat in seats {
                            seat["answer"]["cost"] = json!("nothing_extra");
                            if let Some(id) = seat["answer"]["decision_id"].as_str() {
                                state.restricted_decisions.insert(id.into());
                            }
                        }
                    }
                    reply
                }))
            }
            ops::ROUTE_ACCOUNT_FOR if params["mode"] == "continue" => {
                if !params["previous_decision_id"]
                    .as_str()
                    .is_some_and(|id| state.restricted_decisions.contains(id))
                {
                    return None;
                }
                if self.fault("nothing_extra_continuation") {
                    return Some(Ok(
                        json!({"kind":"offer","decision_id":"paid-spare","provider":"example-subscription","model":"model-c","account_id":"account-2","credential_id":overage,"method":"oauth","paid_credits":true}),
                    ));
                }
                Some(Ok(
                    json!({"kind":"refuse","routing_code":"account_unservable","detail":{"reason":"none_without_extra_cost"}}),
                ))
            }
            ops::ROUTE_ACCOUNT_FOR => {
                let restrict = explicit || inherited || params["expected_pin"].is_object();
                if tagged("admission_id", "nothing_extra_unknown_decision") {
                    unwrapped.as_object_mut().unwrap().remove("decision_id");
                }
                let mut covered = Self::catalog(state);
                if restrict {
                    covered.accounts.retain(|account| {
                        account.method != "apikey" && account.credential_id != overage
                    });
                }
                let original = state.catalog.replace(covered);
                let result = self.account_for(state, &unwrapped);
                state.catalog = original;
                Some(result.map(|mut reply| {
                    if explicit {
                        reply["cost"] = json!("nothing_extra");
                    }
                    if (explicit && self.fault("nothing_extra_admission"))
                        || (params["mode"] == "renew" && self.fault("nothing_extra_renewal"))
                        || tagged("admission_id", "nothing_extra_restart")
                    {
                        reply["account"]["credential_id"] = json!(overage);
                        reply["paid_credits"] = json!(true);
                    }
                    reply
                }))
            }
            _ => None,
        }
    }
}
