use super::*;
use cortexkit_role_routing::{
    account_continue::{ContinueAnswer, ContinueRequest, ExhaustedAccount},
    cost::Cost,
    panel::{self, SelectPanelAnswer, SelectPanelEstimate},
};

fn covered(grant: &AccountForAnswer) -> Check {
    if grant.paid_credits || grant.account.credential_id != "credential-1" {
        return Err(format!(
            "restricted admission offered an uncovered credential: {:?}",
            grant.account
        ));
    }
    Ok(())
}

async fn refused<R: RoutingRoute>(
    route: &R,
    op: &str,
    request: &Value,
    code: &str,
) -> Result<Value, String> {
    match route.request(op, request).await.map_err(|e| e.message)? {
        Reply::Error(error) if error.code == code => Ok(error.detail.unwrap_or_else(|| json!({}))),
        answer => Err(format!("expected {code}, got {answer:?}")),
    }
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn nothing_extra(&self, name: &str) -> Result<Ending, String> {
        let consumer = self.route_as(CONSUMER).await?;
        let describe: RoleDescribe =
            answer(&consumer, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
        for needed in [
            Some(capabilities::COST_NOTHING_EXTRA),
            (name == "nothing_extra_panel").then_some(capabilities::SELECT_PANEL),
            (name == "nothing_extra_continuation").then_some(capabilities::ACCOUNT_CONTINUE),
        ]
        .into_iter()
        .flatten()
        {
            if !describe.serves(needed) {
                return Ok(Ending::NotApplicable(format!(
                    "router does not declare {needed}"
                )));
            }
        }
        let mut catalog = fixture::catalog();
        for (i, model) in catalog.models.iter_mut().enumerate() {
            model.family = Some(format!("cost-family-{i}"));
        }
        let mut key = catalog.accounts[0].clone();
        key.provider = fixture::PRICED_PROVIDER.into();
        key.serves = vec![key.provider.clone()];
        key.method = "apikey".into();
        key.account_id = "cost-paid-account".into();
        key.credential_id = "cost-paid-key".into();
        catalog.accounts.insert(0, key);
        self.subject.configure_catalog(&catalog).await?;
        if !self.subject.configure_paid_overage("credential-2").await? {
            return Ok(Ending::NotApplicable(
                "adapter cannot configure subscription overage".into(),
            ));
        }
        let mut restriction = with(base(), "cost", json!(Cost::NothingExtra));
        restriction["affinity"] = json!(name);
        if name == "nothing_extra_pinned" {
            let mut input = restriction;
            input["pin"] = json!(fixture::HOLD_PRICED);
            input["pin_fallback"] = json!("route");
            let detail = refused(&consumer, ops::ROUTE_SELECT, &input, "pin_unavailable").await?;
            if detail["reason"] != "costs_extra" {
                return Err(format!("wrong pinned-route refusal: {detail}"));
            }
            return Ok(Ending::Passed);
        }
        if name == "nothing_extra_panel" {
            return self.check_nothing_extra_panel(&consumer, &describe).await;
        }
        let selected = select(&consumer, &restriction, "nothing-extra selection").await?;
        if selected.cost.as_deref() != Some("nothing_extra")
            || selected.route.provider != fixture::SUBSCRIPTION_PROVIDER
        {
            return Err(format!(
                "selection did not confirm a covered route: {selected:?}"
            ));
        }
        if name == "nothing_extra_select" {
            return Ok(Ending::Passed);
        }
        let mut runner = self.route_as(&selected.runner.module).await?;
        let mut req = json!({"provider":selected.route.provider, "model":selected.route.model, "conversation_key":"cost-chat", "admission_id":format!("{name}-first"), "decision_id":selected.decision_id});
        if name == "nothing_extra_unknown_decision" {
            req["decision_id"] = json!("missing-restricted-decision");
            refused(&runner, ops::ROUTE_ACCOUNT_FOR, &req, "unknown_decision").await?;
            return Ok(Ending::Passed);
        }
        if name == "nothing_extra_restart" {
            if !self.subject.restart_for_spending_limits().await? {
                return Ok(Ending::NotApplicable(
                    "adapter cannot restart the router".into(),
                ));
            }
            runner = self.route_as(&selected.runner.module).await?;
        }
        let admission: AccountForAnswer = answer(
            &runner,
            ops::ROUTE_ACCOUNT_FOR,
            &req,
            "admission under a restricted decision",
        )
        .await?;
        covered(&admission)?;
        if admission.cost.is_some() {
            return Err("a request without cost received an unsolicited echo".into());
        }
        match name {
            "nothing_extra_admission" => {
                req["admission_id"] = json!("nothing_extra_admission-direct");
                req["conversation_key"] = json!("cost-direct-chat");
                req.as_object_mut().unwrap().remove("decision_id");
                req["cost"] = json!("nothing_extra");
                let direct: AccountForAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &req,
                    "direct restricted admission",
                )
                .await?;
                covered(&direct)?;
                if direct.cost.as_deref() != Some("nothing_extra") {
                    return Err("direct admission did not echo cost".into());
                }
            }
            "nothing_extra_renewal" => {
                req["admission_id"] = json!("nothing_extra_renewal-next");
                req["mode"] = json!("renew");
                req.as_object_mut().unwrap().remove("decision_id");
                req["expected_pin"] =
                    json!({"id":admission.pin.id,"generation":admission.pin.generation});
                let renewed: AccountForAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &req,
                    "renewed restricted admission without decision id",
                )
                .await?;
                covered(&renewed)?;
                if renewed.cost.is_some() {
                    return Err("renewal must not echo an inherited restriction".into());
                }
            }
            "nothing_extra_continuation" => {
                self.subject
                    .configure_continue_credentials(
                        &catalog
                            .accounts
                            .iter()
                            .filter(|account| account.provider == admission.account.provider)
                            .cloned()
                            .map(|account| {
                                crate::ContinueCredential::new(
                                    account,
                                    vec![selected.route.model.clone()],
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                    .await?;
                let _: AccountObserveAnswer = answer(&runner, ops::ROUTE_ACCOUNT_OBSERVE, &json!({"event_id":"cost-run-started","kind":"admission_started","run_id":"cost-run","admission_id":admission.admission.id,"served_account_id":admission.account.account_id,"credential_id":admission.account.credential_id,"observed_at_ms":now_ms()}), "restricted run starts").await?;
                let request = ContinueRequest::new(
                    "cost-run",
                    &admission.admission.id,
                    "cost-chat",
                    &admission.reason.decision_id,
                    ExhaustedAccount::new(
                        &admission.account.credential_id,
                        &admission.account.account_id,
                        "five_hour",
                        now_ms(),
                    )
                    .with_resets_at_ms(now_ms() + 300_000),
                    "nothing_extra_continuation-next",
                );
                let continued: ContinueAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_FOR,
                    &json!(request),
                    "restricted continuation",
                )
                .await?;
                if matches!(continued, ContinueAnswer::Offer(_)) {
                    return Err(format!(
                        "continuation offered an uncovered alternate: {continued:?}"
                    ));
                }
            }
            "nothing_extra_restart" => {}
            _ => return Err(format!("unknown cost check {name}")),
        }
        Ok(Ending::Passed)
    }

    async fn check_nothing_extra_panel<R: RoutingRoute>(
        &self,
        consumer: &R,
        describe: &RoleDescribe,
    ) -> Result<Ending, String> {
        let raw = json!({"class":"audit","consumer":SUMMARY,"cost":"nothing_extra"});
        let parsed = panel::parse_select_panel_request_serving(&raw, &describe.capabilities)
            .map_err(|e| e.message)?;
        for size in [2, 3] {
            self.subject
                .configure_panel_class("audit", size, size, 0)
                .await?;
            let panel: SelectPanelAnswer = answer(
                consumer,
                ops::ROUTE_SELECT_PANEL,
                &raw,
                "nothing-extra panel",
            )
            .await?;
            panel::check_panel_answer(&parsed, &panel).map_err(|e| e.to_string())?;
            if panel.seats.len() != 2
                || panel.shortfall.is_some() != (size > 2)
                || panel
                    .seats
                    .iter()
                    .any(|seat| seat.answer.route.provider != fixture::SUBSCRIPTION_PROVIDER)
            {
                return Err(format!(
                    "panel should seat two covered routes and report any shortfall: {panel:?}"
                ));
            }
            if describe.serves(capabilities::SELECT_PANEL_ESTIMATE) {
                let estimate: SelectPanelEstimate = answer(
                    consumer,
                    ops::ROUTE_SELECT_PANEL,
                    &with(raw.clone(), "estimate", json!(true)),
                    "nothing-extra estimate",
                )
                .await?;
                panel::check_panel_estimate_cost(&parsed, &estimate).map_err(|e| e.to_string())?;
                if estimate.seats.len() != 2
                    || estimate.shortfall.is_some() != (size > 2)
                    || estimate
                        .seats
                        .iter()
                        .any(|seat| seat.answer.route.provider != fixture::SUBSCRIPTION_PROVIDER)
                {
                    return Err(format!(
                        "estimate should fit only the two covered routes: {estimate:?}"
                    ));
                }
            }
        }
        Ok(Ending::Passed)
    }
}
