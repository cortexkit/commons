use super::*;
use cortexkit_role_routing::panel::{SelectPanelAnswer, SelectPanelRequest};

const ADMISSION: &str = "retirement-admission";
const UNKNOWN_ADMISSION: &str = "unknown-retirement-admission";

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn model_retired_check(
        &self,
        name: &str,
        consumer: &S::Route,
        describe: &RoleDescribe,
    ) -> Check {
        let pin = with(base(), "pin", json!(HOLD_FIRST));
        let mut params = json!({
            "event_id": name, "kind": "model_retired", "admission_id": ADMISSION,
            "provider": fixture::SUBSCRIPTION_PROVIDER, "model": "model-c",
            "provider_code": "ModelDeprecated", "status": 410, "replacement": "model-d"
        });
        let runner = self.route_as(fixture::RUNNER_ONE).await?;
        if let Some(field) = name.strip_prefix("model_retired_missing_") {
            params.as_object_mut().unwrap().remove(field);
            return Self::invalid_field(&runner, ops::ROUTE_ACCOUNT_OBSERVE, &params, field).await;
        }
        if name == "model_retired_retry_at_ms_refused" {
            params["retry_at_ms"] = json!(now_ms() + 30_000);
            return Self::invalid_field(
                &runner,
                ops::ROUTE_ACCOUNT_OBSERVE,
                &params,
                "retry_at_ms",
            )
            .await;
        }

        // Make an unpinned select try the retired route, not a valid alternative.
        if name == "model_retired_blocks_route" {
            let mut catalog = fixture::catalog();
            catalog
                .models
                .retain(|model| model.route_key() == HOLD_FIRST);
            for runner in &mut catalog.runners {
                runner.route_keys.retain(|key| key == HOLD_FIRST);
            }
            self.subject.configure_catalog(&catalog).await?;
            select(consumer, &base(), "unpinned selection before retirement").await?;
        }

        let selected = select(
            consumer,
            &with(pin.clone(), "runners", json!([fixture::RUNNER_ONE])),
            "retirement decision",
        )
        .await?;
        if name != "model_retired_unbound" {
            let admit = with(
                Self::account_for(ADMISSION, ADMISSION, "model-c"),
                "decision_id",
                json!(selected.decision_id),
            );
            let _: AccountForAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_FOR,
                &admit,
                "retirement admission",
            )
            .await?;
        }

        match name {
            "model_retired_blocks_route" => {
                let observed: AccountObserveAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_OBSERVE,
                    &params,
                    "retirement report",
                )
                .await?;
                if !observed.observation.bound
                    || observed.observation.duplicate
                    || observed.observation.effects.is_empty()
                {
                    return Err("a fresh matching report must be bound and name its effect".into());
                }
                self.retired_route_blocked(consumer, describe, &pin).await?;
            }
            "model_retired_mismatched_route" => {
                for (field, wrong) in [("provider", fixture::PRICED_PROVIDER), ("model", "model-d")]
                {
                    let mut mismatch = with(params.clone(), field, json!(wrong));
                    mismatch["event_id"] = json!(format!("retirement-mismatched-{field}"));
                    let observed: AccountObserveAnswer = answer(
                        &runner,
                        ops::ROUTE_ACCOUNT_OBSERVE,
                        &mismatch,
                        "mismatched retirement report",
                    )
                    .await?;
                    if observed.observation.duplicate || !observed.observation.effects.is_empty() {
                        return Err(format!(
                            "retirement with a mismatched {field} must have no effect"
                        ));
                    }
                    select(
                        consumer,
                        &pin,
                        "admission route after mismatched retirement",
                    )
                    .await?;
                    if field == "model" {
                        let other = format!("{}/{wrong}", fixture::SUBSCRIPTION_PROVIDER);
                        select(
                            consumer,
                            &with(base(), "pin", json!(other)),
                            "reported route after mismatched retirement",
                        )
                        .await?;
                    }
                }
            }
            "model_retired_unbound" | "model_retired_duplicate" => {
                // The replay could block the route if it were evaluated as a new event.
                let unbound = with(params.clone(), "admission_id", json!(UNKNOWN_ADMISSION));
                let first: AccountObserveAnswer = answer(
                    &runner,
                    ops::ROUTE_ACCOUNT_OBSERVE,
                    &unbound,
                    "unbound retirement report",
                )
                .await?;
                if first.observation.bound
                    || first.observation.duplicate
                    || !first.observation.effects.is_empty()
                {
                    return Err("an unbound retirement report must have no effect".into());
                }
                if name == "model_retired_duplicate" {
                    let replay: AccountObserveAnswer = answer(
                        &runner,
                        ops::ROUTE_ACCOUNT_OBSERVE,
                        &params,
                        "retirement replay",
                    )
                    .await?;
                    if !replay.observation.duplicate
                        || replay.observation.id != first.observation.id
                        || !replay.observation.effects.is_empty()
                    {
                        return Err(
                            "retirement replay must return the first id with no effect".into()
                        );
                    }
                }
                select(
                    consumer,
                    &pin,
                    "selection after an unbound or replayed retirement",
                )
                .await?;
            }
            "model_retired_decision_owner_refused" => {
                params["decision_id"] = json!(selected.decision_id);
                refused(
                    consumer,
                    ops::ROUTE_ACCOUNT_OBSERVE,
                    &params,
                    RefusalCode::AccountNotAuthorized,
                    "decision owner's retirement report",
                )
                .await?;
            }
            _ => unreachable!("unknown model retirement check {name}"),
        }
        Ok(())
    }

    async fn retired_route_blocked(
        &self,
        consumer: &S::Route,
        describe: &RoleDescribe,
        pin: &Value,
    ) -> Check {
        for runner in [fixture::RUNNER_ONE, fixture::RUNNER_TWO] {
            let refusal = refused(
                consumer,
                ops::ROUTE_SELECT,
                &with(pin.clone(), "runners", json!([runner])),
                RefusalCode::PinUnavailable,
                "select pinned to the retired route",
            )
            .await?;
            if refusal.detail["pin"] != HOLD_FIRST
                || refusal.detail["reason"] != PinUnavailableReason::DeprecatedUpstream.as_str()
            {
                return Err(format!(
                    "expected a pin refusal with deprecated_upstream, got {refusal}"
                ));
            }
        }
        refused(
            consumer,
            ops::ROUTE_SELECT,
            &base(),
            RefusalCode::NoRoute,
            "unpinned select with only the retired route",
        )
        .await?;
        if describe.serves(capabilities::SELECT_PANEL) {
            self.subject.configure_panel_class("audit", 3, 2, 1).await?;
            // A panel request carries no requirements (the panel schema refuses
            // `requirements.iq`), so this body doesn't start from `base()`.
            let body = json!({"class": "audit", "consumer": SUMMARY});
            serde_json::from_value::<SelectPanelRequest>(body.clone())
                .map_err(|error| format!("the kit's panel request doesn't parse: {error}"))?;
            let panel: SelectPanelAnswer = answer(
                consumer,
                ops::ROUTE_SELECT_PANEL,
                &body,
                "panel after retirement",
            )
            .await?;
            if !panel.seats.is_empty() {
                return Err("a panel seated the retired route".into());
            }
            let detail = panel
                .shortfall
                .and_then(|shortfall| shortfall.typed_detail())
                .ok_or("panel shortfall must name the retired route")?
                .map_err(|error| error.to_string())?;
            if !detail.causes.iter().any(|cause| {
                cause.model == HOLD_FIRST
                    && cause.reason == PinUnavailableReason::DeprecatedUpstream.as_str()
            }) {
                return Err(
                    "panel shortfall must name the retired route with deprecated_upstream".into(),
                );
            }
        }
        Ok(())
    }
}
