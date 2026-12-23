//! Moving a head's whole history to another harness (CONTRACT §9.29): the
//! `harness_move` describe member and the shared history package codec.
//!
//! A runner that declares the `harness_move` capability group lists, in its
//! `role.describe` answer, which harnesses it can export a head from, which
//! it can import a head into from a `harness-move/v1` package, and which
//! same-runner pairs it moves in-process without a package. The freeze,
//! export and import wire types are in [`crate::sealed`].

use serde::{Deserialize, Serialize};

mod codec;
mod facts;
mod package;

pub use codec::{CodecError, Decoder, Encoder, ErrorReason};
pub use facts::EntryFacts;
pub(crate) use package::object as package_object;
pub use package::*;

/// The only package form this contract defines (§9.29).
pub const FORMAT: &str = "harness-move/v1";

/// The most entries each of `exports`, `imports` and `within` may hold.
pub const MAX_ENTRIES: usize = 16;

/// The `harness_move` member of a `role.describe` answer:
/// `{format, exports, imports, within?}`.
///
/// Decoded leniently, like the rest of the describe answer: an unknown member
/// inside it is ignored. [`check_harness_move`] checks the rules a consumer
/// relies on. Non-exhaustive so a later optional member is additive: build
/// one with [`HarnessMove::new`] and [`HarnessMove::with_within`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HarnessMove {
    /// The package form; [`FORMAT`] is the only accepted value.
    pub format: String,
    /// Harnesses whose heads this runner can export as a package.
    pub exports: Vec<String>,
    /// Harnesses this runner can create a head in from any exporting
    /// runner's package.
    pub imports: Vec<String>,
    /// Same-runner pairs this runner moves in-process with its own move
    /// operation, without a package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Vec<HarnessPair>>,
}

impl HarnessMove {
    /// A member in the [`FORMAT`] form with these export and import lists
    /// and no `within` pairs.
    pub fn new(exports: Vec<String>, imports: Vec<String>) -> Self {
        Self {
            format: FORMAT.to_owned(),
            exports,
            imports,
            within: None,
        }
    }

    pub fn with_within(mut self, pairs: Vec<HarnessPair>) -> Self {
        self.within = Some(pairs);
        self
    }

    /// Whether the runner must serve the seven `harness_move.*` operations:
    /// true when it exports or imports any harness by package. A runner that
    /// lists only `within` pairs moves them with its own operation and needs
    /// none of them (§9.29.1, `harness_move.ops`).
    pub fn requires_ops(&self) -> bool {
        !self.exports.is_empty() || !self.imports.is_empty()
    }
}

/// One same-runner pair in [`HarnessMove::within`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HarnessPair {
    pub from: String,
    pub to: String,
}

impl HarnessPair {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
        }
    }
}

/// Whether `name` is a harness name: `^[a-z][a-z0-9-]{0,31}$`.
pub fn valid_harness_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Check a decoded `harness_move` member against §9.29.1. On failure the
/// error names what is wrong, for example `exports lists "pi" twice`;
/// `describe::check_describe` reports it as
/// `invalid_harness_move: <that text>`.
pub fn check_harness_move(member: &HarnessMove) -> Result<(), String> {
    if member.format != FORMAT {
        return Err(format!("format is {:?}, not {FORMAT:?}", member.format));
    }
    check_names("exports", &member.exports)?;
    check_names("imports", &member.imports)?;
    let within = member.within.as_deref().unwrap_or_default();
    if within.len() > MAX_ENTRIES {
        return Err(format!(
            "within has {} entries, more than {MAX_ENTRIES}",
            within.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for pair in within {
        for name in [&pair.from, &pair.to] {
            if !valid_harness_name(name) {
                return Err(format!("within names {name:?}, not a harness name"));
            }
        }
        if !seen.insert(pair) {
            return Err(format!(
                "within lists {{from: {:?}, to: {:?}}} twice",
                pair.from, pair.to
            ));
        }
    }
    if !member.requires_ops() && within.is_empty() {
        return Err("exports, imports and within are all empty".to_owned());
    }
    Ok(())
}

fn check_names(list: &str, names: &[String]) -> Result<(), String> {
    if names.len() > MAX_ENTRIES {
        return Err(format!(
            "{list} has {} entries, more than {MAX_ENTRIES}",
            names.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if !valid_harness_name(name) {
            return Err(format!("{list} names {name:?}, not a harness name"));
        }
        if !seen.insert(name.as_str()) {
            return Err(format!("{list} lists {name:?} twice"));
        }
    }
    Ok(())
}
