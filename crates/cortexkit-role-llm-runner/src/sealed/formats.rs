//! Names of the record formats in a store's files (CONTRACT §9.31.1,
//! `sealed_history.formats`).

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Deserializer};

use super::valid_store;

/// One list of format names per store. The order of the names in a list means
/// nothing.
pub type Formats = BTreeMap<String, Vec<String>>;

/// How many format names one store may have. A runner names every format that it
/// can still read, so its list only grows.
const MAX_NAMES: usize = 512;

/// Check the store names, and that each store has 1 to 512 distinct format
/// names of the form `^[a-z][a-z0-9./-]{0,63}$`. A map without any store is
/// refused too: a chat always needs at least its runner's own store, and an
/// empty map would look like a chat that every program can read.
pub fn check_formats(formats: &Formats) -> Result<(), String> {
    if formats.is_empty() {
        return Err("formats names no store".into());
    }
    for (store, names) in formats {
        if !valid_store(store) {
            return Err(format!("formats has the invalid store name {store:?}"));
        }
        if !(1..=MAX_NAMES).contains(&names.len()) {
            return Err(format!(
                "formats.{store} must contain 1 to {MAX_NAMES} names"
            ));
        }
        let mut seen = HashSet::new();
        for (index, name) in names.iter().enumerate() {
            if !valid_format(name) {
                return Err(format!("invalid format name at formats.{store}[{index}]"));
            }
            if !seen.insert(name) {
                return Err(format!("duplicate format name at formats.{store}[{index}]"));
            }
        }
    }
    Ok(())
}

fn valid_format(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'/' | b'-')
        })
}

/// Decode a member that may be absent but never `null`. An absent member means
/// a program older than the member, which `null` doesn't say.
pub(super) fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Formats>, D::Error> {
    Formats::deserialize(d).map(Some)
}

/// Why a destination can't be offered for a chat with sealed parts. Each
/// variant says what a coordinator can tell the person.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MissingFormat {
    /// The destination can't read `name` in parts of `store`. The
    /// destination's program needs an update.
    Name { store: String, name: String },
    /// The destination says no valid names. A runner that declares
    /// `sealed_history` without them is older than the rule, so the
    /// destination's program needs an update.
    ReadableUnknown,
    /// The chat's runner says no valid names for this chat. It may be older
    /// than the rule, or unable to tell for this chat. So a coordinator names
    /// a program that needs an update only when it knows more, for example
    /// that the runner's own describe answer has no `formats` either.
    NeededUnknown,
    /// Neither side says valid names. Both variants above apply.
    BothUnknown,
}

impl fmt::Display for MissingFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name { store, name } => {
                write!(f, "the destination can't read {name:?} in store {store:?}")
            }
            Self::ReadableUnknown => f.write_str("the destination names no readable formats"),
            Self::NeededUnknown => f.write_str("the source names no needed formats"),
            Self::BothUnknown => f.write_str("neither side names its formats"),
        }
    }
}

impl std::error::Error for MissingFormat {}

/// Can the destination read every format that a chat with sealed parts needs?
///
/// `needed` is `sealed_formats` of the chat's `session.head`, and later
/// `sealed.formats` of the `harness_move.freeze` answer. `readable` is
/// `sealed_history.formats` of the destination's describe answer. `Ok(())` is
/// the only answer that allows the move. A missing map on either side is an
/// error and never "nothing is missing"; a malformed one ([`check_formats`])
/// counts as missing.
///
/// [`MissingFormat::Name`] holds the first name that the destination lacks,
/// ordered by store and then by name, both ascending, so that the same two
/// answers always give the person the same message.
///
/// A coordinator doesn't call this when source and destination are the same
/// runner module: one program then reads both sides.
///
/// The comparison only prevents a wait that would end in a refusal. The
/// destination still opens the parts at the import and may refuse
/// `sealed_part_unreadable {reason: "unsupported"}`.
pub fn missing_format(
    needed: Option<&Formats>,
    readable: Option<&Formats>,
) -> Result<(), MissingFormat> {
    let valid = |formats: &&Formats| check_formats(formats).is_ok();
    let (needed, readable) = match (needed.filter(valid), readable.filter(valid)) {
        (Some(needed), Some(readable)) => (needed, readable),
        (Some(_), None) => return Err(MissingFormat::ReadableUnknown),
        (None, Some(_)) => return Err(MissingFormat::NeededUnknown),
        (None, None) => return Err(MissingFormat::BothUnknown),
    };
    for (store, names) in needed {
        let known = readable.get(store).map(Vec::as_slice).unwrap_or_default();
        if let Some(name) = names.iter().filter(|name| !known.contains(name)).min() {
            return Err(MissingFormat::Name {
                store: store.clone(),
                name: name.clone(),
            });
        }
    }
    Ok(())
}
