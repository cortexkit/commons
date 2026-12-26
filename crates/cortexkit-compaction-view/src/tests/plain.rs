//! Compares the checks that skip or shorten their searches with the same rules
//! written plainly, over many generated transcripts and views.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;

use super::*;
use crate::render::{check_final_turn, find_carried};
use crate::rules::{edits_for_view, invalid_signed_parts_at, Binding, GAP_VISITS};

/// Repeatable pseudo-random numbers (xorshift64).
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }

    /// True once in `n` draws.
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn version(&mut self) -> u64 {
        self.below(4) as u64
    }
}

/// A transcript place as the rules order them: the message, then 0 for the
/// message itself or the part's index plus one.
type Place = (usize, usize);

/// The rules for bound parts, searching the whole transcript every time.
/// `gaps` counts the parts that only a gap between signed parts invalidates.
fn plain_invalid(
    version: u32,
    entries: &[Entry],
    edits: &[Edit],
    rules: &ProviderRules,
    floor: Floor<'_>,
    gaps: &mut usize,
) -> Vec<(String, String)> {
    if rules.signed_parts == SignedParts::None {
        return Vec::new();
    }
    let message = |mid: &str| entries.iter().position(|entry| entry.mid == mid);
    let part = |mid: &str, id: &str| -> Option<Place> {
        let entry = message(mid)?;
        let index = entries[entry]
            .parts
            .iter()
            .position(|part| !part.omitted && part.id == id)?;
        Some((entry, index + 1))
    };
    let seal = |place: Place| &entries[place.0].parts[place.1 - 1].seal;
    let binds = |seal: &Seal| match seal {
        Seal::Signed => true,
        Seal::Encrypted => version >= 5,
        _ => false,
    };
    let floor = floor.mid().and_then(message);
    let covered = |entry: usize| floor.is_some_and(|floor| entry <= floor);

    let mut changes: Vec<(Place, u64)> = Vec::new();
    let mut drops: BTreeMap<Place, u64> = BTreeMap::new();
    let mut gone: Vec<usize> = Vec::new();
    for edit in edits {
        let since = edit.since;
        match &edit.op {
            EditOp::Drop {
                mid,
                part: Some(id),
            } => {
                let Some(place) = part(mid, id) else { continue };
                if !binds(seal(place)) {
                    changes.push((place, since));
                } else if !covered(place.0) {
                    drops.insert(place, since);
                    if *seal(place) == Seal::Encrypted {
                        changes.push((place, since));
                    }
                }
            }
            EditOp::Drop { mid, part: None } => {
                let Some(entry) = message(mid) else { continue };
                let parts = &entries[entry].parts;
                if parts.is_empty() || parts.iter().any(|part| !part.omitted) {
                    changes.push(((entry, 0), since));
                    gone.push(entry);
                }
            }
            EditOp::Replace { mid, part: id, .. } => {
                changes.extend(part(mid, id).map(|place| (place, since)));
            }
            EditOp::Cut { through } => {
                if let Some(last) = message(through) {
                    changes.push(((0, 0), since));
                    gone.extend(0..=last);
                }
            }
            EditOp::Insert {
                at: InsertAt::Before(mid),
                ..
            } => changes.extend(message(mid).map(|entry| ((entry, 0), since))),
            _ => changes.push(((0, 0), since)),
        }
    }

    let mut bound: Vec<Place> = Vec::new();
    for (entry, message) in entries.iter().enumerate() {
        for (index, part) in message.parts.iter().enumerate() {
            if !covered(entry) && !part.omitted && binds(&part.seal) {
                bound.push((entry, index + 1));
            }
        }
    }
    let mut invalid = Vec::new();
    for &place in &bound {
        if gone.contains(&place.0) || drops.contains_key(&place) {
            continue;
        }
        let generated = entries[place.0]
            .generated_under
            .as_ref()
            .map_or(0, |view| view.version);
        let edited = changes
            .iter()
            .any(|(change, since)| *since > generated && *change < place);
        let left_out = if *seal(place) == Seal::Encrypted {
            drops
                .iter()
                .any(|(drop, since)| *since > generated && *drop < place)
        } else {
            let (mut kept_before, mut gap) = (false, false);
            for earlier in &bound {
                if *earlier >= place || *seal(*earlier) != Seal::Signed {
                    continue;
                }
                match drops.get(earlier) {
                    Some(since) => gap |= *since > generated && kept_before,
                    None => kept_before |= !gone.contains(&earlier.0),
                }
            }
            *gaps += usize::from(gap && !edited);
            gap
        };
        if edited || left_out {
            let entry = &entries[place.0];
            invalid.push((entry.mid.clone(), entry.parts[place.1 - 1].id.clone()));
        }
    }
    invalid
}

/// Stripping under the view's permission, searching for each part's message.
fn plain_edits_for_view(
    version: u32,
    entries: &[Entry],
    view: &View,
    rules: &ProviderRules,
    floor: Floor<'_>,
) -> Result<Vec<Edit>, RuleBreak> {
    let position = |mid: &str| entries.iter().position(|entry| entry.mid == mid);
    let anchor = view.built_through.as_deref().and_then(position);
    let mut edits = view.edits.clone();
    loop {
        let invalid = plain_invalid(version, entries, &edits, rules, floor, &mut 0);
        if invalid.is_empty() {
            return Ok(edits);
        }
        for (mid, part) in invalid {
            let permitted = view.new_signed.as_deref() == Some("strip")
                && anchor.is_some_and(|anchor| position(&mid).unwrap() > anchor);
            edits.push(drop_part(view.version, &mid, &part));
            if !permitted || check_final_turn(entries, &edits).is_err() {
                return Err(RuleBreak::SignedPartInvalid { mid, part });
            }
        }
    }
}

fn random_entries(random: &mut Random) -> Vec<Entry> {
    (0..1 + random.below(7))
        .map(|index| {
            let parts = (0..random.below(5))
                .map(|slot| {
                    let id = format!("p{slot}");
                    let mut part = match random.below(8) {
                        0..=3 => signed(&id),
                        4 | 5 => signed(&id).with_seal(Seal::Encrypted),
                        6 => signed(&id).with_seal(Seal::from("future".to_owned())),
                        _ => text(&id, 1, "words"),
                    };
                    part.omitted = random.one_in(12);
                    part
                })
                .collect();
            let role = if random.one_in(3) {
                Role::User
            } else {
                Role::Assistant
            };
            let generated = (!random.one_in(4)).then(|| random.version());
            entry(
                index as u64 + 1,
                &format!("m{index}"),
                role,
                parts,
                generated,
            )
        })
        .collect()
}

/// A view's edits: mostly dropped parts, sometimes of a part or message that
/// the transcript doesn't have.
fn random_edits(random: &mut Random, entries: &[Entry]) -> Vec<Edit> {
    (0..random.below(5))
        .map(|index| {
            let mid = format!("m{}", random.below(entries.len() + 1));
            let part = format!("p{}", random.below(5));
            let since = random.version() + 1;
            match random.below(16) {
                0 => drop_message(since, &mid),
                1 => insert(since, InsertAt::Before(mid), &format!("i{index}")),
                2 => insert(since, InsertAt::Start, &format!("i{index}")),
                3 => Edit::new(since, EditOp::Cut { through: mid }),
                4 => Edit::new(
                    since,
                    EditOp::Replace {
                        mid,
                        part,
                        field: "text".into(),
                        value: json!("new"),
                        expect: signed("p0").digest,
                    },
                ),
                5 => serde_json::from_value(json!({"since": since, "op": "future"})).unwrap(),
                _ => drop_part(since, &mid, &part),
            }
        })
        .collect()
}

#[test]
fn bound_part_checks_agree_with_the_plain_rules_on_generated_views() {
    let mut random = Random(0x5EED_CAFE);
    let (mut gaps, mut refused, mut stripped) = (0, 0, 0);
    for case in 0..4_000 {
        let entries = random_entries(&mut random);
        let edits = random_edits(&mut random, &entries);
        let signed_parts = match random.below(10) {
            0 => SignedParts::None,
            1 => SignedParts::from("future".to_owned()),
            _ => SignedParts::Bound,
        };
        let rules = ProviderRules::new(signed_parts, EditCost::Suffix);
        let floor_mid = format!("m{}", random.below(entries.len() + 1));
        let floor = if random.one_in(3) {
            Floor::through(&floor_mid)
        } else {
            Floor::none()
        };
        let anchor = (!random.one_in(8)).then(|| format!("m{}", random.below(entries.len() + 1)));
        let policy = (!random.one_in(8)).then(|| "strip".to_owned());
        let view = View::seal_with_policy(4, edits, anchor, policy);
        for version in [4, 5] {
            assert_eq!(
                invalid_signed_parts_at(version, &entries, &view.edits, &rules, floor).unwrap(),
                plain_invalid(version, &entries, &view.edits, &rules, floor, &mut gaps),
                "case {case}, version {version}: {entries:?} {view:?} {floor:?}"
            );
            let binding = Binding::for_version(version).unwrap();
            let actual =
                edits_for_view(&entries, &view, &rules, floor, binding).map(Cow::into_owned);
            let expected = plain_edits_for_view(version, &entries, &view, &rules, floor);
            assert_eq!(
                actual, expected,
                "case {case}, version {version}: {entries:?} {view:?} {floor:?}"
            );
            match expected {
                Err(_) => refused += 1,
                Ok(edits) if edits.len() > view.edits.len() => stripped += 1,
                Ok(_) => {}
            }
        }
    }
    // The comparison means something only if the generator reaches each outcome.
    assert!(gaps > 0 && refused > 0 && stripped > 0);
}

#[test]
fn a_view_that_drops_no_signed_part_searches_for_no_gap() {
    let mut entries: Vec<Entry> = (0..200)
        .map(|index| {
            entry(
                index + 1,
                &format!("m{index}"),
                Role::Assistant,
                vec![signed("r"), text("t", index + 1, "words")],
                None,
            )
        })
        .collect();
    entries[0].parts[0].seal = Seal::Encrypted;
    let visits = |edits: &[Edit]| {
        GAP_VISITS.with(|visits| visits.set(0));
        invalid_signed_parts(&entries, edits, &bound(), Floor::none());
        GAP_VISITS.with(Cell::get)
    };
    assert_eq!(visits(&[]), 0);
    assert_eq!(visits(&[drop_part(1, "m199", "t")]), 0);
    // An encrypted part left out changes the history but opens no gap.
    assert_eq!(visits(&[drop_part(1, "m0", "r")]), 0);
    assert!(visits(&[drop_part(1, "m198", "r")]) > 0);
}

/// An edit that counts how often it is compared.
struct Compared<'a>(usize, &'a Cell<usize>);

impl PartialEq for Compared<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.1.set(self.1.get() + 1);
        self.0 == other.0
    }
}

#[test]
fn edits_carried_in_order_are_compared_once_each() {
    let compared = Cell::new(0);
    let previous: Vec<_> = (0..5_000).map(|index| Compared(index, &compared)).collect();
    let mut at = 0;
    for index in 0..5_000 {
        at = find_carried(&previous, at, &Compared(index, &compared)).unwrap() + 1;
    }
    assert_eq!(compared.get(), 5_000);
}

#[test]
fn carried_edits_agree_with_a_plain_search_on_generated_views() {
    let mut random = Random(0xCA44_1ED0);
    let (mut accepted, mut refused) = (0, 0);
    for case in 0..4_000 {
        // Few different edits, so that a list also holds the same one twice.
        let edit = |random: &mut Random| {
            let since = if random.one_in(20) {
                0
            } else {
                1 + random.below(3) as u64
            };
            let mid = format!("m{}", random.below(3));
            drop_part(since, &mid, if random.one_in(2) { "p0" } else { "p1" })
        };
        let previous = (!random.one_in(10)).then(|| {
            let edits = (0..random.below(8)).map(|_| edit(&mut random)).collect();
            View::seal(3, edits)
        });
        let mut next = previous
            .as_ref()
            .map_or(Vec::new(), |view| view.edits.clone());
        for _ in 0..random.below(4) {
            let place = random.below(next.len() + 1);
            match random.below(4) {
                0 if place < next.len() => drop(next.remove(place)),
                1 if place < next.len() => next.swap(place, 0),
                2 => next.insert(place, edit(&mut random)),
                _ => next.insert(place, drop_part(4 + random.version(), "m0", "p0")),
            }
        }
        let next = View::seal(6, next);
        let previous_version = previous.as_ref().map_or(0, |view| view.version);
        let honest = next.edits.iter().all(|edit| {
            edit.since != 0
                && edit.since <= next.version
                && (edit.since > previous_version
                    || previous
                        .as_ref()
                        .is_some_and(|view| view.edits.contains(edit)))
        });
        let expected = if honest {
            accepted += 1;
            Ok(())
        } else {
            refused += 1;
            Err(ViewRefusal::BadSince)
        };
        assert_eq!(
            check_carried(previous.as_ref(), &next),
            expected,
            "case {case}: {previous:?} {next:?}"
        );
    }
    assert!(accepted > 0 && refused > 0);
}
