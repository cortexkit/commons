//! Immutable display records for keyed wake sends. No storage or row lookup is performed here.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{schema::validate_id, ErrorBody, InvalidParams, Principal};

pub const WAKE_RECORD_WRITER_CAPABILITY: &str = "wake-record-writer/v1";
pub const WAKE_RECORD_DISPLAY_CAPABILITY: &str = "wake-record-display/v1";
pub const MAX_WAKE_RECORD_BYTES: usize = 16 * 1024;
pub const MAX_WAKE_ITEMS: usize = 64;
pub const MAX_WAKE_EXCERPT_CHARS: usize = 200;
pub const WAKE_RETENTION_DAYS: u64 = 180;

const MAX_ASK_TEXT_CHARS: usize = 200;
const MAX_ASK_OPTION_CHARS: usize = 80;
const MAX_CHAT_SOURCE_TEXT_CHARS: usize = 80;

/// Registry identity and optional fallback name, using the fleet's agent_id/display_name concepts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WakeAgent {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl WakeAgent {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            display_name: None,
        }
    }

    pub fn check(&self) -> Result<(), InvalidParams> {
        let suffix = self.agent_id.strip_prefix("agent_").unwrap_or("");
        if ![8, 16].contains(&suffix.len())
            || !suffix
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(InvalidParams::new("agent_id"));
        }
        Ok(())
    }
}

/// An open item kind and its refs. Readers retain unfamiliar kinds for plain cards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WakeItem {
    pub kind: String,
    pub refs: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<WakeAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<WakeAgent>,
    pub at: i64,
    pub excerpt: String,
}

impl WakeItem {
    pub fn new(
        kind: impl Into<String>,
        refs: Map<String, Value>,
        at: i64,
        excerpt: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            refs,
            from: None,
            to: None,
            at,
            excerpt: excerpt.into(),
        }
    }

    pub fn check(&self) -> Result<(), InvalidParams> {
        if self.excerpt.chars().count() > MAX_WAKE_EXCERPT_CHARS {
            return Err(InvalidParams::new("excerpt"));
        }
        for (field, agent) in [("from", &self.from), ("to", &self.to)] {
            if let Some(agent) = agent {
                agent.check().map_err(|_| InvalidParams::new(field))?;
            }
        }
        if let Some(source) = self.refs.get("source") {
            if self.kind != "notice"
                || self.refs.get("family").and_then(Value::as_str) != Some("chat_message")
            {
                return Err(InvalidParams::new("refs.source"));
            }
            check_chat_source(source)?;
        }
        match self.kind.as_str() {
            "peer_message" => {
                // Any opaque id: core also delivers room invites and removals as peer
                // messages, and their ids are not `pm_…`.
                self.id("id")?;
                if self.from.is_none() {
                    return Err(InvalidParams::new("from"));
                }
                if self.to.is_none() {
                    return Err(InvalidParams::new("to"));
                }
            }
            "room_post" => {
                self.id("room")?;
                let first = self.sequence("first_seq")?;
                let last = self.sequence("last_seq")?;
                if first > last {
                    return Err(InvalidParams::new("refs.last_seq"));
                }
            }
            "worker_question" => {
                self.id("ask")?;
                self.id("task")?;
            }
            "work_result" => {
                self.id("task")?;
                for field in ["run", "item"] {
                    if self.refs.contains_key(field) {
                        self.id(field)?;
                    }
                }
            }
            "sidekick_answer" => {
                self.id("id")?;
            }
            "approval_card" => {
                let id = self.id("id")?;
                if !(id.starts_with("acc_") || id.starts_with("el_"))
                    || id
                        .split_once('_')
                        .is_none_or(|(_, suffix)| suffix.is_empty())
                {
                    return Err(InvalidParams::new("refs.id"));
                }
            }
            "ask_answer" => self.check_ask_answer()?,
            "notice" => {
                self.id("family")?;
                if self
                    .refs
                    .get("title")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(InvalidParams::new("refs.title"));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Writers use the closed vocabulary even though readers accept future kinds.
    pub fn check_writer(&self) -> Result<(), InvalidParams> {
        self.check()?;
        match self.kind.as_str() {
            "peer_message" | "room_post" | "worker_question" | "work_result"
            | "sidekick_answer" | "approval_card" | "ask_answer" | "notice" => Ok(()),
            _ => Err(InvalidParams::new("kind")),
        }
    }

    fn check_ask_answer(&self) -> Result<(), InvalidParams> {
        if !self.id("ask")?.starts_with("ask_") {
            return Err(InvalidParams::new("refs.ask"));
        }
        check_plain_text(
            self.refs.get("question"),
            "refs.question",
            1,
            MAX_ASK_TEXT_CHARS,
        )?;
        if !matches!(
            self.refs.get("by").and_then(Value::as_str),
            Some("person" | "default")
        ) {
            return Err(InvalidParams::new("refs.by"));
        }
        if self.refs.contains_key("round") && self.sequence("round")? < 2 {
            return Err(InvalidParams::new("refs.round"));
        }
        let (kind, value) = self
            .refs
            .get("answer")
            .and_then(Value::as_object)
            .filter(|answer| answer.len() == 1)
            .and_then(|answer| answer.iter().next())
            .ok_or_else(|| InvalidParams::new("refs.answer"))?;
        match kind.as_str() {
            "option" => {
                check_plain_text(Some(value), "refs.answer.option", 1, MAX_ASK_OPTION_CHARS)
            }
            "text" => check_plain_text(Some(value), "refs.answer.text", 0, MAX_ASK_TEXT_CHARS),
            "form" => check_ask_form(value),
            _ => Err(InvalidParams::new("refs.answer")),
        }
    }

    fn id(&self, field: &str) -> Result<&str, InvalidParams> {
        opaque_id(self.refs.get(field)).ok_or_else(|| InvalidParams::new(format!("refs.{field}")))
    }

    fn sequence(&self, field: &str) -> Result<u64, InvalidParams> {
        self.refs
            .get(field)
            .and_then(Value::as_u64)
            .ok_or_else(|| InvalidParams::new(format!("refs.{field}")))
    }
}

fn opaque_id(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|id| validate_id(id))
}

fn check_plain_text(
    value: Option<&Value>,
    field: &str,
    min: usize,
    max: usize,
) -> Result<(), InvalidParams> {
    if value
        .and_then(Value::as_str)
        .is_some_and(|text| (min..=max).contains(&text.chars().count()))
    {
        Ok(())
    } else {
        Err(InvalidParams::new(field))
    }
}

fn check_ask_form(value: &Value) -> Result<(), InvalidParams> {
    let form = value
        .as_object()
        .filter(|form| form.len() == 2)
        .ok_or_else(|| InvalidParams::new("refs.answer.form"))?;
    let total = form
        .get("total")
        .and_then(Value::as_u64)
        .filter(|total| (1..=6).contains(total))
        .ok_or_else(|| InvalidParams::new("refs.answer.form.total"))?;
    form.get("answered")
        .and_then(Value::as_u64)
        .filter(|answered| *answered <= total)
        .ok_or_else(|| InvalidParams::new("refs.answer.form.answered"))?;
    Ok(())
}

fn check_chat_source(value: &Value) -> Result<(), InvalidParams> {
    let source = check_source_object(
        Some(value),
        "refs.source",
        &["platform", "place", "thread_id", "sender", "turn_id"],
    )?;
    let place = check_source_object(
        source.get("place"),
        "refs.source.place",
        &["kind", "id", "name"],
    )?;
    let sender = check_source_object(
        source.get("sender"),
        "refs.source.sender",
        &["account_id", "name", "handle"],
    )?;

    for (field, value) in [
        ("refs.source.platform", source.get("platform")),
        ("refs.source.place.kind", place.get("kind")),
        ("refs.source.place.id", place.get("id")),
        ("refs.source.sender.account_id", sender.get("account_id")),
        ("refs.source.turn_id", source.get("turn_id")),
    ] {
        if opaque_id(value).is_none() {
            return Err(InvalidParams::new(field));
        }
    }
    if source
        .get("thread_id")
        .is_some_and(|id| opaque_id(Some(id)).is_none())
    {
        return Err(InvalidParams::new("refs.source.thread_id"));
    }
    for (field, value) in [
        ("refs.source.place.name", place.get("name")),
        ("refs.source.sender.name", sender.get("name")),
        ("refs.source.sender.handle", sender.get("handle")),
    ] {
        if value.is_some() {
            check_plain_text(value, field, 1, MAX_CHAT_SOURCE_TEXT_CHARS)?;
        }
    }
    Ok(())
}

fn check_source_object<'a>(
    value: Option<&'a Value>,
    field: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, InvalidParams> {
    let object = value
        .and_then(Value::as_object)
        .ok_or_else(|| InvalidParams::new(field))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(InvalidParams::new(format!("{field}.{key}")));
    }
    Ok(object)
}

/// Display-only pointer to a notice record under `(session, writer, id)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct NoticeRecordRef {
    pub writer: String,
    pub id: String,
}

impl NoticeRecordRef {
    pub fn new(writer: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            writer: writer.into(),
            id: id.into(),
        }
    }

    pub fn check(&self) -> Result<(), InvalidParams> {
        for (field, value) in [("writer", &self.writer), ("id", &self.id)] {
            if !validate_id(value) {
                return Err(InvalidParams::new(format!("notice_record.{field}")));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WakeRecord {
    pub items: Vec<WakeItem>,
    #[serde(
        default,
        rename = "omittedItems",
        skip_serializing_if = "Option::is_none"
    )]
    pub omitted_items: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_record: Option<NoticeRecordRef>,
}

impl WakeRecord {
    pub fn new(items: Vec<WakeItem>) -> Self {
        Self {
            items,
            omitted_items: None,
            notice_record: None,
        }
    }

    /// Reader validation preserves unknown kinds but never accepts invalid known refs.
    pub fn check(&self) -> Result<(), ErrorBody> {
        self.bytes()?;
        if let Some(notice_record) = &self.notice_record {
            notice_record.check().map_err(|error| error.refusal())?;
        }
        for item in &self.items {
            item.check().map_err(|error| error.refusal())?;
        }
        Ok(())
    }

    pub fn check_writer(&self) -> Result<(), ErrorBody> {
        self.check()?;
        for item in &self.items {
            item.check_writer().map_err(|error| error.refusal())?;
        }
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>, ErrorBody> {
        let bytes = serde_jcs::to_vec(self).map_err(|_| InvalidParams::new("body").refusal())?;
        if self.items.len() > MAX_WAKE_ITEMS || bytes.len() > MAX_WAKE_RECORD_BYTES {
            return Err(
                ErrorBody::new(crate::DISPLAY_TOO_LARGE, "wake record exceeds the limit")
                    .with_detail(json!({"kind":"wake", "max_bytes":MAX_WAKE_RECORD_BYTES})),
            );
        }
        Ok(bytes)
    }
}

/// Separate params for the same display.write operation; identity comes only from the route.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WakeWrite {
    pub kind: String,
    pub runner: Principal,
    pub session: String,
    pub send_id: String,
    pub body: WakeRecord,
}

impl WakeWrite {
    pub fn new(
        runner: Principal,
        session: impl Into<String>,
        send_id: impl Into<String>,
        body: WakeRecord,
    ) -> Self {
        Self {
            kind: "wake".into(),
            runner,
            session: session.into(),
            send_id: send_id.into(),
            body,
        }
    }

    /// The principal must be the daemon-attested route opener, never a payload claim.
    pub fn check(&self, writer: &Principal) -> Result<Vec<u8>, ErrorBody> {
        crate::check_writer(writer)?;
        if self.kind != "wake" {
            return Err(InvalidParams::new("kind").refusal());
        }
        for (field, value) in [("session", &self.session), ("send_id", &self.send_id)] {
            if !validate_id(value) {
                return Err(InvalidParams::new(field).refusal());
            }
        }
        self.body.check_writer()?;
        self.body.bytes()
    }
}

/// Session-qualified storage key, distinct from a row's cross-session lookup pair.
pub fn wake_idempotency_key(
    writer: &Principal,
    write: &WakeWrite,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_jcs::to_vec(&(&write.session, writer, &write.send_id))
}
