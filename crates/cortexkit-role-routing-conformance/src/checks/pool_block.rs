use super::*;
use crate::{
    subject::{Catalog, CatalogRunner},
    wire::pool_block::read_pool_block_reply,
};

const COORDINATION: &str = "reserved:prefrontal";

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn pool_block_check(&self, name: &str) -> Result<Ending, String> {
        let consumer = self.route_as(CONSUMER).await?;
        let describe: RoleDescribe =
            answer(&consumer, ops::ROLE_DESCRIBE, &json!({}), "role.describe").await?;
        let op = ops::ROUTE_POOL_BLOCK;
        if describe.serves_pool_block() != describe.ops.iter().any(|listed| listed == op) {
            return Err(format!(
                "role.describe must declare {op} and pool_block together"
            ));
        }
        if !describe.serves_pool_block() {
            return Ok(Ending::NotApplicable(
                "role.describe does not declare pool_block".into(),
            ));
        }

        let params = json!({"provider": "example", "model": "model-a"});
        match name {
            "pool_block_empty_roster_no_proof" | "pool_block_runner_no_proof" => {
                let runner = name == "pool_block_runner_no_proof";
                if runner && !describe.serves_pool_block_runner() {
                    return Ok(Ending::NotApplicable(
                        "role.describe does not declare pool_block_runner".into(),
                    ));
                }
                // The runner that asks stays in the catalog, or the router would be
                // right to refuse it.
                let runners = fixture::catalog()
                    .runners
                    .into_iter()
                    .filter(|entry| runner && entry.module == fixture::RUNNER_ONE)
                    .map(|entry| CatalogRunner {
                        route_keys: vec![],
                        ..entry
                    })
                    .collect();
                self.subject
                    .configure_catalog(&Catalog {
                        models: vec![],
                        runners,
                        accounts: vec![],
                    })
                    .await
                    .map_err(|error| format!("configure empty catalog: {error}"))?;
                let caller = if runner {
                    fixture::RUNNER_ONE
                } else {
                    COORDINATION
                };
                let route = self.route_as(caller).await?;
                let reply = route
                    .request(op, &params)
                    .await
                    .map_err(|failure| format!("{op}: the route failed: {}", failure.message))?;
                let Reply::Response(body) = reply else {
                    return Err(format!("empty roster was not answered: {reply:?}"));
                };
                let answer = read_pool_block_reply(body.as_bytes())
                    .map_err(|problem| format!("{op}: {problem}"))?;
                if answer.is_blocked() {
                    return Err("an empty roster cannot prove a quota block".into());
                }
            }
            "pool_block_invalid_params_refused" => {
                let route = self.route_as(COORDINATION).await?;
                for (body, field) in [
                    (json!(["example", "model-a"]), "params"),
                    (json!({"model": "model-a"}), "provider"),
                    (json!({"provider": "example"}), "model"),
                    (json!({"provider": null, "model": "model-a"}), "provider"),
                    (json!({"provider": "example", "model": 7}), "model"),
                    (json!({"provider": " \t", "model": "model-a"}), "provider"),
                    (json!({"provider": "example", "model": ""}), "model"),
                    (
                        json!({"provider": "example", "model": "model-a", "caller": COORDINATION}),
                        "caller",
                    ),
                ] {
                    let refusal = refused(
                        &route,
                        op,
                        &body,
                        RefusalCode::InvalidRequest,
                        &format!("params {body}"),
                    )
                    .await?;
                    if refusal.detail.get("field") != Some(&json!(field)) {
                        return Err(format!(
                            "params {body}: invalid_request must name {field}, got {:?}",
                            refusal.detail
                        ));
                    }
                }
            }
            "pool_block_unbound_callers_refused" => {
                let scope = ScopeStamp {
                    owner: COORDINATION.into(),
                    scope_ref: fixture::PINNED_PROJECT.into(),
                    scope_epoch: 1,
                };
                let mut refused_callers = vec![
                    ("ordinary consumer", RouteStamp::unscoped(CONSUMER)),
                    (
                        "project-bound runner",
                        RouteStamp::project(fixture::RUNNER_ONE, fixture::PINNED_PROJECT),
                    ),
                    (
                        "project-bound coordination",
                        RouteStamp::project(COORDINATION, fixture::PINNED_PROJECT),
                    ),
                    (
                        "scope-bound coordination",
                        RouteStamp::scoped(COORDINATION, scope.clone()),
                    ),
                    (
                        "delegated scope owner",
                        RouteStamp::scoped(fixture::DELEGATE_PRINCIPAL, scope),
                    ),
                ];
                if !describe.serves_pool_block_runner() {
                    refused_callers.push(("runner", RouteStamp::unscoped(fixture::RUNNER_ONE)));
                }
                for (what, stamp) in refused_callers {
                    let route = self.route(stamp).await?;
                    refused(&route, op, &params, RefusalCode::AccountNotAuthorized, what).await?;
                }
            }
            _ => return Err(format!("unknown pool_block check: {name}")),
        }
        Ok(Ending::Passed)
    }
}
