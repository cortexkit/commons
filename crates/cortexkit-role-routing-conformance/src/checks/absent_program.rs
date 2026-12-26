use super::*;
use cortexkit_role_routing::head_choices::{
    check_head_choices, EmptyReason, HeadChoicesAnswer, HeadChoicesRequest,
};

/// The second program that the first fixture runner declares.
const OTHER: &str = "beta";

impl<S: RoutingSubject> Suite<'_, S> {
    /// The runner says for each program why it can't run (`serves.absent`), and the router
    /// passes the reason on before any other. A router may leave `empty` out altogether, so
    /// one that names no reason for an absent program doesn't have this check.
    pub(super) async fn absent_program_check(&self) -> Result<Ending, String> {
        let route = self.route_as(CONSUMER).await?;
        let describe: RoleDescribe =
            answer(&route, ops::ROLE_DESCRIBE, &json!({}), "describe").await?;
        if !describe.serves(capabilities::HEAD_CHOICES) {
            return Ok(Ending::NotApplicable(
                "role.describe does not declare head_choices".into(),
            ));
        }
        let mut catalog = fixture::catalog();
        catalog.runners.truncate(1);
        // Only the runner's own list may place models here.
        catalog.runners[0].route_keys.clear();
        self.subject.configure_catalog(&catalog).await?;

        let not_installed = Some(EmptyReason::ProgramNotInstalled);
        let switched_off = Some(EmptyReason::ProgramSwitchedOff);
        // Per snapshot: why each program is absent, then the program reason expected for a
        // request without a harness, for the first program and for the second.
        let steps = [
            (
                json!({fixture::HARNESS: "not_installed", OTHER: "switched_off"}),
                [not_installed, not_installed, switched_off],
            ),
            (
                json!({fixture::HARNESS: "switched_off", OTHER: "not_installed"}),
                [not_installed, switched_off, not_installed],
            ),
            (
                json!({fixture::HARNESS: "switched_off", OTHER: "switched_off"}),
                [switched_off, switched_off, switched_off],
            ),
            // The second program runs, so a new chat could start there.
            (
                json!({fixture::HARNESS: "not_installed"}),
                [None, not_installed, None],
            ),
            (
                json!({fixture::HARNESS: "from_a_later_version"}),
                [None, None, None],
            ),
            (json!({}), [None, None, None]),
        ];
        for (index, (absent, expected)) in steps.into_iter().enumerate() {
            let snapshot = json!({
                "generation": format!("absent-{index}"),
                "harnesses": {fixture::HARNESS: [], OTHER: []},
                "absent": absent,
            });
            if !self
                .subject
                .configure_runner_serves(fixture::RUNNER_ONE, &snapshot)
                .await?
            {
                return Ok(Ending::NotApplicable(
                    "configure_runner_serves is unsupported".into(),
                ));
            }
            for (harness, expected) in [None, Some(fixture::HARNESS), Some(OTHER)]
                .into_iter()
                .zip(expected)
            {
                let mut request = HeadChoicesRequest::new(fixture::RUNNER_ONE);
                if let Some(harness) = harness {
                    request = request.with_harness(harness);
                }
                let what = format!("absent {absent}, harness {harness:?}");
                let choices: HeadChoicesAnswer = answer(
                    &route,
                    ops::ROUTE_HEAD_CHOICES,
                    &serde_json::to_value(&request).unwrap(),
                    &what,
                )
                .await?;
                check_head_choices(&request, &choices).map_err(|e| format!("{what}: {e}"))?;
                if !choices.models.is_empty() {
                    return Err(format!("{what}: an empty list places no model"));
                }
                let reason = choices.empty.map(|empty| empty.reason);
                if index == 0 && harness.is_none() && reason.is_none() {
                    return Ok(Ending::NotApplicable(
                        "the router doesn't say why the list is empty when no program can run"
                            .into(),
                    ));
                }
                let program = reason.filter(|reason| {
                    matches!(
                        reason,
                        EmptyReason::ProgramNotInstalled | EmptyReason::ProgramSwitchedOff
                    )
                });
                if program != expected {
                    return Err(format!("{what}: expected {expected:?}, got {reason:?}"));
                }
            }
        }
        Ok(Ending::Passed)
    }
}
