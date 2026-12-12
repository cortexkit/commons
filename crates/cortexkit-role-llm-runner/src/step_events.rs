//! Content-free live hints published only after a step's record is durable.
//!
//! `step.finished.v1` is never authority or billing and grants nothing. The
//! `ck.{acct}.live.<runner>.step.finished.v1` subject is a plain publish, not
//! captured by a stream. Durable history remains the source of truth.

use serde::{Deserialize, Serialize};

pub(crate) mod fallback;
pub use fallback::{Fallback, FallbackRound, RefusedAttempt};

/// Publication policy advertised alongside the `step_events` capability.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct StepEvents {
    pub granularity: String,
    pub history_key: String,
}

impl StepEvents {
    pub fn new(granularity: impl Into<String>, history_key: impl Into<String>) -> Self {
        Self {
            granularity: granularity.into(),
            history_key: history_key.into(),
        }
    }

    pub fn with_granularity(mut self, granularity: impl Into<String>) -> Self {
        self.granularity = granularity.into();
        self
    }

    pub fn with_history_key(mut self, history_key: impl Into<String>) -> Self {
        self.history_key = history_key.into();
        self
    }

    /// Discovery refuses policies outside these two closed choices by name.
    pub fn valid(&self) -> bool {
        matches!(
            self.granularity.as_str(),
            "per_attempt" | "per_completed_step"
        ) && matches!(self.history_key.as_str(), "step_ref" | "harness")
    }
}

/// The runner's native durable-log position for a step. Sequence numbers are
/// scoped by runner, session reference and log incarnation, not message ordinals.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct StepRef {
    pub runner: String,
    /// The §14.1 reference from `session_ref(&SessionIdentity { runner, harness,
    /// session })`, with the attested principal's bare runner module id.
    /// Opaque to consumers; consumers never derive it.
    pub session_ref: String,
    pub log_incarnation: String,
    pub seq: u64,
}

impl StepRef {
    pub fn new(
        runner: impl Into<String>,
        session_ref: impl Into<String>,
        log_incarnation: impl Into<String>,
        seq: u64,
    ) -> Self {
        Self {
            runner: runner.into(),
            session_ref: session_ref.into(),
            log_incarnation: log_incarnation.into(),
            seq,
        }
    }

    pub fn with_runner(mut self, runner: impl Into<String>) -> Self {
        self.runner = runner.into();
        self
    }
    pub fn with_session_ref(mut self, session_ref: impl Into<String>) -> Self {
        self.session_ref = session_ref.into();
        self
    }
    pub fn with_log_incarnation(mut self, log_incarnation: impl Into<String>) -> Self {
        self.log_incarnation = log_incarnation.into();
        self
    }
    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = seq;
        self
    }
}

/// The CLOSED body of `step.finished.v1`. All strings are identifiers or
/// classifications, never a place for prompt, tool, error or other user text.
/// Unknown members are refused even though status/classification values are open.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct StepFinished {
    pub runner: String,
    pub session_ref: String,
    pub log_incarnation: String,
    pub seq: u64,
    pub run_id: String,
    pub step_id: String,
    /// One-based, including on a per-completed-step publisher. It is not an
    /// event counter: internally retried attempts may be invisible.
    pub attempt: std::num::NonZeroU64,
    pub terminal_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_step_ref: Option<String>,
    /// Opaque identity copied from the durable provider-attempt record. Required
    /// without `harness_step_ref`; never reused, including after restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    /// The id the runner serves for the assistant message this attempt's reply
    /// was placed as: the same `mid` returned by `session.read` and
    /// `session.entries`. Absent when no message was placed, as for a failed or
    /// cancelled attempt or a warm-up. Never invented or copied from
    /// `harness_step_ref` or `attempt_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_request_id: Option<String>,
    pub harness: String,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_class: Option<String>,
    pub provider: String,
    pub model: String,
    /// Lowercase hex SHA-256 (64 characters) from [`account_ref`], using the
    /// account and credential ids exactly as routing's admission returned them.
    /// Absent when routing did not admit the run. Never send the raw ids:
    /// vault ids can carry account labels.
    /// Equal exactly for the same account and credential, and stable for at
    /// least 30 days for that account and credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_ref: Option<String>,
    /// True for a keep-warm request the runner sent itself. Omitted by runners
    /// whose warm-ups never become steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up: Option<bool>,
    /// Applied compaction view used to render the request: the compaction
    /// contract's `last_prompt_view`, not the newest view. Zero means no view
    /// applied. For hosts rendering some requests without asking the runner,
    /// report the view of the last request that did ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_version: Option<u64>,
    /// Opaque per-runner tool-list digest, 1–128 visible ASCII bytes. Equal
    /// only for byte-identical provider inputs, ignoring cache markers.
    /// Compare only within the same runner and session, never across runners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_digest: Option<String>,
    /// Opaque per-runner system-text digest, with the same grammar and
    /// comparison scope as `tools_digest`, ignoring cache markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_digest: Option<String>,
    /// Stable entry id of the session's newest signed floor (§11.1.1), using
    /// [`valid_message_id`]'s grammar. Sent on every step once a floor exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_floor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_5m_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_tokens: Option<u64>,
    /// Names of present token counters estimated for a stopped step.
    #[serde(
        default,
        deserialize_with = "deserialize_estimated",
        skip_serializing_if = "no_estimated"
    )]
    pub estimated: Option<Vec<String>>,
    /// Actual cache lifetime and session warming state; absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<crate::cache::Report>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_included_in_output: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Milliseconds from the recorded attempt's send to its last content, or
    /// from the last attempt's send under per-completed-step granularity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_to_last_content_ms: Option<u64>,
    /// Milliseconds from first to last content. Absent is unknown, not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_to_last_content_ms: Option<u64>,
    /// The run's routing decision (§9.3.3), absent when the run had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_decision_id: Option<String>,
    /// Refusal that made a different model serve this step. See CONTRACT §14.3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Fallback>,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
}

fn deserialize_estimated<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    // Keep an explicit empty array distinct from omission so the check can refuse it.
    Vec::deserialize(deserializer).map(Some)
}

fn no_estimated(estimated: &Option<Vec<String>>) -> bool {
    estimated.as_ref().is_none_or(Vec::is_empty)
}

impl StepFinished {
    /// Supply the display and position facts; set `attempt_id` or
    /// `harness_step_ref` before publishing, then call [`Self::check`].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        position: StepRef,
        run_id: impl Into<String>,
        step_id: impl Into<String>,
        attempt: std::num::NonZeroU64,
        terminal_status: impl Into<String>,
        harness: impl Into<String>,
        session: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        started_at_ms: u64,
        finished_at_ms: u64,
    ) -> Self {
        Self {
            runner: position.runner,
            session_ref: position.session_ref,
            log_incarnation: position.log_incarnation,
            seq: position.seq,
            run_id: run_id.into(),
            step_id: step_id.into(),
            attempt,
            terminal_status: terminal_status.into(),
            harness: harness.into(),
            session: session.into(),
            provider: provider.into(),
            model: model.into(),
            started_at_ms,
            finished_at_ms,
            harness_step_ref: None,
            attempt_id: None,
            message_id: None,
            provider_request_id: None,
            work_class: None,
            account_ref: None,
            warm_up: None,
            view_version: None,
            tools_digest: None,
            system_digest: None,
            signed_floor: None,
            input_tokens: None,
            cached_input_tokens: None,
            cache_write_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            estimated: None,
            cache: None,
            reasoning_included_in_output: None,
            request_body_bytes: None,
            context_limit: None,
            finish_reason: None,
            sent_to_last_content_ms: None,
            first_to_last_content_ms: None,
            route_decision_id: None,
            fallback: None,
        }
    }

    pub fn step_ref(&self) -> StepRef {
        StepRef::new(
            &self.runner,
            &self.session_ref,
            &self.log_incarnation,
            self.seq,
        )
    }

    /// Copy the five per-step token counters without changing the aggregate
    /// run-usage wire type or interpreting absent counters as zero.
    pub fn with_usage(mut self, usage: crate::usage::StepUsage) -> Self {
        self.input_tokens = usage.input_tokens;
        self.cached_input_tokens = usage.cached_input_tokens;
        self.cache_write_tokens = usage.cache_write_tokens;
        self.output_tokens = usage.output_tokens;
        self.reasoning_tokens = usage.reasoning_tokens;
        self
    }

    pub fn with_harness_step_ref(mut self, value: impl Into<String>) -> Self {
        self.harness_step_ref = Some(value.into());
        self
    }
    pub fn with_attempt_id(mut self, value: impl Into<String>) -> Self {
        self.attempt_id = Some(value.into());
        self
    }
    pub fn with_message_id(mut self, value: impl Into<String>) -> Self {
        self.message_id = Some(value.into());
        self
    }

    /// Check facts that both the publisher and decoder validate. A reader
    /// keeps the step's usage even if its cache or timing measurements violate
    /// producer-side consistency rules.
    fn check_shared(&self) -> Result<(), &'static str> {
        if self
            .attempt_id
            .as_deref()
            .is_some_and(|id| !valid_attempt_id(id))
            || (self.attempt_id.is_none() && self.harness_step_ref.is_none())
        {
            return Err("attempt_id");
        }
        if self
            .message_id
            .as_deref()
            .is_some_and(|id| !valid_message_id(id))
        {
            return Err("message_id");
        }
        if self
            .account_ref
            .as_deref()
            .is_some_and(|value| !crate::content_digest::is_sha256_hex(value))
        {
            return Err("account_ref");
        }
        for (field, value) in [
            ("tools_digest", self.tools_digest.as_deref()),
            ("system_digest", self.system_digest.as_deref()),
        ] {
            if value.is_some_and(|value| value.len() > 128 || !valid_message_id(value)) {
                return Err(field);
            }
        }
        if self
            .signed_floor
            .as_deref()
            .is_some_and(|id| !valid_message_id(id))
        {
            return Err("signed_floor");
        }
        if let Some(fallback) = &self.fallback {
            fallback.check(&self.model)?;
        }
        if let Some(estimated) = &self.estimated {
            if self.terminal_status == "completed"
                || crate::usage::estimated_flags(
                    Some(estimated),
                    [
                        self.input_tokens,
                        self.cached_input_tokens,
                        self.cache_write_tokens,
                        self.output_tokens,
                        self.reasoning_tokens,
                        self.cache_write_5m_tokens,
                        self.cache_write_1h_tokens,
                    ],
                )
                .is_none()
            {
                return Err("estimated");
            }
        }
        Ok(())
    }

    /// Check identity, fallback, estimated usage, cache consistency and timing before publication:
    /// `first_to_last_content_ms` must not exceed
    /// `sent_to_last_content_ms` when both are present. Uniqueness and
    /// equality with the durable record are the runner's to enforce.
    pub fn check(&self) -> Result<(), &'static str> {
        self.check_shared()?;
        if let Some(cache) = &self.cache {
            cache.check()?;
        }
        if let (Some(sent), Some(first)) =
            (self.sent_to_last_content_ms, self.first_to_last_content_ms)
        {
            if first > sent {
                return Err("first_to_last_content_ms");
            }
        }
        Ok(())
    }
    pub fn with_provider_request_id(mut self, value: impl Into<String>) -> Self {
        self.provider_request_id = Some(value.into());
        self
    }
    pub fn with_work_class(mut self, value: impl Into<String>) -> Self {
        self.work_class = Some(value.into());
        self
    }
    pub fn with_cache_write_5m_tokens(mut self, value: u64) -> Self {
        self.cache_write_5m_tokens = Some(value);
        self
    }
    pub fn with_cache_write_1h_tokens(mut self, value: u64) -> Self {
        self.cache_write_1h_tokens = Some(value);
        self
    }
    pub fn with_reasoning_included_in_output(mut self, value: bool) -> Self {
        self.reasoning_included_in_output = Some(value);
        self
    }
    pub fn with_request_body_bytes(mut self, value: u64) -> Self {
        self.request_body_bytes = Some(value);
        self
    }
    pub fn with_context_limit(mut self, value: u64) -> Self {
        self.context_limit = Some(value);
        self
    }
    pub fn with_finish_reason(mut self, value: impl Into<String>) -> Self {
        self.finish_reason = Some(value.into());
        self
    }
    pub fn with_sent_to_last_content_ms(mut self, value: u64) -> Self {
        self.sent_to_last_content_ms = Some(value);
        self
    }
    pub fn with_first_to_last_content_ms(mut self, value: u64) -> Self {
        self.first_to_last_content_ms = Some(value);
        self
    }
    pub fn with_route_decision_id(mut self, value: impl Into<String>) -> Self {
        self.route_decision_id = Some(value.into());
        self
    }
    pub fn with_fallback(mut self, fallback: Fallback) -> Self {
        self.fallback = Some(fallback);
        self
    }
}

/// Whether an opaque attempt identity has 1–128 ASCII letters, digits, `_` or
/// `-`. The grammar does not establish uniqueness or durable-record equality.
pub fn valid_attempt_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether an opaque assistant-message id has 1–256 visible ASCII bytes
/// (0x21–0x7E). Equality with a served session message is the runner's to enforce.
pub fn valid_message_id(value: &str) -> bool {
    (1..=256).contains(&value.len()) && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

/// Content-free account-and-credential reference for an admitted run.
/// Hash the UTF-8 bytes `cortexkit.account_ref.v1`, NUL, the admitted account
/// id, NUL, and the admitted credential id, without normalizing either id.
/// Use ids exactly as routing's admission returned them. Callers omit the
/// reference when routing did not admit the run, and never send raw ids,
/// because vault ids can carry account labels.
pub fn account_ref(account_id: &str, credential_id: &str) -> String {
    let bytes = [
        b"cortexkit.account_ref.v1\0".as_slice(),
        account_id.as_bytes(),
        b"\0",
        credential_id.as_bytes(),
    ]
    .concat();
    crate::content_digest::sha256_hex(&bytes)
}

/// Why a live step hint must be dropped rather than used to update a view.
#[derive(Debug)]
#[non_exhaustive]
pub enum StepEventDecodeError {
    InvalidSubject,
    Body(serde_json::Error),
    InvalidField(&'static str),
    PublisherMismatch { publisher: String, runner: String },
}

impl std::fmt::Display for StepEventDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSubject => f.write_str(
                "expected a concrete ck.<account>.live.<module>.step.finished.v1 subject",
            ),
            Self::Body(error) => error.fmt(f),
            Self::InvalidField(field) => write!(f, "invalid or missing {field}"),
            Self::PublisherMismatch { publisher, runner } => write!(
                f,
                "subject publisher {publisher:?} differs from body runner {runner:?}"
            ),
        }
    }
}

impl std::error::Error for StepEventDecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Body(error) => Some(error),
            _ => None,
        }
    }
}

/// Decode a captured publication, taking its publisher from the subject's module
/// token, never from the body. Bus grants restrict a module to its own live
/// subjects. A consumer drops every error, including a mismatched body runner.
pub fn decode_step_finished(
    subject: &str,
    body: &[u8],
) -> Result<StepFinished, StepEventDecodeError> {
    let tokens: Vec<_> = subject.split('.').collect();
    let concrete = |token: &str| {
        !token.is_empty()
            && !token
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b == b'*' || b == b'>')
    };
    let publisher = match tokens.as_slice() {
        ["ck", account, "live", publisher, "step", "finished", "v1"]
            if concrete(account) && concrete(publisher) =>
        {
            *publisher
        }
        _ => return Err(StepEventDecodeError::InvalidSubject),
    };
    let event: StepFinished = serde_json::from_slice(body).map_err(|error| {
        // A present category is checked during deserialization so it cannot
        // be mistaken for the empty string that represents an omitted member.
        // Preserve the field error exposed by the step decoder.
        if error.is_data()
            && error
                .to_string()
                .split_once(" at line ")
                .is_some_and(|(message, _)| message == fallback::CATEGORY_FIELD)
        {
            StepEventDecodeError::InvalidField(fallback::CATEGORY_FIELD)
        } else {
            StepEventDecodeError::Body(error)
        }
    })?;
    event
        .check_shared()
        .map_err(StepEventDecodeError::InvalidField)?;
    if event.runner != publisher {
        return Err(StepEventDecodeError::PublisherMismatch {
            publisher: publisher.into(),
            runner: event.runner,
        });
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capabilities,
        describe::{check_describe, problem_names, DescribeProblem},
        PROVIDES, REQUIRED_OPS,
    };
    use serde_json::{json, Value};

    const SUBJECT: &str = "ck.account_a.live.runner_a.step.finished.v1";

    fn vectors() -> Value {
        serde_json::from_str(crate::vectors::file("step-events.json").unwrap()).unwrap()
    }

    fn describe(policy: Value) -> Value {
        json!({"majors": [{"version": PROVIDES, "ops": REQUIRED_OPS}],
            "implementation_version": "fixture", "capabilities": [capabilities::STEP_EVENTS],
            "session_capabilities_from": "admission", "step_events": policy})
    }

    #[test]
    fn full_and_minimal_step_events_round_trip() {
        let vectors = vectors();
        for name in ["full", "minimal"] {
            let event: StepFinished = serde_json::from_value(vectors[name].clone()).unwrap();
            assert_eq!(serde_json::to_value(&event).unwrap(), vectors[name]);
            assert_eq!(event.step_ref().seq, vectors[name]["seq"].as_u64().unwrap());
        }
        let minimal: StepFinished = serde_json::from_value(vectors["minimal"].clone()).unwrap();
        assert_eq!(minimal.input_tokens, None);
        assert_eq!(minimal.reasoning_included_in_output, None);
        assert_eq!(minimal.provider_request_id, None);
        let mut zero = vectors["minimal"].clone();
        zero["input_tokens"] = json!(0);
        let zero: StepFinished = serde_json::from_value(zero).unwrap();
        assert_eq!(zero.input_tokens, Some(0));
    }

    #[test]
    fn stopped_step_estimates_round_trip_including_crash_without_output() {
        let vectors = vectors();
        for (name, counter, output) in [
            ("stopped_estimated", "output_tokens", Some(12)),
            ("stopped_crash_input_estimated", "input_tokens", None),
        ] {
            let body = &vectors[name];
            let event = decode_step_finished(SUBJECT, &serde_json::to_vec(body).unwrap()).unwrap();
            assert_eq!(event.check(), Ok(()), "{name}");
            assert_eq!(event.estimated, Some(vec![counter.to_owned()]), "{name}");
            assert_eq!(event.output_tokens, output, "{name}");
            assert_eq!(event.reasoning_tokens, None, "{name}");
            assert_eq!(serde_json::to_value(event).unwrap(), *body, "{name}");
        }
    }

    #[test]
    fn stopped_step_rejects_malformed_estimates() {
        let vectors = vectors();
        for case in vectors["refused_estimated"].as_array().unwrap() {
            let mut body = vectors["stopped_estimated"].clone();
            body.as_object_mut()
                .unwrap()
                .extend(case["members"].as_object().unwrap().clone());
            let event: StepFinished = serde_json::from_value(body.clone()).unwrap();
            if case["name"] == "empty" {
                assert_eq!(event.estimated, Some(vec![]));
                assert!(serde_json::to_value(&event)
                    .unwrap()
                    .get("estimated")
                    .is_none());
            }
            assert_eq!(event.check(), Err("estimated"), "{}", case["name"]);
            assert!(
                matches!(
                    decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()),
                    Err(StepEventDecodeError::InvalidField("estimated"))
                ),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn refusal_fallback_step_round_trips_full_record() {
        let wire = &vectors()["refusal_fallback"];
        let step = decode_step_finished(SUBJECT, &serde_json::to_vec(wire).unwrap()).unwrap();
        let refused_attempt = RefusedAttempt::new("model_a")
            .with_input_tokens(12)
            .with_cached_input_tokens(5)
            .with_cache_write_tokens(3)
            .with_cache_write_5m_tokens(1)
            .with_cache_write_1h_tokens(2)
            .with_output_tokens(2)
            .with_reasoning_tokens(0);
        let fallback = Fallback::new("client", "model_a", "sensitive_1-a", "refused_here")
            .with_credited(true)
            .with_refused_attempts(vec![refused_attempt, RefusedAttempt::new("model_a")])
            .with_round(FallbackRound::new(3, 2));
        assert_eq!(step.fallback.as_ref(), Some(&fallback));
        assert_eq!(step.input_tokens, Some(100));
        assert_eq!(step.model, "model_b");
        assert_eq!(step.check(), Ok(()));
        assert_eq!(
            serde_json::to_value(step.with_fallback(fallback)).unwrap(),
            *wire
        );
    }

    #[test]
    fn refusal_fallback_step_round_trips_without_category() {
        let wire = &vectors()["refusal_fallback_without_category"];
        let step = decode_step_finished(SUBJECT, &serde_json::to_vec(wire).unwrap()).unwrap();
        let fallback = Fallback::new("client", "model_a", "", "refused_here")
            .with_credited(true)
            .with_refused_attempts(vec![RefusedAttempt::new("model_a")])
            .with_round(FallbackRound::new(3, 1));
        assert_eq!(step.fallback.as_ref(), Some(&fallback));
        let step = step.with_fallback(fallback);
        assert_eq!(step.check(), Ok(()));
        assert_eq!(serde_json::to_value(&step).unwrap(), *wire);
    }

    #[test]
    fn refusal_fallback_step_accepts_boundary_values_and_a_round_without_attempts() {
        let mut step: StepFinished = serde_json::from_value(vectors()["minimal"].clone()).unwrap();
        step.model = String::new();
        for count in [1, 8] {
            let fallback = Fallback::new("client", "requested/模型", "a", "refused_here")
                .with_refused_attempts(vec![RefusedAttempt::new("requested/模型"); count])
                .with_credited(false);
            let step = step.clone().with_fallback(fallback);
            assert_eq!(step.check(), Ok(()));
            assert_eq!(
                decode_step_finished(SUBJECT, &serde_json::to_vec(&step).unwrap()).unwrap(),
                step
            );
        }
        let fallback = Fallback::new("provider", "requested", "a0_-".repeat(16), "round")
            .with_round(FallbackRound::new(u32::MAX, u32::MAX));
        let step = step.with_fallback(fallback);
        assert_eq!(step.check(), Ok(()));
        assert_eq!(
            decode_step_finished(SUBJECT, &serde_json::to_vec(&step).unwrap()).unwrap(),
            step
        );
    }

    #[test]
    fn refusal_fallback_step_checks_name_invalid_fields() {
        let valid = vectors()["refusal_fallback"].clone();
        let assert_refused = |body: Value, field| {
            let step: StepFinished = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(step.check(), Err(field), "{body}");
            assert!(
                matches!(
                    decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()),
                    Err(StepEventDecodeError::InvalidField(actual)) if field == actual
                ),
                "{body}"
            );
        };
        for (key, value, field) in [
            ("by", json!("host"), "fallback.by"),
            ("cause", json!("retry"), "fallback.cause"),
            ("requested_model", json!(""), "fallback.requested_model"),
            (
                "requested_model",
                valid["model"].clone(),
                "fallback.requested_model",
            ),
            ("by", json!("provider"), "fallback.credited"),
            ("cause", json!("round"), "fallback.refused_attempts"),
            ("refused_attempts", json!([]), "fallback.refused_attempts"),
            (
                "refused_attempts",
                json!(vec![json!({"model": "model_a"}); 9]),
                "fallback.refused_attempts",
            ),
            (
                "refused_attempts",
                json!([{"model": ""}]),
                "fallback.refused_attempts[].model",
            ),
            (
                "round",
                json!({"steps": 2, "steps_left": 3}),
                "fallback.round.steps_left",
            ),
        ] {
            let mut body = valid.clone();
            body["fallback"][key] = value;
            assert_refused(body, field);
        }
        let mut missing_attempts = valid;
        missing_attempts["fallback"]
            .as_object_mut()
            .unwrap()
            .remove("refused_attempts");
        assert_refused(missing_attempts, "fallback.refused_attempts");
    }

    #[test]
    fn refusal_fallback_step_rejects_invalid_present_category() {
        let valid = vectors()["refusal_fallback"].clone();
        for category in ["", "Upper", "has space", "a.b", "é", &"a".repeat(65)] {
            let mut body = valid.clone();
            body["fallback"]["category"] = json!(category);
            let error = serde_json::from_value::<StepFinished>(body.clone()).unwrap_err();
            assert_eq!(error.to_string(), "fallback.category");
            assert!(matches!(
                decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()),
                Err(StepEventDecodeError::InvalidField("fallback.category"))
            ));
            if !category.is_empty() {
                let mut step: StepFinished = serde_json::from_value(valid.clone()).unwrap();
                step.fallback.as_mut().unwrap().category = category.into();
                assert_eq!(step.check(), Err("fallback.category"));
            }
        }
        let mut null = valid;
        null["fallback"]["category"] = Value::Null;
        assert!(serde_json::from_value::<StepFinished>(null).is_err());
    }

    #[test]
    fn refusal_fallback_step_objects_are_closed_and_require_their_fields() {
        let valid = vectors()["refusal_fallback"].clone();
        for (path, required) in [
            ("/fallback", &["by", "requested_model", "cause"][..]),
            ("/fallback/refused_attempts/0", &["model"][..]),
            ("/fallback/round", &["steps", "steps_left"][..]),
        ] {
            for missing_or_extra in required.iter().copied().chain(["refusal_text"]) {
                let mut body = valid.clone();
                let object = body.pointer_mut(path).unwrap().as_object_mut().unwrap();
                if missing_or_extra == "refusal_text" {
                    object.insert(missing_or_extra.into(), json!("forbidden content"));
                } else {
                    object.remove(missing_or_extra).unwrap();
                }
                let error =
                    decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()).unwrap_err();
                assert!(matches!(error, StepEventDecodeError::Body(_)));
                assert!(
                    error.to_string().contains(&format!("`{missing_or_extra}`")),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn refusal_fallback_step_preserves_old_body_bytes() {
        let old = concat!(
            r#"{"runner":"runner_a","session_ref":"runner_session_a","log_incarnation":"log_a","seq":43,"#,
            r#""run_id":"run_a","step_id":"step_b","attempt":1,"terminal_status":"completed","#,
            r#""attempt_id":"attempt_invented_b","harness":"host_a","session":"session_a","#,
            r#""provider":"provider_a","model":"model_a","started_at_ms":1790000001001,"finished_at_ms":1790000002000}"#,
        );
        let step = decode_step_finished(SUBJECT, old.as_bytes()).unwrap();
        assert_eq!(step.fallback, None);
        assert_eq!(serde_json::to_string(&step).unwrap(), old);
    }

    #[test]
    fn refusal_fallback_step_decodes_null_as_absent_and_omits_it_on_write() {
        let mut body = vectors()["minimal"].clone();
        body["fallback"] = Value::Null;
        let step = decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()).unwrap();
        assert!(step.fallback.is_none());
        body["fallback"] = json!({
            "by": "provider", "requested_model": "requested", "category": "category", "cause": "round",
            "credited": null, "refused_attempts": null, "round": null,
        });
        let step = decode_step_finished(SUBJECT, &serde_json::to_vec(&body).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(step).unwrap()["fallback"],
            json!({"by": "provider", "requested_model": "requested", "category": "category", "cause": "round"})
        );
    }

    #[test]
    fn step_event_message_id_round_trips_with_and_without_message() {
        let subject = "ck.account_a.live.runner_a.step.finished.v1";
        let body = vectors()["minimal"].clone();
        let absent = decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()).unwrap();
        assert_eq!(absent.message_id, None);
        assert_eq!(serde_json::to_value(&absent).unwrap(), body);
        assert!(serde_json::to_value(&absent)
            .unwrap()
            .get("message_id")
            .is_none());

        let reported = absent.with_message_id("message-1");
        let mut body_with_message = body.clone();
        body_with_message["message_id"] = json!("message-1");
        let decoded =
            decode_step_finished(subject, &serde_json::to_vec(&body_with_message).unwrap())
                .unwrap();
        assert_eq!(decoded.message_id.as_deref(), Some("message-1"));
        assert_eq!(decoded.attempt_id.as_deref(), body["attempt_id"].as_str());
        assert_eq!(decoded, reported);
        assert_eq!(decoded.check(), Ok(()));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), body_with_message);
    }

    #[test]
    fn step_event_message_id_accepts_identifier_boundaries() {
        let mut event: StepFinished = serde_json::from_value(vectors()["minimal"].clone()).unwrap();
        for id in [
            "m".to_owned(),
            "ga2e91addeba364d6.16628".to_owned(),
            "msg_01ABC".to_owned(),
            "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            "!~".repeat(128),
        ] {
            assert!(valid_message_id(&id), "{id:?}");
            event = event.with_message_id(&id);
            assert_eq!(event.check(), Ok(()));
            assert_eq!(event.message_id.as_deref(), Some(id.as_str()));
            assert_eq!(
                decode_step_finished(
                    "ck.account_a.live.runner_a.step.finished.v1",
                    &serde_json::to_vec(&event).unwrap(),
                )
                .unwrap(),
                event
            );
        }
    }

    #[test]
    fn step_event_message_id_rejects_non_identifiers() {
        let event: StepFinished = serde_json::from_value(vectors()["minimal"].clone()).unwrap();
        for id in [
            "",
            "reply text",
            "a\nb",
            "\x1f",
            "\x7f",
            "é",
            &"m".repeat(257),
        ] {
            assert!(!valid_message_id(id), "{id:?}");
            let event = event.clone().with_message_id(id);
            assert_eq!(event.check(), Err("message_id"), "{id:?}");
            assert!(
                matches!(
                    decode_step_finished(
                        "ck.account_a.live.runner_a.step.finished.v1",
                        &serde_json::to_vec(&event).unwrap(),
                    ),
                    Err(StepEventDecodeError::InvalidField("message_id"))
                ),
                "{id:?}"
            );
        }
    }

    #[test]
    fn step_event_account_ref_known_answers_and_grammar() {
        let subject = "ck.account_a.live.runner_a.step.finished.v1";
        for vector in vectors()["account_refs"].as_array().unwrap() {
            let reference = account_ref(
                vector["account_id"].as_str().unwrap(),
                vector["credential_id"].as_str().unwrap(),
            );
            assert_eq!(reference, vector["account_ref"].as_str().unwrap());
            let mut body = vectors()["minimal"].clone();
            body["account_ref"] = json!(reference);
            let event = decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()).unwrap();
            assert_eq!(event.check(), Ok(()));
        }
        for reference in [
            "".to_owned(),
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            "0".repeat(63) + " ",
            "é".repeat(32),
        ] {
            let mut body = vectors()["minimal"].clone();
            body["account_ref"] = json!(reference);
            let event: StepFinished = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(event.check(), Err("account_ref"));
            assert!(matches!(
                decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()),
                Err(StepEventDecodeError::InvalidField("account_ref"))
            ));
        }
    }

    #[test]
    fn step_event_rewrite_facts_round_trip_and_validate_boundaries() {
        let subject = "ck.account_a.live.runner_a.step.finished.v1";
        let minimal = vectors()["minimal"].clone();
        let event: StepFinished = serde_json::from_value(minimal.clone()).unwrap();
        assert_eq!(event.check(), Ok(()));
        assert_eq!(serde_json::to_value(event).unwrap(), minimal);
        for (warm_up, view_version) in [(false, 0), (true, u64::MAX)] {
            let mut body = minimal.clone();
            body["account_ref"] = json!(account_ref("account-a", "credential-a"));
            for field in ["tools_digest", "system_digest"] {
                body[field] = json!("!~".repeat(64));
            }
            body["signed_floor"] = json!("!~".repeat(128));
            body["warm_up"] = json!(warm_up);
            body["view_version"] = json!(view_version);
            let event = decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()).unwrap();
            assert_eq!(event.check(), Ok(()));
            assert_eq!(event.warm_up, Some(warm_up));
            assert_eq!(event.view_version, Some(view_version));
            assert_eq!(serde_json::to_value(event).unwrap(), body);
        }
        for (field, limit) in [
            ("tools_digest", 128),
            ("system_digest", 128),
            ("signed_floor", 256),
        ] {
            for value in ["x".to_owned(), "x".repeat(limit)] {
                let mut body = minimal.clone();
                body[field] = json!(value);
                let event =
                    decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()).unwrap();
                assert_eq!(event.check(), Ok(()));
            }
            for value in [
                "",
                "has space",
                "\n",
                "\u{1f}",
                "\u{7f}",
                "é",
                &"x".repeat(limit + 1),
            ] {
                let mut body = minimal.clone();
                body[field] = json!(value);
                let event: StepFinished = serde_json::from_value(body.clone()).unwrap();
                assert_eq!(event.check(), Err(field));
                assert!(matches!(
                    decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()),
                    Err(StepEventDecodeError::InvalidField(actual)) if actual == field
                ));
            }
        }
        for (field, value) in [
            ("warm_up", json!(1)),
            ("warm_up", json!("true")),
            ("view_version", json!(-1)),
            ("view_version", json!(1.5)),
            ("view_version", json!("1")),
        ] {
            let mut body = minimal.clone();
            body[field] = value;
            assert!(decode_step_finished(subject, &serde_json::to_vec(&body).unwrap()).is_err());
        }
    }

    #[test]
    fn closed_step_event_refuses_unknown_and_content_members() {
        let vectors = vectors();
        for extra in vectors["refused_members"].as_array().unwrap() {
            let mut body = vectors["minimal"].clone();
            body.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(
                serde_json::from_value::<StepFinished>(body).is_err(),
                "{extra}"
            );
        }
    }

    #[test]
    fn step_event_publisher_comes_from_subject() {
        let body = serde_json::to_vec(&vectors()["minimal"]).unwrap();
        let accepted =
            decode_step_finished("ck.account_a.live.runner_a.step.finished.v1", &body).unwrap();
        assert_eq!(accepted.runner, "runner_a");
        assert!(
            matches!(decode_step_finished("ck.account_a.live.runner_b.step.finished.v1", &body), Err(StepEventDecodeError::PublisherMismatch { publisher, runner }) if publisher == "runner_b" && runner == "runner_a")
        );
        for subject in [
            "ck.account_a.event.runner_a.step.finished.v1",
            "ck.account_a.live.*.step.finished.v1",
            "ck..live.runner_a.step.finished.v1",
            "ck.account_a.live.runner_a.step.finished.v2",
            "ck.account_a.live.runner_a.step.finished.v1.extra",
        ] {
            assert!(
                matches!(
                    decode_step_finished(subject, &body),
                    Err(StepEventDecodeError::InvalidSubject)
                ),
                "{subject}"
            );
        }
    }

    #[test]
    fn step_event_requires_facts_and_one_based_attempt() {
        let vectors = vectors();
        for key in vectors["minimal"].as_object().unwrap().keys() {
            let mut body = vectors["minimal"].clone();
            body.as_object_mut().unwrap().remove(key);
            assert!(
                decode_step_finished(
                    "ck.account_a.live.runner_a.step.finished.v1",
                    &serde_json::to_vec(&body).unwrap(),
                )
                .is_err(),
                "missing {key}"
            );
        }
        let mut body = vectors["minimal"].clone();
        body["attempt"] = json!(0);
        assert!(serde_json::from_value::<StepFinished>(body).is_err());
    }

    #[test]
    fn step_event_attempt_id_refusals() {
        let vectors = vectors();
        for case in vectors["refused_attempt_ids"].as_array().unwrap() {
            let mut body = vectors["minimal"].clone();
            body.as_object_mut().unwrap().remove("attempt_id");
            body.as_object_mut()
                .unwrap()
                .extend(case["members"].as_object().unwrap().clone());
            let event: StepFinished = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(event.check(), Err("attempt_id"), "{}", case["name"]);
            assert!(
                matches!(
                    decode_step_finished(
                        "ck.account_a.live.runner_a.step.finished.v1",
                        &serde_json::to_vec(&body).unwrap(),
                    ),
                    Err(StepEventDecodeError::InvalidField("attempt_id"))
                ),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn step_event_attempt_id_boundaries_and_host_reference() {
        let mut event: StepFinished = serde_json::from_value(vectors()["full"].clone()).unwrap();
        assert!(event.attempt_id.is_none());
        assert_eq!(event.check(), Ok(()));
        for id in ["a".to_owned(), "A0_-".repeat(32)] {
            event = event.with_attempt_id(&id);
            assert_eq!(event.check(), Ok(()));
            assert_eq!(event.attempt_id.as_deref(), Some(id.as_str()));
        }
        for id in ["", "bad.id", "é"] {
            event = event.with_attempt_id(id);
            assert_eq!(event.check(), Err("attempt_id"));
        }
    }

    #[test]
    fn step_events_declarations_refused_by_name() {
        let vectors = vectors();
        for policy in vectors["valid_policies"].as_array().unwrap() {
            assert!(check_describe(&describe(policy.clone())).is_ok());
        }
        for policy in vectors["malformed_groups"].as_array().unwrap() {
            assert_eq!(
                check_describe(&describe(policy.clone())),
                Err(vec![DescribeProblem::Undecodable(
                    problem_names::INVALID_STEP_EVENTS.into()
                )])
            );
        }
        let mut raw = describe(vectors["valid_policies"][0].clone());
        raw.as_object_mut().unwrap().remove("step_events");
        assert_eq!(
            check_describe(&raw),
            Err(vec![DescribeProblem::Undecodable(
                problem_names::STEP_EVENTS_MISSING.into()
            )])
        );
        raw["step_events"] = vectors["valid_policies"][0].clone();
        raw["capabilities"] = json!([]);
        assert_eq!(
            check_describe(&raw),
            Err(vec![DescribeProblem::Undecodable(
                problem_names::STEP_EVENTS_UNDECLARED.into()
            )])
        );
    }

    #[test]
    fn constructor_and_setters_preserve_reported_usage() {
        let event = StepFinished::new(
            StepRef::new("runner_a", "ref", "log", 9),
            "run",
            "step",
            std::num::NonZeroU64::new(1).unwrap(),
            "completed",
            "host",
            "session",
            "provider",
            "model",
            10,
            20,
        )
        .with_usage(
            crate::usage::StepUsage::unreported()
                .with_input_tokens(0)
                .with_output_tokens(3),
        )
        .with_cache_write_5m_tokens(1)
        .with_cache_write_1h_tokens(2)
        .with_reasoning_included_in_output(false)
        .with_request_body_bytes(4)
        .with_context_limit(5)
        .with_finish_reason("stop")
        .with_harness_step_ref("record")
        .with_provider_request_id("request")
        .with_work_class("interactive");
        assert_eq!(event.input_tokens, Some(0));
        assert_eq!(event.reasoning_tokens, None);
        assert_eq!(event.reasoning_included_in_output, Some(false));
        assert_eq!(
            serde_json::from_value::<StepFinished>(serde_json::to_value(&event).unwrap()).unwrap(),
            event
        );
    }
}
