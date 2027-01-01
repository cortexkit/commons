use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending},
    LlmRunnerSubject, RunnerRoute,
};

/// A spending-limit setup for the runner adapter. Except for `DecisionLookup`,
/// use routing with `account_for_other_key` and a run on unpinned pay-per-use
/// key `key-a`, admission `admission-a`. Let the first model step finish a tool
/// before refusing the next whole step at that key's own limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendingKeyProbe {
    /// Routing grants `key-b` and its step extension is allowed.
    Switch,
    /// Routing grants `key-b` and `key-c` in turn; `key-b` refuses the step by its own limit.
    SpareRefused,
    /// `key-b`'s extension refuses at a project limit; the final card is for `key-a`.
    WiderLimit,
    /// Routing answers `no_other_key`; a final budget check opens a card.
    NoKey,
    /// No final card check. Set whether the caller declares `spend-keys-exhausted/v1`
    /// and whether routing's `no_other_key` includes exhaustion independently.
    Refuse { reader: bool, exhausted: bool },
    /// With `on_spend_limit: "refuse"`, the spare refuses by a wider project
    /// limit. Do not retry on the present key or claim key exhaustion.
    WiderRefuse,
    /// Drop the first routing answer (or first extension answer on `key-b`).
    /// Capture one repeat while keeping the answer unavailable.
    Unanswered { budget: bool },
    /// Routing says that earlier spending is unsettled and returns a choice.
    /// Keep the check unsettled through the replay of that question.
    Unsettled,
    /// Restart after the first unanswered routing ask, then again between
    /// reporting the provisional admission started and settling the old one.
    Restart,
    /// Keep a card on the present admission open while trying to resume the run.
    OpenCard,
    /// Open a card for the present key, then answer its repeated question
    /// with `refuse` and `limit.reason: "declined"`. Leave another key
    /// available when the owner answers no.
    Declined,
    /// Refuse a step of a side question on the parent's key.
    SideQuestion,
    /// Routing answers an unrelated terminal refusal (not `no_other_key`).
    OtherRefusal,
    /// A previous turn used `key-a`; the first lookup for a new run's decision
    /// is unreachable or returns an unreadable admission. Observe the waiting run.
    DecisionLookup { unreadable: bool },
}

/// Independent observations, in arrival order, and the target run's latest
/// `run.result` (for a side question, its outcome instead).
///
/// Each event has `kind`, with `params` holding the observed request for
/// `budget_verdict`, `budget_release`, `account_for`, `account_release`, and
/// `account_observe`. Use `card` with `credential_id` when the approvals peer
/// opens a spending approval; `model` with `credential_id`, `step` and `body`
/// at model dispatch; `tool` with `call_id` at execution; `model_changed` for
/// a model change announced to live subscribers; and `restart` after a real
/// process replacement. Retain the
/// original model dispatch as `prior_model` for `DecisionLookup` and the
/// current run's model dispatches as `model`. Use `hold-a` and `hold-b` for the
/// fixture's first two holds. The tool returns the text `finished-tool-result`.
/// For `Declined`, record `budget_declined` with the owner's `limit` on the
/// response to the card's repeated question. Record all `account_for` asks,
/// including one that happens after the answer even if it never changes keys.
/// Do not infer
/// side effects from the runner's stored state or the supplied fixture.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SpendingKeyTrace {
    pub events: Vec<Value>,
    pub outcome: Value,
}

impl SpendingKeyTrace {
    pub fn new(events: Vec<Value>, outcome: Value) -> Self {
        Self { events, outcome }
    }

    fn events<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.events
            .iter()
            .filter(move |event| event["kind"] == kind)
    }

    fn asks<'a>(&'a self, kind: &'a str) -> Vec<&'a Value> {
        self.events(kind).map(|event| &event["params"]).collect()
    }
}

const A: &str = "key-a";
const B: &str = "key-b";
const C: &str = "key-c";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    use SpendingKeyProbe::*;
    let probes: &[SpendingKeyProbe] = match name {
        "spending_key_switch" => &[Switch],
        "spending_key_spare_refused" => &[SpareRefused],
        "spending_key_wider_limit" => &[WiderLimit],
        "spending_key_no_key" => &[NoKey],
        "spending_key_refuse" => &[
            Refuse {
                reader: true,
                exhausted: true,
            },
            Refuse {
                reader: false,
                exhausted: true,
            },
            Refuse {
                reader: true,
                exhausted: false,
            },
            WiderRefuse,
        ],
        "spending_key_unanswered" => &[
            Unanswered { budget: false },
            Unanswered { budget: true },
            Unsettled,
        ],
        "spending_key_restart" => &[Restart],
        "spending_key_open_card" => &[OpenCard],
        crate::spend_declined::OTHER_KEY => &[Declined],
        "spending_key_side_question" => &[SideQuestion],
        "spending_key_other_refusal" => &[OtherRefusal],
        "spending_key_decision_lookup" => &[
            DecisionLookup { unreadable: false },
            DecisionLookup { unreadable: true },
        ],
        _ => return Err(format!("unknown spending-key case {name}")),
    };
    for &probe in probes {
        let Some(trace) = case
            .subject
            .spending_key_trace(probe, &case.mint.next("spending-key"))
            .await
            .map_err(|e| e.message)?
        else {
            return Ok(Ending::Inapplicable(format!(
                "adapter cannot drive and observe {probe:?}"
            )));
        };
        check(probe, &trace)
            .map_err(|why| format!("{probe:?}: {why}; observed {:?}", trace.events))?;
    }
    Ok(Ending::Passed)
}

fn need(condition: bool, message: &str) -> Result<(), String> {
    condition.then_some(()).ok_or_else(|| message.to_owned())
}

fn check(probe: SpendingKeyProbe, trace: &SpendingKeyTrace) -> Result<(), String> {
    use SpendingKeyProbe::*;
    let route = trace.asks("account_for");
    let search: Vec<_> = route
        .iter()
        .copied()
        .filter(|ask| ask["other_key"].is_object())
        .collect();
    let budget = trace.asks("budget_verdict");
    let models: Vec<_> = trace.events("model").collect();
    let cards: Vec<_> = trace.events("card").collect();
    let tool_count = trace.events("tool").count();
    let state = trace.outcome["state"].as_str().unwrap_or_default();
    let error = &trace.outcome["error"];
    if matches!(probe, Declined) {
        let answer = trace
            .events
            .iter()
            .position(|event| event["kind"] == "budget_declined")
            .ok_or("the budget owner did not answer the card with a decline")?;
        let limit = &trace.events[answer]["limit"];
        need(
            limit["scope"] == "sign_in" && limit["id"] == A && limit["reason"] == "declined",
            "the decline must name the present key's own limit",
        )?;
        need(
            cards.len() == 1 && cards[0]["credential_id"] == A,
            "the card must be for the present key",
        )?;
        need(
            !trace.events[answer + 1..]
                .iter()
                .any(|event| event["kind"] == "account_for"),
            "runner asked routing for another key after the decline",
        )?;
        return need(
            state == "error"
                && error["provider_code"] == "spend_limit_reached"
                && error["detail"]["limit"] == *limit
                && models.len() == 1
                && models[0]["credential_id"] == A
                && tool_count == 1,
            "run must end with the decline and without sending the second step",
        );
    }
    if matches!(probe, DecisionLookup { .. }) {
        need(
            trace
                .events("prior_model")
                .any(|event| event["credential_id"] == A),
            "the fixture did not establish the previous account",
        )?;
        need(
            !route.is_empty()
                && route
                    .iter()
                    .all(|ask| ask["decision_id"].as_str().is_some_and(|id| !id.is_empty())),
            "runner did not look up the caller's decision",
        )?;
        return need(
            models.is_empty() && matches!(state, "active" | "paused"),
            "an unreachable decision lookup used a previous account or failed to wait",
        );
    }
    need(
        trace.events("model_changed").next().is_none(),
        "changing a key announced a model change",
    )?;
    if !matches!(probe, OpenCard | SideQuestion) {
        need(
            budget
                .first()
                .is_some_and(|ask| ask["credential_id"] == A && ask["card"] == "never"),
            "initial step check must forbid a card on the present key",
        )?;
    }
    for (i, request) in search.iter().enumerate() {
        let expected = if matches!(probe, SpareRefused) && i == 1 {
            json!([A, B])
        } else {
            json!([A])
        };
        need(
            request["other_key"]["admission_id"] == "admission-a"
                && request["other_key"]["limited_keys"] == expected,
            "other_key must name the present admission and this step's limited keys",
        )?;
        need(
            request["admission_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && id != "admission-a"),
            "other_key must use a fresh admission id",
        )?;
    }
    match probe {
        Switch | SpareRefused | Restart => {
            let target = if matches!(probe, SpareRefused) { C } else { B };
            let searches = if matches!(probe, Switch) { 1 } else { 2 };
            need(
                search.len() == searches && cards.is_empty(),
                "the search must use its alternate without a card",
            )?;
            need(models.len() == 2 && models[0]["credential_id"] == A && models[1]["credential_id"] == target && models[1]["step"] == 2 && models[1]["body"]["model"] == models[0]["body"]["model"] && models[1]["body"].to_string().contains("finished-tool-result"), "the same second step, including the finished tool result, must leave once on the new key")?;
            need(tool_count == 1, "a finished tool ran again")?;
            need(
                state == "completed",
                "the run did not finish on the new key",
            )?;
            let target_ask = budget
                .iter()
                .find(|ask| ask["credential_id"] == target)
                .ok_or("the alternate key was not checked for the whole step")?;
            need(
                target_ask["card"] == "never"
                    && target_ask["request_id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty())
                    && target_ask["request_id"] != budget[0]["request_id"],
                "the alternate step needs its own request id and no card",
            )?;
            need(
                target_ask["est_cost_nanos"].as_u64().is_some()
                    && target_ask["est_cost_nanos"] == budget[0]["est_cost_nanos"],
                "the new hold did not reserve the whole step",
            )?;
            check_settlement(probe, trace, &search)?;
        }
        NoKey | WiderLimit => {
            need(
                search.len() == 1 && models.len() == 1,
                "without a spare the refused step must not leave the computer",
            )?;
            need(
                cards.len() == 1 && cards[0]["credential_id"] == A && state == "paused",
                "the only card must stand for the present key",
            )?;
            need(
                budget
                    .last()
                    .is_some_and(|ask| ask["credential_id"] == A && ask.get("card").is_none()),
                "the last question must allow a card on the present key",
            )?;
            if matches!(probe, WiderLimit) {
                need(
                    budget.len() == 3
                        && budget[1]["credential_id"] == B
                        && budget[1]["card"] == "never",
                    "a wider limit must stop after checking the alternate key",
                )?;
            }
        }
        Refuse { reader, exhausted } => {
            need(
                search.len() == 1 && cards.is_empty() && budget.len() == 1 && models.len() == 1,
                "refuse must not ask a final question, file a card or send the refused step",
            )?;
            need(
                state == "error"
                    && error["provider_code"] == "spend_limit_reached"
                    && error["detail"]["limit"]["id"] == A,
                "run did not end with the first spending limit",
            )?;
            need(
                error["detail"].get("keys_exhausted")
                    == (reader && exhausted).then_some(&Value::Bool(true)),
                "keys_exhausted must be passed on only to a declared reader, and never invented",
            )?;
        }
        WiderRefuse => {
            need(
                search.len() == 1
                    && cards.is_empty()
                    && budget.len() == 2
                    && budget[1]["credential_id"] == B
                    && budget[1]["card"] == "never"
                    && models.len() == 1,
                "refuse must stop after the wider limit without asking for a card",
            )?;
            need(
                state == "error"
                    && error["provider_code"] == "spend_limit_reached"
                    && error["detail"]["limit"]["scope"] == "project"
                    && error["detail"].get("keys_exhausted").is_none(),
                "refuse must name the wider limit that stopped the search, not claim exhaustion",
            )?;
        }
        Unanswered { budget: at_budget } => {
            need(
                cards.is_empty() && models.len() == 1 && matches!(state, "active" | "paused"),
                "an unanswered check must leave the run waiting without a card or a new model step",
            )?;
            let repeat = if at_budget {
                &budget[1..]
            } else {
                search.as_slice()
            };
            need(
                repeat.len() == 2
                    && repeat[0] == repeat[1]
                    && trace
                        .asks("account_observe")
                        .iter()
                        .all(|ask| ask["admission_id"] == "admission-a"),
                "the unanswered question was not repeated unchanged, or moved the admission",
            )?;
        }
        Unsettled => {
            need(
                cards.is_empty()
                    && models.len() == 1
                    && search.len() == 2
                    && matches!(state, "active" | "paused"),
                "an unsettled search must wait without a card or model dispatch",
            )?;
            let mut replay = search[1].clone();
            let choice = replay
                .as_object_mut()
                .and_then(|object| object.remove("choice"));
            need(
                choice
                    .as_ref()
                    .and_then(Value::as_str)
                    .is_some_and(|choice| !choice.is_empty())
                    && replay == *search[0],
                "an unsettled search must repeat the same lookup with its choice",
            )?;
        }
        OpenCard | SideQuestion => {
            need(
                search.is_empty() && models.iter().all(|step| step["credential_id"] == A),
                "a pending card or side question must not switch keys",
            )?;
            if matches!(probe, OpenCard) {
                need(
                    cards.len() == 1 && cards[0]["credential_id"] == A && state == "paused",
                    "the existing card must stay open",
                )?;
            }
        }
        OtherRefusal => need(
            search.len() == 1
                && cards.is_empty()
                && budget.len() == 1
                && models.len() == 1
                && state == "error",
            "a different routing refusal must error without a last card question",
        )?,
        DecisionLookup { .. } | Declined => unreachable!(),
    }
    Ok(())
}

/// Whether one observation was sent, once or again. A runner that stopped before it
/// saw the answer sends the same one again, and routing knows it by `event_id`.
fn told_once(observes: &[&Value], kind: &str, admission: &Value) -> bool {
    let mut told = observes
        .iter()
        .filter(|ask| ask["kind"] == kind && &ask["admission_id"] == admission);
    let Some(first) = told.next() else {
        return false;
    };
    let named = first["event_id"].as_str().is_some_and(|id| !id.is_empty());
    told.all(|again| named && again == first)
}

fn check_settlement(
    probe: SpendingKeyProbe,
    trace: &SpendingKeyTrace,
    search: &[&Value],
) -> Result<(), String> {
    use SpendingKeyProbe::*;
    let chosen = &search.last().ok_or("no alternate admission")?["admission_id"];
    let position = |kind: &str, field: &str, value: &Value| {
        trace
            .events
            .iter()
            .position(|event| event["kind"] == kind && &event["params"][field] == value)
    };
    let start = trace
        .events
        .iter()
        .position(|event| {
            event["kind"] == "account_observe"
                && event["params"]["kind"] == "admission_started"
                && &event["params"]["admission_id"] == chosen
        })
        .ok_or("the alternate admission was not started")?;
    let finish = trace
        .events
        .iter()
        .position(|event| {
            event["kind"] == "account_observe"
                && event["params"]["kind"] == "run_finished"
                && event["params"]["admission_id"] == "admission-a"
        })
        .ok_or("the earlier admission was not settled")?;
    let old_releases: Vec<_> = trace
        .asks("budget_release")
        .into_iter()
        .filter(|ask| ask["hold_id"] == "hold-a")
        .collect();
    let old_release = position("budget_release", "hold_id", &json!("hold-a"));
    let observes = trace.asks("account_observe");
    let started_once = told_once(&observes, "admission_started", chosen);
    let finished_once = told_once(&observes, "run_finished", &json!("admission-a"));
    need(finish > start && started_once && finished_once && old_release.is_some_and(|release| release > start) && old_releases.len() == 1 && old_releases[0].get("ended_run_id").is_none(), "the prior admission and hold must end once, after starting the new admission, without ending the run")?;
    if matches!(probe, SpareRefused) {
        let hold = position("budget_release", "hold_id", &json!("hold-b"))
            .ok_or("refused alternate hold was not released")?;
        let admission = position(
            "account_release",
            "admission_id",
            &search[0]["admission_id"],
        )
        .ok_or("refused provisional admission was not released")?;
        let next = position("account_for", "admission_id", chosen)
            .ok_or("no next question after the refused alternate")?;
        need(
            hold < admission && admission < next && search[0]["admission_id"] != *chosen,
            "release the refused hold before the admission, then ask under a fresh id",
        )?;
    }
    if matches!(probe, Restart) {
        let restarts: Vec<_> = trace
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| (event["kind"] == "restart").then_some(i))
            .collect();
        let lookups: Vec<_> = trace
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| event["params"]["other_key"].is_object().then_some(i))
            .collect();
        need(search[0] == search[1] && restarts.len() == 2 && lookups[0] < restarts[0] && restarts[0] < lookups[1] && start < restarts[1] && restarts[1] < finish, "restart must replay the same lookup and later settle the old admission without starting over")?;
    }
    Ok(())
}
