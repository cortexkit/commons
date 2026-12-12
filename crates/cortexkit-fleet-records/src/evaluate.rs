use std::collections::{BTreeMap, BTreeSet};

use crate::{Cancel, Setting, SettingSubject};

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
    let replaced: BTreeSet<_> = grants.iter().flat_map(|grant| &grant.replaces).collect();
    let mut set = EffectiveSet::default();
    for grant in grants {
        if replaced.contains(&grant.grant_id)
            || grant.expires_at_ms.is_some_and(|end| now_ms >= end)
        {
            continue;
        }
        for row in &grant.rows {
            for action in &row.actions {
                if !removals
                    .iter()
                    .any(|removal| cancels(removal, grant, row, action))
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

fn cancels(removal: &RemovalFacts, grant: &GrantFacts, row: &RowFacts, action: &str) -> bool {
    removal.cancels.iter().any(|cancel| {
        let (matches, row_key, action_id) = match cancel {
            Cancel::Grant {
                grant_id,
                row_key,
                action_id,
            } => (grant_id == &grant.grant_id, row_key, action_id),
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

/// The current setting and the generations with more than one distinct id.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct SettingSelection<'a> {
    pub current: &'a Setting,
    /// Ids for each conflicting generation, sorted with the winner last.
    pub conflicts: BTreeMap<u64, BTreeSet<&'a str>>,
}

/// Selects from already verified settings for the requested subject in a single fleet.
/// Intermediate generations need not be present.
pub fn select_setting<'a>(
    settings: &'a [Setting],
    subject: &SettingSubject,
) -> Option<SettingSelection<'a>> {
    let candidates = settings
        .iter()
        .filter(|setting| &setting.subject == subject);
    let current = candidates
        .clone()
        .max_by_key(|s| (s.generation, s.id.as_str()))?;
    let mut conflicts = BTreeMap::<_, BTreeSet<_>>::new();
    for candidate in candidates {
        conflicts
            .entry(candidate.generation)
            .or_default()
            .insert(candidate.id.as_str());
    }
    conflicts.retain(|_, ids| ids.len() > 1);
    Some(SettingSelection { current, conflicts })
}
