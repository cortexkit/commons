use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{check_caller_id, encoded_len, errors::Failure, CheckError, CheckResult};

open_enum!(CallProtocol { GeminiLive => "gemini_live", OpenAiLive => "openai_live" });

/// Byte bound of `offer_sdp` and `answer_sdp` (`media.realtime.offer`).
pub const SDP_MAX: usize = 65_536;
/// Most entries of `languages` (`media.realtime.languages`).
pub const LANGUAGES_MAX: usize = 8;
/// Longest entry of `languages`, in characters.
pub const LANGUAGE_TAG_MAX: usize = 35;
/// Upper bound of `video_ms` on call_ended (`media.realtime.video`).
pub const VIDEO_MS_MAX: u64 = 86_400_000;

// An unknown purpose decodes, so that a provider can refuse it by name
// (`TokenRequest::validate`) instead of failing to read the request.
open_enum!(RealtimePurpose { VoiceFront => "voice_front" });

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    pub call_id: String,
    pub agent_id: String,
    pub purpose: RealtimePurpose,
    pub model: String,
    pub decision_id: String,
    /// The call protocols the caller can carry. An absent or empty list offers
    /// none, so the provider refuses with
    /// [`crate::errors::protocol_unsupported`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub protocols: Option<Vec<CallProtocol>>,
    /// The caller's WebRTC offer for an `openai_live` call. It carries network
    /// addresses, so Debug never prints it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub offer_sdp: Option<String>,
    /// The person's languages, the one that the voice starts in first.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub languages: Option<Vec<String>>,
}

impl std::fmt::Debug for TokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenRequest")
            .field("call_id", &self.call_id)
            .field("agent_id", &self.agent_id)
            .field("purpose", &self.purpose)
            .field("model", &self.model)
            .field("decision_id", &self.decision_id)
            .field("protocols", &self.protocols)
            .field("offer_sdp", &self.offer_sdp.as_ref().map(|_| "[REDACTED]"))
            .field("languages", &self.languages)
            .finish()
    }
}

fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The form of a BCP 47 tag, such as `en-ES`. Whether anybody knows the language
/// isn't checked, because an unknown one is left out and never refused.
fn is_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    tag.len() <= LANGUAGE_TAG_MAX
        && parts.next().is_some_and(|language| {
            (2..=8).contains(&language.len())
                && language.bytes().all(|byte| byte.is_ascii_alphabetic())
        })
        && parts.all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

impl TokenRequest {
    pub fn new(
        call_id: String,
        agent_id: String,
        purpose: RealtimePurpose,
        model: String,
        decision_id: String,
    ) -> Self {
        Self {
            call_id,
            agent_id,
            purpose,
            model,
            decision_id,
            protocols: None,
            offer_sdp: None,
            languages: None,
        }
    }

    pub fn with_protocols(mut self, protocols: Vec<CallProtocol>) -> Self {
        self.protocols = Some(protocols);
        self
    }

    pub fn with_offer_sdp(mut self, offer_sdp: String) -> Self {
        self.offer_sdp = Some(offer_sdp);
        self
    }

    /// Only for a provider that lists the group `realtime_languages`: others
    /// refuse a member they don't know.
    pub fn with_languages(mut self, languages: Vec<String>) -> Self {
        self.languages = Some(languages);
        self
    }

    /// Check the offer a provider needs when the requested model's protocol is
    /// `openai_live`: present, 1 to 65,536 bytes, starting with `v=0`. On other
    /// protocols the provider ignores `offer_sdp`, so `validate` does not call this.
    /// Refuse a failure with [`crate::errors::offer_sdp_invalid`].
    pub fn check_offer_sdp(&self) -> CheckResult {
        match self.offer_sdp.as_deref() {
            Some(offer) if offer.len() <= SDP_MAX && offer.starts_with("v=0") => Ok(()),
            _ => Err(invalid("offer_sdp")),
        }
    }

    /// Check the members. A purpose other than `voice_front` gives the code
    /// `unsupported` and field `purpose`; refuse it with
    /// [`crate::errors::purpose_unsupported`]. Every other error is
    /// `invalid_params`.
    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
        if self.purpose.as_str() != "voice_front" {
            return Err(CheckError::new("unsupported").with_field("purpose"));
        }
        if let Some(protocols) = &self.protocols {
            if protocols.len() > 8
                || protocols
                    .iter()
                    .map(CallProtocol::as_str)
                    .collect::<BTreeSet<_>>()
                    .len()
                    != protocols.len()
            {
                return Err(invalid("protocols"));
            }
        }
        if self.languages.as_ref().is_some_and(|languages| {
            !(1..=LANGUAGES_MAX).contains(&languages.len())
                || !languages.iter().all(|tag| is_language_tag(tag))
        }) {
            return Err(invalid("languages"));
        }
        Ok(())
    }

    pub fn offers_protocol(&self, protocol: &CallProtocol) -> bool {
        self.protocols
            .iter()
            .flatten()
            .any(|entry| entry.as_str() == protocol.as_str())
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TokenAnswer {
    /// Empty, and then absent on the wire, only on an `openai_live` answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// Empty, and then absent on the wire, only on an `openai_live` answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_ref: String,
    pub expires_at_ms: u64,
    pub provider: String,
    pub model: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_connect_url"
    )]
    pub connect_url: Option<String>,
    /// Always present: an answer without it does not decode.
    pub protocol: CallProtocol,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub interaction_id: Option<String>,
    /// The vendor's WebRTC answer on `openai_live`. It carries network
    /// addresses, so Debug never prints it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub answer_sdp: Option<String>,
    /// The vendor's session id on `openai_live`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub vendor_session_id: Option<String>,
}
fn deserialize_connect_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = <Option<String> as serde::Deserialize>::deserialize(deserializer)?;
    if let Some(value) = &value {
        if value.len() > 2048
            || !url::Url::parse(value)
                .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
        {
            return Err(serde::de::Error::custom(
                "connect_url must be an HTTPS URL of at most 2048 bytes",
            ));
        }
    }
    Ok(value)
}

impl TokenAnswer {
    pub fn new(
        token: String,
        token_ref: String,
        expires_at_ms: u64,
        provider: String,
        model: String,
        protocol: CallProtocol,
    ) -> Self {
        Self {
            token,
            token_ref,
            expires_at_ms,
            provider,
            model,
            connect_url: None,
            protocol,
            interaction_id: None,
            answer_sdp: None,
            vendor_session_id: None,
        }
    }
    /// An `openai_live` answer: no token or token_ref, and the vendor's answer
    /// SDP and session id (`media.realtime.offer`).
    pub fn openai_live(
        expires_at_ms: u64,
        provider: String,
        model: String,
        answer_sdp: String,
        vendor_session_id: String,
    ) -> Self {
        let mut answer = Self::new(
            String::new(),
            String::new(),
            expires_at_ms,
            provider,
            model,
            CallProtocol::OpenAiLive,
        );
        answer.answer_sdp = Some(answer_sdp);
        answer.vendor_session_id = Some(vendor_session_id);
        answer
    }
    pub fn with_connect_url(mut self, connect_url: String) -> Self {
        self.connect_url = Some(connect_url);
        self
    }
    pub fn with_interaction_id(mut self, interaction_id: String) -> Self {
        self.interaction_id = Some(interaction_id);
        self
    }
    pub fn validate(&self) -> CheckResult {
        if self.is_gemini_live() != self.interaction_id.is_some() {
            return Err(invalid("interaction_id"));
        }
        if self.is_openai_live() {
            if !self.token.is_empty() {
                return Err(invalid("token"));
            }
            if !self.token_ref.is_empty() {
                return Err(invalid("token_ref"));
            }
            if !self
                .answer_sdp
                .as_ref()
                .is_some_and(|sdp| (1..=SDP_MAX).contains(&sdp.len()))
            {
                return Err(invalid("answer_sdp"));
            }
            if !self
                .vendor_session_id
                .as_ref()
                .is_some_and(|id| (1..=256).contains(&id.len()))
            {
                return Err(invalid("vendor_session_id"));
            }
            if self.connect_url.is_some() {
                return Err(invalid("connect_url"));
            }
        } else {
            if self.token.is_empty() {
                return Err(invalid("token"));
            }
            if self.token_ref.is_empty() {
                return Err(invalid("token_ref"));
            }
            if self.answer_sdp.is_some() {
                return Err(invalid("answer_sdp"));
            }
            if self.vendor_session_id.is_some() {
                return Err(invalid("vendor_session_id"));
            }
        }
        Ok(())
    }
    fn is_gemini_live(&self) -> bool {
        self.protocol.as_str() == "gemini_live"
    }
    fn is_openai_live(&self) -> bool {
        self.protocol.as_str() == "openai_live"
    }
}
impl std::fmt::Debug for TokenAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("TokenAnswer");
        debug
            .field("token", &"[REDACTED]")
            .field("token_ref", &self.token_ref)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("provider", &self.provider)
            .field("model", &self.model);
        // The URL contains the pass, so it is as secret as the token.
        debug
            .field(
                "connect_url",
                &self.connect_url.as_ref().map(|_| "[REDACTED]"),
            )
            .field("protocol", &self.protocol)
            .field("interaction_id", &self.interaction_id)
            .field(
                "answer_sdp",
                &self.answer_sdp.as_ref().map(|_| "[REDACTED]"),
            )
            .field("vendor_session_id", &self.vendor_session_id)
            .finish()
    }
}

wire_struct!(
    #[serde(deny_unknown_fields)]
    CallStartedRequest {
        call_id: String,
        token_ref: String,
        vendor_session_id: String
    }
);
wire_struct!(CallStartedAnswer {
    call_id: String,
    vendor_session_id: String
});
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct CallEndedRequest {
    pub call_id: String,
    #[serde(
        rename = "final",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub final_report: Option<FinalReport>,
    /// The caller's measured camera-on time, only on an `openai_live` call
    /// (`media.realtime.video`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub video_ms: Option<u64>,
}

impl CallEndedRequest {
    pub fn new(call_id: String) -> Self {
        Self {
            call_id,
            final_report: None,
            video_ms: None,
        }
    }
    pub fn with_final_report(mut self, final_report: FinalReport) -> Self {
        self.final_report = Some(final_report);
        self
    }
    pub fn with_video_ms(mut self, video_ms: u64) -> Self {
        self.video_ms = Some(video_ms);
        self
    }
    /// Check bounds only. Whether `final` or `video_ms` suits the call's protocol
    /// is the provider's check (`media.realtime.end`).
    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
        if self.video_ms.is_some_and(|ms| ms > VIDEO_MS_MAX) {
            return Err(invalid("video_ms"));
        }
        if encoded_len(self)? > 1_048_576 {
            return Err(invalid("params"));
        }
        if let Some(final_report) = &self.final_report {
            if final_report.reports.len() > 64 {
                return Err(invalid("final.reports"));
            }
            for (index, report) in final_report.reports.iter().enumerate() {
                report.validate().map_err(|error| {
                    let path = format!("final.reports[{index}]");
                    invalid(match error.field.as_deref() {
                        None | Some("params") => path,
                        Some(field) => format!("{path}.{field}"),
                    })
                })?;
            }
        }
        Ok(())
    }
}

wire_struct!(#[serde(deny_unknown_fields)] FinalReport { reports: Vec<CallReportBody> });

const TEXT_MAX: usize = 16_384;

pub const ASK_TIMEOUT_RESULT: &str = "Lookup timed out. Offer to look into it properly instead.";
pub const HAND_OFF_TIMEOUT_RESULT: &str = "Delivery not confirmed.";
pub const HAND_OFF_EMPTY_RESULT: &str = "Nothing new to pass on.";

/// The prefix Google may put in front of a function's name in a `gemini_live`
/// `function_call` event (`media.realtime.tool_call`).
pub const GEMINI_TOOL_PREFIX: &str = "thinker:";

/// The function's own name: `thinker:hand_off` and `hand_off` both give
/// `hand_off`.
///
/// A caller returns its `function_result` to the vendor under this name, because
/// the vendor closes the connection with an error when the result carries the
/// prefixed one.
pub fn tool_name_without_prefix(name: &str) -> &str {
    name.strip_prefix(GEMINI_TOOL_PREFIX).unwrap_or(name)
}

wire_struct!(
    #[serde(deny_unknown_fields)]
    ToolCallRequest {
        call_id: String,
        tool_call_id: String,
        name: WatchTool,
        arguments: Value,
        elapsed_ms: u64,
    }
);

impl ToolCallRequest {
    /// The tool the caller asks for, without the vendor's prefix. Use it instead
    /// of `name` to run the tool, to fill the watch event and to compare a repeat.
    pub fn tool(&self) -> WatchTool {
        WatchTool::new(tool_name_without_prefix(self.name.as_str()))
    }

    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
        if !(1..=256).contains(&self.tool_call_id.len()) {
            return Err(invalid("tool_call_id"));
        }
        if !self.arguments.is_object() || encoded_len(&self.arguments)? > 65_536 {
            return Err(invalid("arguments"));
        }
        Ok(())
    }
}

wire_struct!(ToolCallAnswer {
    result: String,
    is_error: bool
});

impl ToolCallAnswer {
    pub fn validate(&self) -> CheckResult {
        if self.result.len() > TEXT_MAX {
            return Err(invalid("result"));
        }
        Ok(())
    }
}

open_enum!(TranscriptSpeaker { Person => "person", Voice => "voice" });

wire_struct!(
    #[serde(deny_unknown_fields)]
    TranscriptLine {
        line_id: String,
        speaker: TranscriptSpeaker,
        text: String,
    }
);

wire_struct!(#[serde(deny_unknown_fields)] CallReportBody {
    seq: u64,
    usage: Vec<Value>,
    transcript: Vec<TranscriptLine>,
    said: Vec<String>,
});

impl CallReportBody {
    /// Validate the encoded report body (seq, usage, transcript and said), without call_id.
    pub fn validate(&self) -> CheckResult {
        self.as_ref().validate()
    }

    fn as_ref(&self) -> ReportBodyRef<'_> {
        ReportBodyRef {
            seq: self.seq,
            usage: &self.usage,
            transcript: &self.transcript,
            said: &self.said,
        }
    }
}

wire_struct!(#[serde(deny_unknown_fields)] CallReportRequest {
    call_id: String,
    seq: u64,
    usage: Vec<Value>,
    transcript: Vec<TranscriptLine>,
    said: Vec<String>,
});

impl CallReportRequest {
    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
        ReportBodyRef {
            seq: self.seq,
            usage: &self.usage,
            transcript: &self.transcript,
            said: &self.said,
        }
        .validate()
    }

    pub fn into_body(self) -> CallReportBody {
        CallReportBody::new(self.seq, self.usage, self.transcript, self.said)
    }
}

#[derive(serde::Serialize)]
struct ReportBodyRef<'a> {
    seq: u64,
    usage: &'a [Value],
    transcript: &'a [TranscriptLine],
    said: &'a [String],
}

impl ReportBodyRef<'_> {
    fn validate(&self) -> CheckResult {
        if self.seq == 0 {
            return Err(invalid("seq"));
        }
        if self.usage.len() > 64 {
            return Err(invalid("usage"));
        }
        for (index, event) in self.usage.iter().enumerate() {
            if !event.is_object() {
                return Err(invalid(format!("usage[{index}]")));
            }
        }
        if self.transcript.len() > 256 {
            return Err(invalid("transcript"));
        }
        for (index, line) in self.transcript.iter().enumerate() {
            if !(1..=128).contains(&line.line_id.len()) {
                return Err(invalid(format!("transcript[{index}].line_id")));
            }
            if line.text.len() > TEXT_MAX {
                return Err(invalid(format!("transcript[{index}].text")));
            }
        }
        for (index, id) in self.said.iter().enumerate() {
            if !valid_say_id(id) {
                return Err(invalid(format!("said[{index}]")));
            }
        }
        if encoded_len(self)? > 262_144 {
            return Err(invalid("params"));
        }
        Ok(())
    }
}

wire_struct!(CallReportAnswer { acked_seq: u64 });

/// Report state for one call. The provider owns admission, persistence and usage interpretation.
#[derive(Debug, Clone, Default)]
pub struct CallReports {
    applied: BTreeMap<u64, CallReportBody>,
    line_ids: BTreeSet<String>,
    said: BTreeSet<String>,
}

impl CallReports {
    /// Keep the original body for retries and return only newly applied content.
    pub fn apply(&mut self, body: CallReportBody) -> Result<Option<CallReportBody>, CheckError> {
        if let Some(previous) = self.applied.get(&body.seq) {
            return if previous == &body {
                Ok(None)
            } else {
                Err(invalid("seq"))
            };
        }
        body.validate()?;
        let mut delta = body.clone();
        delta
            .transcript
            .retain(|line| self.line_ids.insert(line.line_id.clone()));
        delta.said.retain(|id| self.said.insert(id.clone()));
        self.applied.insert(body.seq, body);
        Ok(Some(delta))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CallStatus {
    Ended,
}

wire_struct!(CallEndedAnswer {
    call_id: String,
    status: CallStatus
} optional {
    failure: Failure => with_failure
});
wire_struct!(
    #[serde(deny_unknown_fields)]
    WatchRequest { call_id: String }
);
open_enum!(WatchType { Started => "started", ToolCall => "tool_call", Ended => "ended", Say => "say" });
open_enum!(WatchTool { Ask => "ask", HandOff => "hand_off" });
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct WatchEvent {
    #[serde(rename = "type")]
    pub event_type: WatchType,
    pub call_id: String,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<WatchTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Why, beside `failure` (`media.failure.causes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<serde_json::Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub say_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub text: Option<String>,
}
impl WatchEvent {
    pub fn new(event_type: WatchType, call_id: String, at_ms: u64) -> Self {
        Self {
            event_type,
            call_id,
            at_ms,
            tool: None,
            failure: None,
            causes: None,
            say_id: None,
            text: None,
        }
    }
    pub fn with_tool(mut self, tool: WatchTool) -> Self {
        self.tool = Some(tool);
        self
    }
    pub fn with_failure(mut self, failure: Failure) -> Self {
        self.failure = Some(failure);
        self
    }
    pub fn with_causes(mut self, causes: serde_json::Value) -> Self {
        self.causes = Some(causes);
        self
    }
    pub fn with_say(mut self, say_id: String, text: String) -> Self {
        self.say_id = Some(say_id);
        self.text = Some(text);
        self
    }
}

/// Check type-specific members without closing the decoder to future members.
pub fn check_watch_event(event: &WatchEvent) -> CheckResult {
    if event.tool.is_some() && event.event_type != WatchType::ToolCall {
        return Err(invalid("tool"));
    }
    if event.event_type == WatchType::Say {
        if !event.say_id.as_deref().is_some_and(valid_say_id) {
            return Err(invalid("say_id"));
        }
        if !event
            .text
            .as_ref()
            .is_some_and(|text| text.len() <= TEXT_MAX)
        {
            return Err(invalid("text"));
        }
    } else if event.say_id.is_some() {
        return Err(invalid("say_id"));
    } else if event.text.is_some() {
        return Err(invalid("text"));
    }
    Ok(())
}

fn invalid(field: impl Into<String>) -> CheckError {
    CheckError::new("invalid_params").with_field(field)
}

fn valid_say_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_graphic())
}
