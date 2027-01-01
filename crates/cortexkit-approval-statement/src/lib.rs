//! What a person's device signs to approve something on a CortexKit computer, and the
//! checks on it.
//!
//! - [`settings`]: the answer to a card for changed settings (`ck-config-consent/v3`,
//!   `ck-config-consent-local/v1`).
//! - [`presence`]: the answer to "Verify it's you" (`cortexkit-operator-presence-*`).
//! - [`update`]: one approval to update one or more computers (`ck-update-consent/v1`).
//!
//! Every statement is RFC 8785 canonical JSON. Member values are strings except for
//! the update statement's array of computers, whose rows have string values.
//! The device signs those bytes with its [`ApprovalKey`]. Nothing here reads a clock, a
//! file or the network: the caller says what it asked for and which key counts, and never
//! takes either from the answer. `CONTRACT.md` has the rules.

mod key;
pub mod presence;
pub mod settings;
pub mod update;

pub use key::{ApprovalKey, KeyKind};

use std::collections::BTreeMap;

/// The members of a statement: exactly `names`, each a string.
fn members(bytes: &[u8], names: &[&str]) -> Option<BTreeMap<String, String>> {
    let members: BTreeMap<String, String> = serde_json::from_slice(bytes).ok()?;
    (members.len() == names.len() && names.iter().all(|name| members.contains_key(*name)))
        .then_some(members)
}

/// Writing the members again and comparing the bytes also refuses a member that stands
/// there twice, spaces, and any other way to write the same values.
fn is_canonical(bytes: &[u8], members: &BTreeMap<String, String>) -> bool {
    canonical(members) == bytes
}

fn canonical<K: Ord + AsRef<str>, V: AsRef<str>>(members: &BTreeMap<K, V>) -> Vec<u8> {
    let members: BTreeMap<&str, &str> = members
        .iter()
        .map(|(name, value)| (name.as_ref(), value.as_ref()))
        .collect();
    serde_jcs::to_vec(&members).expect("an object of strings always has a canonical form")
}

/// Digits only, no leading zero except in `0` itself, within `u64`.
fn decimal(text: &str) -> Option<u64> {
    if text.is_empty()
        || !text.bytes().all(|byte| byte.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return None;
    }
    text.parse().ok()
}
