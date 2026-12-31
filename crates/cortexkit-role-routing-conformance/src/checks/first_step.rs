use super::*;
use crate::{KeySearchBudget, SelectionFacts};

const RUN_APPROVAL: &str = "budget-run-approval/v1";
const PLACEMENT_APPROVAL: &str = "budget-run-approval-placement/v1";
const RUN_ESTIMATE: &str = "budget-run-estimate/v1";
const UNPRICED: &str = "budget-unpriced/v1";
const KEY: &str = "search-key-0";
const INPUT_TOKENS: u64 = 100_000;
const CACHE_TOKENS: u64 = 40_000;

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn account_first_step(&self, name: &str) -> Result<Ending, String> {
        let consumer = self.route_as(CONSUMER).await?;
        let describe: RoleDescribe =
            answer(&consumer, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
        let declared = describe.serves(capabilities::ACCOUNT_FIRST_STEP);
        let undeclared = name == "account_first_step_undeclared";
        if declared == undeclared {
            return Ok(Ending::NotApplicable(if declared {
                "router declares account_first_step".into()
            } else {
                "router does not declare account_first_step".into()
            }));
        }

        let model_key = format!("{}/model-a", fixture::PRICED_PROVIDER);
        let mut catalog = fixture::catalog();
        let mut account = catalog.accounts[0].clone();
        account.provider = fixture::PRICED_PROVIDER.into();
        account.serves = vec![account.provider.clone()];
        account.credential_id = KEY.into();
        account.account_id = "search-account-0".into();
        account.method = "apikey".into();
        catalog.accounts = vec![account];
        self.subject.configure_catalog(&catalog).await?;

        let whole_run = name == "account_first_step_whole_run";
        let unpriced = name == "account_first_step_unpriced";
        let mut budget = KeySearchBudget::new(true, vec![]);
        if whole_run {
            budget = budget
                .with_capability(RUN_ESTIMATE)
                .with_capability(RUN_APPROVAL)
                .with_capability(PLACEMENT_APPROVAL);
        }
        if unpriced {
            budget = budget.with_capability(UNPRICED);
        }
        if !undeclared {
            if !self.subject.configure_key_search_budget(&budget).await?
                || self.subject.key_search_budget_trace().await?.is_none()
            {
                return Ok(Ending::NotApplicable(
                    "adapter cannot drive and observe the budget dependency".into(),
                ));
            }
            let mut facts = if unpriced {
                SelectionFacts::new()
            } else {
                crate::placement_facts::facts()
            };
            if whole_run {
                facts.estimates.insert(model_key.clone(), 2.into());
            }
            self.subject.configure_selection_facts(&facts).await?;
        }

        let selection = with(base(), "pin", json!(model_key));
        let selected = select(&consumer, &selection, "paid route").await?;
        let runner = &selected.runner.module;
        let Some(route) = self.first_step_route(runner).await? else {
            return Ok(Ending::NotApplicable(
                "adapter cannot set consumer_capabilities".into(),
            ));
        };
        let mut request = json!({
            "provider":fixture::PRICED_PROVIDER, "model":"model-a", "conversation_key":name,
            "admission_id":name, "decision_id":selected.decision_id,
        });
        if undeclared {
            for (field, value) in [
                ("request_input_tokens", json!(INPUT_TOKENS)),
                ("expected_cache_read_tokens", json!(CACHE_TOKENS)),
                ("run_id", json!("example-run")),
            ] {
                let mut probe = request.clone();
                probe[field] = value;
                let refusal = refusal(&route, &probe, "invalid_request").await?;
                if refusal
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.get("field"))
                    != Some(&json!(field))
                {
                    return Err(format!(
                        "expected a refusal naming {field}, got {refusal:?}"
                    ));
                }
            }
            return Ok(Ending::Passed);
        }

        request["request_input_tokens"] = json!(INPUT_TOKENS);
        request["expected_cache_read_tokens"] = json!(CACHE_TOKENS);
        if name == "account_first_step_run" || whole_run {
            request["run_id"] = json!("example-run");
        }
        let grant = admitted(&route, &request).await?;
        let questions = self.first_step_questions().await?;
        let asked = questions
            .iter()
            .rev()
            .find(|question| question["credential_id"] == KEY);
        match name {
            "account_first_step_price" => {
                let asked = asked.ok_or("the budget owner did not receive a placement question")?;
                let price = asked["est_cost_nanos"]
                    .as_u64()
                    .ok_or("the question had no estimate")?;
                // The fixture charges $4 per million input tokens and $1 per million cache reads.
                let input_nanos = ((INPUT_TOKENS - CACHE_TOKENS) * 4 + CACHE_TOKENS) * 1_000;
                if price < input_nanos || asked.get("max_cost_nanos").is_some() {
                    return Err(format!("expected at least {input_nanos} nanodollars without a maximum, got {asked}"));
                }
                if asked["strict_placement"] != true {
                    return Err(format!(
                        "a hold with a first-step amount needs a question with strict_placement, got {asked}"
                    ));
                }
                if first_step_nanos(&grant)? != price {
                    return Err(format!(
                        "the hold did not echo the owner's estimate of {price}: {grant}"
                    ));
                }
            }
            "account_first_step_repeat" => {
                let first = first_step_nanos(&grant)?;
                let repeat = admitted(&route, &request).await?;
                if first_step_nanos(&repeat)? != first {
                    return Err(format!(
                        "repeat changed the first-step amount: {grant} then {repeat}"
                    ));
                }
                request["request_input_tokens"] = json!(INPUT_TOKENS + 1);
                refusal(&route, &request, "admission_conflict").await?;
            }
            "account_first_step_run" => {
                if questions.is_empty() || questions.iter().any(|ask| ask.get("run").is_some()) {
                    return Err(format!(
                        "the older budget owner should get questions without a run: {questions:?}"
                    ));
                }
                let with_run = budget
                    .with_capability(RUN_APPROVAL)
                    .with_capability(PLACEMENT_APPROVAL);
                if !self.subject.configure_key_search_budget(&with_run).await? {
                    return Ok(Ending::NotApplicable(
                        "adapter cannot change the budget owner's capabilities".into(),
                    ));
                }
                request["admission_id"] = json!(format!("{name}-with-capability"));
                request["conversation_key"] = json!(format!("{name}-with-capability"));
                let selected =
                    select(&consumer, &selection, "paid route with the newer owner").await?;
                request["decision_id"] = json!(selected.decision_id);
                let route = self
                    .first_step_route(&selected.runner.module)
                    .await?
                    .ok_or("the adapter stopped setting consumer_capabilities")?;
                admitted(&route, &request).await?;
                let updated = self.first_step_questions().await?;
                let new_questions = updated.get(questions.len()..).unwrap_or_default();
                let expected = json!({"runner":selected.runner.module, "run_id":"example-run"});
                if new_questions.is_empty()
                    || new_questions
                        .iter()
                        .any(|ask| ask.get("run") != Some(&expected))
                {
                    return Err(format!(
                        "expected the attested run on every new budget question: {new_questions:?}"
                    ));
                }
            }
            "account_first_step_whole_run" => {
                let Some(asked) = asked.filter(|ask| ask["est_covers"] == "run") else {
                    return Ok(Ending::NotApplicable(
                        "router did not ask for a whole-run estimate".into(),
                    ));
                };
                if asked.get("run").is_some() {
                    return Err(format!(
                        "a whole-run estimate carried an approval run: {asked}"
                    ));
                }
                no_first_step_amount(&grant, "a whole-run estimate")?;
            }
            "account_first_step_unpriced" => {
                if asked.is_none_or(|ask| ask.get("est_cost_nanos").is_some()) {
                    return Ok(Ending::NotApplicable(
                        "router did not ask for an unpriced hold".into(),
                    ));
                }
                no_first_step_amount(&grant, "an unpriced placement")?;
            }
            _ => return Err(format!("unknown first-step check {name}")),
        }
        Ok(Ending::Passed)
    }

    /// The first-step amount stands only on a route that can take a final answer when it repeats its question.
    async fn first_step_route(&self, runner: &str) -> Result<Option<S::Route>, String> {
        self.subject
            .route_with_consumer_capabilities(
                &RouteStamp::unscoped(runner),
                &[cortexkit_role_routing::ACCOUNT_FINAL_ON_RESUME_CONSUMER],
            )
            .await
    }

    async fn first_step_questions(&self) -> Result<Vec<Value>, String> {
        self.subject
            .key_search_budget_trace()
            .await?
            .map(|trace| trace.questions)
            .ok_or_else(|| "the budget trace disappeared".into())
    }
}

async fn admitted<R: RoutingRoute>(route: &R, request: &Value) -> Result<Value, String> {
    let raw: Value = answer(route, ops::ROUTE_ACCOUNT_FOR, request, "account admission").await?;
    serde_json::from_value::<AccountForAnswer>(raw.clone()).map_err(|e| e.to_string())?;
    Ok(raw)
}

async fn refusal<R: RoutingRoute>(
    route: &R,
    request: &Value,
    code: &str,
) -> Result<subc_protocol::ErrorBody, String> {
    match route
        .request(ops::ROUTE_ACCOUNT_FOR, request)
        .await
        .map_err(|e| e.message)?
    {
        Reply::Error(error) if error.code == code => Ok(error),
        other => Err(format!("expected {code}, got {other:?}")),
    }
}

fn first_step_nanos(grant: &Value) -> Result<u64, String> {
    grant["budget_hold"]["first_step_nanos"]
        .as_u64()
        .ok_or_else(|| format!("the hold was missing a first-step amount: {grant}"))
}

fn no_first_step_amount(grant: &Value, placement: &str) -> Check {
    if grant["budget_hold"].get("first_step_nanos").is_some() {
        return Err(format!("{placement} carried a first-step amount: {grant}"));
    }
    Ok(())
}
