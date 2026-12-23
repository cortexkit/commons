use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{fmt, marker::PhantomData};

use super::{CodecError, EntryFacts, ErrorReason, FORMAT};
use crate::tool_result_limit::ResultCut;

// Package objects are closed: accepting an unknown field would drop history
// on re-encoding. Expand the shared fields instead of flattening deserializers.
macro_rules! objects {
    ($common:tt $( $(#[$meta:meta])* $name:ident { $($fields:tt)* } )*) => {
        $(objects!(@one $(#[$meta])* $name { $($fields)* } $common);)*
    };
    (@one $(#[$meta:meta])* $name:ident {
        $($(#[$attr:meta])* pub $field:ident: $ty:ty,)*
    } [$($(#[$common_attr:meta])* pub $common:ident: $common_ty:ty,)*]) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize)]
        #[non_exhaustive]
        pub struct $name {
            $($(#[$common_attr])* pub $common: $common_ty,)*
            $($(#[$attr])* pub $field: $ty,)*
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Fields {
                    $($(#[$common_attr])* $common: $common_ty,)*
                    $($(#[$attr])* $field: $ty,)*
                }
                let Fields { $($common,)* $($field,)* } = object(d)?;
                Ok(Self { $($common,)* $($field,)* })
            }
        }
    };
}

pub(crate) fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    // Derived structs also accept positional sequences. The package uses
    // named JSON objects, including inside the header and parts.
    struct Object<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a package object")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(PhantomData))
}

// Absence and a JSON null are different for wire fields whose presence matters.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn is_false(value: &bool) -> bool {
    !value
}

objects! { []
    /// The first package line. `summary` is opaque display data, not prompt content.
    Header {
        pub format: String,
        pub package_id: String,
        pub source: Source,
        pub through: Through,
        pub entries: u64,
        pub media: MediaTotals,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub summary: Option<Value>,
        pub created_at_ms: i64,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub sealed: Option<crate::sealed::SealedParts>,
        /// The highest `§N§` number that the chat ever gave, also to messages
        /// that are gone (CONTRACT §9.31, `sealed_history.tag_floor`).
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub tag_floor: Option<u64>,
        /// What the destination needs for the move list. Absent for a chat
        /// without a compaction provider.
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub compaction: Option<Compaction>,
    }
    /// The chat's compaction provider, and what the source session keeps for it
    /// (CONTRACT §9.31, `sealed_history.compaction`).
    Compaction {
        /// The only module that may read the move list.
        pub provider: String,
        pub preset: String,
        /// The applied view at the freeze, unchanged. Its form belongs to the
        /// compaction contract (W6).
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub view: Option<Value>,
    }
    /// Where the source history was stored and which model the head used.
    Source {
        pub runner_module: String,
        pub harness: String,
        pub session_ref: String,
        /// The session's name at its runner, as its routes carry it (CONTRACT
        /// §9.31, `sealed_history.source_session`). `session_ref` is only a hash.
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub session: Option<String>,
        pub model: Model,
    }
    /// A provider and exact model name.
    Model {
        pub provider: String,
        pub model: String,
    }
    /// The newest source message included in the cut.
    Through {
        pub mid: String,
        pub source_entry: u64,
    }
    /// Count and total bytes of distinct package media references.
    MediaTotals {
        pub count: u64,
        pub bytes: u64,
    }
    /// One source message, even when it has no parts or only incoming results.
    Entry {
        pub source_entry: u64,
        pub source_mid: String,
        pub role: Role,
        pub parts: Vec<Part>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub run: Option<String>,
        /// Absent for a message that `session.read` doesn't list.
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub facts: Option<EntryFacts>,
    }
    /// Opaque standard-base64 provider data. Its presence does not authorize replay.
    Signature {
        pub provider: String,
        pub model: String,
        pub data: String,
    }
}

impl Compaction {
    pub fn new(provider: impl Into<String>, preset: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            preset: preset.into(),
            view: None,
        }
    }

    pub fn with_view(mut self, view: Value) -> Self {
        self.view = Some(view);
        self
    }
}

impl Header {
    pub fn new(
        package_id: String,
        source: Source,
        through: Through,
        entries: u64,
        media: MediaTotals,
        created_at_ms: i64,
    ) -> Self {
        Self {
            format: FORMAT.to_owned(),
            package_id,
            source,
            through,
            entries,
            media,
            summary: None,
            created_at_ms,
            sealed: None,
            tag_floor: None,
            compaction: None,
        }
    }

    /// The source session's name, for an importer in another module than the
    /// exporter. It can't know that name in any other way.
    pub fn source_session(&self) -> Result<&str, CodecError> {
        self.source
            .session
            .as_deref()
            .ok_or_else(|| ErrorReason::MissingSourceSession.at(1))
    }

    pub fn with_tag_floor(mut self, tag_floor: u64) -> Self {
        self.tag_floor = Some(tag_floor);
        self
    }

    pub fn with_compaction(mut self, compaction: Compaction) -> Self {
        self.compaction = Some(compaction);
        self
    }

    pub fn with_sealed(mut self, sealed: crate::sealed::SealedParts) -> Self {
        self.sealed = Some(sealed);
        self
    }
}

impl Source {
    pub fn new(runner_module: String, harness: String, session_ref: String, model: Model) -> Self {
        Self {
            runner_module,
            harness,
            session_ref,
            session: None,
            model,
        }
    }

    /// Name the session as the source's routes do.
    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }
}

impl Model {
    pub fn new(provider: String, model: String) -> Self {
        Self { provider, model }
    }
}

impl Through {
    pub fn new(mid: String, source_entry: u64) -> Self {
        Self { mid, source_entry }
    }
}

impl MediaTotals {
    pub fn new(count: u64, bytes: u64) -> Self {
        Self { count, bytes }
    }
}

impl Entry {
    pub fn new(source_entry: u64, source_mid: String, role: Role, parts: Vec<Part>) -> Self {
        Self {
            source_entry,
            source_mid,
            role,
            parts,
            at_ms: None,
            run: None,
            facts: None,
        }
    }
}

impl Signature {
    pub fn new(provider: String, model: String, data: String) -> Self {
        Self {
            provider,
            model,
            data,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Seal {
    #[default]
    None,
    Signed,
    Encrypted,
}

impl Seal {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

/// A stored history part. A tool call stays at its original position, even
/// when its result belongs to a later message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Part {
    Text(TextPart),
    Reasoning(ReasoningPart),
    Tool(Box<ToolPart>),
    File(FilePart),
    Opaque(OpaquePart),
}

macro_rules! part_fields {
    ($objects:ident; $($definitions:tt)*) => { $objects! {
        [
            pub id: String,
            #[serde(default, skip_serializing_if = "Seal::is_none")]
            pub seal: Seal,
            #[serde(default, skip_serializing_if = "is_false")]
            pub omitted: bool,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub signature: Option<Signature>,
        ]
        $($definitions)*
    } };
}

part_fields! { objects;
    TextPart {
        #[serde(default, skip_serializing_if = "is_false")]
        pub host_written: bool,
        pub text: String,
    }
    ReasoningPart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub text_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub summary: Option<String>,
    }
    OpaquePart {
        pub provider_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub size: Option<u64>,
    }
    ToolPart {
        pub call_id: String,
        pub name: String,
        pub input: Value,
        #[serde(default, skip_serializing_if = "is_false")]
        pub provider_executed: bool,
        pub status: ToolStatus,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub output_format: Option<OutputFormat>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub output: Option<String>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub output_bytes: Option<u64>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub attachments: Option<Vec<Attachment>>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub output_parts: Option<Vec<ResultPart>>,
        #[serde(default, deserialize_with = "cut", skip_serializing_if = "Option::is_none")]
        pub cut: Option<ResultCut>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub approval: Option<Approval>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub delivered: Vec<Delivered>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub result_entry: Option<u64>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        pub result_index: Option<u64>,
    }
}

fn cut<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ResultCut>, D::Error> {
    // ResultCut's existing decoder is lenient in other runner replies.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        lines_omitted: usize,
        bytes_omitted: usize,
    }
    let fields: Fields = object(d)?;
    Ok(Some(ResultCut::new(
        fields.lines_omitted,
        fields.bytes_omitted,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolStatus {
    Running,
    Completed,
    Error,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OutputFormat {
    Text,
    Json,
}

impl TextPart {
    pub fn new(id: String, text: String) -> Self {
        Self {
            id,
            seal: Seal::None,
            omitted: false,
            signature: None,
            host_written: false,
            text,
        }
    }
}

impl ReasoningPart {
    pub fn new(id: String) -> Self {
        Self {
            id,
            seal: Seal::None,
            omitted: false,
            signature: None,
            text: None,
            text_bytes: None,
            summary: None,
        }
    }
}

impl OpaquePart {
    pub fn new(id: String, provider_kind: String) -> Self {
        Self {
            id,
            seal: Seal::None,
            omitted: false,
            signature: None,
            provider_kind,
            size: None,
        }
    }
}

impl ToolPart {
    pub fn new(
        id: String,
        call_id: String,
        name: String,
        input: Value,
        status: ToolStatus,
    ) -> Self {
        Self {
            id,
            seal: Seal::None,
            omitted: false,
            signature: None,
            call_id,
            name,
            input,
            provider_executed: false,
            status,
            output_format: None,
            output: None,
            output_bytes: None,
            attachments: None,
            output_parts: None,
            cut: None,
            approval: None,
            delivered: Vec::new(),
            result_entry: None,
            result_index: None,
        }
    }

    /// The result's position if stored in a separate message. An inline
    /// result has neither field; a partial slot is invalid.
    pub fn result_slot(&self) -> Result<Option<ResultSlot>, ErrorReason> {
        match (self.result_entry, self.result_index) {
            (None, None) => Ok(None),
            (Some(source_entry), Some(index)) => Ok(Some(ResultSlot {
                source_entry,
                index,
            })),
            _ => Err(ErrorReason::IncompleteResultSlot),
        }
    }

    /// Record a separately stored result, or clear both fields for an inline result.
    pub fn set_result_slot(&mut self, slot: Option<ResultSlot>) {
        self.result_entry = slot.as_ref().map(|slot| slot.source_entry);
        self.result_index = slot.map(|slot| slot.index);
    }
}

impl Part {
    /// The part's identity within its message, not a provider call ID.
    pub fn id(&self) -> &str {
        match self {
            Self::Text(part) => &part.id,
            Self::Reasoning(part) => &part.id,
            Self::Tool(part) => &part.id,
            Self::File(part) => &part.id,
            Self::Opaque(part) => &part.id,
        }
    }

    pub(super) fn signature(&self) -> Option<&Signature> {
        match self {
            Self::Text(part) => part.signature.as_ref(),
            Self::Reasoning(part) => part.signature.as_ref(),
            Self::Tool(part) => part.signature.as_ref(),
            Self::File(part) => part.signature.as_ref(),
            Self::Opaque(part) => part.signature.as_ref(),
        }
    }
}

objects! { []
    /// A provider-executed call's approval answer.
    Approval {
        pub approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub reason: Option<String>,
    }
    /// A stored send delivered with a tool result.
    Delivered {
        pub sender: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub template: Option<String>,
        pub text: String,
        pub text_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub send_id: Option<String>,
        // Keep the stored forms; the destination decides how to render each delivered send.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub forms: Option<Vec<String>>,
    }
    /// A provider-specific result attachment, never text to render.
    OpaqueAttachment {
        pub id: String,
        pub provider_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub signature: Option<Signature>,
    }
}

impl Approval {
    pub fn new(approved: bool) -> Self {
        Self {
            approved,
            reason: None,
        }
    }
}

impl Delivered {
    pub fn new(sender: String, text: String) -> Self {
        Self {
            sender,
            template: None,
            text_bytes: text.len() as u64,
            text,
            send_id: None,
            forms: None,
        }
    }
}

impl OpaqueAttachment {
    pub fn new(id: String, provider_kind: String) -> Self {
        Self {
            id,
            provider_kind,
            size: None,
            signature: None,
        }
    }
}

macro_rules! file_objects {
    ([$($common:tt)*] $( $(#[$meta:meta])* $name:ident { $($fields:tt)* } )*) => {
        objects! { [$($common)*
            /// An opaque key scoped to this package, not a URL or path to open.
            pub media_ref: String,
            pub mime: String,
            pub bytes: u64,
            pub sha256: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub name: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub width: Option<u64>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub height: Option<u64>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub duration_ms: Option<u64>,
            #[serde(default, skip_serializing_if = "is_false")]
            pub reasoning: bool,
        ] $( $(#[$meta])* $name { $($fields)* } )* }

        $(impl $name {
            pub(super) fn reference(&self) -> (&str, &str, u64, &str) {
                (&self.media_ref, &self.mime, self.bytes, &self.sha256)
            }
        })*
    }
}

part_fields! { file_objects;
    /// A stored file part. Only reference and metadata travel on the line.
    FilePart {}
}

file_objects! { []
    /// A file in an ordered result.
    MediaRef {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub signature: Option<Signature>,
    }
    /// A file attached to a scalar result or carried without result text.
    FileAttachment {
        pub id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub signature: Option<Signature>,
    }
}

impl MediaRef {
    pub fn new(media_ref: String, mime: String, bytes: u64, sha256: String) -> Self {
        Self {
            media_ref,
            mime,
            bytes,
            sha256,
            name: None,
            width: None,
            height: None,
            duration_ms: None,
            reasoning: false,
            signature: None,
        }
    }
}

macro_rules! from_media {
    ($($name:ident { $($extra:tt)* })*) => { $(impl $name {
        pub fn new(id: String, media: MediaRef) -> Self {
            let MediaRef { media_ref, mime, bytes, sha256, name, width, height,
                duration_ms, reasoning, signature } = media;
            Self { id, media_ref, mime, bytes, sha256, name, width, height,
                duration_ms, reasoning, signature, $($extra)* }
        }
    })* };
}

from_media! {
    FilePart { seal: Seal::None, omitted: false }
    FileAttachment {}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Attachment {
    File(FileAttachment),
    Opaque(OpaqueAttachment),
}

/// A result item in its original order, independent of a text-only projection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResultPart {
    Text(ResultText),
    File(Box<MediaRef>),
}

objects! { []
    /// A text item in an ordered result.
    ResultText {
        pub text: String,
    }
}

impl ResultText {
    pub fn new(text: String) -> Self {
        Self { text }
    }
}

objects! { []
    /// Where a separately stored result goes, counting all original parts.
    ResultSlot {
        #[serde(rename = "result_entry")]
        pub source_entry: u64,
        #[serde(rename = "result_index")]
        pub index: u64,
    }
}

impl ResultSlot {
    pub fn new(source_entry: u64, index: u64) -> Self {
        Self {
            source_entry,
            index,
        }
    }
}

/// The identity of one call occurrence. Provider call IDs can repeat.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallOccurrence {
    pub source_entry: u64,
    pub part_id: String,
}

/// One item of the original message, in order. A result in a different
/// message points back to its call; an inline result stays with its part.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OriginalSlot {
    Part(usize),
    Result(CallOccurrence),
}

/// A package entry and its original message layout. Each `Part` slot indexes
/// `entry.parts`; each `Result` slot names a call from an earlier entry.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DecodedEntry {
    pub entry: Entry,
    pub slots: Vec<OriginalSlot>,
}
