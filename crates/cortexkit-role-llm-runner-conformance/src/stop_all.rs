//! Session-wide stop checks with externally observed provider requests.
use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_code, expect_error, expect_ok, head, run_result, wait_run_end},
    route::RunnerRoute,
    subject::{LlmRunnerSubject, ScriptedTurn},
};
use cortexkit_role_llm_runner::{
    capabilities, errors, ops,
    run::RunCancelRequest,
    send::SendReply,
    stop_all::{StopAllReply, StopAllRequest, BUDGET_MS},
};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, time::Duration};

const QUEUED: &str = "stop_all_holds_queued_send";
const NOT_ENDED: &str = "stop_all_turn_not_ended_is_retryable";
const AT_ONCE: &str = "stop_all_same_request_id_at_once";
const TWO_COMPUTERS: &str = "stop_all_provider_on_two_computers";

/// A provider on one computer. No `peer` is the runner's own.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct StopAllTarget {
    pub provider: String,
    pub peer: Option<String>,
}
impl StopAllTarget {
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            peer: None,
        }
    }
    pub fn with_peer(mut self, peer: impl Into<String>) -> Self {
        self.peer = Some(peer.into());
        self
    }
}

/// Actual provider-bound requests and committed host-store observations.
/// Provider sets come from the run snapshot and applied plan, not the fixture's
/// intended configuration. Request rows contain `provider`, `request_id` and
/// `sequence`. Reply rows retain the provider's unmodified response body. A row of a
/// provider on another computer also has `peer`.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct StopAllObservation {
    pub frozen_providers: Vec<String>,
    pub applied_providers: Vec<String>,
    pub requests: Vec<Value>,
    pub turn_end_sequence: Option<u64>,
    pub provider_replies: Vec<Value>,
    pub stored_reply: Option<Value>,
    /// When the stored reply was committed, in the same log as `turn_end_sequence`.
    /// `None` when the adapter doesn't record it, which makes the case about a queued
    /// send inapplicable.
    pub reply_sequence: Option<u64>,
    /// When each later turn of the session started, in the same log.
    pub later_turn_starts: Vec<u64>,
    /// Every provider and computer that the applied plan or a call of the run names.
    /// Leave it empty when all providers run on the runner's own computer.
    pub targets: Vec<StopAllTarget>,
}
impl StopAllObservation {
    /// The keys of the entries that the reply must have.
    fn expected(&self) -> BTreeSet<(&str, Option<&str>)> {
        if !self.targets.is_empty() {
            return self
                .targets
                .iter()
                .map(|target| (target.provider.as_str(), target.peer.as_deref()))
                .collect();
        }
        self.frozen_providers
            .iter()
            .chain(&self.applied_providers)
            .map(|provider| (provider.as_str(), None))
            .collect()
    }
}
/// After a refusal because the turn hasn't ended, nothing may have happened yet.
fn check_not_ended(observation: &StopAllObservation) -> Result<(), String> {
    if !observation.requests.is_empty() {
        return Err("a provider was asked although the turn's end isn't durable".into());
    }
    if observation.stored_reply.is_some() {
        return Err("the refusal left a stored reply".into());
    }
    if observation.turn_end_sequence.is_some() {
        return Err("the fixture let the turn's end through while it was withheld".into());
    }
    Ok(())
}
fn check(
    name: &str,
    observation: &StopAllObservation,
    reply: Option<&Value>,
) -> Result<(), String> {
    if name == "stop_all_interrupt_grant_required" {
        return if observation.requests.is_empty()
            && observation.turn_end_sequence.is_none()
            && observation.stored_reply.is_none()
        {
            Ok(())
        } else {
            Err("ungranted sender caused stop-all effects".into())
        };
    }
    let reply = reply.ok_or("stop-all did not return a reply")?;
    let parsed: StopAllReply = serde_json::from_value(reply.clone()).map_err(|e| e.to_string())?;
    let allowed = observation.expected();
    let answered: BTreeSet<_> = parsed
        .providers
        .iter()
        .map(|entry| (entry.provider.as_str(), entry.peer.as_deref()))
        .collect();
    if answered != allowed || answered.len() != parsed.providers.len() {
        return Err("reply omitted or duplicated a provider in the plan union".into());
    }
    for request in &observation.requests {
        let provider = request["provider"]
            .as_str()
            .ok_or("observed request lacks provider")?;
        if !allowed.contains(&(provider, request["peer"].as_str())) {
            return Err("called a provider in neither plan".into());
        }
        if !matches!((observation.turn_end_sequence, request["sequence"].as_u64()), (Some(end), Some(sent)) if end < sent)
        {
            return Err("fan-out preceded durable turn end".into());
        }
    }
    if matches!(name, "stop_all_request_id_replays" | AT_ONCE) {
        let mut seen = BTreeSet::new();
        for request in &observation.requests {
            if !seen
                .insert(["provider", "peer", "request_id"].map(|member| request[member].as_str()))
            {
                return Err("a repeated request_id fanned out again".into());
            }
        }
    }
    if name == QUEUED {
        let stored = observation
            .reply_sequence
            .ok_or("observation lacks the reply's commit")?;
        if observation.later_turn_starts.is_empty() {
            return Err("the queued send never started a turn".into());
        }
        if observation
            .later_turn_starts
            .iter()
            .any(|start| *start <= stored)
        {
            return Err("a queued send started a turn before the reply was stored".into());
        }
    }
    if name == TWO_COMPUTERS {
        let asked: BTreeSet<_> = observation
            .requests
            .iter()
            .filter_map(|request| Some((request["provider"].as_str()?, request["peer"].as_str())))
            .collect();
        if asked != allowed {
            return Err("a provider wasn't asked on every computer the plan names".into());
        }
    }
    if observation.stored_reply.as_ref() != Some(reply) {
        return Err("first stop-all reply was not durably stored unchanged".into());
    }
    for observed in &observation.provider_replies {
        let provider = parsed
            .providers
            .iter()
            .find(|entry| {
                observed["provider"] == entry.provider
                    && observed["peer"].as_str() == entry.peer.as_deref()
            })
            .ok_or("observed provider absent from reply")?;
        if provider.outcome != "answered"
            || provider.items.as_ref().map(|items| json!(items))
                != observed["reply"].get("items").cloned()
            || provider.more.map(|more| json!(more)) != observed["reply"].get("more").cloned()
        {
            return Err("provider items or more were not forwarded unchanged".into());
        }
    }
    Ok(())
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    if !case
        .checked_describe()
        .await?
        .declares(capabilities::STOP_ALL)
    {
        return Ok(Ending::Inapplicable(
            "runner does not declare stop_all".into(),
        ));
    }
    if case.subject.plan_sender().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no named sender fixture".into(),
        ));
    }
    let granted = name != "stop_all_interrupt_grant_required";
    let (session, sender) = crate::delivery_order::sender_session(
        case,
        name,
        ["held-for-stop-all", "after-stop-all"]
            .map(|text| ScriptedTurn::new(vec![case.mint.text(text).0]))
            .into(),
        false,
        granted,
    )
    .await?;
    let mut two_computers = Vec::new();
    if name == TWO_COMPUTERS {
        let Some(targets) = case
            .subject
            .install_stop_all_on_two_computers(&session.name)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Ok(Ending::Inapplicable(
                "adapter supplies no provider on two computers".into(),
            ));
        };
        if !matches!(targets.as_slice(), [a, b] if a.provider == b.provider && a.peer != b.peer) {
            return Err(format!(
                "install_stop_all_on_two_computers must name one provider on two computers: {targets:?}"
            ));
        }
        two_computers = targets;
    } else if !case
        .subject
        .install_stop_all(&session.name, name == "stop_all_provider_failure_isolated")
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no scripted stop-all providers".into(),
        ));
    }
    if name == NOT_ENDED
        && !case
            .subject
            .withhold_turn_end(&session.name, true)
            .await
            .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no turn end that can be withheld".into(),
        ));
    }
    case.subject
        .hold_next_model_step(&session.name)
        .await
        .map_err(|e| e.to_string())?;
    let _: SendReply = decode(
        "start",
        expect_ok(
            "start",
            call(
                &session.route,
                ops::SESSION_SEND,
                crate::send_helpers::params(
                    case,
                    &session,
                    None,
                    "start",
                    &case.mint.next("start"),
                    &Map::new(),
                ),
            )
            .await?,
        )?,
    )?;
    case.subject
        .await_model_step(&session.name)
        .await
        .map_err(|e| e.to_string())?;
    let run_id = head(&session.route)
        .await?
        .last_run_state
        .ok_or("no active run")?
        .run_id;
    let queued: Option<SendReply> = if name == QUEUED {
        Some(decode(
            "queued send",
            expect_ok(
                "queued send",
                call(
                    &session.route,
                    ops::SESSION_SEND,
                    crate::send_helpers::params(
                        case,
                        &session,
                        None,
                        "after the stop",
                        &case.mint.next("queued"),
                        &Map::new(),
                    ),
                )
                .await?,
            )?,
        )?)
    } else {
        None
    };
    let id = case.mint.next("stop-all");
    let params = serde_json::to_value(StopAllRequest::new(&id).with_run_id(&run_id)).unwrap();
    let mut released = false;
    let mut inapplicable = None;
    let stop = |spare: Duration| {
        let request = call(&sender, ops::SESSION_STOP_ALL, params.clone());
        async move {
            tokio::time::timeout(Duration::from_millis(BUDGET_MS) + spare, request)
                .await
                .map_err(|_| "stop-all exceeded its total 15 s budget".to_owned())?
        }
    };
    let observe = async || {
        case.subject
            .observe_stop_all(&session.name, &id)
            .await
            .map_err(|e| e.to_string())
    };
    let result = async {
        let answer = if name == NOT_ENDED {
            // The runner may use the whole budget before it refuses.
            let error = expect_error(
                "stop-all of a turn that doesn't end",
                stop(Duration::from_secs(5)).await?,
            )?;
            expect_code(
                "stop-all of a turn that doesn't end",
                &error,
                errors::STOP_ALL_TURN_NOT_ENDED,
            )?;
            check_not_ended(&observe().await?)?;
            case.subject
                .withhold_turn_end(&session.name, false)
                .await
                .map_err(|e| e.to_string())?;
            stop(Duration::ZERO).await?
        } else if name == AT_ONCE {
            let (one, other) =
                futures_util::future::join(stop(Duration::ZERO), stop(Duration::ZERO)).await;
            let one = expect_ok("first of two stop-alls", one?)?;
            let other = expect_ok("second of two stop-alls", other?)?;
            if one != other {
                return Err("two requests with one request_id got different replies".into());
            }
            crate::Reply::Response(one)
        } else {
            stop(Duration::ZERO).await?
        };
        if !granted {
            let error = expect_error("ungranted stop-all", answer)?;
            expect_code("ungranted stop-all", &error, errors::SCOPE_OWNER_MISMATCH)?;
            if run_result(&session.route, &run_id)
                .await?
                .run_state()
                .is_terminal()
            {
                return Err("ungranted stop-all ended the turn".into());
            }
            check(name, &observe().await?, None)?;
            expect_ok(
                "cleanup Stop",
                call(
                    &session.route,
                    ops::RUN_CANCEL,
                    serde_json::to_value(RunCancelRequest::new(&run_id)).unwrap(),
                )
                .await?,
            )?;
        } else {
            let reply = expect_ok("stop-all", answer)?;
            if run_result(&session.route, &run_id).await?.state != "cancelled" {
                return Err("stop-all did not end the turn cancelled".into());
            }
            if name == "stop_all_request_id_replays" {
                let replay = expect_ok("stop-all replay", stop(Duration::ZERO).await?)?;
                if replay != reply {
                    return Err("request_id replay changed the first reply".into());
                }
            }
            if let Some(queued) = &queued {
                case.subject
                    .release_model_step(&session.name)
                    .await
                    .map_err(|e| e.to_string())?;
                released = true;
                wait_run_end(
                    case.subject,
                    &session.route,
                    case.declared,
                    Some(&run_id),
                    queued,
                )
                .await
                .map_err(|e| format!("the queued send after stop-all: {e}"))?;
            }
            let observation = observe().await?;
            if name == QUEUED && observation.reply_sequence.is_none() {
                inapplicable = Some("adapter supplies no reply_sequence in its observation");
                return Ok(());
            }
            if name == TWO_COMPUTERS {
                if two_computers
                    .iter()
                    .any(|target| !observation.targets.contains(target))
                {
                    return Err("observed targets lack the installed provider".into());
                }
            } else if observation.frozen_providers.len() < 2
                && observation.applied_providers.len() < 2
            {
                return Err("stop-all fixture observed fewer than two providers".into());
            }
            check(name, &observation, Some(&reply))?;
        }
        Ok::<_, String>(())
    }
    .await;
    if name == NOT_ENDED {
        // Also after a failure, so that the session's turn can end.
        case.subject
            .withhold_turn_end(&session.name, false)
            .await
            .map_err(|e| e.to_string())?;
    }
    if !released {
        case.subject
            .release_model_step(&session.name)
            .await
            .map_err(|e| e.to_string())?;
    }
    result.map_err(|e| format!("{name}: {e}"))?;
    Ok(match inapplicable {
        Some(reason) => Ending::Inapplicable(reason.into()),
        None => Ending::Passed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        BeforeCommit,
        RepeatFanout,
        AbortOnFailure,
        OutsidePlan,
        Ungranted,
        StartsQueued,
        LosesQueued,
        MergesComputers,
        AsksOneComputer,
    }
    struct FakeRunner {
        fault: Fault,
    }
    impl FakeRunner {
        fn execute(&self, name: &str) -> (StopAllObservation, Option<Value>) {
            if name == "stop_all_interrupt_grant_required" && self.fault != Fault::Ungranted {
                return (StopAllObservation::default(), None);
            }
            let mut observed = StopAllObservation {
                frozen_providers: vec!["one".into()],
                applied_providers: vec!["two".into()],
                turn_end_sequence: Some(if self.fault == Fault::BeforeCommit {
                    3
                } else {
                    1
                }),
                ..Default::default()
            };
            let mut providers = vec![];
            for provider in ["one", "two"] {
                if provider == "two" {
                    if self.fault == Fault::AbortOnFailure {
                        return (observed, None);
                    }
                    providers.push(json!({"provider":provider,"outcome":"unreachable"}));
                } else {
                    observed
                        .requests
                        .push(json!({"provider":provider,"request_id":"stop-1","sequence":2}));
                    observed
                        .provider_replies
                        .push(json!({"provider":provider,"reply":{"items":[]}}));
                    providers.push(json!({"provider":provider,"outcome":"answered","items":[]}));
                }
            }
            if self.fault == Fault::OutsidePlan {
                observed
                    .requests
                    .push(json!({"provider":"outside","request_id":"stop-1","sequence":2}));
            }
            if name == TWO_COMPUTERS {
                observed.targets = ["one", "one", "two"].map(StopAllTarget::new).into();
                observed.targets[1].peer = Some("computer-b".into());
                observed
                    .requests
                    .push(json!({"provider":"two","request_id":"stop-1","sequence":2}));
                if self.fault != Fault::AsksOneComputer {
                    observed
                        .requests
                        .push(json!({"provider":"one","peer":"computer-b",
                        "request_id":"stop-1","sequence":2}));
                }
                observed
                    .provider_replies
                    .push(json!({"provider":"one","peer":"computer-b",
                    "reply":{"items":[{"kind":"command"}]}}));
                if self.fault != Fault::MergesComputers {
                    providers.push(json!({"provider":"one","peer":"computer-b",
                        "outcome":"answered","items":[{"kind":"command"}]}));
                }
            }
            observed.reply_sequence = Some(5);
            observed.later_turn_starts = match self.fault {
                Fault::StartsQueued => vec![2],
                Fault::LosesQueued => vec![],
                _ => vec![6],
            };
            let reply = json!({"providers":providers,"runner":{"items":[]}});
            observed.stored_reply = Some(reply.clone());
            if matches!(name, "stop_all_request_id_replays" | AT_ONCE)
                && self.fault == Fault::RepeatFanout
            {
                observed
                    .requests
                    .push(json!({"provider":"one","request_id":"stop-1","sequence":4}));
            }
            (observed, Some(reply))
        }
    }
    #[test]
    fn stop_all_faulty_runners_fail_each_named_case() {
        for (name, fault) in [
            ("stop_all_after_durable_turn_end", Fault::BeforeCommit),
            ("stop_all_request_id_replays", Fault::RepeatFanout),
            ("stop_all_provider_failure_isolated", Fault::AbortOnFailure),
            ("stop_all_plan_union_only", Fault::OutsidePlan),
            ("stop_all_interrupt_grant_required", Fault::Ungranted),
            (QUEUED, Fault::StartsQueued),
            (QUEUED, Fault::LosesQueued),
            (NOT_ENDED, Fault::BeforeCommit),
            (AT_ONCE, Fault::RepeatFanout),
            (TWO_COMPUTERS, Fault::MergesComputers),
            (TWO_COMPUTERS, Fault::AsksOneComputer),
        ] {
            let (observed, reply) = FakeRunner { fault: Fault::None }.execute(name);
            check(name, &observed, reply.as_ref()).unwrap();
            let (observed, reply) = FakeRunner { fault }.execute(name);
            let failure = check(name, &observed, reply.as_ref())
                .map_err(|error| format!("{name}: {error}"))
                .unwrap_err();
            assert!(failure.starts_with(name), "{failure}");
        }
    }

    #[test]
    fn stop_all_refused_turn_leaves_nothing_behind() {
        let refused = StopAllObservation {
            frozen_providers: vec!["one".into()],
            ..Default::default()
        };
        check_not_ended(&refused).unwrap();
        for (faulty, why) in [
            (
                StopAllObservation {
                    requests: vec![json!({"provider":"one","request_id":"stop-1","sequence":1})],
                    ..refused.clone()
                },
                "a provider was asked",
            ),
            (
                StopAllObservation {
                    stored_reply: Some(json!({})),
                    ..refused.clone()
                },
                "left a stored reply",
            ),
            (
                StopAllObservation {
                    turn_end_sequence: Some(1),
                    ..refused
                },
                "the fixture let",
            ),
        ] {
            assert!(check_not_ended(&faulty).unwrap_err().contains(why));
        }
    }
}
