//! Isolated question-answering branches of the head's newest served request,
//! including its finished no-tool-call answer when present. The prepared base
//! stays fixed when the head advances.
//!
//! These wire types and admission helpers do not implement branch storage,
//! model execution or recovery. Runners implement those rules in CONTRACT.md §9.20.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{capabilities, session_change, usage::RunUsage};

/// Fixed branch-only result for a tool the quick question cannot use.
pub const TOOL_UNAVAILABLE: &str = "This tool isn't available on a quick question.";
/// Appended after the cached base when the ask reaches its request cap.
pub const ANSWER_NOW: &str = "Answer now from what you have; no more tools.";
pub const MAX_MODEL_REQUESTS: usize = 8;

/// Placement declared per model provider in `role.describe.fork_tools`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FramingPlacement {
    /// A system or developer message immediately before the question.
    System,
    /// Framing, a blank line, and the question in one user message.
    Prefix,
}

fn present_tools<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(deserializer).map(Some)
}

fn present_framing<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

pub const PLAN_FORK_CALLERS: &str = "fork_callers";
pub const PLAN_FORK_CALLERS_FIELD: &str = "plan.fork_callers";

/// Why routing could not supply a fork's frozen account, credential or tier.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ForkAccountHeldDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<f64>,
}

impl ForkAccountHeldDetail {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_routing_code(mut self, code: impl Into<String>) -> Self {
        self.routing_code = Some(code.into());
        self
    }

    pub fn with_mismatch(mut self, mismatch: impl Into<String>) -> Self {
        self.mismatch = Some(mismatch.into());
        self
    }

    /// Carry the routing hold duration in both wire spellings, as on
    /// `session.send`. A provider's own reset is not a routing hold.
    pub fn with_retry_after_s(mut self, seconds: u64) -> Self {
        self.retry_after_s = Some(seconds);
        self.retry_after_secs = Some(seconds as f64);
        self
    }
}

/// Strict, empty `session.fork_prepare` request on the management route's session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ForkPrepareRequest {}

impl ForkPrepareRequest {
    pub fn new() -> Self {
        Self::default()
    }
}

/// The prepared fork's runner-wide unique, never-reused identity.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ForkPrepareReply {
    pub fork_id: String,
}

impl ForkPrepareReply {
    pub fn new(fork_id: impl Into<String>) -> Self {
        Self {
            fork_id: fork_id.into(),
        }
    }
}

/// Closed effort hint values, ordered from least to most reasoning effort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForkEffort {
    Low,
    Medium,
    High,
}

fn present_effort<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ForkEffort>, D::Error> {
    ForkEffort::deserialize(deserializer).map(Some)
}

/// Strict `session.fork_ask` request. Validate bounds with [`Self::check`]
/// and capability support with [`Self::check_effort`] and [`Self::check_tools`]
/// before looking up a fork or making a model call.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ForkAskRequest {
    pub fork_id: String,
    pub ask_id: String,
    pub question: String,
    /// Send only to runners declaring `fork_effort`. Never raises head effort.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_effort"
    )]
    pub effort: Option<ForkEffort>,
    /// Presence selects read-only tool use; absence keeps the no-tools behavior.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_tools"
    )]
    pub allowed_tools: Option<Vec<String>>,
    /// Framing always follows the frozen head bytes, never changes them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_framing"
    )]
    pub framing: Option<String>,
}

impl ForkAskRequest {
    pub fn new(
        fork_id: impl Into<String>,
        ask_id: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            fork_id: fork_id.into(),
            ask_id: ask_id.into(),
            question: question.into(),
            effort: None,
            allowed_tools: None,
            framing: None,
        }
    }

    /// The field an `invalid_params` refusal must name. The ask id counts
    /// Unicode scalar values; framing counts UTF-8 bytes. Whitespace is a
    /// non-empty question, not a missing one.
    pub fn check(&self) -> Result<(), &'static str> {
        if !(1..=256).contains(&self.ask_id.chars().count()) {
            return Err("ask_id");
        }
        if self.question.is_empty() {
            return Err("question");
        }
        if let Some(tools) = &self.allowed_tools {
            let mut names = std::collections::BTreeSet::new();
            if tools.len() > 32
                || tools
                    .iter()
                    .any(|name| name.is_empty() || !names.insert(name))
            {
                return Err("allowed_tools");
            }
        }
        if self
            .framing
            .as_ref()
            .is_some_and(|text| text.is_empty() || text.len() > 4096)
        {
            return Err("framing");
        }
        Ok(())
    }

    /// Refuse a hint as an unknown member when `fork_effort` is undeclared.
    /// Return `invalid_params` naming the returned field before any model call.
    pub fn check_effort<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        if self.effort.is_some()
            && !declared
                .iter()
                .any(|group| group.as_ref() == capabilities::FORK_EFFORT)
        {
            return Err("effort");
        }
        Ok(())
    }

    /// Refuse new members as unknown before lookup when `fork_tools` is absent.
    pub fn check_tools<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        if !declared
            .iter()
            .any(|group| group.as_ref() == capabilities::FORK_TOOLS)
        {
            if self.allowed_tools.is_some() {
                return Err("allowed_tools");
            }
            if self.framing.is_some() {
                return Err("framing");
            }
        }
        Ok(())
    }

    /// Ask identity excludes the lookup ids but includes presence of each option.
    pub fn same_question(&self, other: &Self) -> bool {
        self.question == other.question
            && self.effort == other.effort
            && self.allowed_tools == other.allowed_tools
            && self.framing == other.framing
    }

    /// The list never substitutes for the provider's frozen read-only promise.
    pub fn permits_tool(&self, name: &str, read_only: bool) -> bool {
        self.permits_tool_on_route(name, read_only, false)
    }

    /// A quick question only calls the item's own provider. A supplied routing
    /// argument is refused even when the default provider marks the tool safe:
    /// the runner does not know the target's read-only promise.
    pub fn permits_tool_on_route(
        &self,
        name: &str,
        read_only: bool,
        routing_argument_present: bool,
    ) -> bool {
        !routing_argument_present
            && read_only
            && self
                .allowed_tools
                .as_ref()
                .is_some_and(|names| names.iter().any(|n| n == name))
    }

    /// Append these messages after the frozen base. `System` also permits a
    /// runner to use the provider's developer-message spelling.
    pub fn question_messages(&self, placement: FramingPlacement) -> Vec<Value> {
        match (&self.framing, placement) {
            (Some(framing), FramingPlacement::System) => vec![
                serde_json::json!({"role":"system", "content":framing}),
                serde_json::json!({"role":"user", "content":self.question}),
            ],
            (Some(framing), FramingPlacement::Prefix) => vec![serde_json::json!({
                "role":"user", "content":format!("{framing}\n\n{}", self.question)
            })],
            (None, _) => vec![serde_json::json!({"role":"user", "content":self.question})],
        }
    }
}

/// Open fork finish value, preserving later spellings verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum ForkFinish {
    EndTurn,
    MaxTokens,
    ToolCallRefused,
    ModelError,
    StepLimit,
    Unknown(String),
}

impl ForkFinish {
    pub fn parse(value: &str) -> Self {
        match value {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "tool_call_refused" => Self::ToolCallRefused,
            "model_error" => Self::ModelError,
            "step_limit" => Self::StepLimit,
            value => Self::Unknown(value.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::EndTurn => "end_turn",
            Self::MaxTokens => "max_tokens",
            Self::ToolCallRefused => "tool_call_refused",
            Self::ModelError => "model_error",
            Self::StepLimit => "step_limit",
            Self::Unknown(value) => value,
        }
    }
}

impl From<String> for ForkFinish {
    fn from(value: String) -> Self {
        Self::parse(&value)
    }
}

impl From<ForkFinish> for String {
    fn from(value: ForkFinish) -> Self {
        value.as_str().to_owned()
    }
}

/// A stored ask answer. Replays return all members unchanged, including
/// usage incurred by a tool refusal or a model failure.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ForkAskReply {
    pub answer: String,
    pub finish: ForkFinish,
    pub usage: RunUsage,
    /// Present only when the hint changed this ask's request effort.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_effort"
    )]
    pub effort_applied: Option<ForkEffort>,
    /// Why a `model_error` answer has no text. Read it with [`Self::why`],
    /// because it means nothing beside another `finish`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ForkAskError>,
}

impl ForkAskReply {
    pub fn new(answer: impl Into<String>, finish: ForkFinish, usage: RunUsage) -> Self {
        Self {
            answer: answer.into(),
            finish,
            usage,
            effort_applied: None,
            error: None,
        }
    }

    /// The answer of an ask whose model call failed or couldn't go out, with
    /// what its earlier calls used.
    pub fn failed(usage: RunUsage, error: ForkAskError) -> Self {
        Self {
            error: Some(error),
            ..Self::new("", ForkFinish::ModelError, usage)
        }
    }

    /// Why the model gave no answer, if the runner says so.
    pub fn why(&self) -> Option<&ForkAskError> {
        self.error
            .as_ref()
            .filter(|_| self.finish == ForkFinish::ModelError)
    }
}

/// The error beside `finish: "model_error"`: a code of the runner contract and
/// the detail that the contract gives it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ForkAskError {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl ForkAskError {
    pub fn new(code: impl Into<String>, detail: Option<Value>) -> Self {
        Self {
            code: code.into(),
            detail,
        }
    }
}

/// Strict `session.fork_end` request, scoped to the preparing principal.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ForkEndRequest {
    pub fork_id: String,
}

impl ForkEndRequest {
    pub fn new(fork_id: impl Into<String>) -> Self {
        Self {
            fork_id: fork_id.into(),
        }
    }
}

/// Idempotent end acknowledgement. Producers always set `ended` to true.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ForkEndReply {
    pub fork_id: String,
    pub ended: bool,
}

impl ForkEndReply {
    pub fn new(fork_id: impl Into<String>) -> Self {
        Self {
            fork_id: fork_id.into(),
            ended: true,
        }
    }
}

/// Decode the optional admission list. Absence and an empty list both admit
/// nobody; null, non-strings, empty principals and exact duplicates are invalid.
pub fn plan_callers(plan: &Map<String, Value>) -> Result<Vec<String>, &'static str> {
    let Some(raw) = plan.get(PLAN_FORK_CALLERS) else {
        return Ok(Vec::new());
    };
    let callers: Vec<String> =
        serde_json::from_value(raw.clone()).map_err(|_| PLAN_FORK_CALLERS_FIELD)?;
    let mut seen = std::collections::BTreeSet::new();
    if callers
        .iter()
        .any(|caller| caller.is_empty() || !seen.insert(caller))
    {
        return Err(PLAN_FORK_CALLERS_FIELD);
    }
    Ok(callers)
}

/// Admission and refresh validation. An error means `invalid_params` naming
/// `plan.fork_callers`, before any writes. Without the group, leave the member
/// uninterpreted and verbatim, even when its shape would otherwise be invalid.
pub fn check_plan<S: AsRef<str>>(
    plan: &Map<String, Value>,
    declared: &[S],
) -> Result<(), &'static str> {
    if declared
        .iter()
        .any(|group| group.as_ref() == capabilities::FORK_ANSWER)
    {
        plan_callers(plan).map(|_| ())
    } else {
        Ok(())
    }
}

/// Prepare admission from the route's attested principal and the most recently
/// accepted policy. Call only for a runner declaring `fork_answer`. No implicit
/// owner grant applies; false is `scope_owner_mismatch`. Ask/end additionally
/// require a principal-bound, unrevoked fork, which the runner must track.
pub fn admit_prepare(
    effective: &Map<String, Value>,
    pending: Option<&Map<String, Value>>,
    caller: &str,
) -> Result<bool, &'static str> {
    let plan = session_change::admission_plan(effective, pending);
    Ok(plan_callers(plan)?
        .iter()
        .any(|principal| principal == caller))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        send::SendRequest,
        session_change::{RefreshRequest, RelaunchRefreshRequest},
        vectors,
    };
    use serde_json::json;

    #[test]
    fn fork_answer_wire_vectors_and_constructors() {
        let file = vectors::load("fork-answer.json");
        assert_eq!(
            vectors::round_trip::<ForkPrepareRequest>("prepare", &file["prepare"]["request"]),
            ForkPrepareRequest::new()
        );
        assert_eq!(
            vectors::round_trip::<ForkPrepareReply>("prepared", &file["prepare"]["reply"]),
            ForkPrepareReply::new("fork-1")
        );
        let ask: ForkAskRequest = vectors::round_trip("ask", &file["ask"]["request"]);
        assert_eq!(ask, ForkAskRequest::new("fork-1", "ask-1", "What changed?"));
        assert_eq!(ask.check(), Ok(()));
        let reply: ForkAskReply = vectors::round_trip("answer", &file["ask"]["reply"]);
        assert_eq!(reply.usage.cached_input_tokens, Some(110));
        assert_eq!(
            reply,
            ForkAskReply::new(
                "The title changed.",
                ForkFinish::EndTurn,
                reply.usage.clone()
            )
        );
        assert_eq!(
            vectors::round_trip::<ForkEndRequest>("end", &file["end"]["request"]),
            ForkEndRequest::new("fork-1")
        );
        assert_eq!(
            vectors::round_trip::<ForkEndReply>("ended", &file["end"]["reply"]),
            ForkEndReply::new("fork-1")
        );
        let [silent, limit] = &file["failed_asks"].as_array().unwrap()[..] else {
            panic!("two failed asks");
        };
        let silent: ForkAskReply = vectors::round_trip("failed ask", silent);
        assert_eq!(silent.why(), None);
        let limit: ForkAskReply = vectors::round_trip("ask at a limit", limit);
        let why = limit.why().unwrap();
        assert_eq!(why.code, crate::errors::SPEND_LIMIT_REACHED);
        assert!(why.detail.as_ref().unwrap()["limit"].is_object());
        assert_eq!(limit, ForkAskReply::failed(silent.usage, why.clone()));
        let answered: ForkAskReply =
            vectors::round_trip("answered ask", &file["error_beside_another_finish"]);
        assert_eq!(answered.why(), None, "it means nothing beside end_turn");
        for value in file["finishes"].as_array().unwrap() {
            let finish: ForkFinish = vectors::round_trip("finish", value);
            assert_eq!(finish.as_str(), value.as_str().unwrap());
        }
        assert_eq!(
            ForkFinish::parse("future-finish"),
            ForkFinish::Unknown("future-finish".into())
        );
        for finish in [
            ForkFinish::MaxTokens,
            ForkFinish::ToolCallRefused,
            ForkFinish::ModelError,
        ] {
            assert_eq!(ForkFinish::parse(finish.as_str()), finish);
        }
    }

    #[test]
    fn fork_effort_wire_values_are_closed_and_absence_preserves_bytes() {
        let file = vectors::load("fork-answer.json");
        for (case, effort) in file["effort_asks"].as_array().unwrap().iter().zip([
            ForkEffort::Low,
            ForkEffort::Medium,
            ForkEffort::High,
        ]) {
            let ask: ForkAskRequest = vectors::round_trip("effort request", &case["request"]);
            assert_eq!(ask.effort, Some(effort));
            assert_eq!(ask.check(), Ok(()));
            assert_eq!(ask.check_effort(&[capabilities::FORK_EFFORT]), Ok(()));
            assert_eq!(ask.check_effort::<&str>(&[]), Err("effort"));
            let _: ForkAskReply = vectors::round_trip("effort reply", &case["reply"]);
        }
        for value in file["invalid_efforts"].as_array().unwrap() {
            let mut request = file["ask"]["request"].clone();
            request["effort"] = value.clone();
            assert!(serde_json::from_value::<ForkAskRequest>(request).is_err());
            let mut reply = file["ask"]["reply"].clone();
            reply["effort_applied"] = value.clone();
            assert!(serde_json::from_value::<ForkAskReply>(reply).is_err());
        }
        assert_eq!(
            serde_json::to_string(&ForkAskRequest::new("f", "a", "q")).unwrap(),
            r#"{"fork_id":"f","ask_id":"a","question":"q"}"#
        );
        assert_eq!(
            ForkAskRequest::new("f", "a", "q").check_effort::<&str>(&[]),
            Ok(())
        );
        assert_eq!(
            serde_json::to_string(&ForkAskReply::new(
                "a",
                ForkFinish::EndTurn,
                RunUsage::default()
            ))
            .unwrap(),
            r#"{"answer":"a","finish":"end_turn","usage":{"steps":0,"unreported_steps":0,"by_model":[]}}"#
        );
        let mut reply = file["ask"]["reply"].clone();
        reply["effort_applied"] = json!("high");
        assert_eq!(
            serde_json::from_value::<ForkAskReply>(reply)
                .unwrap()
                .effort_applied,
            Some(ForkEffort::High)
        );
    }

    #[test]
    fn fork_answer_requests_are_strict_and_bounds_count_scalars() {
        assert!(
            serde_json::from_value::<ForkPrepareRequest>(json!({"session_id":"other"})).is_err()
        );
        assert!(serde_json::from_value::<ForkAskRequest>(
            json!({"fork_id":"f", "ask_id":"a", "question":"q", "future":true})
        )
        .is_err());
        assert!(
            serde_json::from_value::<ForkEndRequest>(json!({"fork_id":"f", "future":true}))
                .is_err()
        );
        let file = vectors::load("fork-answer.json");
        for case in file["refused_asks"].as_array().unwrap() {
            let ask: ForkAskRequest = serde_json::from_value(case["request"].clone()).unwrap();
            assert_eq!(ask.check(), Err(case["field"].as_str().unwrap()));
        }
        assert_eq!(
            ForkAskRequest::new("f", "🦀".repeat(256), " ").check(),
            Ok(())
        );
        assert_eq!(
            ForkAskRequest::new("f", "🦀".repeat(257), "q").check(),
            Err("ask_id")
        );
    }

    #[test]
    fn fork_answer_plan_validation_at_admission_and_refresh() {
        let file = vectors::load("fork-answer.json");
        for case in file["plans"].as_array().unwrap() {
            let plan = case["plan"].as_object().unwrap();
            assert_eq!(
                serde_json::to_value(plan_callers(plan).unwrap()).unwrap(),
                case["callers"]
            );
            assert_eq!(check_plan(plan, &[capabilities::FORK_ANSWER]), Ok(()));
        }
        for value in file["invalid_plans"].as_array().unwrap() {
            let plan = value.as_object().unwrap().clone();
            let original = plan.clone();
            assert_eq!(
                check_plan(&plan, &[capabilities::FORK_ANSWER]),
                Err(PLAN_FORK_CALLERS_FIELD)
            );
            assert_eq!(check_plan::<&str>(&plan, &[]), Ok(()));
            assert_eq!(plan, original);
            let send: SendRequest =
                serde_json::from_value(json!({"prompt":"p", "send_id":"s", "plan":plan})).unwrap();
            assert_eq!(
                send.check_plan(&[capabilities::PLANS, capabilities::FORK_ANSWER]),
                Err(PLAN_FORK_CALLERS_FIELD)
            );
            assert_eq!(send.check_plan(&[capabilities::PLANS]), Ok(()));
            let refresh = RefreshRequest::new(plan.clone(), "next_run", 1);
            let relaunch = RelaunchRefreshRequest::from(refresh.clone());
            let adopt = crate::adopt::AdoptRequest::new("adopt-1", plan.clone());
            assert_eq!(
                adopt.check_fork_callers(&[capabilities::FORK_ANSWER]),
                Err(PLAN_FORK_CALLERS_FIELD)
            );
            assert_eq!(adopt.check_fork_callers::<&str>(&[]), Ok(()));
            assert_eq!(serde_json::to_value(adopt).unwrap()["plan"], value.clone());
            assert_eq!(
                refresh.check_fork_callers(&[capabilities::FORK_ANSWER]),
                Err(PLAN_FORK_CALLERS_FIELD)
            );
            assert_eq!(
                relaunch.check_fork_callers(&[capabilities::FORK_ANSWER]),
                Err(PLAN_FORK_CALLERS_FIELD)
            );
            assert_eq!(refresh.check_fork_callers::<&str>(&[]), Ok(()));
            assert_eq!(relaunch.check_fork_callers::<&str>(&[]), Ok(()));
            assert_eq!(serde_json::to_value(send).unwrap()["plan"], value.clone());
            assert_eq!(
                serde_json::to_value(refresh).unwrap()["plan"],
                value.clone()
            );
            assert_eq!(
                serde_json::to_value(relaunch).unwrap()["plan"],
                value.clone()
            );
        }
    }

    #[test]
    fn fork_answer_prepare_uses_accepted_policy_without_owner_privilege() {
        let effective = json!({"fork_callers":["caller-a"]})
            .as_object()
            .unwrap()
            .clone();
        let pending = json!({"fork_callers":["caller-b"]})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(admit_prepare(&effective, None, "caller-a"), Ok(true));
        assert_eq!(admit_prepare(&effective, None, "owner"), Ok(false));
        assert_eq!(
            admit_prepare(&effective, Some(&pending), "caller-a"),
            Ok(false)
        );
        assert_eq!(
            admit_prepare(&effective, Some(&pending), "caller-b"),
            Ok(true)
        );
        assert_eq!(admit_prepare(&Map::new(), None, "owner"), Ok(false));
        assert_eq!(
            admit_prepare(&effective, Some(&Map::new()), "caller-a"),
            Ok(false)
        );
    }
}
