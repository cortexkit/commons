use super::*;
use cortexkit_role_routing::account_release::{
    check_account_release, AccountRelease, AccountReleaseAnswer, AccountReleaseRequest,
};

const ID: &str = "release-first";
const WAITING: &str = "release-while-reserved";

impl<S: RoutingSubject> Suite<'_, S> {
    pub(super) async fn account_release_check(&self, name: &str) -> Result<Ending, String> {
        let runner = self.route_as(fixture::RUNNER_ONE).await?;
        let describe: RoleDescribe =
            answer(&runner, ops::ROLE_DESCRIBE, &json!({}), "describe").await?;
        if !describe.serves(capabilities::ACCOUNT_RELEASE) {
            return Ok(Ending::NotApplicable(
                "role.describe does not declare account_release".into(),
            ));
        }
        if name == "account_release_unknown" {
            for attempt in ["an id nobody asked with", "the same id again"] {
                let release = release(&runner, attempt).await?;
                if release.state.is_some() || release.released {
                    return Err(format!(
                        "{attempt}: nothing is known, so state is null and nothing is released, got {release:?}"
                    ));
                }
            }
            return Ok(Ending::Passed);
        }

        // Only a router with this group has to support the hook that limits an account to
        // one place. Without it the checks read what the answers say, not who gets a place.
        let one_place = describe.serves_account_head_turn();
        if one_place {
            let mut catalog = fixture::catalog();
            catalog.accounts.truncate(1);
            self.subject.configure_catalog(&catalog).await?;
            self.subject
                .configure_account_concurrency(&catalog.accounts[0].account_id, 1)
                .await?;
        }
        let question = Self::account_for(ID, ID, "model-c");
        let admitted: AccountForAnswer = answer(
            &runner,
            ops::ROUTE_ACCOUNT_FOR,
            &question,
            "the admission to release",
        )
        .await?;
        let event = |kind: &str| {
            json!({"event_id": format!("release-{kind}"), "kind": kind,
                "admission_id": ID, "run_id": "release-run",
                "served_account_id": admitted.account.account_id,
                "credential_id": admitted.account.credential_id, "observed_at_ms": now_ms()})
        };

        if name == "account_release_started" {
            let _: AccountObserveAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_OBSERVE,
                &event("admission_started"),
                "start the run",
            )
            .await?;
            let release = release(&runner, "a started admission").await?;
            if release.state.is_none() || release.released || release.lease_ended {
                return Err(format!(
                    "a started admission keeps its place and its lease, got {release:?}"
                ));
            }
            if one_place {
                Self::head_turn_full(&runner, "release-while-running", None).await?;
            }
            let finished: AccountObserveAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_OBSERVE,
                &event("run_finished"),
                "finish the run",
            )
            .await?;
            if !finished.observation.bound {
                return Err("run_finished no longer finds the admission after the release".into());
            }
            return Ok(Ending::Passed);
        }

        if one_place {
            Self::head_turn_full(&runner, WAITING, None).await?;
        }
        let first = release(&runner, "an unstarted admission").await?;
        if first.state.is_none() || !first.released || !first.lease_ended {
            return Err(format!(
                "releasing an unstarted admission names its state and ends its lease, got {first:?}"
            ));
        }
        if one_place {
            // The refused head turn may stand in the router's queue, so it is the one that
            // asks again: another conversation would rightly wait behind it.
            let _: AccountForAnswer = answer(
                &runner,
                ops::ROUTE_ACCOUNT_FOR,
                &Self::account_for(WAITING, WAITING, "model-c"),
                "the freed place",
            )
            .await?;
        }
        if name == "account_release_twice" {
            let second = release(&runner, "a second release").await?;
            if second.released || second.lease_ended {
                return Err(format!(
                    "the second release has nothing left to take back, got {second:?}"
                ));
            }
            // A second release that frees "one place" again would take the next run's.
            if one_place {
                Self::head_turn_full(&runner, "release-after-twice", None).await?;
            }
        }
        Ok(Ending::Passed)
    }
}

async fn release<R: RoutingRoute>(route: &R, what: &str) -> Result<AccountRelease, String> {
    let request = AccountReleaseRequest::new(ID);
    let reply: AccountReleaseAnswer = answer(
        route,
        ops::ROUTE_ACCOUNT_RELEASE,
        &serde_json::to_value(&request).unwrap(),
        what,
    )
    .await?;
    check_account_release(&request, &reply).map_err(|problem| format!("{what}: {problem}"))?;
    Ok(reply.release)
}
