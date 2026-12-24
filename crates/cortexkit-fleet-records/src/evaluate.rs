use std::collections::{BTreeMap, BTreeSet};

use crate::{Cancel, Deny, DenyLift, Record, Setting, SettingSubject};

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantFacts {
    pub grant_id: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub replaces: Vec<String>,
    pub rows: Vec<RowFacts>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowFacts {
    pub row_key: String,
    pub subject: String,
    pub actions: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovalFacts {
    pub id: String,
    pub issued_at_ms: u64,
    pub cancels: Vec<Cancel>,
}

/// Row key → action id → the grant ids that still give it.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Deserialize)]
pub struct EffectiveSet(pub BTreeMap<String, BTreeMap<String, BTreeSet<String>>>);

/// Computes permissions from accumulated grants and removals applied on this machine.
pub fn effective(grants: &[GrantFacts], removals: &[RemovalFacts], now_ms: u64) -> EffectiveSet {
    // Applying a replacement removes its predecessors even if the replacement later expires or is revoked.
    let mut predecessors = BTreeMap::<&str, BTreeSet<&str>>::new();
    for grant in grants.iter().filter(|grant| !grant.replaces.is_empty()) {
        predecessors
            .entry(&grant.grant_id)
            .or_default()
            .extend(grant.replaces.iter().map(String::as_str));
    }
    let replaced: BTreeSet<_> = predecessors.values().flatten().copied().collect();
    let inherits_cancels = removals
        .iter()
        .flat_map(|removal| &removal.cancels)
        .any(|cancel| matches!(cancel, Cancel::Grant { .. }));
    let mut set = EffectiveSet::default();
    for grant in grants {
        if replaced.contains(grant.grant_id.as_str())
            || grant.expires_at_ms.is_some_and(|end| now_ms >= end)
        {
            continue;
        }
        let ancestors = if inherits_cancels {
            replacement_ancestors(&grant.grant_id, &predecessors)
        } else {
            BTreeSet::new()
        };
        for row in &grant.rows {
            for action in &row.actions {
                if !removals
                    .iter()
                    .any(|removal| cancels(removal, grant, &ancestors, row, action))
                {
                    set.0
                        .entry(row.row_key.clone())
                        .or_default()
                        .entry(action.clone())
                        .or_default()
                        .insert(grant.grant_id.clone());
                }
            }
        }
    }
    set
}

fn replacement_ancestors<'a>(
    grant: &str,
    predecessors: &BTreeMap<&'a str, BTreeSet<&'a str>>,
) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut pending = Vec::new();
    pending.extend(predecessors.get(grant).into_iter().flatten().copied());
    while let Some(parent) = pending.pop() {
        if seen.insert(parent) {
            pending.extend(predecessors.get(parent).into_iter().flatten().copied());
        }
    }
    seen
}

fn cancels(
    removal: &RemovalFacts,
    grant: &GrantFacts,
    ancestors: &BTreeSet<&str>,
    row: &RowFacts,
    action: &str,
) -> bool {
    removal.cancels.iter().any(|cancel| {
        let (matches, row_key, action_id) = match cancel {
            Cancel::Grant {
                grant_id,
                row_key,
                action_id,
            } => (
                grant_id == &grant.grant_id
                    || (grant.issued_at_ms < removal.issued_at_ms
                        && ancestors.contains(grant_id.as_str())),
                row_key,
                action_id,
            ),
            Cancel::Subject {
                subject,
                row_key,
                action_id,
            } => (
                subject == &row.subject && grant.issued_at_ms < removal.issued_at_ms,
                row_key,
                action_id,
            ),
        };
        matches
            && row_key.as_ref().is_none_or(|key| key == &row.row_key)
            && action_id.as_deref().is_none_or(|id| id == action)
    })
}

/// The ids of the denies that count on this computer, in any order of input.
///
/// A lift ends exactly the deny whose id and canonical digest it names, and only
/// when it isn't dated before that deny. Two different records can share an id:
/// each is looked at by itself, and the id is returned while one of them is still
/// in force. The caller then applies every record it holds with that id.
///
/// This function checks no signature, signer, fleet or computer. Pass only
/// records that [`verify`](crate::verify) has accepted for this computer and its
/// fleet: an unverified lift would end a deny, and a record addressed to another
/// computer would count here. A lift from a removed device is accepted or refused
/// by the known time of that removal, so two computers agree on the same records
/// only when they verified them with the same removals. A lift accepted before the
/// removal of its signer was known may be refused when it is verified again.
pub fn denies_in_force(denies: &[Deny], lifts: &[DenyLift]) -> BTreeSet<String> {
    let mut lifted_at = BTreeMap::<(&str, &str), u64>::new();
    for lift in lifts {
        for entry in &lift.lifts {
            let latest = lifted_at
                .entry((&entry.deny_id, &entry.deny_digest))
                .or_default();
            *latest = lift.issued_at_ms.max(*latest);
        }
    }
    let lifted = |deny: &Deny| {
        // A malformed deny has no digest, so nothing can lift it.
        let Ok(digest) = Record::Deny(deny.clone()).canonical_digest() else {
            return false;
        };
        lifted_at
            .get(&(deny.id.as_str(), digest.as_str()))
            .is_some_and(|latest| *latest >= deny.issued_at_ms)
    };
    denies
        .iter()
        .filter(|deny| !lifted(deny))
        .map(|deny| deny.id.clone())
        .collect()
}

/// The current setting and the generations with more than one distinct record.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct SettingSelection<'a> {
    pub current: &'a Setting,
    /// Records at each conflicting generation, sorted by id then digest with the winner last.
    pub conflicts: BTreeMap<u64, Vec<&'a Setting>>,
}

/// Selects from already verified settings for the requested subject in a single fleet.
/// Intermediate generations need not be present.
pub fn select_setting<'a>(
    settings: &'a [Setting],
    subject: &SettingSubject,
) -> Option<SettingSelection<'a>> {
    let mut generations = BTreeMap::<_, BTreeMap<_, _>>::new();
    for setting in settings
        .iter()
        .filter(|setting| &setting.subject == subject)
    {
        let Ok(digest) = Record::Setting(setting.clone()).canonical_digest() else {
            continue;
        };
        generations
            .entry(setting.generation)
            .or_default()
            .insert((setting.id.as_str(), digest), setting);
    }
    let (_, highest) = generations.last_key_value()?;
    let (_, &current) = highest.last_key_value()?;
    let conflicts = generations
        .into_iter()
        .filter(|(_, records)| records.len() > 1)
        .map(|(generation, records)| (generation, records.into_values().collect()))
        .collect();
    Some(SettingSelection { current, conflicts })
}
