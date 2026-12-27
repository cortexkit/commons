//! Structured causes and other texts that an app can say in the person's
//! language, plus the `cortexkit.causes/v1` lists that define them.
//!
//! `CONTRACT.md` is normative. This crate is pure: no connection, clock,
//! threads or file access, and no panic on any input. Producers build a
//! [`Cause`] or [`Causes`] and call `check()` in their tests; readers use
//! [`Causes::from_detail`] (or [`Causes::from_object`]) for a lenient read and
//! [`Group::for_reader`] for the group to report. A program's published
//! [`CauseList`] checks what it really sends with [`CauseList::allows`] and
//! compares releases with [`compatible`].
//! For other texts, [`Text::from_json`] reads a whole text or returns an error.

#![forbid(unsafe_code)]

mod cause;
mod compat;
mod grammar;
mod list;
mod open;
mod text;
mod value;

pub use cause::{Cause, CauseError, Causes};
pub use compat::{compatible, Problem};
pub use list::{
    AllowError, CauseDefinition, CauseList, ListError, PhraseDefinition, StaticCauseDefinition,
    StaticCauseList, StaticPhraseDefinition, StaticValueSpec, ValueSpec,
};
pub use open::{As, Group, Join, Started, ThingOf};
pub use text::{Phrase, Text, TextError};
pub use value::{Value, ValueType};

/// The schema string of a published cause list.
pub const SCHEMA: &str = "cortexkit.causes/v1";
/// Fewest causes in a [`Causes`] list.
pub const MIN_CAUSES: usize = 1;
/// Most causes in a [`Causes`] list.
pub const MAX_CAUSES: usize = 8;
/// Most values on one cause.
pub const MAX_VALUES: usize = 16;
/// Most characters in a value name.
pub const MAX_VALUE_NAME_CHARS: usize = 32;
/// Most characters in a string value or value part.
pub const MAX_VALUE_TEXT_CHARS: usize = 400;
/// Most names in a `names` value.
pub const MAX_NAMES: usize = 20;
/// Most characters in a cause code.
pub const MAX_CODE_CHARS: usize = 64;
/// Most characters in a module id or `owner`.
pub const MAX_MODULE_CHARS: usize = 64;
/// Most characters this crate accepts in a group string.
pub const MAX_GROUP_CHARS: usize = 64;
/// Largest integer a value can hold (`2^53 - 1`), exact in JSON peers.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
