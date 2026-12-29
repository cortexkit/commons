use super::*;
use cortexkit_role_routing_conformance::wire::pinnable_models::{
    self, Billing, PinnableCause, PinnableModel, PinnableModelsAnswer,
};

const VERSION: &str = "fixture-v1";

impl FakeRoute {
    pub(super) fn pinnable_models(
        &self,
        state: &mut State,
        body: &Value,
    ) -> Result<Value, Refusal> {
        let mut params = body.clone();
        if let Some(params) = params.as_object_mut() {
            for (fault, field, invalid) in [
                (
                    "pinnable_models_unknown_member_refused",
                    "project",
                    Value::Null,
                ),
                ("pinnable_models_bad_query_refused", "query", json!(false)),
                ("pinnable_models_bad_limit_refused", "limit", json!(0)),
            ] {
                if self.fault(fault) && params.get(field) == Some(&invalid) {
                    params.remove(field);
                }
            }
        }
        let request = pinnable_models::parse_pinnable_models_request(&params)?;
        let consumer = state.consumers.iter().find(|c| c.id == request.consumer);
        if let Some((owner, _)) = state.declarations.get(&request.consumer) {
            let scope_owner = self.stamp.scope.as_ref().map(|scope| scope.owner.as_str());
            if !owner
                .as_deref()
                .is_some_and(|owner| self.principal() == owner || scope_owner == Some(owner))
            {
                return Err(Refusal::consumer_not_owned(request.consumer));
            }
        } else if consumer.is_none() && !self.fault("pinnable_models_unknown_consumer") {
            return Err(Refusal::unknown_consumer(request.consumer));
        }
        let priced_only = consumer.is_some_and(|c| c.priced_only);
        let words = pinnable_models::query_words(request.query.as_deref().unwrap_or(""));
        let catalog = Self::catalog(state);
        let mut rows = Vec::new();
        for model in &catalog.models {
            let ignores_words = self.fault("pinnable_models_query_matches")
                && request.query.as_deref() == Some("EXAMPLE / MoDeLa");
            if !ignores_words
                && !pinnable_models::matches(&words, &model.provider, &model.model, None)
            {
                continue;
            }
            let pin = model.route_key();
            // The read fixtures install only a route cooldown or a selective
            // subscription reserve, not a caller's extra select constraints.
            let reason = if priced_only && !model.priced_per_token {
                Some((PinUnavailableReason::NotAvailable, None))
            } else if let Some(until) = state.cooldowns.get(&pin).filter(|time| **time > now_ms()) {
                Some((
                    PinUnavailableReason::Cooldown,
                    (!self.defects.drops_reset_at_ms).then_some(*until),
                ))
            } else if state
                .pin_origin_reserve
                .as_ref()
                .is_some_and(|(provider, enrolled)| {
                    &model.provider == provider
                        && (self.fault("select_pin_origin_enrolled")
                            || !enrolled.contains(&self.stamp.principal))
                })
            {
                Some((PinUnavailableReason::QuotaExhausted, None))
            } else {
                None
            };
            let mut row = PinnableModel::new(&model.provider, &model.model, reason.is_none());
            if let Some((reason, reset)) = reason {
                if words.is_empty() && !self.fault("pinnable_models_without_query") {
                    continue;
                }
                let reserve = reason == PinUnavailableReason::QuotaExhausted;
                let mut refusal = Refusal::pin_unavailable(pin, reason, reset);
                if reserve {
                    refusal
                        .detail
                        .insert("cause".into(), json!("subscription_reserve"));
                }
                if self.fault("pinnable_models_select_agreement") {
                    refusal.detail.remove("reset_at_ms");
                }
                row = row.with_cause(PinnableCause::new(refusal.code, refusal.detail));
            } else {
                row = row.with_billing(if model.priced_per_token {
                    Billing::PerToken
                } else {
                    Billing::Subscription
                });
            }
            rows.push(row);
        }
        rows.sort_by(|a, b| {
            (!a.pinnable, &a.provider, &a.model).cmp(&(!b.pinnable, &b.provider, &b.model))
        });
        if self.fault("pinnable_models_valid") && request.limit == Some(5) {
            rows.reverse();
        }
        let offset = self.pinnable_offset(state, &request, &rows)?;
        let limit = request.limit.unwrap_or(25);
        let end = (offset + limit).min(rows.len());
        let mut answer = PinnableModelsAnswer::new(VERSION, &request.consumer);
        if end < rows.len() {
            answer.next_cursor = Some(cursor_binding(self, &request, &rows, end).to_string());
        }
        answer.models = rows.drain(offset..end).collect();
        if self.fault("pinnable_models_read_only") {
            // A real decision makes the read change the subject's record counts.
            let params = json!({"consumer": request.consumer, "requirements": {"iq": 0}});
            let _ = self.select_pin_origin(state, &params);
        }
        Ok(json!(answer))
    }

    fn pinnable_offset(
        &self,
        state: &mut State,
        request: &pinnable_models::PinnableModelsRequest,
        rows: &[PinnableModel],
    ) -> Result<usize, Refusal> {
        let Some(cursor) = &request.cursor else {
            return Ok(0);
        };
        let invalid = || Refusal::invalid_request("cursor", "invalid model pins cursor");
        if self.fault("pinnable_models_cursor_query_refused")
            && request.query.as_deref() == Some("MODELB")
        {
            return Ok(0);
        }
        let cursor: Value = serde_json::from_str(cursor).map_err(|_| invalid())?;
        let offset = cursor[0]
            .as_u64()
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or_else(invalid)?;
        if offset == 0
            || offset >= rows.len()
            || cursor != cursor_binding(self, request, rows, offset)
        {
            return Err(invalid());
        }
        if self.fault("pinnable_models_stale_cursor_twice")
            || (self.fault("pinnable_models_stale_cursor_once") && !state.rejected_pinnable_cursor)
        {
            state.rejected_pinnable_cursor = true;
            return Err(invalid());
        }
        if self.fault("pinnable_models_paging") {
            return Ok(offset - 1);
        }
        Ok(offset)
    }
}

fn cursor_binding(
    route: &FakeRoute,
    request: &pinnable_models::PinnableModelsRequest,
    rows: &[PinnableModel],
    offset: usize,
) -> Value {
    let order: Vec<_> = rows
        .iter()
        .map(|row| (&row.provider, &row.model, row.pinnable))
        .collect();
    json!([
        offset,
        VERSION,
        request.consumer,
        request.query,
        route.stamp.project_id,
        order
    ])
}
