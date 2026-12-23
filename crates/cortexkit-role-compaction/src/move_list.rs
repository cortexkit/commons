//! Version 2 of the sealed-history move list (CONTRACT W5.9).

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::part::PartBody;
use crate::read::{Cursor, Entry, SessionRef};
use crate::rules::ProviderRules;
use crate::setup::ModelRef;
use crate::view::{EditOp, View};
use crate::SealedThrough;

pub const LIST_VERSION: u64 = 2;
pub const LIST_VERSION_UNSUPPORTED: &str = "list_version_unsupported";
pub const LIST_UNREADABLE: &str = "list_unreadable";
pub const SOURCE_INCOMPLETE: &str = "source_incomplete";
pub const VIEW_MISMATCH: &str = "view_mismatch";
pub const BORDER_PAST_CUT: &str = "border_past_cut";
pub const BORDER_MISMATCH: &str = "border_mismatch";
pub const MESSAGE_ID_REPEATED: &str = "message_id_repeated";
pub const FIRST_VIEW_INVALID: &str = "first_view_invalid";
pub const FIRST_REQUEST_TOO_LARGE: &str = "first_request_too_large";

// Derived struct deserializers also accept positional sequences. New list
// objects require named fields; reused contract types keep their own decoders.
macro_rules! objects {
    ($($(#[$doc:meta])* $name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty,)* })*) => {$ (
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Serialize)]
        #[non_exhaustive]
        pub struct $name { $($(#[$attr])* pub $field: $ty,)* }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Fields { $($(#[$attr])* $field: $ty,)* }
                let Fields { $($field,)* } = object(d)?;
                Ok(Self { $($field,)* })
            }
        }
    )*};
}

fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a move-list object")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(std::marker::PhantomData))
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn present_integer<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    crate::integer::required(d).map(Some)
}

fn check_source_runner_entries(value: bool) -> Result<(), CheckError> {
    if value {
        Ok(())
    } else {
        Err(CheckError::SourceRunnerEntriesNotTrue)
    }
}

fn source_runner_entries<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let value = bool::deserialize(d)?;
    check_source_runner_entries(value)
        .map_err(|_| serde::de::Error::custom("source_runner_entries must be true"))?;
    Ok(value)
}

/// Stands for an absent `sealed_through`. Entry numbers start at 1.
fn no_border() -> SealedThrough {
    SealedThrough::new(0, "", 0)
}

fn is_no_border(border: &SealedThrough) -> bool {
    border.ordinal == 0
}

fn border<'de, D: Deserializer<'de>>(d: D) -> Result<SealedThrough, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        #[serde(deserialize_with = "crate::integer::required")]
        ordinal: u64,
        mid: String,
        #[serde(deserialize_with = "crate::integer::required")]
        tag_checkpoint: u64,
    }
    let fields: Fields = object(d)?;
    if fields.ordinal == 0 {
        return Err(serde::de::Error::custom(
            "sealed_through is left out when nothing is sealed",
        ));
    }
    Ok(SealedThrough::new(
        fields.ordinal,
        fields.mid,
        fields.tag_checkpoint,
    ))
}

objects! {
    /// Ordered destination entries and their mappings from the source at freeze.
    MoveList {
        #[serde(deserialize_with = "crate::integer::required")]
        list_version: u64,
        /// The border. When nothing of the chat is sealed yet, the list leaves it
        /// out, and this has ordinal 0 and an empty `mid`: see [`MoveList::border`].
        #[serde(default = "no_border", deserialize_with = "border", skip_serializing_if = "is_no_border")]
        sealed_through: SealedThrough,
        session: SessionRef,
        source_harness: String,
        source_session: String,
        #[serde(deserialize_with = "source_runner_entries")]
        source_runner_entries: bool,
        preset: String,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        project: Option<MoveProject>,
        model: ModelRef,
        #[serde(deserialize_with = "crate::integer::required")]
        context_window: u64,
        #[serde(deserialize_with = "crate::integer::required")]
        output_reserve: u64,
        rules: ProviderRules,
        #[serde(deserialize_with = "crate::integer::required")]
        now: u64,
        #[serde(default, deserialize_with = "present_integer", skip_serializing_if = "Option::is_none")]
        tag_floor: Option<u64>,
        source_newest: EntryRef,
        newest: Cursor,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        view: Option<View>,
        messages: Vec<MoveRow>,
    }
    /// The project and its folder, used to select settings for the first view.
    MoveProject {
        id: String,
        root: String,
    }
    /// Entry identity without a digest. The border already names sealed history.
    EntryRef {
        #[serde(deserialize_with = "crate::integer::required")]
        ordinal: u64,
        mid: String,
    }
    /// The destination's compact entry, and the source entries it took from.
    MoveRow {
        entry: Entry,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        source: Option<Vec<SourceEntry>>,
    }
    SourceEntry {
        #[serde(deserialize_with = "crate::integer::required")]
        ordinal: u64,
        mid: String,
        parts: Vec<SourcePart>,
    }
    SourcePart {
        id: String,
        to: Vec<String>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        attachments: Option<Vec<SourceAttachment>>,
    }
    SourceAttachment {
        id: String,
        to: Vec<String>,
    }
}

/// Session identities and the settings the destination will announce at Setup.
/// Passed by named field so the source session and destination preset cannot
/// be confused in a positional argument list.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveContext {
    pub session: SessionRef,
    pub source_harness: String,
    pub source_session: String,
    pub preset: String,
    pub project: Option<MoveProject>,
    pub model: ModelRef,
    pub context_window: u64,
    pub output_reserve: u64,
    pub rules: ProviderRules,
    pub now: u64,
    pub tag_floor: Option<u64>,
}

impl MoveList {
    /// The last sealed entry, or `None` when nothing of the chat is sealed yet and
    /// `messages` holds all of it.
    pub fn border(&self) -> Option<&SealedThrough> {
        (!is_no_border(&self.sealed_through)).then_some(&self.sealed_through)
    }

    /// Build the list of a chat of which nothing is sealed yet.
    pub fn without_border(
        context: MoveContext,
        source_newest: EntryRef,
        newest: Cursor,
        messages: Vec<MoveRow>,
    ) -> Self {
        Self::new(context, no_border(), source_newest, newest, messages)
    }

    /// Build a list with destination entries and no applied source view.
    pub fn new(
        context: MoveContext,
        sealed_through: SealedThrough,
        source_newest: EntryRef,
        newest: Cursor,
        messages: Vec<MoveRow>,
    ) -> Self {
        Self {
            list_version: LIST_VERSION,
            sealed_through,
            session: context.session,
            source_harness: context.source_harness,
            source_session: context.source_session,
            source_runner_entries: true,
            preset: context.preset,
            project: context.project,
            model: context.model,
            context_window: context.context_window,
            output_reserve: context.output_reserve,
            rules: context.rules,
            now: context.now,
            tag_floor: context.tag_floor,
            source_newest,
            newest,
            view: None,
            messages,
        }
    }
}

impl MoveProject {
    pub fn new(id: impl Into<String>, root: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            root: root.into(),
        }
    }
}

impl EntryRef {
    pub fn new(ordinal: u64, mid: impl Into<String>) -> Self {
        Self {
            ordinal,
            mid: mid.into(),
        }
    }
}

impl MoveRow {
    pub fn new(entry: Entry, source: Option<Vec<SourceEntry>>) -> Self {
        Self { entry, source }
    }
}

impl SourceEntry {
    pub fn new(entry: EntryRef, parts: Vec<SourcePart>) -> Self {
        Self {
            ordinal: entry.ordinal,
            mid: entry.mid,
            parts,
        }
    }
}

impl SourcePart {
    pub fn new(id: impl Into<String>, to: Vec<String>) -> Self {
        Self {
            id: id.into(),
            to,
            attachments: None,
        }
    }
}

impl SourceAttachment {
    pub fn new(id: impl Into<String>, to: Vec<String>) -> Self {
        Self { id: id.into(), to }
    }
}

/// A violation visible in the list itself. Row indices are zero-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckError {
    ListVersionUnsupported,
    SourceRunnerEntriesNotTrue,
    DestinationOrder {
        row: usize,
    },
    SourceIncomplete {
        row: Option<usize>,
    },
    PartMapping {
        row: usize,
    },
    UnmappedPart {
        row: usize,
    },
    MessageIdRepeated {
        row: usize,
    },
    NewestMismatch,
    /// The view cuts, so something is closed, but no border says what.
    CutWithoutBorder,
}

impl CheckError {
    /// The provider's refusal code. Several structural errors share `list_unreadable`.
    pub fn code(self) -> &'static str {
        match self {
            Self::ListVersionUnsupported => LIST_VERSION_UNSUPPORTED,
            Self::SourceRunnerEntriesNotTrue
            | Self::DestinationOrder { .. }
            | Self::PartMapping { .. }
            | Self::UnmappedPart { .. }
            | Self::NewestMismatch
            | Self::CutWithoutBorder => LIST_UNREADABLE,
            Self::SourceIncomplete { .. } => SOURCE_INCOMPLETE,
            Self::MessageIdRepeated { .. } => MESSAGE_ID_REPEATED,
        }
    }
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {self:?}", self.code())
    }
}

impl std::error::Error for CheckError {}

/// Check version, the destination-entry flag, entry order and identity,
/// source coverage, part mappings, and the newest destination cursor's position.
/// The list cannot prove content digests, the source's view, or history outside it.
pub fn check(list: &MoveList) -> Result<(), CheckError> {
    if list.list_version != LIST_VERSION {
        return Err(CheckError::ListVersionUnsupported);
    }
    check_source_runner_entries(list.source_runner_entries)?;
    if list.border().is_none() {
        if list.messages.is_empty() {
            return Err(CheckError::NewestMismatch);
        }
        let mut edits = list.view.iter().flat_map(|view| &view.edits);
        if edits.any(|edit| matches!(edit.op, EditOp::Cut { .. })) {
            return Err(CheckError::CutWithoutBorder);
        }
    }
    let mut destination = list.sealed_through.ordinal;
    let mut mids = HashSet::from([list.sealed_through.mid.as_str()]);
    let mut source = (
        list.sealed_through.ordinal,
        list.sealed_through.mid.as_str(),
    );
    let mut source_row = None;
    let mut current_parts = HashMap::new();
    for (row, message) in list.messages.iter().enumerate() {
        if destination.checked_add(1) != Some(message.entry.ordinal) {
            return Err(CheckError::DestinationOrder { row });
        }
        destination = message.entry.ordinal;
        if !mids.insert(&message.entry.mid) {
            return Err(CheckError::MessageIdRepeated { row });
        }
        let Some(entries) = &message.source else {
            continue;
        };
        if entries.is_empty() {
            return Err(CheckError::SourceIncomplete { row: Some(row) });
        }
        let parts: HashMap<_, _> = message
            .entry
            .parts
            .iter()
            .map(|part| (part.id.as_str(), &part.body))
            .collect();
        let mut named = HashSet::new();
        for entry in entries {
            let first_mention = source.0.checked_add(1) == Some(entry.ordinal);
            if first_mention {
                source = (entry.ordinal, &entry.mid);
                current_parts.clear();
            } else if source != (entry.ordinal, &entry.mid)
                || source_row.is_none()
                || source_row == Some(row)
            {
                return Err(CheckError::SourceIncomplete { row: Some(row) });
            }
            source_row = Some(row);
            let mut ids = HashSet::new();
            for part in &entry.parts {
                if !ids.insert(part.id.as_str()) {
                    return Err(CheckError::PartMapping { row });
                }
                let mapped = !part.to.is_empty();
                let previous = current_parts.insert(part.id.as_str(), mapped);
                if (!mapped && (!first_mention || previous.is_some())) || previous == Some(false) {
                    return Err(CheckError::UnmappedPart { row });
                }
                for id in &part.to {
                    if !parts.contains_key(id.as_str()) || !named.insert(id.as_str()) {
                        return Err(CheckError::PartMapping { row });
                    }
                }
                if let Some(attachments) = &part.attachments {
                    let targets: HashSet<_> = part
                        .to
                        .iter()
                        .filter_map(|id| match parts[id.as_str()] {
                            PartBody::Tool(tool) => Some(tool.attachments()),
                            _ => None,
                        })
                        .flatten()
                        .map(|attachment| attachment.id.as_str())
                        .collect();
                    if attachments
                        .iter()
                        .flat_map(|attachment| &attachment.to)
                        .any(|id| !targets.contains(id.as_str()))
                    {
                        return Err(CheckError::PartMapping { row });
                    }
                }
            }
        }
    }
    if source != (list.source_newest.ordinal, list.source_newest.mid.as_str()) {
        return Err(CheckError::SourceIncomplete { row: None });
    }
    let newest_mid = list
        .messages
        .last()
        .map_or(list.sealed_through.mid.as_str(), |row| {
            row.entry.mid.as_str()
        });
    if (list.newest.ordinal, list.newest.mid.as_str()) != (destination, newest_mid) {
        return Err(CheckError::NewestMismatch);
    }
    Ok(())
}
