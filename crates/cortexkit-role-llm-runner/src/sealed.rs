//! Sealed history references, move members and validation (CONTRACT §9.31).

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

mod blocked;
mod formats;
mod wire;
pub use blocked::{unavailable_reasons, SealBlocked};
pub use formats::{check_formats, missing_format, Formats, MissingFormat};
pub use wire::*;

/// What stands in place of the harness in the `sessionRef` of a part's stream
/// (contract §9.31.7).
pub const PART_STREAM_HARNESS: &str = "sealed-part";

/// The agent-data ref kinds of parts, one for each module that owns a store
/// (contract §9.31.7).
pub mod part_ref_kinds {
    pub const BROCA: &str = "broca-sealed-part";
    pub const THALAMUS: &str = "thalamus-sealed-part";
}

/// The last message in a sealed range and the highest tag through it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealedThrough {
    pub ordinal: u64,
    pub mid: String,
    pub tag_checkpoint: u64,
}

impl SealedThrough {
    pub fn new(ordinal: u64, mid: impl Into<String>, tag_checkpoint: u64) -> Self {
        Self {
            ordinal,
            mid: mid.into(),
            tag_checkpoint,
        }
    }
}

/// A range of closed messages at a particular position in its owner's store.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealedPart {
    pub store: String,
    pub locator: String,
    pub incarnation: String,
    pub position: String,
    pub first: u64,
    pub tag_before: u64,
    pub through: SealedThrough,
}

impl SealedPart {
    pub fn new(
        part: PartRef,
        position: impl Into<String>,
        first: u64,
        tag_before: u64,
        through: SealedThrough,
    ) -> Self {
        Self {
            store: part.store,
            locator: part.locator,
            incarnation: part.incarnation,
            position: position.into(),
            first,
            tag_before,
            through,
        }
    }

    /// Identify the whole part for release, independent of which position was read.
    pub fn part_ref(&self) -> PartRef {
        PartRef::new(
            self.store.clone(),
            self.locator.clone(),
            self.incarnation.clone(),
        )
    }
}

/// Opaque identity for release, never a path or a key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PartRef {
    pub store: String,
    pub locator: String,
    pub incarnation: String,
}

impl PartRef {
    pub fn new(
        store: impl Into<String>,
        locator: impl Into<String>,
        incarnation: impl Into<String>,
    ) -> Self {
        Self {
            store: store.into(),
            locator: locator.into(),
            incarnation: incarnation.into(),
        }
    }
}

/// The `sealed_history` describe member. Unknown answer fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealedHistory {
    pub store: String,
    pub reads: Vec<String>,
    /// Every format name that this build can read in a part of each store in
    /// `reads` (`sealed_history.formats`). Absent on a runner older than
    /// 0.10.69, which then can't be offered for a move with sealed parts to
    /// another runner module.
    #[serde(
        default,
        deserialize_with = "formats::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub formats: Option<Formats>,
}

impl SealedHistory {
    pub fn new(store: impl Into<String>, reads: Vec<String>) -> Self {
        Self {
            store: store.into(),
            reads,
            formats: None,
        }
    }

    pub fn with_formats(mut self, formats: Formats) -> Self {
        self.formats = Some(formats);
        self
    }

    /// Check the store name, the read list, the ability to read one's own
    /// store, and that `formats` has a valid list for exactly the stores in
    /// `reads`.
    pub fn check(&self) -> Result<(), String> {
        if !valid_store(&self.store) {
            return Err("invalid store name".into());
        }
        if !(1..=16).contains(&self.reads.len()) {
            return Err("reads must contain 1 to 16 names".into());
        }
        let mut names = HashSet::new();
        for (index, store) in self.reads.iter().enumerate() {
            if !valid_store(store) {
                return Err(format!("invalid store name at reads[{index}]"));
            }
            if !names.insert(store) {
                return Err(format!("duplicate store name at reads[{index}]"));
            }
        }
        if !names.contains(&self.store) {
            return Err("reads does not include store".into());
        }
        if let Some(formats) = &self.formats {
            check_formats(formats)?;
            if let Some(store) = self
                .reads
                .iter()
                .find(|store| !formats.contains_key(*store))
            {
                return Err(format!("formats has no list for {store:?}"));
            }
            if let Some(store) = formats.keys().find(|store| !names.contains(store)) {
                return Err(format!("formats has a list for {store:?}, not in reads"));
            }
        }
        Ok(())
    }
}

fn valid_store(name: &str) -> bool {
    // Both names use the same ASCII grammar, independent of what they name.
    crate::harness_move::valid_harness_name(name)
}

pub(crate) fn check_include_sealed<S: AsRef<str>>(
    include_sealed: bool,
    groups: &[S],
) -> Result<(), &'static str> {
    if include_sealed
        && !groups
            .iter()
            .any(|group| group.as_ref() == crate::capabilities::SEALED_HISTORY)
    {
        return Err(crate::read::fields::INCLUDE_SEALED);
    }
    Ok(())
}

pub(crate) fn deserialize_sealed_first<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    bool::deserialize(deserializer)
        .map_err(|error| serde::de::Error::custom(format_args!("sealed_first: {error}")))
}

pub(crate) fn check_sealed_first<S: AsRef<str>>(
    sealed_first: bool,
    groups: &[S],
) -> Result<(), &'static str> {
    if sealed_first
        && !groups
            .iter()
            .any(|group| group.as_ref() == crate::capabilities::SEALED_FIRST)
    {
        return Err(crate::read::fields::SEALED_FIRST);
    }
    Ok(())
}

/// A part-list violation. Indices are zero-based; length applies to the whole list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PartsError {
    Length,
    Store { index: usize },
    Locator { index: usize },
    Incarnation { index: usize },
    Position { index: usize },
    First { index: usize },
    TagBefore { index: usize },
    ThroughOrdinal { index: usize },
    ThroughTagCheckpoint { index: usize },
}

impl fmt::Display for PartsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid sealed part list: {self:?}")
    }
}

impl std::error::Error for PartsError {}

/// Check the reference fields and the contiguous ordinal and tag ranges. Only
/// the store can verify the contents at an opaque locator and position. An
/// empty list is valid: nothing of the chat is closed yet (CONTRACT §9.31,
/// `sealed_history.list`).
pub fn check_parts(parts: &[SealedPart]) -> Result<(), PartsError> {
    if parts.len() > 256 {
        return Err(PartsError::Length);
    }
    let mut first = Some(1);
    let mut tag_before = 0;
    for (index, part) in parts.iter().enumerate() {
        if !valid_store(&part.store) {
            return Err(PartsError::Store { index });
        }
        if !(1..=1024).contains(&part.locator.len()) {
            return Err(PartsError::Locator { index });
        }
        if !(1..=128).contains(&part.incarnation.len()) {
            return Err(PartsError::Incarnation { index });
        }
        if !(1..=256).contains(&part.position.len()) {
            return Err(PartsError::Position { index });
        }
        if first != Some(part.first) {
            return Err(PartsError::First { index });
        }
        if tag_before != part.tag_before {
            return Err(PartsError::TagBefore { index });
        }
        if part.through.ordinal < part.first {
            return Err(PartsError::ThroughOrdinal { index });
        }
        if part.through.tag_checkpoint < part.tag_before {
            return Err(PartsError::ThroughTagCheckpoint { index });
        }
        first = part.through.ordinal.checked_add(1);
        tag_before = part.through.tag_checkpoint;
    }
    Ok(())
}

/// A successor that does not retain the saved prefix. Indices are zero-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SuccessorError {
    Saved(PartsError),
    New(PartsError),
    Removed { index: usize },
    ChangedEarlierPart { index: usize },
    ChangedLastIdentity { index: usize },
    OrdinalWentBack { index: usize },
    TagCheckpointWentBack { index: usize },
    ChangedMidAtSameOrdinal { index: usize },
}

impl fmt::Display for SuccessorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid sealed history successor: {self:?}")
    }
}

impl std::error::Error for SuccessorError {}

/// Check a newly frozen list against the chat's saved list. An empty `saved`
/// slice means this chat has no previously saved parts. After a list with parts,
/// an empty one is refused as [`SuccessorError::Removed`].
pub fn check_successor(saved: &[SealedPart], new: &[SealedPart]) -> Result<(), SuccessorError> {
    if !saved.is_empty() {
        check_parts(saved).map_err(SuccessorError::Saved)?;
    }
    if new.len() < saved.len() {
        return Err(SuccessorError::Removed { index: new.len() });
    }
    check_parts(new).map_err(SuccessorError::New)?;
    for (index, (old, next)) in saved.iter().zip(new).enumerate() {
        if index + 1 < saved.len() {
            if old != next {
                return Err(SuccessorError::ChangedEarlierPart { index });
            }
            continue;
        }
        if old.store != next.store
            || old.locator != next.locator
            || old.incarnation != next.incarnation
            || old.first != next.first
            || old.tag_before != next.tag_before
        {
            return Err(SuccessorError::ChangedLastIdentity { index });
        }
        if next.through.ordinal < old.through.ordinal {
            return Err(SuccessorError::OrdinalWentBack { index });
        }
        if next.through.tag_checkpoint < old.through.tag_checkpoint {
            return Err(SuccessorError::TagCheckpointWentBack { index });
        }
        if next.through.ordinal == old.through.ordinal && next.through.mid != old.through.mid {
            return Err(SuccessorError::ChangedMidAtSameOrdinal { index });
        }
    }
    Ok(())
}
