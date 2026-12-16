use super::*;
use cortexkit_role_llm_runner::service_tier::{
    check_send, parse_request, Served, ServiceTier, Support,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServiceTierDefect {
    #[default]
    None,
    CallBeforeUnsupportedRefusal,
    AcceptConflictingSteer,
    AcceptConflictingListSteer,
    RejectConflictingQueue,
    EchoServed,
    NoFixture,
}

pub(super) fn support() -> cortexkit_role_llm_runner::service_tier::ServiceTiers {
    [(
        "openai.responses".into(),
        Support::new(vec![ServiceTier::Fast], Served::Unknown),
    )]
    .into()
}

impl Module {
    pub(super) fn has_tier_fixture(&self, session: &str) -> bool {
        self.world
            .service_tier_sessions
            .lock()
            .unwrap()
            .contains(session)
    }

    fn starting_tier(
        &self,
        sess: Option<&Sess>,
        params: &Value,
        requested: Option<ServiceTier>,
    ) -> Option<ServiceTier> {
        if self.world.serves(groups::HEAD_SELECTION) {
            let plan_tier = sess
                .and_then(|sess| sess.plan_model.as_ref())
                .and_then(|model| model.service_tier)
                .or_else(|| {
                    params
                        .get("plan")
                        .and_then(|plan| plan.get("model"))
                        .and_then(|model| model.get("service_tier"))
                        .and_then(Value::as_str)
                        .and_then(ServiceTier::parse)
                });
            if self.world.defects.head_selection == Some("plan_wins") {
                return plan_tier.or(requested);
            }
            if self.world.defects.head_selection != Some("ignore_tier") {
                return requested.or(plan_tier);
            }
        }
        requested
    }

    pub(super) fn tier_send(
        &self,
        session: &str,
        params: &Value,
    ) -> Result<Option<ServiceTier>, Reply> {
        if !self.has_tier_fixture(session) {
            return Ok(None);
        }
        let requested = parse_request(params.get("service_tier"))
            .map_err(|problem| refuse(errors::INVALID_PARAMS, Some(problem.detail())))?;
        let sessions = self.sessions.lock().unwrap();
        let sess = sessions.get(session);
        let delivery = params.get(DELIVERY_FIELD);
        let literal_steer = delivery.and_then(Value::as_str) == Some(groups::STEER);
        let list_steer = self.world.serves(groups::DELIVERY_ORDER)
            && self.world.declares_mode(Mode::Steer)
            && delivery.and_then(Value::as_array).is_some_and(|modes| {
                modes
                    .iter()
                    .any(|mode| mode.as_str() == Some(Mode::Steer.as_str()))
            });
        let reject_queue = self.world.defects.service_tier
            == ServiceTierDefect::RejectConflictingQueue
            && (delivery.is_none() || delivery.and_then(Value::as_str) == Some(groups::QUEUE));
        let joining = if literal_steer || list_steer || reject_queue {
            sess.and_then(|sess| sess.runs.iter().find(|run| run.state == "active"))
                .and_then(|run| run.service_tier)
        } else {
            None
        };
        let requested = if joining.is_some() {
            requested
        } else {
            self.starting_tier(sess, params, requested)
        };
        match check_send(requested, joining, "openai.responses", Some(&support())) {
            Ok(applied) => Ok(Some(applied)),
            Err(problem) => {
                let defect = self.world.defects.service_tier;
                if problem.reason() == "unsupported_tier"
                    && defect == ServiceTierDefect::CallBeforeUnsupportedRefusal
                {
                    self.world.model_calls.lock().unwrap().insert((
                        session.into(),
                        "refused-tier".into(),
                        0,
                    ));
                }
                let accepts_conflict = match defect {
                    ServiceTierDefect::AcceptConflictingSteer => literal_steer,
                    ServiceTierDefect::AcceptConflictingListSteer => list_steer,
                    _ => false,
                };
                if problem.reason() == "run_tier_fixed" && accepts_conflict {
                    return Ok(requested);
                }
                Err(refuse(errors::INVALID_PARAMS, Some(problem.detail())))
            }
        }
    }

    pub(super) fn queued_starting_tier(
        &self,
        session: &str,
        sess: &Sess,
        queued: &Queued,
    ) -> Option<ServiceTier> {
        self.has_tier_fixture(session).then(|| {
            let requested = parse_request(queued.request.get("service_tier"))
                .expect("a queued send has an accepted service tier");
            self.starting_tier(Some(sess), &queued.request, requested)
                .unwrap_or_default()
        })
    }

    pub(super) fn tier_usage(&self, run: &RunRec, usage: &mut RunUsage) {
        if let Some(tier) = run.service_tier {
            usage.service_tier_applied = (!tier.is_standard()).then(|| tier.as_str().into());
            if self.world.defects.service_tier == ServiceTierDefect::EchoServed {
                usage.service_tier_served = Some(tier.as_str().into());
            }
        }
    }
}
