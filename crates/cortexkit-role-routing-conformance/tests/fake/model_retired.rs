use super::*;
use cortexkit_role_routing_conformance::wire::observe::{
    check_observe_authorization, parse_account_observe_request_serving, ObserveArm,
};

impl FakeRoute {
    pub(super) fn observe_model_retired(
        &self,
        state: &mut State,
        params: &Value,
    ) -> Result<Value, Refusal> {
        let mut params = params.clone();
        if let Some(field) = self
            .defects
            .extension
            .and_then(|name| name.strip_prefix("model_retired_missing_"))
        {
            if params.get(field).is_none() {
                params[field] = json!("ignored-missing-member");
            }
        }
        if self.fault("model_retired_retry_at_ms_refused") {
            params.as_object_mut().unwrap().remove("retry_at_ms");
        }
        let request = parse_account_observe_request_serving(&params, extensions::GROUPS)?;
        let admission_id = request.admission_id.as_deref().unwrap();
        let provider = request.provider.as_deref().unwrap();
        let model = request.model.as_deref().unwrap();
        let arm = if self.is_runner(state) {
            ObserveArm::runner()
        } else if let Some((decision_id, decision)) =
            request.decision_id.as_deref().and_then(|id| {
                state
                    .decisions
                    .get(id)
                    .filter(|decision| decision.principal == self.principal())
                    .map(|decision| (id, decision))
            })
        {
            let carried = state
                .admissions
                .get(&(decision.runner.clone(), admission_id.into()))
                .and_then(|(admit, _)| admit.decision_id.as_deref());
            if self.fault("model_retired_decision_owner_refused") && carried == Some(decision_id) {
                ObserveArm::runner()
            } else {
                ObserveArm::decision_owner(decision_id, admission_id, carried)
            }
        } else {
            ObserveArm::other()
        };
        check_observe_authorization(arm, &request)?;

        let key = (self.principal().to_owned(), request.event_id.clone());
        if let Some(first) = state.observations.get(&key) {
            if !self.fault("model_retired_duplicate") {
                return to_value(AccountObserveAnswer {
                    observation: Observation {
                        id: first.id.clone(),
                        duplicate: true,
                        bound: first.bound,
                        effects: vec![],
                    },
                });
            }
        }
        let admission = state
            .admissions
            .get(&(self.principal().into(), admission_id.into()));
        let bound = admission.is_some();
        let matches_route =
            admission.is_some_and(|(admit, _)| admit.provider == provider && admit.model == model);
        let block = matches_route
            || (bound && self.fault("model_retired_mismatched_route"))
            || (request.event_id == "model_retired_unbound" && self.fault("model_retired_unbound"));
        let mut effects = vec![];
        if block && !self.fault("model_retired_blocks_route") {
            let route = format!("{provider}/{model}");
            if state.retired_routes.insert(route.clone()) {
                effects.push(format!("retired {route}"));
            }
        }
        let observation = Observation {
            id: state.next("observation"),
            duplicate: false,
            bound,
            effects,
        };
        state.observations.insert(key, observation.clone());
        to_value(AccountObserveAnswer { observation })
    }
}
