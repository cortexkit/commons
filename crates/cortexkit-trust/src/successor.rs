use std::cmp::Ordering;

use crate::document::{Cutoff, Document};
use crate::{KeyId, KeyState, TrustError, VerifiedKeyList};

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Change {
    Added {
        key: KeyId,
        state: KeyState,
    },
    StateChanged {
        key: KeyId,
        before: KeyState,
        after: KeyState,
    },
    CutoffChanged {
        key: KeyId,
    },
}

/// Enforce the restrictions even if the reader skipped intermediate lists.
pub fn check_successor(prev: &VerifiedKeyList, next: &VerifiedKeyList) -> Result<(), TrustError> {
    if prev.root != next.root {
        return Err(TrustError::WrongRoot);
    }
    match next.seq().cmp(&prev.seq()) {
        Ordering::Less => Err(TrustError::OlderList),
        Ordering::Equal if next.digest == prev.digest => Ok(()),
        Ordering::Equal => Err(TrustError::ConflictingList),
        Ordering::Greater => check(&prev.parsed, &next.parsed),
    }
}

/// The refused lists that still contradict `record`, or an error if `record` doesn't
/// follow one of them. A refused list that `record` follows needs no further attention.
pub(crate) fn still_contradicting(
    refused: &[VerifiedKeyList],
    record: &VerifiedKeyList,
) -> Result<Vec<VerifiedKeyList>, TrustError> {
    let mut contradicting = Vec::new();
    for list in refused {
        match check_successor(list, record) {
            Ok(()) => (),
            Err(TrustError::ConflictingList) => contradicting.push(list.clone()),
            Err(error) => return Err(error),
        }
    }
    Ok(contradicting)
}

pub(crate) fn check(prev: &Document, next: &Document) -> Result<(), TrustError> {
    // Both dates use a fixed-width, UTC-only form, so their byte order is time order.
    if next.issued_at < prev.issued_at {
        return Err(TrustError::IssuedAtDecreased);
    }
    for (id, before) in &prev.keys {
        let after = next.keys.get(id).ok_or(TrustError::KeyOmitted)?;
        if before.public_key != after.public_key {
            return Err(TrustError::KeyReassigned);
        }
        use KeyState::*;
        match (before.state, after.state) {
            (Active, _) => continue, // A cutoff can be introduced when a key first closes.
            (Retired, Retired | Compromised) | (Compromised, Compromised) => (),
            _ => return Err(TrustError::StateRegressed),
        }
        match (&before.cutoff, &after.cutoff) {
            (_, None) => (),
            (left, right) if left == right => (),
            (Some(Cutoff::Catalog(old)), Some(Cutoff::Catalog(new)))
                if new.iter().all(|record| old.binary_search(record).is_ok()) => {}
            // A different checkpoint does not prove a smaller history. A closed key
            // cannot gain a new historical allowance, even when marked compromised.
            _ => return Err(TrustError::CutoffExpanded),
        }
    }
    Ok(())
}

pub(crate) fn changes(prev: Option<&Document>, next: &Document) -> Vec<Change> {
    let mut changes = Vec::new();
    for (key, after) in &next.keys {
        if let Some(before) = prev.and_then(|doc| doc.keys.get(key)) {
            if before.state != after.state {
                changes.push(Change::StateChanged {
                    key: key.clone(),
                    before: before.state,
                    after: after.state,
                });
            }
            if before.cutoff != after.cutoff {
                changes.push(Change::CutoffChanged { key: key.clone() });
            }
        } else {
            changes.push(Change::Added {
                key: key.clone(),
                state: after.state,
            });
        }
    }
    changes
}

pub(crate) fn changed_keys(
    prev: Option<&VerifiedKeyList>,
    next: Option<&VerifiedKeyList>,
) -> Vec<KeyId> {
    let (Some(prev), Some(next)) = (prev, next) else {
        return Vec::new();
    };
    prev.parsed
        .keys
        .iter()
        .filter_map(|(key, before)| {
            let after = next.parsed.keys.get(key)?;
            (before.state != after.state || before.cutoff != after.cutoff).then(|| key.clone())
        })
        .collect()
}
