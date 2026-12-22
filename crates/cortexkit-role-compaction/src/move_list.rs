//! Version 2 of the sealed-history move list (CONTRACT W5.9).

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::part::PartBody;
use crate::read::Entry;
use crate::view::View;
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

// Derived struct deserializers also accept positional sequences. The levels
// W5.9 defines are named objects, without changing Entry or View decoding.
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
        #[serde(deserialize_with = "border")]
        sealed_through: SealedThrough,
        source_newest: EntryRef,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        view: Option<View>,
        messages: Vec<MoveRow>,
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

impl MoveList {
    pub fn new(
        sealed_through: SealedThrough,
        source_newest: EntryRef,
        messages: Vec<MoveRow>,
    ) -> Self {
        Self {
            list_version: LIST_VERSION,
            sealed_through,
            source_newest,
            view: None,
            messages,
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
    DestinationOrder { row: usize },
    SourceIncomplete { row: Option<usize> },
    PartMapping { row: usize },
    UnmappedPart { row: usize },
    MessageIdRepeated { row: usize },
}

impl CheckError {
    /// The provider's refusal code. Several structural errors share `list_unreadable`.
    pub fn code(self) -> &'static str {
        match self {
            Self::ListVersionUnsupported => LIST_VERSION_UNSUPPORTED,
            Self::DestinationOrder { .. }
            | Self::PartMapping { .. }
            | Self::UnmappedPart { .. } => LIST_UNREADABLE,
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

/// Check version and rules 1–5. This cannot verify the source's view, actual
/// part coverage or stored border, or the destination's history before it.
pub fn check(list: &MoveList) -> Result<(), CheckError> {
    if list.list_version != LIST_VERSION {
        return Err(CheckError::ListVersionUnsupported);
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
        let mut named = HashMap::new();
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
                let identity = (entry.ordinal, part.id.as_str());
                for id in &part.to {
                    if !parts.contains_key(id.as_str())
                        || named
                            .insert(id.as_str(), identity)
                            .is_some_and(|other| other != identity)
                    {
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
    Ok(())
}
