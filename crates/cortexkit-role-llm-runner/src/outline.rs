//! `session.outline`: ordered transcript facts without message contents (CONTRACT §4.10).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::display::{DisplayEntry, DisplayPart, RunnerEntry, ToolCallPart};
use crate::message_marks::SpeaksFor;
use crate::read::{ReadMessage, RunAttribution, ToolTime};
use crate::reply_method::ReplyMethod;

pub const DEFAULT_LIMIT: u64 = 200;
pub const MAX_LIMIT: u64 = 1_000;
pub const MAX_PATTERNS: usize = 16;
pub const MAX_STRETCH_CALL_NAMES: usize = 64;

/// A strict outline seek. No position asks for the newest page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OutlineRequest {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "from_ordinal"
    )]
    pub from_ordinal: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "before_ordinal"
    )]
    pub before_ordinal: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "select"
    )]
    pub select: Option<Select>,
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "stretches"
    )]
    pub stretches: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "limit"
    )]
    pub limit: Option<u64>,
}

macro_rules! request_members {
    ($($name:ident: $ty:ty => $value:ty),+ $(,)?) => {$ (
        fn $name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<$ty, D::Error> {
            <$value>::deserialize(deserializer)
                .map(Into::into)
                .map_err(|error| D::Error::custom(format_args!("{}: {error}", stringify!($name))))
        }
    )+};
}

request_members! {
    from_ordinal: Option<u64> => u64,
    before_ordinal: Option<u64> => u64,
    select: Option<Select> => Select,
    stretches: bool => bool,
    limit: Option<u64> => u64,
}

impl OutlineRequest {
    pub fn newest() -> Self {
        Self::default()
    }

    pub fn from_ordinal(ordinal: u64) -> Self {
        Self {
            from_ordinal: Some(ordinal),
            ..Self::default()
        }
    }

    pub fn before_ordinal(ordinal: u64) -> Self {
        Self {
            before_ordinal: Some(ordinal),
            ..Self::default()
        }
    }

    pub fn with_select(mut self, select: Select) -> Self {
        self.select = Some(select);
        self
    }

    pub fn with_stretches(mut self, stretches: bool) -> Self {
        self.stretches = stretches;
        self
    }

    pub fn with_limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Validate parameters independently of storage. The runner must still
    /// resolve a specified ordinal and refuse a missing one as `unknown_ordinal`.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.from_ordinal.is_some() && self.before_ordinal.is_some() {
            return Err("before_ordinal");
        }
        if !(1..=MAX_LIMIT).contains(&self.limit.unwrap_or(DEFAULT_LIMIT)) {
            return Err("limit");
        }
        if let Some(select) = &self.select {
            select.check()?;
        }
        Ok(())
    }

    fn fits(&self, message: &Message) -> bool {
        self.select
            .as_ref()
            .is_none_or(|select| select.fits(message))
    }
}

/// A disjunction of patterns. Each pattern is a conjunction of its members.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Select {
    pub any: Vec<Pattern>,
}

impl Select {
    pub fn new(any: Vec<Pattern>) -> Self {
        Self { any }
    }

    pub fn check(&self) -> Result<(), &'static str> {
        if !(1..=MAX_PATTERNS).contains(&self.any.len()) || self.any.iter().any(Pattern::is_empty) {
            return Err("select");
        }
        Ok(())
    }

    pub fn fits(&self, message: &Message) -> bool {
        self.any.iter().any(|pattern| pattern.fits(message))
    }
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Pattern {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub roles: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub sender: Option<Sender>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub notice: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub files: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub text: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub reply_methods: Option<Vec<ReplyMethodMatch>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub calls: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub notices: Option<Notices>,
}

impl Pattern {
    pub fn new() -> Self {
        Self::default()
    }

    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    fn fits(&self, message: &Message) -> bool {
        self.roles
            .as_ref()
            .is_none_or(|roles| roles.contains(&message.role))
            && self.sender.as_ref().is_none_or(|sender| match sender {
                Sender::None => message.sender.is_none(),
                Sender::Any => message.sender.is_some(),
                Sender::Modules(ids) => message.sender.as_ref().is_some_and(|id| ids.contains(id)),
            })
            && self.notice.is_none_or(|notice| notice == message.notice)
            && self.files.is_none_or(|files| files == (message.files > 0))
            && self
                .text
                .is_none_or(|text| text == (message.text_bytes > 0 && !message.closing_only))
            && self.reply_methods.as_ref().is_none_or(|methods| {
                methods.contains(&ReplyMethodMatch::from(message.reply_method))
            })
            && self
                .calls
                .as_ref()
                .is_none_or(|names| message.calls.iter().any(|call| names.contains(&call.name)))
            && self.notices.as_ref().is_none_or(|notices| match notices {
                Notices::Any => !message.notices.is_empty(),
                Notices::Modules(ids) => message
                    .notices
                    .iter()
                    .any(|notice| ids.contains(&notice.sender)),
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sender {
    None,
    Any,
    Modules(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notices {
    Any,
    Modules(Vec<String>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ModuleMatch {
    Keyword(String),
    Modules(Vec<String>),
}

impl<'de> Deserialize<'de> for Sender {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match ModuleMatch::deserialize(deserializer)? {
            ModuleMatch::Keyword(word) if word == "none" => Ok(Self::None),
            ModuleMatch::Keyword(word) if word == "any" => Ok(Self::Any),
            ModuleMatch::Modules(ids) => Ok(Self::Modules(ids)),
            ModuleMatch::Keyword(word) => Err(D::Error::unknown_variant(&word, &["none", "any"])),
        }
    }
}

impl Serialize for Sender {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::None => serializer.serialize_str("none"),
            Self::Any => serializer.serialize_str("any"),
            Self::Modules(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Notices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match ModuleMatch::deserialize(deserializer)? {
            ModuleMatch::Keyword(word) if word == "any" => Ok(Self::Any),
            ModuleMatch::Modules(ids) => Ok(Self::Modules(ids)),
            ModuleMatch::Keyword(word) => Err(D::Error::unknown_variant(&word, &["any"])),
        }
    }
}

impl Serialize for Notices {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Any => serializer.serialize_str("any"),
            Self::Modules(ids) => ids.serialize(serializer),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReplyMethodMatch {
    Say,
    Text,
    None,
}

impl<'de> Deserialize<'de> for ReplyMethodMatch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "say" => Ok(Self::Say),
            "text" => Ok(Self::Text),
            "none" => Ok(Self::None),
            word => Err(D::Error::unknown_variant(word, &["say", "text", "none"])),
        }
    }
}

impl From<Option<ReplyMethod>> for ReplyMethodMatch {
    fn from(method: Option<ReplyMethod>) -> Self {
        match method {
            Some(ReplyMethod::Say) => Self::Say,
            Some(ReplyMethod::Text) => Self::Text,
            None => Self::None,
        }
    }
}

/// A one-page snapshot, oldest first in either seek direction.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct OutlinePage {
    pub entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered: Option<Covered>,
    pub older: bool,
    pub newer: bool,
    pub history_version: u64,
    pub incarnation: String,
}

impl OutlinePage {
    pub fn new(history_version: u64, incarnation: impl Into<String>) -> Self {
        Self {
            entries: Vec::new(),
            covered: None,
            older: false,
            newer: false,
            history_version,
            incarnation: incarnation.into(),
        }
    }
}

/// Inclusive bounds, including any unlisted positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Covered {
    pub from: u64,
    pub through: u64,
}

impl Covered {
    pub fn new(from: u64, through: u64) -> Self {
        Self { from, through }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
// A page is mostly messages, so boxing them would only add an allocation for each one.
#[allow(clippy::large_enum_variant)]
pub enum Entry {
    Message(Message),
    Stretch(Stretch),
    /// An entry from a newer runner whose shape a reader does not interpret.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Message {
    pub ordinal: u64,
    pub mid: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<SpeaksFor>,
    /// How many sends the host stored in this one message. `sender`,
    /// `speaks_for`, `notice` and the marks name only the first of them, so a
    /// reader that looks for a person's words reads such a message in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_entry: Option<RunnerEntry>,
    pub text_bytes: u64,
    #[serde(default, skip_serializing_if = "zero")]
    pub files: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closing_only: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::reply_method::deserialize_optional"
    )]
    pub reply_method: Option<ReplyMethod>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallCount>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<NoticeMark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_mark: Option<String>,
    #[serde(default, rename = "final", skip_serializing_if = "std::ops::Not::not")]
    pub is_final: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_mark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_mark: Option<String>,
    /// Pieces of reasoning with something to read in them.
    #[serde(default, skip_serializing_if = "zero")]
    pub thoughts: u64,
}

fn zero(count: &u64) -> bool {
    *count == 0
}

impl Message {
    pub fn new(
        ordinal: u64,
        mid: impl Into<String>,
        role: impl Into<String>,
        text_bytes: u64,
    ) -> Self {
        Self {
            ordinal,
            mid: mid.into(),
            role: role.into(),
            at: None,
            done_at: None,
            sender: None,
            speaks_for: None,
            joined: None,
            notice: false,
            runner_entry: None,
            text_bytes,
            files: 0,
            closing_only: false,
            reply_method: None,
            calls: Vec::new(),
            notices: Vec::new(),
            run_mark: None,
            is_final: false,
            send_mark: None,
            client_mark: None,
            thoughts: 0,
        }
    }

    /// Whether a module sent this message. Notices that rode along on tool
    /// results belong to their call and are no messages of their own.
    fn arrived(&self) -> bool {
        self.role == "user" && (self.notice || self.sender.is_some())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CallCount {
    pub name: String,
    pub count: u64,
    #[serde(default, skip_serializing_if = "zero")]
    pub failed: u64,
    #[serde(default, skip_serializing_if = "zero")]
    pub unanswered: u64,
}

impl CallCount {
    pub fn new(name: impl Into<String>, count: u64) -> Self {
        Self {
            name: name.into(),
            count,
            failed: 0,
            unanswered: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct NoticeMark {
    pub sender: String,
    pub send_mark: String,
    pub text_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<SpeaksFor>,
}

impl NoticeMark {
    pub fn new(sender: impl Into<String>, send_mark: impl Into<String>, text_bytes: u64) -> Self {
        Self {
            sender: sender.into(),
            send_mark: send_mark.into(),
            text_bytes,
            speaks_for: None,
        }
    }
}

/// The raw facts the display projection alone does not carry. A writer can
/// borrow them from the stored message without constructing a raw wire entry.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct MessageFacts<'a> {
    pub run: Option<&'a RunAttribution>,
    pub send_id: Option<&'a str>,
    pub created_at: Option<u64>,
    pub completed_at: Option<u64>,
    pub tool_times: &'a [ToolTime],
}

impl MessageFacts<'_> {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<'a> From<&'a ReadMessage> for MessageFacts<'a> {
    fn from(raw: &'a ReadMessage) -> Self {
        Self {
            run: raw.run.as_ref(),
            send_id: raw.send_id.as_deref(),
            created_at: raw.created_at,
            completed_at: raw.completed_at,
            tool_times: &raw.tool_times,
        }
    }
}

/// How a call ended. No recorded end yet is represented by `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallEnd {
    Answered,
    Failed,
    Unanswered,
}

/// The first 16 hexadecimal digits of SHA-256, with no change to the id's bytes.
pub fn mark(id: &str) -> String {
    let mut mark = String::with_capacity(16);
    for byte in &Sha256::digest(id.as_bytes())[..8] {
        write!(mark, "{byte:02x}").expect("writing to String cannot fail");
    }
    mark
}

/// Derive index facts from a display entry projected without `limits`. The
/// lookup supplies call ends not recorded on this row (often in a later row).
/// It is scoped to this message: a tool call id alone is not session-unique.
pub fn message(
    entry: &DisplayEntry,
    facts: MessageFacts<'_>,
    mut call_end: impl FnMut(&ToolCallPart) -> Option<CallEnd>,
) -> Message {
    let row = &entry.row;
    // Some hosts keep the results of calls in `user` messages. Sealed history says
    // `tool` for them, and a reader that asks for `user` wants people's words.
    let only_results = row.role == "user"
        && !row.parts.is_empty()
        && row
            .parts
            .iter()
            .all(|part| matches!(part, DisplayPart::ToolResult(_)));
    let role = if only_results { "tool" } else { &row.role };
    let mut out = Message::new(entry.ordinal, &entry.mid, role, 0);
    out.at = Some(facts.created_at.unwrap_or(entry.written_at));
    out.done_at = facts.completed_at;
    out.sender.clone_from(&row.sender);
    out.speaks_for.clone_from(&row.speaks_for);
    out.joined = (!row.joined_sends.is_empty()).then_some(row.joined_sends.len() as u64);
    out.notice = row.notice;
    out.runner_entry.clone_from(&row.runner_entry);
    out.reply_method = row.reply_method;
    out.run_mark = facts.run.map(|run| mark(&run.run_id));
    out.is_final = facts.run.is_some_and(|run| run.is_final);
    out.send_mark = facts.send_id.map(mark);
    out.client_mark = row.client_message_id.as_deref().map(mark);
    out.notices = row
        .notices
        .iter()
        .map(|notice| NoticeMark {
            sender: notice.sender.clone(),
            send_mark: mark(&notice.send_id),
            text_bytes: notice.text.len() as u64,
            speaks_for: notice.speaks_for.clone(),
        })
        .collect();

    let times: HashMap<_, _> = facts
        .tool_times
        .iter()
        .map(|time| (time.tool_call_id.as_str(), time))
        .collect();
    let local_results: HashMap<_, _> = row
        .parts
        .iter()
        .filter_map(|part| match part {
            DisplayPart::ToolResult(result) => {
                Some((result.tool_call_id.as_str(), result.is_error))
            }
            _ => None,
        })
        .collect();
    let mut names = HashMap::new();
    let word = row.turn_end_word.as_ref().and_then(|stamp| stamp.word());
    let mut text = String::new();
    let mut tool_follows = false;
    for part in &row.parts {
        match part {
            DisplayPart::Text(part) if !part.host => {
                out.text_bytes += part.text.len() as u64;
                if word.is_some() {
                    text.push_str(&part.text);
                    if !part.text.trim().is_empty() {
                        tool_follows = false;
                    }
                }
            }
            DisplayPart::File(_) => out.files += 1,
            // A provider can keep its reasoning to itself and send an empty part.
            DisplayPart::Reasoning(part) if !part.text.trim().is_empty() => out.thoughts += 1,
            DisplayPart::ToolCall(call) => {
                tool_follows = true;
                let id = call.tool_call_id.as_str();
                let time = times.get(id).copied();
                let name = time
                    .and_then(|time| time.name.as_deref())
                    .unwrap_or(&call.name);
                let index = *names.entry(name).or_insert_with(|| {
                    out.calls.push(CallCount::new(name, 0));
                    out.calls.len() - 1
                });
                let count = &mut out.calls[index];
                count.count += 1;
                use crate::live::tool_outcomes;
                let recorded = match time
                    .and_then(|time| time.outcome.as_deref())
                    .or(call.outcome.as_deref())
                {
                    Some(tool_outcomes::ERROR) => Some(CallEnd::Failed),
                    Some(tool_outcomes::OK) => Some(CallEnd::Answered),
                    Some(
                        tool_outcomes::CANCELLED
                        | tool_outcomes::INTERRUPTED
                        | tool_outcomes::DENIED,
                    ) => Some(CallEnd::Unanswered),
                    _ => None,
                };
                // A synthetic error result does not turn a call the provider
                // never answered into a failed answer.
                let end = if time.is_some_and(|time| time.unanswered.is_some())
                    || call.unanswered.is_some()
                {
                    Some(CallEnd::Unanswered)
                } else {
                    recorded.or_else(|| call_end(call)).or_else(|| {
                        local_results.get(id).map(|&error| {
                            if error {
                                CallEnd::Failed
                            } else {
                                CallEnd::Answered
                            }
                        })
                    })
                };
                match end {
                    Some(CallEnd::Failed) => count.failed += 1,
                    Some(CallEnd::Unanswered) => count.unanswered += 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out.closing_only = !tool_follows
        && word.is_some_and(|word| crate::turn_end_word::is_closing_line(&text, word));
    out
}

/// A stretch endpoint names a message that actually contributes to the stretch.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Point {
    pub ordinal: u64,
    pub mid: String,
}

impl Point {
    pub fn new(ordinal: u64, mid: impl Into<String>) -> Self {
        Self {
            ordinal,
            mid: mid.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Stretch {
    pub from: Point,
    pub through: Point,
    pub messages: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallCount>,
    #[serde(default, skip_serializing_if = "zero")]
    pub other_calls: u64,
    #[serde(default, skip_serializing_if = "zero")]
    pub thoughts: u64,
    /// Messages that reached the chat from a module.
    #[serde(default, skip_serializing_if = "zero")]
    pub arrivals: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
}

impl Stretch {
    pub fn from_message(message: Message) -> Self {
        let arrivals = u64::from(message.arrived());
        let point = Point::new(message.ordinal, message.mid);
        let (calls, other_calls) = stretch_counts(message.calls, 0);
        Self {
            from: point.clone(),
            through: point,
            messages: 1,
            calls,
            other_calls,
            thoughts: message.thoughts,
            arrivals,
            at: message.at,
            done_at: message.done_at,
        }
    }

    /// Join an older and a newer stretch when no listed messages lie between
    /// them. Ordinals in the gap may be unlisted.
    pub fn join(self, newer: Self) -> Self {
        let (calls, other_calls) = stretch_counts(
            self.calls.into_iter().chain(newer.calls),
            self.other_calls.saturating_add(newer.other_calls),
        );
        Self {
            from: self.from,
            through: newer.through,
            messages: self.messages.saturating_add(newer.messages),
            calls,
            other_calls,
            thoughts: self.thoughts.saturating_add(newer.thoughts),
            arrivals: self.arrivals.saturating_add(newer.arrivals),
            at: match (self.at, newer.at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
            done_at: self.done_at.max(newer.done_at),
        }
    }
}

fn stretch_counts(
    counts: impl IntoIterator<Item = CallCount>,
    mut other: u64,
) -> (Vec<CallCount>, u64) {
    // A name outside a sub-stretch's first 64 cannot be in the first 64
    // of their union, so keeping just those names is sufficient to join pages.
    let mut by_name = BTreeMap::new();
    for call in counts {
        let totals = by_name.entry(call.name).or_insert((0_u64, 0_u64, 0_u64));
        totals.0 = totals.0.saturating_add(call.count);
        totals.1 = totals.1.saturating_add(call.failed);
        totals.2 = totals.2.saturating_add(call.unanswered);
    }
    let mut calls = Vec::with_capacity(by_name.len().min(MAX_STRETCH_CALL_NAMES));
    for (name, (count, failed, unanswered)) in by_name {
        if calls.len() == MAX_STRETCH_CALL_NAMES {
            other = other.saturating_add(count);
        } else {
            calls.push(CallCount {
                name,
                count,
                failed,
                unanswered,
            });
        }
    }
    (calls, other)
}

/// One ordinal in the requested direction, even when it cannot be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[allow(clippy::large_enum_variant)] // An iterator holds one fact at a time; boxing would allocate per message.
pub enum Fact {
    Message(Message),
    Unlisted(u64),
}

impl Fact {
    pub fn ordinal(&self) -> u64 {
        match self {
            Self::Message(message) => message.ordinal,
            Self::Unlisted(ordinal) => *ordinal,
        }
    }
}

impl From<Message> for Fact {
    fn from(message: Message) -> Self {
        Self::Message(message)
    }
}

/// Fold a seek that the runner has already positioned and checked for unknown
/// ordinals. Feed facts in seek order: ascending starting at `from_ordinal`,
/// or descending from the newest or just below `before_ordinal`. Include
/// unlisted facts so they take scan budget and remain in `covered`.
///
/// `bounds` are the first and last ordinal of the entire chat in this snapshot,
/// not just the slice being scanned. Knowing them avoids reading one more fact
/// just to set a continuation flag. A budget of zero still examines one fact
/// if available, so a caller can always make progress.
pub fn page(
    facts: impl IntoIterator<Item = Fact>,
    request: &OutlineRequest,
    bounds: Option<Covered>,
    budget: usize,
    history_version: u64,
    incarnation: impl Into<String>,
) -> Result<OutlinePage, &'static str> {
    request.check()?;
    let mut page = OutlinePage::new(history_version, incarnation);
    let Some(bounds) = bounds else {
        return Ok(page);
    };
    let backward = request.from_ordinal.is_none();
    let limit = request.limit.unwrap_or(DEFAULT_LIMIT);
    let mut listed = 0;
    let mut pending: Option<Stretch> = None;
    for fact in facts.into_iter().take(budget.max(1)) {
        let ordinal = fact.ordinal();
        match &mut page.covered {
            Some(covered) if backward => covered.from = ordinal,
            Some(covered) => covered.through = ordinal,
            None => page.covered = Some(Covered::new(ordinal, ordinal)),
        }
        if let Fact::Message(message) = fact {
            if request.fits(&message) {
                page.entries.extend(pending.take().map(Entry::Stretch));
                page.entries.push(Entry::Message(message));
                listed += 1;
                if listed == limit {
                    break;
                }
            } else if request.stretches {
                let stretch = Stretch::from_message(message);
                pending = Some(match pending.take() {
                    Some(prior) if backward => stretch.join(prior),
                    Some(prior) => prior.join(stretch),
                    None => stretch,
                });
            }
        }
    }
    page.entries.extend(pending.map(Entry::Stretch));
    if let Some(covered) = page.covered {
        page.older = bounds.from < covered.from;
        page.newer = covered.through < bounds.through;
    }
    if backward {
        page.entries.reverse();
    }
    Ok(page)
}

impl OutlinePage {
    /// Check what a reader can verify without opening the transcript. A gap
    /// between entries is legal: the positions could be unlisted, or filtered
    /// out when stretches weren't asked for.
    pub fn check(&self, request: &OutlineRequest) -> Result<(), &'static str> {
        request.check()?;
        if !(1..=128).contains(&self.incarnation.len()) {
            return Err("incarnation");
        }
        let Some(covered) = self.covered else {
            return if self.entries.is_empty()
                && !self.older
                && !self.newer
                && request.from_ordinal.is_none()
            {
                Ok(())
            } else {
                Err("covered")
            };
        };
        if covered.from == 0
            || covered.from > covered.through
            || request
                .from_ordinal
                .is_some_and(|from| covered.from != from)
            || request
                .before_ordinal
                .is_some_and(|before| covered.through.checked_add(1) != Some(before))
        {
            return Err("covered");
        }
        if self.older && covered.from == 1 {
            return Err("older");
        }
        if (self.newer && covered.through == u64::MAX)
            || (request.from_ordinal.is_none() && self.newer != request.before_ordinal.is_some())
        {
            return Err("newer");
        }
        let mut last = covered.from - 1;
        let mut listed = 0;
        let mut last_stretch = false;
        for entry in &self.entries {
            let (from, through) = match entry {
                Entry::Message(message) => {
                    listed += 1;
                    if listed > request.limit.unwrap_or(DEFAULT_LIMIT) {
                        return Err("limit");
                    }
                    if !request.fits(message) {
                        return Err("select");
                    }
                    last_stretch = false;
                    (message.ordinal, message.ordinal)
                }
                Entry::Stretch(stretch) => {
                    if !request.stretches || last_stretch || !stretch.valid() {
                        return Err("stretches");
                    }
                    last_stretch = true;
                    (stretch.from.ordinal, stretch.through.ordinal)
                }
                Entry::Unknown => {
                    last_stretch = false;
                    continue;
                }
            };
            if from <= last || through > covered.through {
                return Err("entries");
            }
            last = through;
        }
        Ok(())
    }
}

impl Stretch {
    fn valid(&self) -> bool {
        self.from.ordinal > 0
            && self.from.ordinal <= self.through.ordinal
            && if self.from.ordinal == self.through.ordinal {
                self.messages == 1 && self.from.mid == self.through.mid
            } else {
                (2..=self.through.ordinal - self.from.ordinal + 1).contains(&self.messages)
            }
            && self.calls.len() <= MAX_STRETCH_CALL_NAMES
            && (self.other_calls == 0 || self.calls.len() == MAX_STRETCH_CALL_NAMES)
            && self
                .calls
                .windows(2)
                .all(|pair| pair[0].name < pair[1].name)
            && self.calls.iter().all(|call| {
                call.count > 0
                    && call.failed <= call.count
                    && call.unanswered <= call.count - call.failed
            })
    }
}
