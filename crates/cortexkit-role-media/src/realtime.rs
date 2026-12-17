use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{check_caller_id, encoded_len, errors::Failure, CheckError, CheckResult};

open_enum!(CallProtocol { OpenAiRealtime => "openai_realtime", GeminiLive => "gemini_live" });

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RealtimePurpose {
    VoiceFront,
    Dictation,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    pub call_id: String,
    pub agent_id: String,
    pub purpose: RealtimePurpose,
    pub model: String,
    pub decision_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub protocols: Option<Vec<CallProtocol>>,
}

fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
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
        }
    }

    pub fn with_protocols(mut self, protocols: Vec<CallProtocol>) -> Self {
        self.protocols = Some(protocols);
        self
    }

    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
        if let Some(protocols) = &self.protocols {
            if !(1..=8).contains(&protocols.len())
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
        Ok(())
    }

    pub fn offers_protocol(&self, protocol: &CallProtocol) -> bool {
        self.protocols.as_ref().map_or_else(
            || protocol.as_str() == "openai_realtime",
            |offered| {
                offered
                    .iter()
                    .any(|entry| entry.as_str() == protocol.as_str())
            },
        )
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TokenAnswer {
    pub token: String,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub protocol: Option<CallProtocol>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub interaction_id: Option<String>,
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
    ) -> Self {
        Self {
            token,
            token_ref,
            expires_at_ms,
            provider,
            model,
            connect_url: None,
            protocol: None,
            interaction_id: None,
        }
    }
    pub fn with_connect_url(mut self, connect_url: String) -> Self {
        self.connect_url = Some(connect_url);
        self
    }
    pub fn with_protocol(mut self, protocol: CallProtocol) -> Self {
        self.protocol = Some(protocol);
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
        Ok(())
    }
    fn is_gemini_live(&self) -> bool {
        self.protocol.as_ref().map(CallProtocol::as_str) == Some("gemini_live")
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
        if self.is_gemini_live() && self.connect_url.is_some() {
            debug.field("connect_url", &"[REDACTED]");
        } else {
            debug.field("connect_url", &self.connect_url);
        }
        debug
            .field("protocol", &self.protocol)
            .field("interaction_id", &self.interaction_id)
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
}

impl CallEndedRequest {
    pub fn new(call_id: String) -> Self {
        Self {
            call_id,
            final_report: None,
        }
    }
    pub fn with_final_report(mut self, final_report: FinalReport) -> Self {
        self.final_report = Some(final_report);
        self
    }
    pub fn validate(&self) -> CheckResult {
        check_caller_id(&self.call_id, "call_id")?;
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
