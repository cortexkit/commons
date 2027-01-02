//! `session.read` and `session.head`: the transcript reads.
//!
//! Three read modes share one request ([`ReadRequest::mode`]):
//!
//! - **tail**: no cursor. The newest page. This is the contract, not a
//!   default a runner may change.
//! - **range**: `from_ordinal`. Messages from that ordinal forward.
//! - **after**: `after_mid` with its `history_version`. Messages strictly after
//!   that message. Refused by name as `history_changed` or `unknown_mid`,
//!   never answered from the tail instead.
//!
//! Reads serve the whole active path from ordinal 1, including entries below
//! the latest host marker, read from the host's own store. `from_ordinal: 0`
//! and `from_ordinal: 1` both start at the first entry. A marker hides older
//! entries from the model, never from reads.
//!
//! A page stops at `limit` messages or at the byte cap, whichever comes
//! first, and carries `next_from_ordinal` whenever it stops before the end
//! of the transcript. Every page carries `history_version` and `incarnation`.
//!
//! A page is an ordinal range and nothing more: it is not aligned to turns,
//! runs or tool-call boundaries, so a tool call and its result may arrive on
//! different pages.
//!
use serde::{Deserialize, Deserializer, Serialize};

pub use crate::tag_read::{TagReadAnswer, TagReadRequest, TagWindow};
use serde_json::{Map, Value};

pub mod descriptors;
pub use descriptors::MediaMode;

#[cfg(test)]
mod tool_media_refs_tests {
    use super::*;
    use crate::capabilities::{MEDIA_REFS, TOOL_MEDIA_REFS};
    use serde_json::json;

    #[test]
    fn tool_media_refs_request_gate_and_wire() {
        let old = ReadRequest::range(1).with_media(MediaMode::MediaRefs);
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            r#"{"media":"media_refs","from_ordinal":1}"#
        );
        let request = old.with_tool_media(ToolMedia::Refs);
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(
            wire,
            json!({"from_ordinal":1,"media":"media_refs","tool_media":"refs"})
        );
        assert_eq!(
            serde_json::from_value::<ReadRequest>(wire).unwrap(),
            request
        );
        assert_eq!(request.check_media(&[MEDIA_REFS, TOOL_MEDIA_REFS]), Ok(()));
        assert_eq!(request.check_media(&[MEDIA_REFS]), Err("tool_media"));
        for mode in [
            None,
            Some(MediaMode::Inline),
            Some(MediaMode::Blocks),
            Some(MediaMode::Descriptors),
        ] {
            let mut request = request.clone();
            request.media = mode;
            assert_eq!(
                request.check_media(&[MEDIA_REFS, TOOL_MEDIA_REFS]),
                Err("tool_media")
            );
        }
        for bad in [
            json!(null),
            json!(false),
            json!(3),
            json!("blocks"),
            json!({}),
        ] {
            let error = serde_json::from_value::<ReadRequest>(
                json!({"media":"media_refs","tool_media":bad}),
            )
            .unwrap_err();
            assert!(error.to_string().contains("tool_media"), "{error}");
        }
    }
}

/// The `field` an `invalid_params` refusal names when a read combines
/// fields that exclude each other, or names `after_mid` without
/// `history_version`.
pub mod fields {
    pub const MEDIA: &str = "media";
    pub const TOOL_MEDIA: &str = "tool_media";
    /// `session.history`'s opaque page cursor.
    pub const CURSOR: &str = "cursor";
    /// `session.history`'s forward start, inclusive.
    pub const FROM_MID: &str = "from_mid";
    /// `session.history`'s backward end, exclusive.
    pub const BEFORE_MID: &str = "before_mid";
    /// `session.history`'s backward seek by ordinal, exclusive.
    pub const BEFORE_ORDINAL: &str = "before_ordinal";
    pub const FROM_ORDINAL: &str = "from_ordinal";
    pub const HISTORY_VERSION: &str = "history_version";
    pub const VIEW: &str = "view";
    /// The `session.read` opt-in to each assistant entry's rich UI stamp,
    /// served only by a runner declaring `rich_ui_stamp`.
    pub const INCLUDE_RICH_UI: &str = "include_rich_ui";
    /// The `session.read` opt-in to each assistant entry's reply method.
    pub const INCLUDE_REPLY_METHOD: &str = "include_reply_method";
    /// The `session.read` opt-in to what each reply's plan said about its
    /// end-of-turn word.
    pub const INCLUDE_TURN_END_WORD: &str = "include_turn_end_word";
    pub const INCLUDE_SEALED: &str = "include_sealed";
    pub const SEALED_FIRST: &str = "sealed_first";
    pub const ORDINALS: &str = "ordinals";
    pub const INCLUDE_DISPLAY_FACTS: &str = "include_display_facts";
}

/// Which list of messages a read pages through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadView {
    /// The transcript as written, with each message's final values. The
    /// default.
    Raw,
}

fn deserialize_view<'de, D>(deserializer: D) -> Result<Option<ReadView>, D::Error>
where
    D: Deserializer<'de>,
{
    crate::strict::optional(deserializer, fields::VIEW, "\"raw\"")
}

/// Tool-output media representation on an opted-in media-refs read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolMedia {
    /// Preserve structured output with media references, never media bytes.
    Refs,
}

fn deserialize_tool_media<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ToolMedia>, D::Error> {
    match Value::deserialize(d)? {
        Value::String(value) if value == "refs" => Ok(Some(ToolMedia::Refs)),
        _ => Err(serde::de::Error::custom("tool_media must be \"refs\"")),
    }
}

/// The `session.read` request.
///
/// Strict on unknown fields: absence is meaningful here (no cursor means
/// "the newest page"), so a misspelled cursor must be refused rather than
/// read as a tail request. A runner refuses a field it does not serve with
/// `invalid_params` naming it.
///
/// For a staged migration from 0.7, decoding accepts a legacy `lineage_id`
/// (absent, null or a string) and discards it; serializing omits it. It does
/// not validate continuity or replace `history_version`: an `after_mid`
/// request without that version is still refused `invalid_params` naming
/// `history_version`, so the caller fetches a fresh head and page rather than
/// reusing old ordinals. Scheduled for removal in 0.9.
///
/// Non-exhaustive so a later optional member is additive: build one with
/// [`ReadRequest::tail`], [`ReadRequest::range`] or [`ReadRequest::after`]
/// and the `with_*` setters, or decode one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReadRequest {
    #[serde(default, rename = "lineage_id", skip_serializing)]
    _lineage_id: crate::wire::DiscardedOptionalString,
    /// Payload representation; absent means `inline`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "descriptors::deserialize_media"
    )]
    pub media: Option<MediaMode>,
    /// Preserve tool-output media references. Valid only with `media_refs`
    /// and sent only to a runner declaring `tool_media_refs`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_tool_media"
    )]
    pub tool_media: Option<ToolMedia>,
    /// Read forward from this ordinal. Excludes `after_mid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ordinal: Option<u64>,
    /// Read exactly these messages: 1 to 200 ascending ordinals, in place of any
    /// other position and of `limit`. Send only to a runner declaring `session_outline`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_ordinals"
    )]
    pub ordinals: Option<Vec<u64>>,
    /// Read strictly after this message id. Requires `history_version`. A `mid`
    /// is opaque to consumers: only ever a value a page returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_mid: Option<String>,
    /// The history version the cursor came from. A mismatch is refused
    /// `history_changed`; a cut or append does not invalidate the cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_version: Option<u64>,
    /// At most this many messages. The runner may cap it lower.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// At most this many bytes of messages. The runner may cap it lower.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Add `originals` to every message a hook changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_originals: bool,
    /// The view to page through. Absent means `raw`. The value is strict: an
    /// unknown view is refused naming `view`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_view"
    )]
    pub view: Option<ReadView>,
    /// Add `rich_ui` to every assistant entry a stamped run wrote. Served
    /// only by a runner declaring `rich_ui_stamp`; any other runner refuses
    /// it as it refuses any field it does not serve, `invalid_params` naming
    /// `include_rich_ui` ([`ReadRequest::check_rich_ui`]). Absent means
    /// `false`, and a read without it is answered exactly as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_rich_ui: bool,
    /// Add each stamped assistant entry's reply method. Only served by a
    /// runner declaring `reply_method`; absent means `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_reply_method: bool,
    /// Add to each stamped assistant entry what its plan said about its
    /// end-of-turn word. Only served by a runner declaring `turn_end_stamp`;
    /// absent means `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_turn_end_word: bool,
    /// Allow a page of closed rows. Send only to a runner declaring `sealed_history`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_sealed: bool,
    /// Prefer the sealed store. Also allows closed rows, even without `include_sealed`.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "crate::sealed::deserialize_sealed_first"
    )]
    pub sealed_first: bool,
    /// Add client ids, creation/completion times, reasoning summaries and per-call times
    /// beside message bodies. Only served by a runner declaring
    /// `read_display_facts`; absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_display_facts: bool,
}

/// The most messages one list of ordinals may name.
pub const MAX_ORDINALS: usize = 200;

fn deserialize_ordinals<'de, D>(deserializer: D) -> Result<Option<Vec<u64>>, D::Error>
where
    D: Deserializer<'de>,
{
    Vec::<u64>::deserialize(deserializer)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format_args!("ordinals: {error}")))
}

/// The mode a well-formed [`ReadRequest`] selects: the newest page, a range
/// from an ordinal, or the messages after a message id at a history version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadMode<'a> {
    Tail,
    Range { from_ordinal: u64 },
    After { mid: &'a str, history_version: u64 },
}

impl ReadRequest {
    pub fn with_media(mut self, media: MediaMode) -> Self {
        self.media = Some(media);
        self
    }

    pub fn with_tool_media(mut self, tool_media: ToolMedia) -> Self {
        self.tool_media = Some(tool_media);
        self
    }
    /// The newest page.
    pub fn tail() -> Self {
        Self::default()
    }

    /// Messages from `from_ordinal` forward.
    pub fn range(from_ordinal: u64) -> Self {
        Self {
            from_ordinal: Some(from_ordinal),
            ..Self::default()
        }
    }

    /// Exactly the messages with these ordinals.
    pub fn exactly(ordinals: Vec<u64>) -> Self {
        Self {
            ordinals: Some(ordinals),
            ..Self::default()
        }
    }

    /// Check the opt-in against the runner's declared groups.
    pub fn check_ordinals<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        if self.ordinals.is_some()
            && !groups
                .iter()
                .any(|group| group.as_ref() == crate::capabilities::SESSION_OUTLINE)
        {
            return Err(fields::ORDINALS);
        }
        Ok(())
    }

    /// Validate the list of exact positions before trying [`Self::mode`]. A
    /// declaring runner must still look up every one of them before it serves a page.
    pub fn ordinals(&self) -> Result<Option<&[u64]>, &'static str> {
        let Some(ordinals) = self.ordinals.as_deref() else {
            return Ok(None);
        };
        if self.from_ordinal.is_some()
            || self.after_mid.is_some()
            || self.view.is_some()
            || self.limit.is_some()
            || !(1..=MAX_ORDINALS).contains(&ordinals.len())
            || ordinals.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(fields::ORDINALS);
        }
        Ok(Some(ordinals))
    }

    /// Messages strictly after `mid` at `history_version`.
    pub fn after(mid: impl Into<String>, history_version: u64) -> Self {
        Self {
            after_mid: Some(mid.into()),
            history_version: Some(history_version),
            ..Self::default()
        }
    }

    /// Set the expected history version. The runner refuses a mismatch in
    /// any read mode.
    pub fn with_history_version(mut self, history_version: u64) -> Self {
        self.history_version = Some(history_version);
        self
    }

    pub fn with_limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = Some(max_bytes);
        self
    }

    pub fn with_include_originals(mut self, include_originals: bool) -> Self {
        self.include_originals = include_originals;
        self
    }

    /// Check opt-in media modes against the runner's declared groups.
    pub fn check_media<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        if self.tool_media.is_some()
            && (self.media != Some(MediaMode::MediaRefs)
                || !groups
                    .iter()
                    .any(|group| group.as_ref() == crate::capabilities::TOOL_MEDIA_REFS))
        {
            return Err(fields::TOOL_MEDIA);
        }
        self.media.unwrap_or_default().check_declared(groups)
    }

    pub fn with_view(mut self, view: ReadView) -> Self {
        self.view = Some(view);
        self
    }

    /// Ask for each stamped assistant entry's `rich_ui`. Send it only to a
    /// runner whose `role.describe` declares `rich_ui_stamp`.
    pub fn with_include_rich_ui(mut self, include_rich_ui: bool) -> Self {
        self.include_rich_ui = include_rich_ui;
        self
    }

    /// Ask for each stamped assistant entry's reply method. Send it only to
    /// a runner whose `role.describe` declares `reply_method`.
    pub fn with_include_reply_method(mut self, include_reply_method: bool) -> Self {
        self.include_reply_method = include_reply_method;
        self
    }

    /// Ask for each stamped assistant entry's end-of-turn word. Send it only
    /// to a runner whose `role.describe` declares `turn_end_stamp`.
    pub fn with_include_turn_end_word(mut self, include_turn_end_word: bool) -> Self {
        self.include_turn_end_word = include_turn_end_word;
        self
    }

    pub fn with_include_sealed(mut self, include_sealed: bool) -> Self {
        self.include_sealed = include_sealed;
        self
    }

    /// The field an `invalid_params` refusal names when the group is undeclared.
    pub fn check_include_sealed<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        crate::sealed::check_include_sealed(self.include_sealed, groups)
    }

    pub fn with_sealed_first(mut self, sealed_first: bool) -> Self {
        self.sealed_first = sealed_first;
        self
    }

    /// Check the opt-in against the runner's declared groups.
    pub fn check_sealed_first<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        crate::sealed::check_sealed_first(self.sealed_first, groups)
    }

    /// Either opt-in allows a page of closed rows.
    pub fn allows_closed_rows(&self) -> bool {
        self.include_sealed || self.sealed_first
    }

    /// The field an `invalid_params` refusal names when the request asks
    /// for display facts without the declared group.
    pub fn check_display_facts<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        if self.include_display_facts
            && !groups
                .iter()
                .any(|group| group.as_ref() == crate::capabilities::READ_DISPLAY_FACTS)
        {
            return Err(fields::INCLUDE_DISPLAY_FACTS);
        }
        Ok(())
    }

    pub fn with_include_display_facts(mut self, include_display_facts: bool) -> Self {
        self.include_display_facts = include_display_facts;
        self
    }

    /// The field an `invalid_params` refusal names when the request asks
    /// for `include_rich_ui` from a runner whose declared `groups` lack
    /// `rich_ui_stamp`.
    pub fn check_rich_ui<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        let declared = groups
            .iter()
            .any(|group| group.as_ref() == crate::capabilities::RICH_UI_STAMP);
        if self.include_rich_ui && !declared {
            return Err(fields::INCLUDE_RICH_UI);
        }
        Ok(())
    }

    /// The field an `invalid_params` refusal names when the request asks for
    /// reply methods without the declared group.
    pub fn check_reply_method<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        if self.include_reply_method
            && !groups
                .iter()
                .any(|group| group.as_ref() == crate::capabilities::REPLY_METHOD)
        {
            return Err(fields::INCLUDE_REPLY_METHOD);
        }
        Ok(())
    }

    /// The field an `invalid_params` refusal names when the request asks for
    /// end-of-turn words without the declared group.
    pub fn check_turn_end_word<S: AsRef<str>>(&self, groups: &[S]) -> Result<(), &'static str> {
        if self.include_turn_end_word
            && !groups
                .iter()
                .any(|group| group.as_ref() == crate::capabilities::TURN_END_STAMP)
        {
            return Err(fields::INCLUDE_TURN_END_WORD);
        }
        Ok(())
    }

    /// Select tail, range or after-message mode. Return `from_ordinal` when
    /// combined with `after_mid`, or `history_version` when `after_mid` omits
    /// it. Normalize range ordinal 0 to 1. View validity is checked while decoding.
    /// A list of ordinals is none of these modes and is refused here: call
    /// [`Self::ordinals`] first with `session_outline`.
    pub fn mode(&self) -> Result<ReadMode<'_>, &'static str> {
        if self.ordinals.is_some() {
            return Err(fields::ORDINALS);
        }
        match (&self.after_mid, self.from_ordinal, self.history_version) {
            (Some(_), Some(_), _) => Err(fields::FROM_ORDINAL),
            (Some(_), None, None) => Err(fields::HISTORY_VERSION),
            (Some(mid), None, Some(history_version)) => Ok(ReadMode::After {
                mid,
                history_version,
            }),
            (None, Some(from_ordinal), _) => Ok(ReadMode::Range {
                from_ordinal: from_ordinal.max(1),
            }),
            (None, None, _) => Ok(ReadMode::Tail),
        }
    }
}

/// A `session.read` page. Decoded leniently: unknown fields are ignored.
///
/// Non-exhaustive so later optional members are additive: use
/// [`ReadPage::new`] and the `with_*` setters, or
/// decode one.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReadPage {
    /// Original identities of the pruned parts served on this page, on every read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pruned_reasoning: Vec<crate::archive_prunes_reasoning::PrunedReasoning>,
    /// The session's prune state as of this page, the same value
    /// `session.head` reports. Absent when the session was never pruned or
    /// the runner does not declare `archive_prunes_reasoning`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_pruned: Option<crate::archive_prunes_reasoning::ReasoningPruned>,
    pub messages: Vec<ReadMessage>,
    /// The rewrite version of this snapshot, even on an empty page.
    pub history_version: u64,
    /// Opaque identity of the runner's session record. Readers cache pages
    /// under the pair `(history_version, incarnation)`.
    pub incarnation: String,
    /// Present whenever the page stopped before the end of the transcript,
    /// by count or by bytes: the ordinal to read from next. A single message
    /// larger than the byte cap comes alone on its page, over the cap, with
    /// this set if more follow; a message is never truncated. The complete
    /// encoded reply is served only if it fits the transport frame limit
    /// ([`crate::TRANSPORT_FRAME_LIMIT`], 4,194,304 bytes) including the
    /// 21-byte header; otherwise it is refused `reply_too_large`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_from_ordinal: Option<u64>,
    /// Only on a page asked for by `ordinals`: the first number of that list that
    /// the page leaves out. Ask again with the rest of the list from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ordinal: Option<u64>,
    /// The position of the last durable event covered by the same snapshot
    /// as this page: a JSON object, opaque to consumers. A subscription from
    /// it continues strictly after it. Absent on a session with no events
    /// yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Map<String, Value>>,
    /// Closed pages use [`crate::sealed::row_shapes::BROCA`]; absent on ordinary pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_shape: Option<String>,
    /// The chat's sealed border for this read, even if the page has no sealed rows.
    /// Present with `sealed_first`; zero means no sealed messages can be served.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_through: Option<u64>,
}

impl ReadPage {
    pub fn new(
        history_version: u64,
        incarnation: impl Into<String>,
        messages: Vec<ReadMessage>,
    ) -> Self {
        Self {
            pruned_reasoning: Vec::new(),
            reasoning_pruned: None,
            messages,
            history_version,
            incarnation: incarnation.into(),
            next_from_ordinal: None,
            next_ordinal: None,
            head: None,
            row_shape: None,
            sealed_through: None,
        }
    }

    pub fn empty(history_version: u64, incarnation: impl Into<String>) -> Self {
        Self::new(history_version, incarnation, Vec::new())
    }

    pub fn with_next_from_ordinal(mut self, next_from_ordinal: u64) -> Self {
        self.next_from_ordinal = Some(next_from_ordinal);
        self
    }

    pub fn with_row_shape(mut self, row_shape: impl Into<String>) -> Self {
        self.row_shape = Some(row_shape.into());
        self
    }

    pub fn with_next_ordinal(mut self, next_ordinal: u64) -> Self {
        self.next_ordinal = Some(next_ordinal);
        self
    }

    pub fn with_sealed_through(mut self, sealed_through: u64) -> Self {
        self.sealed_through = Some(sealed_through);
        self
    }

    pub fn with_pruned_reasoning(
        mut self,
        parts: Vec<crate::archive_prunes_reasoning::PrunedReasoning>,
    ) -> Self {
        self.pruned_reasoning = parts;
        self
    }

    pub fn with_head(mut self, head: Map<String, Value>) -> Self {
        self.head = Some(head);
        self
    }

    pub fn with_reasoning_pruned(
        mut self,
        state: crate::archive_prunes_reasoning::ReasoningPruned,
    ) -> Self {
        self.reasoning_pruned = Some(state);
        self
    }

    /// Check that incarnation is 1–128 UTF-8 bytes and every served entry
    /// ordinal is at least 1.
    pub fn snapshot_consistent(&self) -> bool {
        (1..=128).contains(&self.incarnation.len())
            && self.messages.iter().all(|entry| entry.ordinal >= 1)
    }
}

/// One message on a page.
///
/// Non-exhaustive so later optional members are additive: use
/// [`ReadMessage::new`] and the `with_*` setters, or decode one.
/// External callers cannot construct one with a struct literal:
///
/// ```compile_fail,E0639
/// use cortexkit_role_llm_runner::read::ReadMessage;
/// let message = ReadMessage {
///     ordinal: 0,
///     mid: "m0".into(),
///     message: serde_json::json!({}),
///     run: None,
///     originals: None,
///     tool_calls: Vec::new(),
/// };
/// ```
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "ReadMessageWire")]
#[non_exhaustive]
pub struct ReadMessage {
    /// Write-time content identity over the original full inline message.
    /// Required in descriptors mode, optional in inline mode; never computed
    /// over refs or a payload changed by archive pruning.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "descriptors::deserialize_digest"
    )]
    pub digest: Option<String>,
    /// Original write-time identities of every top-level part in message
    /// order, nested media excluded. Required
    /// in descriptors mode, optional in inline mode. Descriptors list exactly
    /// the runner's keys in stored order; readers never derive those keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_digests: Option<Vec<descriptors::PartDigest>>,
    /// Stored-order part keys when `archive_prunes_reasoning` is declared
    /// and `part_digests` is absent. Readers use these keys, never derive them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_keys: Option<Vec<String>>,
    /// The message's position in the transcript. Never reused or
    /// renumbered within a snapshot.
    pub ordinal: u64,
    /// The message's id, opaque to consumers. Never reused within a
    /// history_version.
    pub mid: String,
    /// The message itself, carrying its final values: what later steps
    /// render and what executed. Its schema is the runner's.
    #[serde(deserialize_with = "descriptors::deserialize_content")]
    pub message: Value,
    /// Which run produced the message. Present on a runner that declares
    /// `run_ops`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunAttribution>,
    /// What hooks changed, oldest first. Present only when the request set
    /// `include_originals` and a hook changed this message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originals: Option<Vec<Original>>,
    /// One entry per tool call in the message. Present on a runner that
    /// declares `dispatch_attribution`, for messages that carry tool calls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallAttribution>,
    /// The message's role (`role::USER`, `role::ASSISTANT`, `role::TOOL`,
    /// `role::SYSTEM`), decoded as an open string, so a consumer learns who
    /// spoke without decoding `message`. Absent when the runner does not
    /// know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// When the message was written (or first ingested, for a message the
    /// host stored itself), in milliseconds since the Unix epoch. Absent
    /// when the runner does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_at: Option<u64>,
    /// On an entry a `delivery_order` send wrote: its delivery mode.
    /// Legacy `tool_result` entries remain readable, but new rides are
    /// runner records and create no entry (CONTRACT §9.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_as: Option<crate::delivery_order::EntryDelivery>,
    /// Only when the request set `include_rich_ui`, on a runner declaring
    /// `rich_ui_stamp`: the rich UI stamp of the run that wrote this
    /// assistant message, copied verbatim from that run's frozen plan
    /// (CONTRACT §9.17). It rides beside `mid`, never inside `message`, so
    /// no body, profile or digest changes. With the opt-in, absent on an
    /// assistant entry means unstamped. Never on a user, steered, tool,
    /// imported or adopted entry, and never without the opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_ui: Option<crate::rich_ui::RichUiStamp>,
    /// The assistant message's stored reply method (CONTRACT §9.28). Served
    /// beside `mid`, never inside `message`, only with `include_reply_method`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_method: Option<crate::reply_method::ReplyMethod>,
    /// What the plan of this assistant message said about its end-of-turn word
    /// (CONTRACT §9.32). Served beside `mid`, only with `include_turn_end_word`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_end_word: Option<crate::turn_end_stamp::TurnEndStamp>,
    /// The sent user message's client id, exactly as on its display row.
    /// Present only with `include_display_facts`, never inside `message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_message_id: Option<String>,
    /// Sending module id, only with `include_display_facts`. Required for
    /// module sends stored while both `message_senders` and `read_display_facts`
    /// are declared. Absence proves nothing; outside all checksums and does not
    /// move `history_version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// The module send's own id, or its returned submission_id when unkeyed.
    /// Served beside sender only with include_display_facts. The send_ids group
    /// guarantees it when known; non-declaring runners may omit it (unknown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_id: Option<String>,
    /// Agent whose words this module carries; outside bodies and checksums.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<crate::message_marks::SpeaksFor>,
    /// Positive automatic-message mark; false is absent on the wire.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notice: bool,
    /// Owner-marked notice carrying a person's words; served with notice facts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// The host's recorded creation timestamp for this message, in Unix epoch
    /// milliseconds, exactly as recorded, on any role. A send's entry carries
    /// the host's acceptance time, kept for queued sends and steers; an
    /// assistant message carries the host's own message-creation timestamp.
    /// Only with `include_display_facts`, required when the host recorded one,
    /// otherwise absent. Never derived from the runner's write, ingest or serve
    /// time, and never adjusted against `completed_at`. Host clocks can step,
    /// so a reader showing a duration clamps a negative one to zero. A later
    /// read may gain it, without changing stored bodies or message/part digest
    /// inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    /// When the host recorded this assistant message's finish, in Unix epoch
    /// milliseconds. Served on closed rows and with `include_display_facts`,
    /// where an assistant entry carries any recorded finish time. Absent while
    /// the message is unfinished, when no finish was recorded, and on other
    /// roles. A later read may gain it without changing stored message bytes or
    /// content digests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    /// Readable Responses summaries, in stored part order, only with
    /// `include_display_facts`. This envelope member adds no stored message
    /// parts and is excluded from message and part content-digest inputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_summaries: Vec<ReasoningSummary>,
    /// Notices riding this message's tool results, only with `include_display_facts`
    /// and `notices`. Outside all checksums and history identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<NoticeFact>,
    /// Verified stored relay header, only with `include_display_facts`.
    /// The message bytes remain whole; display rows hide the verified prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<crate::attribution::Attribution>,
    /// Verified wrapper around a person's words, only with `include_display_facts`
    /// on a runner declaring `read_display_facts`. Mutually exclusive with attribution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_frame: Option<crate::attribution::HostFrame>,
    /// Verified wrappers, one per stored text part in part order. Serve only
    /// with `include_display_facts` on a runner declaring `read_display_facts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_frames: Option<Vec<crate::attribution::HostFrame>>,
    /// One item per tool call, in call order, on closed rows and with `include_display_facts`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_times: Vec<ToolTime>,
    /// Host-written user, assistant or native synthetic parts in stored part order,
    /// only with `include_display_facts`. Keys, never indices; absent means no marks.
    /// Synthetic parts remain host text without marks; emit their facts only after
    /// readers pass the synthetic host-code samples (CONTRACT §4.7).
    /// Validate against the entry's role and keys with [`Self::check_host_parts`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_parts: Vec<HostPart>,
    /// Announced orders for every part of an ordered assistant message, in
    /// stored part order. Served only with `include_display_facts` and
    /// `block_order`. Validate against the stored keys with [`Self::check_part_orders`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub part_orders: Vec<PartOrder>,
    /// Exactly recorded replacement of the requested model, only on assistant
    /// entries and only with `include_display_facts`. Absent means no claim.
    /// Outside stored bytes and digests; validate with [`Self::check_model_fallback`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<crate::display::ModelFallback>,
    /// Model that wrote this assistant reply, as recorded with it, only with
    /// `include_display_facts` (CONTRACT §4.2). Absent means unknown, never a
    /// session's model selection. Outside stored bytes and digests; validate
    /// with [`Self::check_reply_model`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_model: Option<ReplyModel>,
    /// Provisional id under which this message was streamed before its host
    /// named it, only with `include_display_facts` on a runner declaring
    /// `live_ids` (CONTRACT §4.2). Absent makes no claim. It joins a reader's
    /// live words to the stored message and is never accepted in place of `mid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_id: Option<String>,
    /// The sent messages that the host wrote into this one stored user message,
    /// each with the exact range of its words (CONTRACT §4.2). The entry's own
    /// `sender`, `send_id`, `client_message_id`, `speaks_for` and `notice` name
    /// the one that was handed over first. Served only with
    /// `include_display_facts` on a runner declaring `message_senders`. Empty
    /// means absent; a served list has at least two items. Outside stored bytes
    /// and digests; validate with [`Self::check_joined_sends`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined_sends: Vec<JoinedSend>,
    /// The modules that the user allowed to change messages and that changed
    /// this one with a `replace` before it was stored, in the order in which
    /// they did (CONTRACT §11.2). It doesn't say what changed. Empty means
    /// absent. Served on every read, without a request flag; outside stored
    /// bytes and digests. Validate with [`Self::check_changed_by`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_by: Vec<String>,
    /// Recorded authorship of an entry the runner wrote itself. Served only
    /// with `include_display_facts`, beside the raw body and outside all digests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_entry: Option<crate::display::RunnerEntry>,
    /// On a closed row, the names a person's files had in the harness (§9.31).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_names: Vec<FileName>,
    /// Reasoning blocks of a reply that the served body doesn't hold, in reply
    /// order (`before` non-decreasing), only on a reply and only with
    /// `include_display_facts` (CONTRACT §4.2). Absent when empty, never `null`
    /// or `[]` from an encoder; outside stored message bytes, part keys and
    /// digests. Validate with [`Self::check_display_reasoning`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub display_reasoning: Vec<DisplayReasoning>,
}

/// The name of one file in a closed row, which the stored block can't hold.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FileName {
    /// Zero-based position of the file's block in the row's message.
    pub part: u32,
    /// 1 to 1,024 bytes, as the harness recorded it. Show it as text, never as a path.
    pub name: String,
}

impl FileName {
    pub fn new(part: u32, name: impl Into<String>) -> Self {
        Self {
            part,
            name: name.into(),
        }
    }
}

/// A reasoning block of a reply that the served message body doesn't hold
/// (`CONTRACT.md` §4.2, `display_reasoning`), served beside the entry as a
/// display fact rather than inside `message`.
///
/// `part` is a stable key, unique in the list and unlike any stored part key,
/// and never an index: a block that streamed live keeps its `reasoning_delta`
/// key (`thought` on today's Antigravity), and another is named `left_out:0`,
/// `left_out:1` and so on, counted through the list. `before` is the zero-based
/// position among the stored parts (in `part_keys` order) of the part the block
/// stood in front of, or their number when none followed, so `before` never
/// falls. `text` is never empty.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct DisplayReasoning {
    pub part: String,
    pub before: u32,
    pub text: String,
}

impl DisplayReasoning {
    pub fn new(part: impl Into<String>, before: u32, text: impl Into<String>) -> Self {
        Self {
            part: part.into(),
            before,
            text: text.into(),
        }
    }

    /// Merge `blocks` into `stored_parts` at their `before` positions, mapping
    /// each block to an item of the stored parts' type with `to_part` (an
    /// exporter building `parts` reasoning items with only `text`, a closed-row
    /// writer building ordinary reasoning blocks). Blocks with `before == s`
    /// come immediately before `stored_parts[s]` in list order; blocks whose
    /// `before` is at or past `stored_parts.len()` come after the last one.
    pub fn merge<T: Clone>(
        stored_parts: &[T],
        blocks: &[DisplayReasoning],
        to_part: impl Fn(&DisplayReasoning) -> T,
    ) -> Vec<T> {
        let mut merged = Vec::with_capacity(stored_parts.len() + blocks.len());
        let mut next = 0;
        for (index, part) in stored_parts.iter().enumerate() {
            while next < blocks.len() && blocks[next].before as usize <= index {
                merged.push(to_part(&blocks[next]));
                next += 1;
            }
            merged.push(part.clone());
        }
        while next < blocks.len() {
            merged.push(to_part(&blocks[next]));
            next += 1;
        }
        merged
    }

    /// The inverse of [`Self::merge`]: walk `merged` in order, let `block`
    /// choose the items that become `display_reasoning` by returning
    /// `Some((part, text))` for them, and keep every other item as a stored
    /// part (`None`). Each extracted block's `before` is the number of kept
    /// stored parts before it. An importer leaving reasoning out of storage
    /// for want of a usable signature passes those parts to `block` (naming
    /// them `left_out:0`, `left_out:1` and so on in list order) and keeps
    /// their text.
    pub fn extract<T: Clone>(
        merged: &[T],
        block: impl Fn(&T) -> Option<(String, String)>,
    ) -> (Vec<T>, Vec<DisplayReasoning>) {
        let mut stored = Vec::with_capacity(merged.len());
        let mut blocks = Vec::new();
        for item in merged {
            if let Some((part, text)) = block(item) {
                blocks.push(DisplayReasoning::new(part, stored.len() as u32, text));
            } else {
                stored.push(item.clone());
            }
        }
        (stored, blocks)
    }
}

// Match ReadMessage's wire fields while ignoring unknown members. The
// all-fields round-trip test catches known fields this decoder drops.
#[derive(Deserialize)]
#[serde(remote = "ReadMessage", rename = "ReadMessage")]
struct ReadMessageFields {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "descriptors::deserialize_digest"
    )]
    digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part_digests: Option<Vec<descriptors::PartDigest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part_keys: Option<Vec<String>>,
    ordinal: u64,
    mid: String,
    #[serde(deserialize_with = "descriptors::deserialize_content")]
    message: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<RunAttribution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    originals: Option<Vec<Original>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<ToolCallAttribution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivered_as: Option<crate::delivery_order::EntryDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rich_ui: Option<crate::rich_ui::RichUiStamp>,
    #[serde(
        default,
        deserialize_with = "crate::reply_method::deserialize_optional"
    )]
    reply_method: Option<crate::reply_method::ReplyMethod>,
    #[serde(
        default,
        deserialize_with = "crate::turn_end_stamp::deserialize_optional"
    )]
    turn_end_word: Option<crate::turn_end_stamp::TurnEndStamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    send_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaks_for: Option<crate::message_marks::SpeaksFor>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    notice: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reasoning_summaries: Vec<ReasoningSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notices: Vec<NoticeFact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribution: Option<crate::attribution::Attribution>,
    #[serde(
        default,
        deserialize_with = "crate::attribution::deserialize_host_frame"
    )]
    host_frame: Option<crate::attribution::HostFrame>,
    #[serde(
        default,
        deserialize_with = "crate::attribution::deserialize_host_frames"
    )]
    host_frames: Option<Vec<crate::attribution::HostFrame>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_times: Vec<ToolTime>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    host_parts: Vec<HostPart>,
    #[serde(default)]
    part_orders: Vec<PartOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_fallback: Option<crate::display::ModelFallback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply_model: Option<ReplyModel>,
    #[serde(default, deserialize_with = "crate::live::deserialize_live_id")]
    live_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_joined_sends")]
    joined_sends: Vec<JoinedSend>,
    #[serde(
        default,
        deserialize_with = "crate::hooked_message::deserialize_changed_by"
    )]
    changed_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runner_entry: Option<crate::display::RunnerEntry>,
    #[serde(default)]
    file_names: Vec<FileName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    display_reasoning: Vec<DisplayReasoning>,
}

#[derive(Deserialize)]
#[serde(transparent)]
struct ReadMessageWire(#[serde(with = "ReadMessageFields")] ReadMessage);

impl TryFrom<ReadMessageWire> for ReadMessage {
    type Error = &'static str;

    fn try_from(wire: ReadMessageWire) -> Result<Self, Self::Error> {
        wire.0.check_frame_facts()?;
        Ok(wire.0)
    }
}

/// The model that wrote an assistant reply, as the runner recorded it with the
/// reply (`CONTRACT.md` §4.2, `reply_model`). Served only with
/// `include_display_facts` and only on an assistant entry; absence means
/// unknown, never the session's current model.
///
/// `provider` follows the provider-id rule of §2.1 and `model` is the
/// provider's own model id, without the provider in front. Both strings are
/// for display or comparison, never a model selection for a send.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "ReplyModelWire")]
#[non_exhaustive]
pub struct ReplyModel {
    pub provider: String,
    pub model: String,
}

#[derive(Deserialize)]
struct ReplyModelWire {
    provider: String,
    model: String,
}

impl TryFrom<ReplyModelWire> for ReplyModel {
    type Error = &'static str;

    fn try_from(wire: ReplyModelWire) -> Result<Self, Self::Error> {
        Self::new(wire.provider, wire.model)
    }
}

impl ReplyModel {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, &'static str> {
        let fact = Self {
            provider: provider.into(),
            model: model.into(),
        };
        fact.check(role::ASSISTANT)?;
        Ok(fact)
    }

    /// Check `role` is `assistant` and validate both ids. [`ReplyModel::new`]
    /// and decoding pass `assistant` because a standalone value has no entry
    /// role; [`ReadMessage::check_reply_model`] passes the entry's role.
    pub fn check(&self, role: &str) -> Result<(), &'static str> {
        if role != role::ASSISTANT {
            return Err("reply_model is allowed only on an assistant entry");
        }
        if !crate::serves::valid_provider(&self.provider) {
            return Err("reply_model.provider must be a valid provider id");
        }
        if !crate::serves::valid_model_id(&self.model) {
            return Err(
                "reply_model.model must be 1-256 bytes with no whitespace or control character",
            );
        }
        Ok(())
    }
}

/// A host-written part of a user, assistant or synthetic entry. Listing its key is the host mark;
/// no separate `host` flag is needed. Outside stored bodies and all digests.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HostPart {
    pub part: String,
    /// Optional open presentation code, with the same shape as display parts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::display::host_codes::deserialize"
    )]
    pub host_code: Option<String>,
}

impl HostPart {
    pub fn new(part: impl Into<String>) -> Self {
        Self {
            part: part.into(),
            host_code: None,
        }
    }

    /// Record the code from the exact match that identified the host part.
    pub fn with_host_code(mut self, code: impl Into<String>) -> Self {
        self.host_code = Some(code.into());
        self
    }
}

/// A stored top-level part key and the order announced for it on the live stream.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct PartOrder {
    pub part: String,
    pub order: u32,
}

impl PartOrder {
    pub fn new(part: impl Into<String>, order: u32) -> Self {
        Self {
            part: part.into(),
            order,
        }
    }
}

/// One of several sent messages that a host wrote into one stored user message
/// (`CONTRACT.md` §4.2, `joined_sends`). A reader draws each item as a message
/// of its own.
///
/// `part` is the zero-based stored top-level part, and `start..end` the UTF-8
/// byte range of this send's exact words in that part's text. The other members
/// have the meaning of the entry's own members of the same name, and decode like
/// them: an id that the entry's own member accepts never costs a reader the page.
/// [`ReadMessage::check_joined_sends`] validates the ids too, and everything
/// that needs the whole list or the stored text.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "JoinedSendWire")]
#[non_exhaustive]
pub struct JoinedSend {
    pub part: u32,
    /// First byte of the words.
    pub start: u64,
    /// The byte after the last one of the words.
    pub end: u64,
    /// The attested module id of whoever sent this message, in the form of the
    /// entry's own [`ReadMessage::sender`]. Never empty.
    pub sender: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<crate::message_marks::SpeaksFor>,
    /// Positive automatic-message mark; false is absent on the wire.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub notice: bool,
}

#[derive(Deserialize)]
struct JoinedSendWire {
    part: u32,
    start: u64,
    end: u64,
    sender: String,
    #[serde(default)]
    send_id: Option<String>,
    #[serde(default)]
    client_message_id: Option<String>,
    #[serde(default)]
    speaks_for: Option<crate::message_marks::SpeaksFor>,
    #[serde(default)]
    notice: bool,
}

impl TryFrom<JoinedSendWire> for JoinedSend {
    type Error = &'static str;

    fn try_from(wire: JoinedSendWire) -> Result<Self, Self::Error> {
        let item = Self {
            part: wire.part,
            start: wire.start,
            end: wire.end,
            sender: wire.sender,
            send_id: wire.send_id,
            client_message_id: wire.client_message_id,
            speaks_for: wire.speaks_for,
            notice: wire.notice,
        };
        item.check_decoded()?;
        Ok(item)
    }
}

impl JoinedSend {
    pub fn new(part: u32, start: u64, end: u64, sender: impl Into<String>) -> Self {
        Self {
            part,
            start,
            end,
            sender: sender.into(),
            send_id: None,
            client_message_id: None,
            speaks_for: None,
            notice: false,
        }
    }

    pub fn with_send_id(mut self, send_id: impl Into<String>) -> Self {
        self.send_id = Some(send_id.into());
        self
    }

    pub fn with_client_message_id(mut self, client_message_id: impl Into<String>) -> Self {
        self.client_message_id = Some(client_message_id.into());
        self
    }

    pub fn with_speaks_for(mut self, speaks_for: crate::message_marks::SpeaksFor) -> Self {
        self.speaks_for = Some(speaks_for);
        self
    }

    pub fn with_notice(mut self, notice: bool) -> Self {
        self.notice = notice;
        self
    }

    /// This send's words in `part_text`, the whole stored text of `part`.
    /// `None` when the range is empty, reaches outside the text or cuts a
    /// character. For a display row, whose text can lack a host frame or a relay
    /// header, use [`crate::display::DisplayRow::joined_send_words`].
    pub fn words<'a>(&self, part_text: &'a str) -> Option<&'a str> {
        if self.start >= self.end {
            return None;
        }
        part_text.get(usize::try_from(self.start).ok()?..usize::try_from(self.end).ok()?)
    }

    /// What decoding refuses in one item, beyond missing members and wrong types.
    fn check_decoded(&self) -> Result<(), &'static str> {
        if self.start >= self.end {
            return Err("joined_sends range must not be empty");
        }
        if self.sender.is_empty() {
            return Err("joined_sends.sender must not be empty");
        }
        Ok(())
    }

    /// Check what this item shows on its own, without its list or the stored
    /// text, including the form of its ids.
    pub fn check(&self) -> Result<(), &'static str> {
        self.check_decoded()?;
        if self.send_id.as_deref() == Some("") {
            return Err("joined_sends.send_id must not be empty");
        }
        if self
            .client_message_id
            .as_deref()
            .is_some_and(|id| !crate::display::client_message_id_valid(id))
        {
            return Err("joined_sends.client_message_id must be 1-64 characters of [A-Za-z0-9_-]");
        }
        if let Some(speaker) = &self.speaks_for {
            if !crate::message_marks::agent_id_valid(&speaker.agent_id) {
                return Err("joined_sends.speaks_for.agent_id must be 1-128 printable ASCII bytes");
            }
            if speaker
                .name
                .as_deref()
                .is_some_and(|name| !crate::message_marks::agent_name_valid(name))
            {
                return Err("joined_sends.speaks_for.name must be 1-64 printable ASCII bytes");
            }
        }
        Ok(())
    }
}

/// Check the items and their order. An empty list makes no claim.
pub(crate) fn check_joined_list(items: &[JoinedSend]) -> Result<(), &'static str> {
    if items.len() == 1 {
        return Err("joined_sends must have at least two items");
    }
    for item in items {
        item.check_decoded()?;
    }
    for pair in items.windows(2) {
        if (pair[0].part, pair[0].start) > (pair[1].part, pair[1].start) {
            return Err("joined_sends must be ordered by part, then start");
        }
        if pair[0].part == pair[1].part && pair[1].start < pair[0].end {
            return Err("joined_sends ranges must not overlap");
        }
    }
    Ok(())
}

/// Check a list against its message: the role, the text of every top-level part
/// (`None` for a part without text) and the entry's host frames. Frames count by
/// their recorded bytes, so the rule also holds for a code this version doesn't know.
pub(crate) fn check_joined_ranges<T: AsRef<str>>(
    items: &[JoinedSend],
    role: &str,
    part_texts: &[Option<T>],
    frames: &[crate::attribution::HostFrame],
) -> Result<(), &'static str> {
    if items.is_empty() {
        return Ok(());
    }
    check_joined_list(items)?;
    if role != role::USER {
        return Err("joined_sends are allowed only on a user entry");
    }
    let text = |part: u32| {
        part_texts
            .get(part as usize)
            .and_then(Option::as_ref)
            .map(T::as_ref)
            .ok_or("joined_sends must name a stored text part")
    };
    for item in items {
        let text = text(item.part)?;
        if item.end > text.len() as u64 {
            return Err("joined_sends range reaches past the text of its part");
        }
        if item.words(text).is_none() {
            return Err("joined_sends range must start and end between characters");
        }
    }
    for frame in frames {
        let mut framed = items.iter().filter(|item| item.part == frame.part);
        let (Some(item), None) = (framed.next(), framed.next()) else {
            return Err("joined_sends must have exactly one item for a part with a host frame");
        };
        let length = text(frame.part)?.len() as u64;
        if item.start != u64::from(frame.head_bytes)
            || length.checked_sub(u64::from(frame.tail_bytes)) != Some(item.end)
        {
            return Err("joined_sends must cover exactly the words inside a host frame");
        }
    }
    Ok(())
}

pub(crate) fn deserialize_joined_sends<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<JoinedSend>, D::Error> {
    let items = Vec::deserialize(d)?;
    if items.is_empty() {
        return Err(serde::de::Error::custom(
            "joined_sends must have at least two items",
        ));
    }
    check_joined_list(&items).map_err(serde::de::Error::custom)?;
    Ok(items)
}

/// A notice beside its carrying message, not a stored content part.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct NoticeFact {
    /// Optional agent label; every riding fact is already a notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<crate::message_marks::SpeaksFor>,
    /// Zero-based stored top-level part index, as in [`ReasoningSummary`].
    pub part: u32,
    /// The carrying call's key. Readers place a `tool_result` notice under it.
    pub call_key: String,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity` on ordinary rows; absent for the serving runner's
    /// own calls there (§9.16). Always named for calls on closed rows (§9.31).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    pub send_id: String,
    pub sender: String,
    pub text: String,
    /// Open delivery-mode string; currently always `"tool_result"`.
    pub delivered_as: String,
}

impl NoticeFact {
    /// Name the other runner that minted the call's key; never set for local calls.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    pub fn with_speaks_for(mut self, speaks_for: crate::message_marks::SpeaksFor) -> Self {
        self.speaks_for = Some(speaks_for);
        self
    }
    /// Construct a tool-result notice. Set its carrying key with
    /// [`Self::with_call_key`] before serving it.
    pub fn new(
        part: u32,
        send_id: impl Into<String>,
        sender: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            part,
            call_key: String::new(),
            call_carrier: None,
            send_id: send_id.into(),
            sender: sender.into(),
            text: text.into(),
            delivered_as: crate::delivery_order::modes::TOOL_RESULT.into(),
            speaks_for: None,
        }
    }

    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = call_key.into();
        self
    }
}

#[deprecated(since = "0.8.11", note = "renamed to NoticeFact")]
pub type RideFact = NoticeFact;

/// A readable summary of one stored Responses reasoning part, not an extra
/// message part. `part` is the zero-based index of the stored top-level
/// content part; with `part_keys` present it names the row at that index, not
/// that row's opaque key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReasoningSummary {
    pub part: u32,
    pub text: String,
}

impl ReasoningSummary {
    pub fn new(part: u32, text: impl Into<String>) -> Self {
        Self {
            part,
            text: text.into(),
        }
    }
}

/// A read entry's per-call display facts, copied from stored call metadata.
/// Missing times are unknown, never inferred from another clock or call.
/// `call_key` and `schema_pin` appear only on a runner that also declares
/// `call_identity`, copied from the call's stored facts under §9.16's
/// presence rules.
/// With `call_outcomes`, older and imported calls keep their recorded finish
/// facts. Missing facts on those calls stay unknown (CONTRACT §4.7.2).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolTime {
    pub tool_call_id: String,
    /// Dispatch time in Unix epoch milliseconds, when stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    /// Answer-recording time in Unix epoch milliseconds. Required with
    /// `call_outcomes` for calls this runner closed under the group (CONTRACT §4.7.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// The finished call's open outcome string ([`crate::live::tool_outcomes`]),
    /// only with `call_outcomes`. Missing means unknown on older or imported
    /// calls (CONTRACT §4.7.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The byte length of the recorded result content, after any intake cut
    /// but before display clipping, only with `call_outcomes` (CONTRACT §4.7.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_bytes: Option<u64>,
    /// Why the provider never answered, decoded as an open string (§4.7.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<String>,
    /// The call's stored `call_key` (§9.16), only on a runner declaring
    /// `call_identity`, and absent when the call has none stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_key: Option<String>,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity`; absent for the serving runner's own calls (§9.16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    /// The `schema_pin` stored when the call was dispatched (§9.16), only on
    /// a runner declaring `call_identity`; a call denied before dispatch has
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_pin: Option<String>,
    /// The call's tool name as the runner names it to readers, the name its
    /// live `tool_started` carries. Required when that name differs from the
    /// tool name in the served `message`; never empty (CONTRACT §4.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// On a closed row, the model provider ran this call itself (§9.31).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provider_executed: bool,
}

impl ToolTime {
    /// Name the source runner; omit local carriers only on ordinary rows.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    pub fn new(tool_call_id: impl Into<String>) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            started_at: None,
            finished_at: None,
            outcome: None,
            output_bytes: None,
            unanswered: None,
            call_key: None,
            call_carrier: None,
            schema_pin: None,
            name: None,
            provider_executed: false,
        }
    }

    pub fn with_provider_executed(mut self, provider_executed: bool) -> Self {
        self.provider_executed = provider_executed;
        self
    }

    pub fn with_started_at(mut self, started_at: u64) -> Self {
        self.started_at = Some(started_at);
        self
    }

    pub fn with_finished_at(mut self, finished_at: u64) -> Self {
        self.finished_at = Some(finished_at);
        self
    }

    pub fn with_outcome(mut self, outcome: impl Into<String>) -> Self {
        self.outcome = Some(outcome.into());
        self
    }

    pub fn with_output_bytes(mut self, output_bytes: u64) -> Self {
        self.output_bytes = Some(output_bytes);
        self
    }

    pub fn with_unanswered(mut self, unanswered: impl Into<String>) -> Self {
        self.unanswered = Some(unanswered.into());
        self
    }

    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = Some(call_key.into());
        self
    }

    pub fn with_schema_pin(mut self, schema_pin: impl Into<String>) -> Self {
        self.schema_pin = Some(schema_pin.into());
        self
    }

    /// Name the call's tool as readers should show it, when that differs from
    /// the name in the served `message`.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// The roles a read entry's `role` names. Decoded as open strings: a
/// runner's own role decodes as itself.
pub mod role {
    /// A message into the session: a prompt, a send, a wake or a reminder.
    pub const USER: &str = "user";
    /// The model's own output.
    pub const ASSISTANT: &str = "assistant";
    /// A tool's result, on a runner that stores it as a message of its own.
    pub const TOOL: &str = "tool";
    /// System text the runner stores in the transcript.
    pub const SYSTEM: &str = "system";
}

impl ReadMessage {
    pub fn with_speaks_for(mut self, speaks_for: crate::message_marks::SpeaksFor) -> Self {
        self.speaks_for = Some(speaks_for);
        self
    }

    pub fn with_notice(mut self, notice: bool) -> Self {
        self.notice = notice;
        self
    }

    pub fn with_part_keys(mut self, keys: Vec<String>) -> Self {
        self.part_keys = Some(keys);
        self
    }

    /// The runner's served identities, preferring write-time digest rows.
    pub fn served_part_keys(&self) -> Option<Vec<&str>> {
        self.part_digests
            .as_ref()
            .map(|rows| rows.iter().map(|row| row.part.as_str()).collect())
            .or_else(|| {
                self.part_keys
                    .as_ref()
                    .map(|keys| keys.iter().map(String::as_str).collect())
            })
    }
    pub fn with_client_message_id(mut self, client_message_id: impl Into<String>) -> Self {
        self.client_message_id = Some(client_message_id.into());
        self
    }

    pub fn with_sender(mut self, sender: impl Into<String>) -> Self {
        self.sender = Some(sender.into());
        self
    }

    pub fn with_send_id(mut self, send_id: impl Into<String>) -> Self {
        self.send_id = Some(send_id.into());
        self
    }

    pub fn with_tool_times(mut self, tool_times: Vec<ToolTime>) -> Self {
        self.tool_times = tool_times;
        self
    }

    /// Attach stored host facts, in stored part order, beside the raw body.
    pub fn with_host_parts(mut self, host_parts: Vec<HostPart>) -> Self {
        self.host_parts = host_parts;
        self
    }

    /// Attach live order facts beside the raw body, in stored part order.
    pub fn with_part_orders(mut self, part_orders: Vec<PartOrder>) -> Self {
        self.part_orders = part_orders;
        self
    }

    pub fn with_model_fallback(mut self, fallback: crate::display::ModelFallback) -> Self {
        self.model_fallback = Some(fallback);
        self
    }

    /// Validate a fallback against the known role without interpreting the raw body.
    pub fn check_model_fallback(&self, role: &str) -> Result<(), &'static str> {
        if let Some(fallback) = &self.model_fallback {
            fallback.check(role)?;
            if let Some(role) = &self.role {
                fallback.check(role)?;
            }
        }
        Ok(())
    }

    /// Attach the model that wrote this assistant reply (`CONTRACT.md` §4.2).
    pub fn with_reply_model(mut self, reply_model: ReplyModel) -> Self {
        self.reply_model = Some(reply_model);
        self
    }

    /// Validate `reply_model` against the known role and this entry's `role`
    /// when served, without interpreting the raw body. Absence is valid on
    /// every role and means unknown.
    pub fn check_reply_model(&self, role: &str) -> Result<(), &'static str> {
        if let Some(fact) = &self.reply_model {
            fact.check(role)?;
            if let Some(role) = &self.role {
                fact.check(role)?;
            }
        }
        Ok(())
    }

    /// Attach the provisional id this message was streamed under
    /// (`CONTRACT.md` §4.2). [`crate::live::validate_live_id`] gives its form.
    pub fn with_live_id(mut self, live_id: impl Into<String>) -> Self {
        self.live_id = Some(live_id.into());
        self
    }

    /// Attach the sends that the host joined into this stored message
    /// (`CONTRACT.md` §4.2), from the runner's own intake record. Without the
    /// exact words of every one of them, attach none.
    pub fn with_joined_sends(mut self, joined_sends: Vec<JoinedSend>) -> Self {
        self.joined_sends = joined_sends;
        self
    }

    /// Name the modules that changed this user message before it was stored
    /// ([`crate::hooked_message::FinishedMessage::changed_by`]).
    pub fn with_changed_by(mut self, changed_by: Vec<String>) -> Self {
        self.changed_by = changed_by;
        self
    }

    /// Validate `changed_by` against the known role and this entry's `role`
    /// when served: only a user message has it. Absent makes no claim.
    pub fn check_changed_by(&self, role: &str) -> Result<(), &'static str> {
        let served = self.role.as_deref().unwrap_or(role);
        crate::hooked_message::check_entry(&self.changed_by, role)?;
        crate::hooked_message::check_entry(&self.changed_by, served)
    }

    /// Validate `joined_sends` against the known role, this entry's `role` when
    /// served, and the text of every stored top-level part, in stored order
    /// (`None` for a part without text). The opaque body can't supply the texts:
    /// [`crate::display::stored_part_texts`] takes them out of a body of a known
    /// profile. An empty list makes no claim.
    ///
    /// Checks each item, their number and order, that no ranges overlap, that
    /// each range holds whole characters of its part's text, that a part with a
    /// host frame has exactly one item with exactly the framed words, and that
    /// the entry's own `sender`, `send_id`, `client_message_id`, `speaks_for`
    /// and `notice` are together those of an item. They name the one that was
    /// handed over first. The list doesn't record that order, so a wrong choice
    /// among the items isn't found here.
    pub fn check_joined_sends<T: AsRef<str>>(
        &self,
        role: &str,
        part_texts: &[Option<T>],
    ) -> Result<(), &'static str> {
        if self.joined_sends.is_empty() {
            return Ok(());
        }
        for item in &self.joined_sends {
            item.check()?;
        }
        let role = self
            .role
            .as_deref()
            .filter(|served| *served != role::USER)
            .unwrap_or(role);
        check_joined_ranges(&self.joined_sends, role, part_texts, self.host_frames())?;
        if !self.joined_sends.iter().any(|item| {
            self.sender.as_ref() == Some(&item.sender)
                && self.send_id == item.send_id
                && self.client_message_id == item.client_message_id
                && self.speaks_for == item.speaks_for
                && self.notice == item.notice
        }) {
            return Err("the entry's own send members must name one of its joined_sends");
        }
        Ok(())
    }

    /// Name the files of a closed row (§9.31).
    pub fn with_file_names(mut self, file_names: Vec<FileName>) -> Self {
        self.file_names = file_names;
        self
    }

    pub fn with_runner_entry(mut self, entry: crate::display::RunnerEntry) -> Self {
        self.runner_entry = Some(entry);
        self
    }

    /// Validate the code on an in-memory entry without interpreting its raw body.
    pub fn check_runner_entry(&self) -> Result<(), &'static str> {
        self.runner_entry
            .as_ref()
            .map_or(Ok(()), crate::display::RunnerEntry::check)
    }

    /// Validate host facts against the entry's known role and stored part keys.
    /// The opaque raw body cannot supply those keys without its serializer profile.
    pub fn check_host_parts(&self, role: &str, part_keys: &[&str]) -> Result<(), &'static str> {
        if !self.host_parts.is_empty()
            && (!matches!(role, "user" | "assistant" | "synthetic")
                || self
                    .role
                    .as_deref()
                    .is_some_and(|role| !matches!(role, "user" | "assistant" | "synthetic")))
        {
            return Err("host_parts are allowed only on a user, assistant or synthetic entry");
        }
        let mut previous = None;
        for fact in &self.host_parts {
            crate::display::host_codes::check(true, fact.host_code.as_deref())?;
            let index = part_keys
                .iter()
                .position(|key| *key == fact.part)
                .ok_or("host_parts names a key not in the entry")?;
            if previous.is_some_and(|previous| previous >= index) {
                return Err("host_parts must be unique and in stored part order");
            }
            previous = Some(index);
        }
        Ok(())
    }

    /// Validate order facts against the entry's known role and stored part keys.
    /// Empty facts make no claim. The opaque body cannot supply the keys.
    pub fn check_part_orders(&self, role: &str, part_keys: &[&str]) -> Result<(), &'static str> {
        if self.part_orders.is_empty() {
            return Ok(());
        }
        if role != "assistant" || self.role.as_deref().is_some_and(|role| role != "assistant") {
            return Err("part_orders are allowed only on an assistant entry");
        }
        if self.part_orders.len() != part_keys.len() {
            return Err("part_orders must list every entry key exactly once");
        }
        let mut seen = std::collections::HashSet::new();
        let mut previous = None;
        for (fact, &key) in self.part_orders.iter().zip(part_keys) {
            if fact.part != key || !seen.insert(key) {
                return Err("part_orders must list every entry key once in stored part order");
            }
            if previous.is_some_and(|previous| previous >= fact.order) {
                return Err("part_orders must have strictly ascending orders");
            }
            previous = Some(fact.order);
        }
        Ok(())
    }

    /// Attach `display_reasoning` blocks beside the raw body (`CONTRACT.md` §4.2).
    pub fn with_display_reasoning(mut self, display_reasoning: Vec<DisplayReasoning>) -> Self {
        self.display_reasoning = display_reasoning;
        self
    }

    /// Validate `display_reasoning` against the entry's `role` when served and
    /// its stored part keys (`part_digests` or `part_keys`). An absent (empty)
    /// list makes no claim. Always checks non-empty `text`, distinct `part`
    /// keys that are not bare numbers, and non-decreasing `before`. When stored
    /// keys are served, also checks `part` is none of them and `before` is at
    /// most their count. `include_display_facts` gating is the read path's.
    pub fn check_display_reasoning(&self) -> Result<(), &'static str> {
        if self.display_reasoning.is_empty() {
            return Ok(());
        }
        if self
            .role
            .as_deref()
            .is_some_and(|role| role != role::ASSISTANT)
        {
            return Err("display_reasoning is allowed only on a reply");
        }
        let stored_keys = self.served_part_keys();
        let mut seen = std::collections::HashSet::new();
        let mut previous_before = None;
        for block in &self.display_reasoning {
            if block.text.is_empty() {
                return Err("display_reasoning text must not be empty");
            }
            if !seen.insert(block.part.as_str()) {
                return Err("display_reasoning part keys must be unique");
            }
            if !block.part.is_empty() && block.part.bytes().all(|b| b.is_ascii_digit()) {
                return Err("display_reasoning part must not be a bare number");
            }
            if let Some(keys) = &stored_keys {
                if keys.contains(&block.part.as_str()) {
                    return Err("display_reasoning part must not be a stored part key");
                }
                if block.before as usize > keys.len() {
                    return Err("display_reasoning before exceeds the number of stored parts");
                }
            }
            if previous_before.is_some_and(|previous| block.before < previous) {
                return Err("display_reasoning before must never fall");
            }
            previous_before = Some(block.before);
        }
        Ok(())
    }

    pub fn with_completed_at(mut self, completed_at: u64) -> Self {
        self.completed_at = Some(completed_at);
        self
    }

    pub fn with_created_at(mut self, created_at: u64) -> Self {
        self.created_at = Some(created_at);
        self
    }

    pub fn with_reasoning_summaries(mut self, summaries: Vec<ReasoningSummary>) -> Self {
        self.reasoning_summaries = summaries;
        self
    }
    pub fn with_attribution(mut self, fact: crate::attribution::Attribution) -> Self {
        self.attribution = Some(fact);
        self
    }

    /// Attach a verified host frame beside the whole stored message.
    /// The runner serves the entry's `user` role even when the fact is not requested.
    pub fn with_host_frame(mut self, fact: crate::attribution::HostFrame) -> Self {
        self.host_frame = Some(fact);
        self
    }

    pub(crate) fn check_frame_facts(&self) -> Result<(), &'static str> {
        crate::attribution::check_host_frames(
            self.attribution.is_some(),
            self.host_frame.as_ref(),
            self.host_frames.as_deref(),
        )
    }

    /// Read either wire form as one list, empty when neither was sent.
    pub fn host_frames(&self) -> &[crate::attribution::HostFrame] {
        self.host_frames
            .as_deref()
            .unwrap_or(self.host_frame.as_slice())
    }

    /// Attach the list form from durable intake facts, omitting any item that
    /// does not verify against the stored message. Call only when display facts
    /// were requested and the reader supports lists. An empty list clears the
    /// fact. The runner serves the entry's `user` role even when the facts are
    /// not requested.
    pub fn with_host_frames(
        mut self,
        profile: &str,
        facts: &[crate::attribution::HostFrame],
    ) -> Result<Self, crate::display::ProjectionError> {
        self.host_frame = None;
        self.host_frames = if facts.is_empty() {
            None
        } else {
            let mut projection = crate::display::ProjectionFacts::default().with_host_frames(facts);
            projection.attribution = self.attribution.as_ref();
            crate::display::project_with_facts(profile, &self.message, None, &projection)?
                .host_frames
        };
        if self.host_frames.is_some() {
            self.role = Some(role::USER.into());
        }
        Ok(self)
    }

    pub fn new(ordinal: u64, mid: impl Into<String>, message: Value) -> Self {
        Self {
            ordinal,
            digest: None,
            part_digests: None,
            part_keys: None,
            mid: mid.into(),
            message,
            run: None,
            originals: None,
            tool_calls: Vec::new(),
            role: None,
            written_at: None,
            delivered_as: None,
            rich_ui: None,
            reply_method: None,
            turn_end_word: None,
            client_message_id: None,
            sender: None,
            send_id: None,
            speaks_for: None,
            notice: false,
            keep: false,
            created_at: None,
            completed_at: None,
            reasoning_summaries: Vec::new(),
            notices: Vec::new(),
            attribution: None,
            host_frame: None,
            host_frames: None,
            tool_times: Vec::new(),
            host_parts: Vec::new(),
            part_orders: Vec::new(),
            model_fallback: None,
            reply_model: None,
            live_id: None,
            joined_sends: Vec::new(),
            changed_by: Vec::new(),
            runner_entry: None,
            file_names: Vec::new(),
            display_reasoning: Vec::new(),
        }
    }

    /// Stamp this assistant entry with its run's rich UI stamp, for a read
    /// that set `include_rich_ui`.
    pub fn with_rich_ui(mut self, rich_ui: crate::rich_ui::RichUiStamp) -> Self {
        self.rich_ui = Some(rich_ui);
        self
    }

    /// Serve this assistant entry's stored method when the read opted in.
    pub fn with_reply_method(mut self, reply_method: crate::reply_method::ReplyMethod) -> Self {
        self.reply_method = Some(reply_method);
        self
    }

    /// Serve what this entry's plan said about its word when the read opted in.
    pub fn with_turn_end_word(
        mut self,
        turn_end_word: crate::turn_end_stamp::TurnEndStamp,
    ) -> Self {
        self.turn_end_word = Some(turn_end_word);
        self
    }

    pub fn with_delivered_as(mut self, delivered_as: crate::delivery_order::EntryDelivery) -> Self {
        self.delivered_as = Some(delivered_as);
        self
    }

    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.role = Some(role.into());
        self
    }

    pub fn with_written_at(mut self, written_at: u64) -> Self {
        self.written_at = Some(written_at);
        self
    }

    pub fn with_run(mut self, run: RunAttribution) -> Self {
        self.run = Some(run);
        self
    }

    pub fn with_originals(mut self, originals: Vec<Original>) -> Self {
        self.originals = Some(originals);
        self
    }

    pub fn with_tool_calls(mut self, tool_calls: Vec<ToolCallAttribution>) -> Self {
        self.tool_calls = tool_calls;
        self
    }
}

/// The run and episode that produced a message, and whether the message is
/// that run's final one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RunAttribution {
    pub run_id: String,
    /// The episode within the session, opaque to consumers.
    pub episode: String,
    /// Whether this is the run's final message.
    #[serde(rename = "final")]
    pub is_final: bool,
}

/// One hooked field's value before a hook changed it. A `post_tool` change to
/// a tool result never has one: nothing of a result from before its last hook
/// is kept (CONTRACT §11.3.1).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Original {
    /// The message field the hook changed, as the runner's message schema
    /// names it.
    pub field: String,
    /// The value before the change.
    pub value: Value,
    /// The module whose hook changed it.
    pub provider: String,
}

/// Where one tool call went.
///
/// Non-exhaustive so later optional members are additive: use
/// [`ToolCallAttribution::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolCallAttribution {
    /// The model's id for the call. Display only: it is not unique.
    pub tool_call_id: String,
    /// The call's key, unique per runner: present once the call was
    /// prepared or dispatched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_key: Option<String>,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity`; absent for the serving runner's own calls (§9.16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    /// The module the call was dispatched to. Absent for a call never
    /// dispatched (denied, say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_to: Option<String>,
    /// Routing argument and chosen value; omitted for default dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_route: Option<crate::tool_routes::ToolRoute>,
    /// The call has a durable dispatch intent and no result: it may or may
    /// not have run.
    #[serde(default)]
    pub indeterminate: bool,
}

impl ToolCallAttribution {
    /// Name the other runner that minted the call's key; never set for local calls.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    pub fn new(tool_call_id: impl Into<String>) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            call_key: None,
            call_carrier: None,
            dispatched_to: None,
            tool_route: None,
            indeterminate: false,
        }
    }

    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = Some(call_key.into());
        self
    }

    pub fn with_dispatched_to(mut self, module: impl Into<String>) -> Self {
        self.dispatched_to = Some(module.into());
        self
    }

    pub fn with_tool_route(mut self, route: crate::tool_routes::ToolRoute) -> Self {
        self.tool_route = Some(route);
        self
    }

    pub fn with_indeterminate(mut self, indeterminate: bool) -> Self {
        self.indeterminate = indeterminate;
        self
    }
}

/// The `session.head` request. It takes no fields, and refuses any.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HeadRequest {}

/// The `session.head` answer: where the transcript stands, without message
/// bodies. Decoded leniently.
///
/// Non-exhaustive so later optional members are additive: use
/// [`HeadMeta::new`], [`HeadMeta::empty`] and the `with_*` setters, or
/// decode one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadMeta {
    /// Under `restart_survival`, present as `unknown` while host liveness is
    /// unresolved. Absence is not a liveness guarantee without that group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostState>,
    /// Initial host-history intake is in progress. Only a runner declaring
    /// `history_intake` promises that absence makes `last_ordinal` final for
    /// that intake. Unknown values mean running; readers must not seed a
    /// "new from here" position while this member is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_intake: Option<String>,
    /// The newest message's ordinal. Absent on an empty transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ordinal: Option<u64>,
    /// The first entry the latest host marker keeps for the model, or 1
    /// without a marker. Reads still reach all entries from ordinal 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ordinal: Option<u64>,
    /// The last entry hidden from the model by the newest host marker.
    /// Absent without a cut; markers themselves are never entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<HeadCut>,
    /// The sole rewrite marker. It rises on revert, branch switch, recovery
    /// rewriting written messages, renumbering and re-hosting a session id;
    /// never on a cut or append, and never decreases. The runner keeps a
    /// per-id high-water outside discarded/restored data. A version served for
    /// an earlier history state is never reallocated to a replacement state,
    /// independently of the never-reused (version, incarnation) pair.
    pub history_version: u64,
    /// The same opaque position a page's `head` carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Map<String, Value>>,
    /// The session's most recent run. Absent before the first run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_state: Option<LastRunState>,
    /// Retry classification and timing for that same run, only when
    /// `last_run_state.state` is `"error"`. Paused and interrupted runs carry
    /// none: their `reason` already explains why they stopped. Absence on an
    /// error means not reported, never permanent; no describe group is needed.
    /// See [`LastRunError`] for the source and intentionally omitted details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_error: Option<LastRunError>,
    /// Why the run of `last_run_state` waits, paused or ended, in the shared form
    /// of `cortexkit-causes`, with an error or without one. Kept as sent, so that
    /// a list nobody can read never costs the head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_causes: Option<serde_json::Value>,
    /// On a runner declaring `rich_ui_stamp`: the stamp in force for the run
    /// `last_run_state` names, as of this head's cursor. It starts as
    /// `run_started`'s stamp and changes at each durable mid-run
    /// apply, not when a plan is pending. An apply with no stamp clears it.
    /// It sits beside `last_run_state` rather than inside it, so code that
    /// builds [`LastRunState`] directly keeps compiling. Absent on a runner
    /// without the group says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_rich_ui: Option<crate::rich_ui::RichUiStamp>,
    /// The method in force for the run `last_run_state` names, as of this
    /// head's cursor. It starts as `run_started`'s method and changes at each
    /// durable mid-run apply, not when a plan is pending. It is absent when
    /// no method is in force, including after an apply clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::reply_method::deserialize_optional"
    )]
    pub last_run_reply_method: Option<crate::reply_method::ReplyMethod>,
    /// What the plan in force says about replies (CONTRACT §9.32), on a runner
    /// declaring `turn_end_stamp`. Absent when no plan is in force yet. It
    /// doesn't describe stored replies, and the head's version doesn't move
    /// for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_reply: Option<crate::turn_end_stamp::PlanReply>,
    /// The `budget/v1` spend limit of the run `last_run_state` names,
    /// present exactly while that run is paused for `spend_limit` (CONTRACT
    /// §4.3, §6.1). It describes that same run, so a resumed run, a later
    /// run or an ended run removes it. It sits beside `last_run_state`
    /// rather than inside it, so code that builds [`LastRunState`] directly
    /// keeps compiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_spend_limit: Option<cortexkit_role_budget::SpendLimitReached>,
    /// On a runner declaring `wait_for_account`: the oldest send still
    /// waiting for an account to take it (CONTRACT §9.35), carrying the same
    /// `awaits` as its `send_awaits`. Absent means none waits this way. It
    /// needs no run of its own, so it sits beside `last_run_state` and
    /// `last_run_spend_limit` and `snapshot_consistent` doesn't read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_send: Option<crate::wait_for_account::WaitingSend>,
    /// When the transcript last changed, in milliseconds since the Unix
    /// epoch. Present after the first transcript change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<u64>,
    /// What a send that names no model can carry. Absent means unknown.
    /// A never-written session may state it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<HeadInput>,
    /// The runner's recorded selection for the next send that names no model,
    /// not the frozen plan's original selection. Absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<HeadModel>,
    /// While a following run still uses a different selection from `model`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::head_selection::read_optional"
    )]
    pub model_change: Option<crate::head_selection::ModelChange>,
    /// The refusal recovery round in force when the runner answers this read.
    /// Absence means there is no round only with the `head_fallback` group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<HeadFallback>,
    /// This computer doesn't back the chat's new messages up, and why (§9.43).
    /// Absence means there is nothing to say only with the `head_backup` group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<crate::head_backup::HeadBackup>,
    /// How many earlier parts of this chat the computer keeps aside (§9.44).
    /// Absence means none only with the `kept_parts` group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_parts: Option<u64>,
    /// The tier a send naming none would use next. Values are open on read.
    /// Under `head_selection`, absence means standard; otherwise it is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Durable session spend, present only with the `session_usage` group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::usage::SessionUsage>,
    /// The attested caller's grant under the latest durably accepted plan,
    /// including a pending refresh whose model input waits for a later run.
    /// With the `head_sender` group, absent means no grant for this caller;
    /// without the group, absent means unknown. Use [`Self::sender_grant`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<HeadSender>,
    /// Opaque 1–128-byte identity minted when the runner's session record is
    /// created, and new whenever discarded data is re-hosted. Compare only
    /// by equality, together with `history_version`.
    pub incarnation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_policy: Option<crate::session_retention::RetentionPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_state: Option<crate::session_retention::RetentionState>,
    /// Recorded release and the end of its minimum storage hold, until deletion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<crate::session_retention::Released>,
    /// The session's prune state (CONTRACT §9.14.1), the authority every
    /// copy on read pages repeats. Only on a runner
    /// that declares `archive_prunes_reasoning`, and absent until the
    /// session's first prune, so a session never written has none. A prune
    /// is not a snapshot change: the value survives cuts and reverts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_pruned: Option<crate::archive_prunes_reasoning::ReasoningPruned>,
    /// On a runner declaring `sealed_history`, for a chat it can seal: every
    /// format name that a reader would need if the chat moved now, for each
    /// store of the chat's parts and for the runner's own
    /// (`sealed_history.formats`, CONTRACT §9.31.1). It includes the names
    /// that the seal and the export of this build would add. Absent when the
    /// runner can't tell; compare with [`crate::sealed::missing_format`], which
    /// never takes absence for "nothing needed".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_formats: Option<crate::sealed::Formats>,
    /// Last ordinal served from the seal, on a runner declaring `sealed_first`.
    /// Zero means none. The border can move in either direction at one history version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_through: Option<u64>,
    /// Why this chat's older messages can't be packed now
    /// (`sealed_history.blocked`, CONTRACT §9.31.3). Absence promises nothing:
    /// it also means that nobody has looked yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seal_blocked: Option<crate::sealed::SealBlocked>,
}

/// Host degradation under `restart_survival`. Other values remain readable
/// without being treated as proof of liveness.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum HostState {
    /// Liveness cannot be established; no replacement host may be started.
    Unknown,
    Other(String),
}

impl From<String> for HostState {
    fn from(value: String) -> Self {
        match value.as_str() {
            "unknown" => Self::Unknown,
            _ => Self::Other(value),
        }
    }
}

impl From<HostState> for String {
    fn from(value: HostState) -> Self {
        match value {
            HostState::Unknown => "unknown".into(),
            HostState::Other(value) => value,
        }
    }
}

/// The caller's own delivery grant on `session.head`, independent of history_version.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadSender {
    /// Delivery-mode names exactly as the admission plan uses them
    /// ([`crate::delivery_order::effective_senders`]), never deferred by a rung.
    pub modes: Vec<String>,
    pub interrupt: bool,
    /// Encoded only for the owner, as `owner: true`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner: bool,
}

/// The caller's delivery grant, interpreted using the runner's describe groups.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SenderGrant {
    /// The runner reported the caller's effective grant.
    Granted(HeadSender),
    /// The runner declares `head_sender` and reported no grant for this caller.
    NoGrant,
    /// No sender was reported and the runner does not declare `head_sender`.
    Unknown,
}

impl HeadSender {
    pub fn new(modes: Vec<String>, interrupt: bool) -> Self {
        Self {
            modes,
            interrupt,
            owner: false,
        }
    }

    /// Every mode accepted from the owner on its next send, with interruption.
    pub fn for_owner(modes: Vec<String>) -> Self {
        Self {
            modes,
            interrupt: true,
            owner: true,
        }
    }
}

/// The next-send selection on `session.head`, independent of its snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadModel {
    pub provider: String,
    pub model: String,
    /// Absent when the recorded selection names no variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The documented reasoning effort the runner will send if no variant is
    /// selected. Absent if `variant` is present or the runner sends no effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
}

impl HeadModel {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            variant: None,
            default_variant: None,
        }
    }

    pub fn with_variant(mut self, variant: impl Into<String>) -> Self {
        self.variant = Some(variant.into());
        self
    }
}

/// `session.head.input`: what a send that names no model can carry.
/// Decoded leniently.
///
/// Non-exhaustive: build one with [`HeadInput::new`] and the `with_*`
/// setters, or decode one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadInput {
    /// Whether such a send can carry attachments: `yes`, `no` or `unknown`
    /// ([`attachments`]), decoded open. A fact the runner lacks is
    /// `unknown`, never `no`; `no` is a known fact, such as a runner that
    /// cannot carry attachments at all.
    pub attachments: String,
    /// The input modalities the model accepts, as the model catalog states
    /// them (`text`, `image`, `pdf`, `audio`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modalities: Option<Vec<String>>,
    /// The media types the runner's own provider adapter accepts. Absent
    /// means the modalities are accepted but the exact types are unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_types: Option<Vec<String>>,
    /// The largest image the head model accepts, measured as the image
    /// file's own bytes as uploaded. If a provider limits the base64-encoded
    /// size, the runner converts that limit to file bytes. Absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_bytes: Option<u64>,
    /// The longest side in pixels, as the limit for one image in a request.
    /// A provider's stricter limit for a request holding many images is outside
    /// this fact. Absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_dimension: Option<u32>,
}

/// The values of [`HeadInput::attachments`].
pub mod attachments {
    pub const YES: &str = "yes";
    pub const NO: &str = "no";
    pub const UNKNOWN: &str = "unknown";
}

impl HeadInput {
    pub fn new(attachments: impl Into<String>) -> Self {
        Self {
            attachments: attachments.into(),
            modalities: None,
            mime_types: None,
            max_image_bytes: None,
            max_image_dimension: None,
        }
    }

    pub fn with_modalities(mut self, modalities: Vec<String>) -> Self {
        self.modalities = Some(modalities);
        self
    }

    pub fn with_mime_types(mut self, mime_types: Vec<String>) -> Self {
        self.mime_types = Some(mime_types);
        self
    }

    pub fn with_max_image_bytes(mut self, max_image_bytes: u64) -> Self {
        self.max_image_bytes = Some(max_image_bytes);
        self
    }

    pub fn with_max_image_dimension(mut self, max_image_dimension: u32) -> Self {
        self.max_image_dimension = Some(max_image_dimension);
        self
    }

    /// Whether attachments are known to be carried (`Some(true)`), known
    /// not to be (`Some(false)`), or not known (`None`, an unknown value
    /// included).
    pub fn carries_attachments(&self) -> Option<bool> {
        match self.attachments.as_str() {
            attachments::YES => Some(true),
            attachments::NO => Some(false),
            _ => None,
        }
    }
}

impl HeadMeta {
    pub fn with_host(mut self, host: HostState) -> Self {
        self.host = Some(host);
        self
    }
    pub fn with_reasoning_pruned(
        mut self,
        state: crate::archive_prunes_reasoning::ReasoningPruned,
    ) -> Self {
        self.reasoning_pruned = Some(state);
        self
    }
    pub fn with_released(mut self, released: crate::session_retention::Released) -> Self {
        self.released = Some(released);
        self
    }
    pub fn with_retention_policy(
        mut self,
        policy: crate::session_retention::RetentionPolicy,
        state: crate::session_retention::RetentionState,
    ) -> Self {
        self.retention_policy = Some(policy);
        self.retention_state = Some(state);
        self
    }
    /// A written session's head. Without a marker the model starts at 1.
    pub fn new(
        history_version: u64,
        incarnation: impl Into<String>,
        first_ordinal: u64,
        updated_at: u64,
    ) -> Self {
        let mut head = Self::empty(history_version, incarnation);
        head.first_ordinal = Some(first_ordinal);
        head.updated_at = Some(updated_at);
        head
    }

    /// A never-written session still has a cache identity.
    pub fn empty(history_version: u64, incarnation: impl Into<String>) -> Self {
        Self {
            host: None,
            history_intake: None,
            last_ordinal: None,
            first_ordinal: None,
            cut: None,
            history_version,
            head: None,
            last_run_state: None,
            last_run_error: None,
            last_run_causes: None,
            last_run_rich_ui: None,
            last_run_reply_method: None,
            plan_reply: None,
            last_run_spend_limit: None,
            waiting_send: None,
            updated_at: None,
            input: None,
            model: None,
            model_change: None,
            fallback: None,
            backup: None,
            kept_parts: None,
            service_tier: None,
            usage: None,
            sender: None,
            incarnation: incarnation.into(),
            retention_policy: None,
            retention_state: None,
            released: None,
            reasoning_pruned: None,
            sealed_formats: None,
            sealed_through: None,
            seal_blocked: None,
        }
    }

    pub fn with_sealed_formats(mut self, formats: crate::sealed::Formats) -> Self {
        self.sealed_formats = Some(formats);
        self
    }

    pub fn with_sealed_through(mut self, sealed_through: u64) -> Self {
        self.sealed_through = Some(sealed_through);
        self
    }

    pub fn with_seal_blocked(mut self, blocked: crate::sealed::SealBlocked) -> Self {
        self.seal_blocked = Some(blocked);
        self
    }

    pub fn with_model_change(mut self, change: crate::head_selection::ModelChange) -> Self {
        self.model_change = Some(change);
        self
    }

    pub fn with_last_ordinal(mut self, last_ordinal: u64) -> Self {
        self.last_ordinal = Some(last_ordinal);
        self
    }

    pub fn with_history_intake_running(mut self) -> Self {
        self.history_intake = Some("running".into());
        self
    }

    /// Unknown intake states are conservatively running, not completed.
    pub fn history_intake_running(&self) -> bool {
        self.history_intake.is_some()
    }

    /// Whether discovery guarantees the initial host-history intake is done.
    /// Without the group, absence promises nothing about a safe seed position.
    pub fn can_seed_new_from_here(&self, describe: &crate::describe::RoleDescribe) -> bool {
        describe.declares(crate::capabilities::HISTORY_INTAKE) && !self.history_intake_running()
    }

    pub fn with_head(mut self, head: Map<String, Value>) -> Self {
        self.head = Some(head);
        self
    }

    pub fn with_cut(mut self, cut: HeadCut) -> Self {
        self.cut = Some(cut);
        self
    }

    pub fn with_history_version(mut self, history_version: u64) -> Self {
        self.history_version = history_version;
        self
    }

    pub fn with_last_run_state(mut self, last_run_state: LastRunState) -> Self {
        self.last_run_state = Some(last_run_state);
        self
    }

    pub fn with_last_run_error(mut self, last_run_error: LastRunError) -> Self {
        self.last_run_error = Some(last_run_error);
        self
    }

    pub fn last_run_error(&self) -> Option<&LastRunError> {
        self.last_run_error.as_ref()
    }

    pub fn with_last_run_causes(mut self, causes: serde_json::Value) -> Self {
        self.last_run_causes = Some(causes);
        self
    }

    /// Record the rich UI stamp in force for the run `last_run_state` names,
    /// as of this head's cursor.
    pub fn with_last_run_rich_ui(mut self, rich_ui: crate::rich_ui::RichUiStamp) -> Self {
        self.last_run_rich_ui = Some(rich_ui);
        self
    }

    /// Record the method in force for the run `last_run_state` names, as of
    /// this head's cursor.
    pub fn with_last_run_reply_method(
        mut self,
        reply_method: crate::reply_method::ReplyMethod,
    ) -> Self {
        self.last_run_reply_method = Some(reply_method);
        self
    }

    /// Say what the plan in force says about replies.
    pub fn with_plan_reply(mut self, plan_reply: crate::turn_end_stamp::PlanReply) -> Self {
        self.plan_reply = Some(plan_reply);
        self
    }

    /// Name the spend limit of the run `last_run_state` names, while that
    /// run is paused for `spend_limit`.
    pub fn with_last_run_spend_limit(
        mut self,
        spend_limit: cortexkit_role_budget::SpendLimitReached,
    ) -> Self {
        self.last_run_spend_limit = Some(spend_limit);
        self
    }

    /// Show the oldest send still waiting for an account (CONTRACT §9.35).
    pub fn with_waiting_send(mut self, waiting_send: crate::wait_for_account::WaitingSend) -> Self {
        self.waiting_send = Some(waiting_send);
        self
    }

    pub fn with_input(mut self, input: HeadInput) -> Self {
        self.input = Some(input);
        self
    }

    pub fn with_model(mut self, model: HeadModel) -> Self {
        self.model = Some(model);
        self
    }

    pub fn with_fallback(mut self, fallback: HeadFallback) -> Self {
        self.fallback = Some(fallback);
        self
    }

    pub fn with_backup(mut self, backup: crate::head_backup::HeadBackup) -> Self {
        self.backup = Some(backup);
        self
    }

    pub fn with_kept_parts(mut self, count: u64) -> Self {
        self.kept_parts = (count > 0).then_some(count);
        self
    }

    pub fn with_service_tier(mut self, service_tier: impl Into<String>) -> Self {
        self.service_tier = Some(service_tier.into());
        self
    }

    pub fn with_usage(mut self, usage: crate::usage::SessionUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    pub fn with_sender(mut self, sender: HeadSender) -> Self {
        self.sender = Some(sender);
        self
    }

    /// Interpret the caller's grant without mistaking an older runner's
    /// omitted field for a known lack of permission.
    pub fn sender_grant(&self, describe: &crate::describe::RoleDescribe) -> SenderGrant {
        match &self.sender {
            Some(sender) => SenderGrant::Granted(sender.clone()),
            None if describe.declares(crate::capabilities::HEAD_SENDER) => SenderGrant::NoGrant,
            None => SenderGrant::Unknown,
        }
    }

    pub fn with_incarnation(mut self, incarnation: impl Into<String>) -> Self {
        self.incarnation = incarnation.into();
        self
    }

    /// Whether a reported log identity fits the opaque 1–128-byte wire bound.
    pub fn incarnation_valid(&self) -> bool {
        (1..=128).contains(&self.incarnation.len())
    }

    /// Check ordinal bounds, marker metadata and the required record identity.
    /// A marker limits model input, not the path available to readers.
    ///
    /// A malformed `sealed_formats` doesn't count here. It only stops a move,
    /// in [`crate::sealed::missing_format`], and the chat stays readable.
    pub fn snapshot_consistent(&self) -> bool {
        if !self.incarnation_valid() {
            return false;
        }
        let sidecar_has_run = (self.last_run_rich_ui.is_none()
            && self.last_run_reply_method.is_none()
            && self.last_run_spend_limit.is_none())
            || self.last_run_state.is_some();
        if self.updated_at.is_none() {
            return self.last_ordinal.is_none()
                && self.first_ordinal.is_none()
                && self.cut.is_none()
                && self.head.is_none()
                && self.last_run_state.is_none()
                && self.reasoning_pruned.is_none()
                && sidecar_has_run;
        }
        let bounded = match (self.first_ordinal, self.last_ordinal) {
            (Some(first), Some(last)) => first >= 1 && last >= 1 && first <= last.saturating_add(1),
            (Some(first), None) => first == 1,
            _ => false,
        };
        bounded && (self.cut.is_some() || self.first_ordinal == Some(1)) && sidecar_has_run
    }
}

/// The last entry hidden from the model by the newest host marker, described
/// by identity rather than content. The marker and its summary are not entries.
/// `digest` is that entry's stored-content checksum. Reads still reach the
/// whole active path below this boundary.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadCut {
    pub mid: String,
    pub digest: String,
    /// When the entry was created, in milliseconds since the Unix epoch.
    pub written_at: u64,
}

impl HeadCut {
    pub fn new(mid: impl Into<String>, digest: impl Into<String>, written_at: u64) -> Self {
        Self {
            mid: mid.into(),
            digest: digest.into(),
            written_at,
        }
    }
}

/// The refusal recovery round that will route the next reply to another model.
///
/// Open for reading, like the rest of the head: readers decode the whole head
/// as one [`HeadMeta`], so refusing an unknown member here would make the
/// whole head unreadable for a reader that predates a later member. Producers
/// send only the members below; the conformance kit refuses any other.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadFallback {
    pub requested: String,
    pub answered: String,
    /// When the refusal that started the round was recorded, in Unix-epoch milliseconds.
    pub since_ms: u64,
    /// What ends the round: `idle` for an idle deadline, `probe` for a reply
    /// count. Readers accept unfamiliar values.
    pub until: String,
    /// The idle deadline in Unix-epoch milliseconds, present only for `idle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    /// The provider's refusal category, if given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The number of replies left on the fallback model, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_replies: Option<u32>,
}

impl HeadFallback {
    pub fn new(
        requested: impl Into<String>,
        answered: impl Into<String>,
        since_ms: u64,
        until: impl Into<String>,
    ) -> Self {
        Self {
            requested: requested.into(),
            answered: answered.into(),
            since_ms,
            until: until.into(),
            until_ms: None,
            category: None,
            remaining_replies: None,
        }
    }

    pub fn with_until_ms(mut self, until_ms: u64) -> Self {
        self.until_ms = Some(until_ms);
        self
    }

    pub fn with_category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }

    pub fn with_remaining_replies(mut self, remaining_replies: u32) -> Self {
        self.remaining_replies = Some(remaining_replies);
        self
    }

    /// Validate the round's fields, not whether the round is still in force.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.requested.is_empty() || self.answered.is_empty() {
            return Err("fallback requires two non-empty model ids");
        }
        if self.requested == self.answered {
            return Err("fallback model ids must differ");
        }
        match (self.until.as_str(), self.until_ms) {
            ("", _) => return Err("fallback.until must not be empty"),
            ("idle", None) => return Err("idle fallback requires until_ms"),
            ("idle", Some(_)) | (_, None) => {}
            (_, Some(_)) => return Err("fallback.until_ms is only allowed with idle"),
        }
        if self
            .category
            .as_deref()
            .is_some_and(|value| !crate::step_events::fallback::valid_category(value))
        {
            return Err("fallback.category");
        }
        Ok(())
    }
}

/// The state of a session's most recent run. Describes that run, never the
/// transcript as a whole.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct LastRunState {
    pub run_id: String,
    /// The same reader-facing wait as `run.status`; absent means no information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits: Option<crate::awaits::RunAwaits>,
    /// A run state ([`crate::run::states`]); any other value decodes as a
    /// plain string.
    pub state: String,
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Earliest automatic resume time, in Unix-epoch milliseconds, while
    /// paused for `account_limit`; may slightly follow the account's reset.
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_not_before_ms: Option<u64>,
}

/// A finite, nonnegative retry delay in seconds, encoded as a JSON number.
/// Fractions are retained exactly; absence is represented by `None`, not zero.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct RetryAfterSecs(f64);

// Every stored value is finite, and f64 equality on finite values is an
// equivalence relation. The private field keeps NaN and infinities out.
impl Eq for RetryAfterSecs {}

impl RetryAfterSecs {
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && value >= 0.0).then_some(Self(value))
    }

    pub fn get(&self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for RetryAfterSecs {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value).ok_or("retry_after_secs must be finite and at least 0")
    }
}

impl From<RetryAfterSecs> for f64 {
    fn from(value: RetryAfterSecs) -> Self {
        value.get()
    }
}

/// Error code and retry metadata for the run named by [`HeadMeta::last_run_state`],
/// present only when its state is `"error"`. Paused (for example
/// `account_changed`) and interrupted runs carry none because `reason`
/// already explains why they stopped. Absence on an error means not reported
/// (including by older runners), never permanent; no describe group is needed.
///
/// Values equal that run's [`crate::run::RunError`] as served by `run.status`,
/// never a separate derivation. A runner should write both from the same
/// terminal record. A negative or non-finite retry delay is omitted here.
///
/// The optional `provider_code` lets client apps word an account wait from
/// the head alone. The head intentionally omits `message`, `status`,
/// `account_ref` and provider diagnostics. A reader wanting text calls
/// `run.status` once. Unknown members are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct LastRunError {
    /// Open string, retaining unknown values. Examples today are `transient`,
    /// `permanent`, `auth_required`, `context_overflow` and
    /// `provider_unavailable`; older records may say `auth`.
    pub class: String,
    /// Fractional seconds, finite and at least 0. Absent when the provider
    /// gave none, never zero as a stand-in for missing information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<RetryAfterSecs>,
    /// Provider reset time in milliseconds since the Unix epoch, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<u64>,
    /// The run error's role code, when reported; identifies account waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_code: Option<String>,
    /// The run error's `limit_window`, when the runner knows which usage limit
    /// stopped the run (see [`crate::run::limit_windows`]). Absent means
    /// unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_window: Option<String>,
    /// The run error's `cause`, an open string (see [`crate::errors::causes`]).
    /// Absent when the run error has none, and from runners older than the
    /// member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The run error's display snapshot, not another retry time.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::pool_reset::deserialize_optional"
    )]
    pub pool_reset: Option<crate::pool_reset::PoolReset>,
    /// The spending limit that ended the run, as in the run error's `detail`.
    /// Only with the `provider_code` `spend_limit_reached`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit: Option<cortexkit_role_budget::SpendLimitReached>,
    /// The run error's `nothing_ran`. `false` means not stated.
    #[serde(
        default,
        deserialize_with = "crate::run::read_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub nothing_ran: bool,
}

impl From<&crate::run::RunError> for LastRunError {
    fn from(error: &crate::run::RunError) -> Self {
        Self {
            class: error.class.clone(),
            retry_after_secs: error.retry_after_secs.and_then(RetryAfterSecs::new),
            resets_at_ms: error.resets_at_ms,
            provider_code: Some(error.provider_code.clone()),
            limit_window: error.limit_window.clone(),
            cause: error.cause.clone(),
            pool_reset: error.pool_reset.clone(),
            spend_limit: error
                .detail
                .as_ref()
                .filter(|_| error.provider_code == crate::errors::SPEND_LIMIT_REACHED)
                .and_then(|detail| serde_json::from_value(detail.clone()).ok()),
            nothing_ran: error.nothing_ran,
        }
    }
}

impl LastRunError {
    pub fn new(class: impl Into<String>) -> Self {
        Self {
            class: class.into(),
            retry_after_secs: None,
            resets_at_ms: None,
            provider_code: None,
            limit_window: None,
            cause: None,
            pool_reset: None,
            spend_limit: None,
            nothing_ran: false,
        }
    }

    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }

    pub fn cause(&self) -> Option<&str> {
        self.cause.as_deref()
    }

    pub fn with_limit_window(mut self, window: impl Into<String>) -> Self {
        self.limit_window = Some(window.into());
        self
    }

    pub fn limit_window(&self) -> Option<&str> {
        self.limit_window.as_deref()
    }

    pub fn with_retry_after_secs(mut self, retry_after_secs: RetryAfterSecs) -> Self {
        self.retry_after_secs = Some(retry_after_secs);
        self
    }

    pub fn retry_after_secs(&self) -> Option<f64> {
        self.retry_after_secs.map(|value| value.get())
    }

    pub fn with_resets_at_ms(mut self, resets_at_ms: u64) -> Self {
        self.resets_at_ms = Some(resets_at_ms);
        self
    }

    pub fn resets_at_ms(&self) -> Option<u64> {
        self.resets_at_ms
    }

    pub fn with_provider_code(mut self, provider_code: impl Into<String>) -> Self {
        self.provider_code = Some(provider_code.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{errors, vectors};

    #[test]
    fn head_incarnation_is_required_and_bounded_in_bytes() {
        assert!(
            serde_json::from_value::<HeadMeta>(serde_json::json!({"history_version":1})).is_err()
        );
        let wire = vectors::load("head-incarnation.json");
        let head: HeadMeta = vectors::round_trip("incarnation", &wire);
        assert!(head.incarnation_valid());
        assert!(head.snapshot_consistent());
        assert!(HeadMeta::empty(1, "log-1").incarnation_valid());
        for (value, valid) in [
            ("".into(), false),
            ("x".repeat(128), true),
            ("x".repeat(129), false),
            ("é".repeat(64), true),
            ("é".repeat(65), false),
        ] {
            assert_eq!(
                HeadMeta::empty(1, "log-1")
                    .with_incarnation(value)
                    .incarnation_valid(),
                valid
            );
        }
    }

    #[test]
    fn absent_sender_without_head_sender_group_is_unknown() {
        let describe = crate::describe::RoleDescribe::default();
        assert_eq!(
            HeadMeta::empty(1, "log-1").sender_grant(&describe),
            SenderGrant::Unknown
        );
    }

    #[test]
    fn absent_sender_with_head_sender_group_is_no_grant() {
        let describe = crate::describe::RoleDescribe::default()
            .with_capabilities(vec![crate::capabilities::HEAD_SENDER.into()]);
        assert_eq!(
            HeadMeta::empty(1, "log-1").sender_grant(&describe),
            SenderGrant::NoGrant
        );
    }

    #[test]
    fn present_sender_is_granted_with_or_without_head_sender_group() {
        let sender = HeadSender::for_owner(vec!["idle_start".into()]);
        let head = HeadMeta::empty(1, "log-1").with_sender(sender.clone());
        for capabilities in [vec![], vec![crate::capabilities::HEAD_SENDER.into()]] {
            let describe = crate::describe::RoleDescribe::default().with_capabilities(capabilities);
            assert_eq!(
                head.sender_grant(&describe),
                SenderGrant::Granted(sender.clone())
            );
        }
    }

    #[test]
    fn head_sender_vectors_round_trip() {
        let vector: Value =
            serde_json::from_str(crate::vectors::file("head-sender.json").unwrap()).unwrap();
        for case in vector["answers"].as_array().unwrap() {
            let head: HeadMeta = serde_json::from_value(case["answer"].clone()).unwrap();
            assert!(head.snapshot_consistent());
            assert_eq!(
                serde_json::to_value(head).unwrap(),
                case["answer"],
                "{}",
                case["name"]
            );
        }
        assert_eq!(
            serde_json::to_value(HeadSender::new(
                vec!["tool_result".into(), "turn_system".into(), "steer".into()],
                false
            ))
            .unwrap(),
            vector["answers"][0]["answer"]["sender"]
        );
        assert_eq!(
            serde_json::to_value(HeadSender::for_owner(vec![
                "tool_result".into(),
                "turn_system".into(),
                "steer".into(),
                "idle_start".into()
            ]))
            .unwrap(),
            vector["answers"][3]["answer"]["sender"]
        );
    }
    #[test]
    fn legacy_0_7_read_discards_lineage_id_but_stays_strict() {
        let mut legacy = serde_json::json!({"from_ordinal": 0, "lineage_id": "lineage-sample"});
        let request: ReadRequest = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(request, ReadRequest::range(0));
        assert_eq!(request.mode(), Ok(ReadMode::Range { from_ordinal: 1 }));
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({"from_ordinal": 0})
        );

        legacy["lineage_idd"] = serde_json::json!("lineage-sample");
        let error = serde_json::from_value::<ReadRequest>(legacy).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `lineage_idd`"),
            "{error}"
        );
    }

    #[test]
    fn legacy_0_7_after_mid_requires_history_version() {
        let request: ReadRequest = serde_json::from_value(serde_json::json!({
            "after_mid": "message-sample", "lineage_id": "lineage-sample"
        }))
        .unwrap();
        assert_eq!(request.mode(), Err(fields::HISTORY_VERSION));
        let refusal = vectors::load("read-requests.json")["refused"][0].clone();
        assert_eq!(refusal["refusal"]["code"], errors::INVALID_PARAMS);
        assert_eq!(
            refusal["refusal"]["detail"]["field"],
            fields::HISTORY_VERSION
        );
        assert_eq!(
            request.with_history_version(7).mode(),
            Ok(ReadMode::After {
                mid: "message-sample",
                history_version: 7
            })
        );
    }

    #[test]
    fn request_vectors_decode_round_trip_and_select_their_mode() {
        let file = vectors::load("read-requests.json");
        for case in vectors::cases(&file, "accepted") {
            let name = case["name"].as_str().unwrap();
            let request: ReadRequest = vectors::round_trip(name, &case["request"]);
            let mode = match request.mode() {
                Ok(ReadMode::Tail) => "tail",
                Ok(ReadMode::Range { .. }) => "range",
                Ok(ReadMode::After { .. }) => "after",
                Err(field) => panic!("{name}: refused naming {field}"),
            };
            assert_eq!(mode, case["mode"].as_str().unwrap(), "{name}");
        }
        for case in vectors::cases(&file, "refused") {
            let name = case["name"].as_str().unwrap();
            let field = case["field"].as_str().unwrap();
            match serde_json::from_value::<ReadRequest>(case["request"].clone()) {
                Err(error) => assert!(error.to_string().contains(field), "{name}: {error}"),
                Ok(request) => assert_eq!(request.mode(), Err(field), "{name}"),
            }
            assert_eq!(case["refusal"]["code"], errors::INVALID_PARAMS, "{name}");
            assert_eq!(
                errors::refused_field(errors::INVALID_PARAMS, Some(&case["refusal"]["detail"])),
                Some(field),
                "{name}"
            );
        }
    }

    #[test]
    fn page_vectors_decode_and_round_trip() {
        let switch = vectors::load("read-renumbering-switch.json");
        let before = &switch["before"];
        let after: ReadPage = vectors::round_trip("renumbered page", &switch["after"]);
        assert!(after.snapshot_consistent());
        assert_eq!(switch["history_version_before_switch"], 4);
        assert_eq!(after.history_version, 5);
        assert_eq!(after.incarnation, "record-cobalt");
        assert_eq!(before["lineage_id"], "lineage-cobalt");
        assert!(before.get("history_version").is_none());
        assert!(before.get("incarnation").is_none());
        assert!(switch["after"].get("lineage_id").is_none());
        let old_messages = before["messages"].as_array().unwrap();
        assert_eq!(old_messages.len(), 2);
        assert_eq!(after.messages.len(), 2);
        assert_eq!(old_messages[0]["ordinal"], 0);
        assert_eq!(old_messages[1]["ordinal"], 1);
        assert_eq!(after.messages[0].ordinal, 1);
        assert_eq!(after.messages[1].ordinal, 2);
        for (old, new) in old_messages.iter().zip(&after.messages) {
            assert_eq!(old["mid"], new.mid);
            assert_eq!(old["message"], new.message);
        }

        let file = vectors::load("read-pages.json");
        for case in vectors::cases(&file, "pages") {
            let name = case["name"].as_str().unwrap();
            let page: ReadPage = vectors::round_trip(name, &case["page"]);
            if case["stopped_early"].as_bool().unwrap() {
                assert!(page.next_from_ordinal.is_some(), "{name}");
            }
            assert!(page.snapshot_consistent(), "{name}");
            if let Some(cap) = case.get("max_bytes").and_then(Value::as_u64) {
                // An oversize message comes alone, whole, over the cap.
                assert_eq!(page.messages.len(), 1, "{name}");
                let bytes = serde_json::to_vec(&page.messages[0]).unwrap().len() as u64;
                assert!(bytes > cap, "{name}: {bytes} bytes is not over {cap}");
            }
        }
        for case in vectors::cases(&file, "inconsistent") {
            let name = case["name"].as_str().unwrap();
            let page: ReadPage = serde_json::from_value(case["page"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!page.snapshot_consistent(), "{name}");
        }
        for case in vectors::cases(&file, "tolerated") {
            let name = case["name"].as_str().unwrap();
            serde_json::from_value::<ReadPage>(case["page"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for case in vectors::cases(&file, "undecodable") {
            let name = case["name"].as_str().unwrap();
            assert!(
                serde_json::from_value::<ReadPage>(case["page"].clone()).is_err(),
                "{name}"
            );
        }
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            let code = case["refusal"]["code"].as_str().unwrap();
            assert!(
                [errors::HISTORY_CHANGED, errors::UNKNOWN_MID].contains(&code),
                "{name}"
            );
            assert!(!errors::is_retryable(code), "{name}");
            serde_json::from_value::<ReadRequest>(case["request"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn head_input_image_limits_are_optional_facts() {
        let legacy = r#"{"attachments":"yes"}"#;
        let input: HeadInput = serde_json::from_str(legacy).unwrap();
        assert_eq!(input, HeadInput::new(attachments::YES));
        assert_eq!(input.max_image_bytes, None);
        assert_eq!(input.max_image_dimension, None);
        assert_eq!(serde_json::to_string(&input).unwrap(), legacy);

        let limited = input
            .with_max_image_bytes(5_000_000)
            .with_max_image_dimension(8192);
        let wire = serde_json::json!({
            "attachments": "yes", "max_image_bytes": 5_000_000,
            "max_image_dimension": 8192
        });
        assert_eq!(serde_json::to_value(&limited).unwrap(), wire);
        assert_eq!(serde_json::from_value::<HeadInput>(wire).unwrap(), limited);
        for (input, expected) in [
            (
                HeadInput::new("unknown").with_max_image_bytes(1),
                serde_json::json!({"attachments":"unknown", "max_image_bytes":1}),
            ),
            (
                HeadInput::new("unknown").with_max_image_dimension(1),
                serde_json::json!({"attachments":"unknown", "max_image_dimension":1}),
            ),
        ] {
            assert_eq!(serde_json::to_value(input).unwrap(), expected);
        }
    }

    #[test]
    fn head_vectors_decode_and_round_trip() {
        let file = vectors::load("head.json");
        for case in vectors::cases(&file, "requests") {
            vectors::round_trip::<HeadRequest>(case["name"].as_str().unwrap(), &case["request"]);
        }
        for case in vectors::cases(&file, "refused_requests") {
            assert!(
                serde_json::from_value::<HeadRequest>(case["request"].clone()).is_err(),
                "{}",
                case["name"]
            );
        }
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = vectors::round_trip(name, &case["answer"]);
            assert!(case["answer"].get("messages").is_none(), "{name}");
            assert!(head.snapshot_consistent(), "{name}");
            if let Some(model) = head.model {
                let wire = &case["answer"]["model"];
                assert_eq!(model.variant.as_deref(), wire["variant"].as_str(), "{name}");
                assert_eq!(
                    model.default_variant.as_deref(),
                    wire["default_variant"].as_str(),
                    "{name}"
                );
                assert!(
                    model.variant.is_none() || model.default_variant.is_none(),
                    "{name}"
                );
            }
        }
        assert!(HeadMeta::empty(1, "log-1").snapshot_consistent());
    }

    #[test]
    fn last_run_error_round_trips_every_field() {
        let head = HeadMeta::new(1, "log-1", 0, 1790000001500)
            .with_history_version(1)
            .with_last_run_state(LastRunState {
                run_id: "error-run".into(),
                awaits: None,
                state: "error".into(),
                reason: Some("provider_error".into()),
                resume_not_before_ms: None,
            })
            .with_last_run_error(
                LastRunError::new("transient")
                    .with_retry_after_secs(RetryAfterSecs::new(1.5).unwrap())
                    .with_resets_at_ms(1790000003000),
            );
        let encoded = serde_json::to_string(&head).unwrap();
        let decoded: HeadMeta = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, head);
        let error = decoded.last_run_error().unwrap();
        assert_eq!(error.class, "transient");
        assert_eq!(error.retry_after_secs(), Some(1.5));
        assert_eq!(error.resets_at_ms(), Some(1790000003000));
        let value = serde_json::to_value(error).unwrap();
        assert_eq!(value["retry_after_secs"], serde_json::json!(1.5));
        assert_eq!(value.as_object().unwrap().len(), 3);
    }

    #[test]
    fn head_without_optional_last_run_error_round_trips_exactly() {
        // Pin the pre-existing error head, which predates retry metadata.
        let file = vectors::load("head.json");
        let answer = &file["answers"][1]["answer"];
        assert_eq!(file["answers"][1]["name"], "last run ended in error");
        let head: HeadMeta = serde_json::from_value(answer.clone()).unwrap();
        assert!(head.last_run_error().is_none());
        let encoded = serde_json::to_value(head).unwrap();
        assert_eq!(
            serde_json::to_vec(&encoded).unwrap(),
            serde_json::to_vec(answer).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&HeadMeta::empty(1, "log-1")).unwrap(),
            r#"{"history_version":1,"incarnation":"log-1"}"#
        );
    }

    #[test]
    fn last_run_error_unknown_class_and_absent_timing_are_preserved() {
        let encoded = r#"{"class":"future_retry_class"}"#;
        let error: LastRunError = serde_json::from_str(encoded).unwrap();
        assert_eq!(error.class, "future_retry_class");
        assert_eq!(error.retry_after_secs(), None);
        assert_eq!(error.resets_at_ms(), None);
        assert_eq!(serde_json::to_string(&error).unwrap(), encoded);
    }

    #[test]
    fn last_run_error_limit_window_round_trips_and_is_omitted_when_absent() {
        // A usage-limit stop names its window; an unknown future value is kept.
        for window in [crate::run::limit_windows::FIVE_HOUR, "future_window"] {
            let error = LastRunError::new("transient")
                .with_provider_code("account_limit_exhausted")
                .with_resets_at_ms(1790000003000)
                .with_limit_window(window);
            let value = serde_json::to_value(&error).unwrap();
            assert_eq!(value["limit_window"], window);
            let decoded: LastRunError = serde_json::from_value(value).unwrap();
            assert_eq!(decoded.limit_window(), Some(window));
            assert_eq!(decoded, error);
        }
        // Absent stays absent on the wire: older bytes are unchanged.
        let plain = LastRunError::new("transient");
        assert_eq!(plain.limit_window(), None);
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"class":"transient"}"#
        );
        // The run error carries the same member, omitted when absent.
        let run_error = crate::run::RunError::new("transient", "limit", "account_limit_exhausted")
            .with_limit_window(crate::run::limit_windows::SEVEN_DAY);
        let value = serde_json::to_value(&run_error).unwrap();
        assert_eq!(value["limit_window"], "seven_day");
        let bare =
            serde_json::to_value(crate::run::RunError::new("t", "m", "provider_error")).unwrap();
        assert!(bare.get("limit_window").is_none());
    }

    #[test]
    fn retry_after_secs_rejects_invalid_numbers_and_head_remains_eq() {
        fn assert_eq_trait<T: Eq>() {}
        assert_eq_trait::<HeadMeta>();
        assert_eq_trait::<LastRunError>();
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert_eq!(RetryAfterSecs::new(value), None);
        }
        assert_eq!(RetryAfterSecs::new(0.0).unwrap().get(), 0.0);
        assert_eq!(RetryAfterSecs::new(1.5).unwrap().get(), 1.5);
        let negative =
            serde_json::from_str::<LastRunError>(r#"{"class":"transient","retry_after_secs":-1}"#)
                .unwrap_err();
        assert!(negative.to_string().contains("finite and at least 0"));
        assert!(serde_json::from_str::<LastRunError>(
            r#"{"class":"transient","retry_after_secs":1e400}"#,
        )
        .is_err());
    }

    #[test]
    fn last_run_error_vector_decodes_and_round_trips() {
        let file = vectors::load("head-last-run-error.json");
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = vectors::round_trip(name, &case["answer"]);
            assert!(head.snapshot_consistent());
            assert_eq!(head.last_run_state.as_ref().unwrap().state, "error");
            if let Some(limit) = &head.last_run_error().unwrap().spend_limit {
                assert_eq!(
                    limit.limit.effective_reason().as_str(),
                    "declined",
                    "{name}"
                );
                assert_eq!(
                    head.last_run_error().unwrap().nothing_ran,
                    name == "a person's no before anything ran",
                    "{name}"
                );
                continue;
            }
            assert_eq!(head.last_run_error().unwrap().retry_after_secs(), Some(1.5));
            // The seven-day and credit answers pin limit_window; the original
            // answer predates the member, so absent still means unknown.
            let expected = match name {
                "last error run naming the seven-day usage limit" => {
                    Some(crate::run::limit_windows::SEVEN_DAY)
                }
                "last error run naming the credit wall" => Some(crate::run::limit_windows::CREDIT),
                _ => None,
            };
            assert_eq!(
                head.last_run_error().unwrap().limit_window(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn the_heads_error_takes_the_limit_and_nothing_ran_from_the_runs_error() {
        let sample = vectors::load("on-spend-limit.json");
        for (case, nothing_ran) in [
            ("declined_before_a_step", true),
            ("declined_in_the_middle", false),
        ] {
            let error: crate::run::RunError =
                vectors::round_trip(case, &sample[case]["run_result"]["error"]);
            let head = LastRunError::from(&error);
            assert_eq!(head.nothing_ran, nothing_ran, "{case}");
            assert_eq!(
                serde_json::to_value(head.spend_limit.unwrap()).unwrap(),
                error.detail.clone().unwrap(),
                "{case}"
            );
            // Another code's detail is no spending limit, whatever it looks like.
            let mut other = error;
            other.provider_code = "provider_error".into();
            assert!(LastRunError::from(&other).spend_limit.is_none(), "{case}");
        }
        for wrong in ["false", "null", "1", "\"true\""] {
            let text = format!(r#"{{"class":"permanent","nothing_ran":{wrong}}}"#);
            let error: LastRunError = serde_json::from_str(&text).unwrap();
            assert!(!error.nothing_ran, "{wrong}");
        }
    }

    #[test]
    fn head_fallback_vectors_decode_and_round_trip() {
        use serde_json::json;

        let file = vectors::load("head-fallback.json");
        let idle = HeadFallback::new(
            "example/requested",
            "example/alternate",
            1790000000000,
            "idle",
        )
        .with_until_ms(1790000060000)
        .with_category("refusal_1")
        .with_remaining_replies(2);
        let probe = HeadFallback::new(
            "example/requested",
            "example/alternate",
            1790000000000,
            "probe",
        )
        .with_remaining_replies(1);
        let expected = [idle, probe].map(|fallback| {
            HeadMeta::new(1, "log-1", 1, 1790000001500)
                .with_last_ordinal(8)
                .with_fallback(fallback)
        });
        let answers = vectors::cases(&file, "answers");
        assert_eq!(answers.len(), expected.len());
        for (case, expected) in answers.iter().zip(expected) {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = vectors::round_trip(name, &case["answer"]);
            assert!(head.snapshot_consistent(), "{name}");
            assert_eq!(head, expected, "{name}");
            assert_eq!(head.fallback.unwrap().check(), Ok(()), "{name}");
        }

        let mut future = answers[1]["answer"].clone();
        future["extra_head_field"] = json!(true);
        future["fallback"]["until"] = json!("future");
        let fallback = serde_json::from_value::<HeadMeta>(future.clone())
            .unwrap()
            .fallback
            .unwrap();
        assert_eq!(fallback.until, "future");
        assert_eq!(fallback.check(), Ok(()));

        future["fallback"]["by"] = json!("provider");
        let head = serde_json::from_value::<HeadMeta>(future).unwrap();
        assert_eq!(head.fallback.unwrap().check(), Ok(()));
    }

    #[test]
    fn head_fallback_vectors_refuse_invalid_fields() {
        let file = vectors::load("head-fallback.json");
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            let fallback: HeadFallback = serde_json::from_value(case["fallback"].clone())
                .unwrap_or_else(|error| panic!("{name} must reach check(): {error}"));
            assert!(fallback.check().is_err(), "accepted {name}");
        }
    }

    #[test]
    fn head_last_run_spend_limit_vector_decodes_and_round_trips() {
        use cortexkit_role_budget::{Period, Scope, SpendLimit, SpendLimitReached};
        use serde_json::json;

        let detail = SpendLimitReached::new(
            SpendLimit::new(
                Scope::Project,
                Period::Day,
                200_000_000,
                199_000_000,
                1_900_000_300_000,
            )
            .with_id("example-project"),
        )
        .with_card_id("example-card");
        let file = vectors::load("head-last-run-spend-limit.json");
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = vectors::round_trip(name, &case["answer"]);
            assert!(head.snapshot_consistent(), "{name}");
            let last = head.last_run_state.as_ref().unwrap();
            assert_eq!(last.state, "paused", "{name}");
            assert_eq!(last.reason.as_deref(), Some("spend_limit"), "{name}");
            assert_eq!(head.last_run_spend_limit.as_ref(), Some(&detail), "{name}");
        }
        let bare = HeadMeta::empty(1, "log-1");
        assert!(bare.last_run_spend_limit.is_none());
        assert_eq!(
            bare.with_last_run_spend_limit(detail.clone())
                .last_run_spend_limit,
            Some(detail.clone())
        );
        let mut future = file["answers"][0]["answer"].clone();
        future["future"] = json!(true);
        future["last_run_spend_limit"]["future"] = json!(true);
        assert_eq!(
            serde_json::from_value::<HeadMeta>(future)
                .unwrap()
                .last_run_spend_limit,
            Some(detail)
        );
    }

    #[test]
    fn head_answers_inconsistent_with_their_snapshot_are_rejected() {
        let file = vectors::load("head.json");
        for case in vectors::cases(&file, "inconsistent") {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = serde_json::from_value(case["answer"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!head.snapshot_consistent(), "{name}");
        }
    }
}
