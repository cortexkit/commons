use std::collections::BTreeSet;

use super::*;
use crate::wire::{
    account_status::AccountStatusAnswer,
    pinnable_models::{self, PinnableModel, PinnableModelsAnswer, PinnableModelsRequest},
};

const READ: &str = ops::ROUTE_PINNABLE_MODELS;
const ALL_MODELS: &str = "EXAMPLE / model";

fn pinned_select(pin: &str, user_pin: bool) -> Value {
    let mut params = json!({"consumer": SUMMARY, "requirements": {"iq": 0}, "pin": pin});
    if user_pin {
        params["pin_origin"] = json!("user");
    }
    params
}

fn is_cursor_refusal(refusal: &Refusal) -> bool {
    refusal.code == RefusalCode::InvalidRequest
        && refusal.detail.get("field") == Some(&json!("cursor"))
}

async fn page<R: RoutingRoute>(
    route: &R,
    request: &PinnableModelsRequest,
) -> Result<PinnableModelsAnswer, String> {
    let answer: PinnableModelsAnswer = answer(route, READ, &json!(request), "model pins").await?;
    check_page(request, &answer)?;
    Ok(answer)
}

fn check_page(request: &PinnableModelsRequest, answer: &PinnableModelsAnswer) -> Check {
    pinnable_models::check_pinnable_models(request, answer).map_err(|e| e.to_string())
}

fn model_keys(rows: &[PinnableModel]) -> Vec<(&str, &str, bool)> {
    rows.iter()
        .map(|row| (row.provider.as_str(), row.model.as_str(), row.pinnable))
        .collect()
}

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn pinnable_models_check(&self, name: &str) -> Result<Ending, String> {
        let principal = if name == "pinnable_models_select_agreement" {
            pin_origin::ENROLLED
        } else {
            CONSUMER
        };
        let route = self.route_as(principal).await?;
        let describe: RoleDescribe =
            answer(&route, ops::ROLE_DESCRIBE, &json!({}), "describe").await?;
        if !describe.serves(capabilities::PINNABLE_MODELS) {
            return Ok(Ending::NotApplicable(
                "role.describe does not declare pinnable_models".into(),
            ));
        }

        let request = PinnableModelsRequest::new(SUMMARY);
        match name {
            "pinnable_models_valid" => {
                self.cool_first_model().await?;
                page(&route, &request.with_query("model").with_limit(5)).await?;
            }
            "pinnable_models_unknown_consumer" => {
                let refusal = refused(
                    &route,
                    READ,
                    &json!({"consumer": fixture::UNCONFIGURED}),
                    RefusalCode::UnknownConsumer,
                    "model pins for an unknown consumer",
                )
                .await?;
                if refusal.detail.get("consumer") != Some(&json!(fixture::UNCONFIGURED)) {
                    return Err("unknown_consumer must echo consumer".into());
                }
            }
            "pinnable_models_unknown_member_refused" => {
                Self::invalid_field(
                    &route,
                    READ,
                    &with(json!(request), "project", Value::Null),
                    "project",
                )
                .await?;
            }
            "pinnable_models_bad_query_refused" => {
                for query in [json!(false), json!("é".repeat(129)), json!(" /-_.:")] {
                    Self::invalid_field(
                        &route,
                        READ,
                        &with(json!(request), "query", query),
                        "query",
                    )
                    .await?;
                }
            }
            "pinnable_models_bad_limit_refused" => {
                for limit in [json!(0), json!(101), json!(1.5)] {
                    Self::invalid_field(
                        &route,
                        READ,
                        &with(json!(request), "limit", limit),
                        "limit",
                    )
                    .await?;
                }
            }
            "pinnable_models_query_matches" => {
                let query = "EXAMPLE / MoDeLa";
                let answer = page(&route, &request.with_query(query)).await?;
                let words = pinnable_models::query_words(query);
                for row in &answer.models {
                    if !pinnable_models::matches(
                        &words,
                        &row.provider,
                        &row.model,
                        row.display_name.as_deref(),
                    ) {
                        return Err(format!(
                            "query {query:?} returned non-matching model {}/{}",
                            row.provider, row.model
                        ));
                    }
                }
                if !answer
                    .models
                    .iter()
                    .any(|row| row.provider == fixture::PRICED_PROVIDER && row.model == "model-a")
                {
                    return Err("the query did not find the matching fixture model".into());
                }
            }
            "pinnable_models_without_query" => {
                self.cool_first_model().await?;
                // The checker rejects blocked rows even when the query is present but blank.
                for request in [request.clone(), request.with_query("\t \u{2003}")] {
                    let answer = page(&route, &request).await?;
                    if !answer.models.iter().any(|row| {
                        row.provider == fixture::PRICED_PROVIDER && row.model == "model-b"
                    }) {
                        return Err(
                            "a read without words did not list the usable fixture model".into()
                        );
                    }
                }
            }
            "pinnable_models_paging" => {
                self.cool_first_model().await?;
                Self::pinnable_models_paging(&route, request.with_query(ALL_MODELS)).await?;
            }
            "pinnable_models_cursor_query_refused" => {
                let first = page(
                    &route,
                    &request.clone().with_query(ALL_MODELS).with_limit(1),
                )
                .await?;
                let cursor = first
                    .next_cursor
                    .ok_or("first page did not return a cursor")?;
                let other = request.with_query("MODELB").with_cursor(cursor);
                Self::invalid_field(&route, READ, &json!(other), "cursor").await?;
            }
            "pinnable_models_select_agreement" => {
                self.cool_first_model().await?;
                let user_pin = describe.serves_select_pin_origin();
                if user_pin {
                    self.subject
                        .configure_pin_origin_reserve(
                            fixture::SUBSCRIPTION_PROVIDER,
                            &[principal.into()],
                        )
                        .await?;
                }
                Self::pinnable_models_select_agreement(
                    &route,
                    request.with_query(ALL_MODELS),
                    user_pin,
                )
                .await?;
            }
            "pinnable_models_read_only" => {
                self.pinnable_models_read_only(&route, &describe, request)
                    .await?;
            }
            _ => return Err(format!("unknown pinnable models check {name}")),
        }
        Ok(Ending::Passed)
    }

    async fn cool_first_model(&self) -> Check {
        // A per-token route with a long cooldown cannot be admitted by a recovery probe or saved reset.
        let blocked = fixture::catalog().models[0].route_key();
        self.subject.cool_down(&blocked, now_ms() + 600_000).await
    }

    async fn pinnable_models_paging<R: RoutingRoute>(
        route: &R,
        request: PinnableModelsRequest,
    ) -> Check {
        'restart: for restarted in [false, true] {
            let large = page(route, &request.clone().with_limit(100)).await?;
            let expected: BTreeSet<_> = fixture::catalog()
                .models
                .iter()
                .map(|m| m.route_key())
                .collect();
            let listed: BTreeSet<_> = large
                .models
                .iter()
                .map(|m| format!("{}/{}", m.provider, m.model))
                .collect();
            if large.next_cursor.is_some() || listed != expected {
                return Err(format!(
                    "the large page must contain all four known pairs, got {listed:?}"
                ));
            }
            let mut rows = Vec::new();
            let mut cursor = None;
            let mut seen = BTreeSet::new();
            let mut blocked = false;
            for page_index in 0..=100 {
                let mut next = request
                    .clone()
                    .with_limit(if page_index == 1 { 2 } else { 1 });
                next.cursor = cursor;
                let part = match call::<_, PinnableModelsAnswer>(route, READ, &json!(next)).await? {
                    Ok(part) => part,
                    // A change in what can be pinned invalidates an in-progress read.
                    Err(refusal)
                        if next.cursor.is_some() && is_cursor_refusal(&refusal) && !restarted =>
                    {
                        continue 'restart
                    }
                    Err(refusal) => return Err(format!("could not finish paging: {refusal}")),
                };
                check_page(&next, &part)?;
                for row in part.models {
                    if !seen.insert((row.provider.clone(), row.model.clone())) {
                        return Err(format!("paging repeated {}/{}", row.provider, row.model));
                    }
                    if blocked && row.pinnable {
                        return Err("a pinnable model followed a blocked one across pages".into());
                    }
                    blocked |= !row.pinnable;
                    rows.push(row);
                }
                cursor = part.next_cursor;
                if cursor.is_none() {
                    return if model_keys(&rows) == model_keys(&large.models) {
                        Ok(())
                    } else {
                        Err("the small pages omitted pairs or changed the large page's order or admission".into())
                    };
                }
            }
            return Err(
                "the cursor chain did not end after 101 pages for four fixture models".into(),
            );
        }
        unreachable!("only the first attempt can restart")
    }

    async fn pinnable_models_select_agreement<R: RoutingRoute>(
        route: &R,
        request: PinnableModelsRequest,
        user_pin: bool,
    ) -> Check {
        let listed_at = std::time::Instant::now();
        let answer = page(route, &request).await?;
        if !answer.models.iter().any(|row| row.pinnable)
            || !answer.models.iter().any(|row| {
                !row.pinnable && row.provider == fixture::PRICED_PROVIDER && row.model == "model-a"
            })
        {
            return Err(
                "the first page must show the cooled fixture model blocked and a usable pin".into(),
            );
        }
        for row in answer.models {
            let pin = format!("{}/{}", row.provider, row.model);
            let params = pinned_select(&pin, user_pin);
            match (
                row.cause,
                call::<_, SelectAnswer>(route, ops::ROUTE_SELECT, &params).await?,
            ) {
                (None, Ok(selected)) if selected.route.route_key() == pin => {}
                (Some(cause), Err(refusal))
                    if cause.code == refusal.code
                        && same_detail(
                            &json!(cause.detail),
                            &json!(refusal.detail),
                            listed_at.elapsed(),
                        ) => {}
                (Some(cause), Err(refusal)) => {
                    return Err(format!(
                    "blocked pin {pin} changed refusal: listed {} {:?}, select returned {} {:?}",
                    cause.code, cause.detail, refusal.code, refusal.detail,
                ))
                }
                (Some(_), Ok(_)) => {
                    return Err(format!("blocked pin {pin} was admitted by select"))
                }
                (None, Err(refusal)) => {
                    return Err(format!("listed usable pin {pin} was refused: {refusal}"))
                }
                (None, Ok(selected)) => {
                    return Err(format!(
                        "pin {pin} selected {} instead",
                        selected.route.route_key()
                    ))
                }
            }
        }
        Ok(())
    }

    async fn pinnable_models_read_only<R: RoutingRoute>(
        &self,
        route: &R,
        describe: &RoleDescribe,
        request: PinnableModelsRequest,
    ) -> Check {
        let params = pinned_select(
            &format!("{}/model-c", fixture::SUBSCRIPTION_PROVIDER),
            false,
        );
        let before = select(route, &params, "before reading model pins").await?;
        let effects = self.subject.spend_check_effects().await?;
        let spending_questions = self.subject.spending_unsettled_checks().await?;
        let account_status = if describe.serves(capabilities::ACCOUNT_STATUS) {
            Some(Self::pinnable_account_status(route).await?)
        } else {
            None
        };
        page(route, &request.with_query(ALL_MODELS)).await?;
        if self.subject.spend_check_effects().await? != effects
            || self.subject.spending_unsettled_checks().await? != spending_questions
        {
            return Err(
                "reading model pins recorded work, placed work, or asked about spending".into(),
            );
        }
        if let Some(status) = account_status {
            if Self::pinnable_account_status(route).await? != status {
                return Err("reading model pins changed public account limit state".into());
            }
        }
        let mut after = select(route, &params, "after reading model pins").await?;
        // A new decision has its own id, expiry and explanatory prose.
        after.decision_id.clone_from(&before.decision_id);
        after.expires_at_ms = before.expires_at_ms;
        after.explanation.clone_from(&before.explanation);
        if before != after {
            return Err(format!(
                "reading model pins changed select: {before:?} -> {after:?}"
            ));
        }
        Ok(())
    }

    async fn pinnable_account_status<R: RoutingRoute>(
        route: &R,
    ) -> Result<Vec<AccountStatusAnswer>, String> {
        let mut statuses = Vec::new();
        for account in fixture::catalog().accounts {
            let params = json!({"provider": account.provider, "account_id": account.account_id});
            statuses.push(
                answer(
                    route,
                    ops::ROUTE_ACCOUNT_STATUS,
                    &params,
                    "account state around model pins",
                )
                .await?,
            );
        }
        Ok(statuses)
    }
}

/// Durations that a router counts down to a moment, so a later call reads less.
const COUNTDOWNS: [(&str, u64); 3] = [("delay", 1), ("retry_after_ms", 1), ("retry_after_s", 1000)];

/// Whether two refusals say the same, when the second one came `later`. Only a countdown
/// may differ: it may be lower by the time that passed, and by one unit for rounding.
fn same_detail(listed: &Value, selected: &Value, later: std::time::Duration) -> bool {
    match (listed, selected) {
        (Value::Object(listed), Value::Object(selected)) => {
            listed.len() == selected.len()
                && listed.iter().all(|(name, listed)| {
                    selected.get(name).is_some_and(|selected| {
                        same_detail(listed, selected, later)
                            || counted_down(name, listed, selected, later)
                    })
                })
        }
        (Value::Array(listed), Value::Array(selected)) => {
            listed.len() == selected.len()
                && listed
                    .iter()
                    .zip(selected)
                    .all(|(listed, selected)| same_detail(listed, selected, later))
        }
        _ => listed == selected,
    }
}

fn counted_down(name: &str, listed: &Value, selected: &Value, later: std::time::Duration) -> bool {
    let Some((_, unit_ms)) = COUNTDOWNS.iter().find(|(known, _)| *known == name) else {
        return false;
    };
    let (Some(listed), Some(selected)) = (listed.as_u64(), selected.as_u64()) else {
        return false;
    };
    let passed = u64::try_from(later.as_millis()).unwrap_or(u64::MAX) / unit_ms + 1;
    listed
        .checked_sub(selected)
        .is_some_and(|less| less <= passed)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn only_a_countdown_may_differ_and_only_by_the_time_that_passed() {
        let refusal = |delay: Value, reset: u64| json!({"causes": [{"code": "model_paused", "values": {"delay": delay}}], "reset_at_ms": reset});
        let later = Duration::from_millis(80);
        let listed = refusal(json!(599_992), 7);
        for (selected, same) in [
            (refusal(json!(599_992), 7), true),
            (refusal(json!(599_911), 7), true),
            (refusal(json!(599_910), 7), false),
            (refusal(json!(599_993), 7), false),
            (refusal(json!("599992"), 7), false),
            (refusal(json!(599_992), 6), false),
            (
                json!({"causes": [{"code": "model_paused", "values": {}}], "reset_at_ms": 7}),
                false,
            ),
        ] {
            assert_eq!(same_detail(&listed, &selected, later), same, "{selected}");
        }
        let seconds = |left: u64| json!({ "retry_after_s": left });
        assert!(same_detail(&seconds(10), &seconds(9), later));
        assert!(!same_detail(&seconds(10), &seconds(8), later));
        assert!(!same_detail(&seconds(9), &seconds(10), later));
    }
}
