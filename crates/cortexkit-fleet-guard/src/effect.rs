//! Works out what the held records allow and deny now, and what each of them is answered with.
//!
//! Everything here follows from the state, the rules and the `Env`. Nothing depends on the
//! order in which records arrived, so any order ends in the same permissions and answers.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use cingulate_grant::{everyday, Action, GrantPayload, Row as PayloadRow};
use cortexkit_fleet_records::{denies_in_force, result, Cancel};

use crate::{
    held::{removal_subject, Body, Grant, Held},
    state::{Entry, Outcome, Phase, State, Wait},
    DeniesKept, DenyInForce, Env, GrantId, GrantRef, InEffect, Review, Row, Rules, Tap, Waiting,
};

pub(crate) struct Evaluation {
    pub in_effect: InEffect,
    pub outcomes: Vec<(Arc<Held>, Outcome)>,
    /// The grants that don't count now and still can, sorted by id.
    pub waiting: Vec<Waiting>,
    /// The next moment at which time alone changes something.
    pub next_change_ms: Option<u64>,
}

/// The actions of one payload row that nothing has taken away: the row's and their positions.
type LiveRow = (usize, Vec<usize>);

pub(crate) fn evaluate<R: Rules>(rules: &R, state: &mut State, env: &Env<'_>) -> Evaluation {
    let here: Vec<Arc<Held>> = state
        .records
        .values()
        .filter(|entry| entry.held.counts_here(env))
        .map(|entry| entry.held.clone())
        .collect();
    let grants: Vec<&Grant> = here.iter().filter_map(|held| held.grant()).collect();
    let mut not_yet = HashMap::new();

    // A removal, a replacement or an expiry doesn't keep a grant from being accepted. If it
    // did, a grant that arrives after its removal would leave in place what it replaces, and
    // the same two records in the other order would not.
    for grant in &grants {
        let Some(entry) = state.records.get_mut(grant.id()) else {
            continue;
        };
        if let Some(review) = review_pending(rules, entry, grant, env) {
            apply_review(entry, &mut not_yet, review);
        }
    }

    let accepted: HashMap<&str, &Grant> = grants
        .iter()
        .filter(|grant| {
            state
                .records
                .get(grant.id())
                .is_some_and(|entry| entry.accepted())
        })
        .map(|grant| (grant.id(), *grant))
        .collect();
    let replaced = replacements(&accepted);
    let cancels = Cancels::collect(state, env, |entry| entry.phase == Phase::Accepted);

    let mut live = HashMap::<&str, Vec<LiveRow>>::new();
    for grant in &grants {
        if !replaced.contains_key(grant.id()) {
            live.insert(grant.id(), cancels.surviving(grant, &accepted));
        }
    }

    // Rows that made sense before can stop doing so, for example when a module loses a part
    // of itself. A grant that has ended isn't asked about: its answer is settled.
    for grant in &grants {
        let ended = expired(grant, env) || live.get(grant.id()).is_none_or(Vec::is_empty);
        if let Some(entry) = state
            .records
            .get_mut(grant.id())
            .filter(|entry| !ended && entry.phase == Phase::Accepted)
        {
            apply_review(entry, &mut not_yet, rules.review(grant));
        }
    }

    let denied = Denied::collect(state, env);

    let mut outcomes = Vec::with_capacity(here.len());
    let mut waiting = Vec::new();
    let mut giving = Vec::new();
    let mut next_change_ms = None;
    for held in &here {
        let Some(entry) = state.records.get(&held.id) else {
            continue;
        };
        if entry.phase == Phase::Unsettled(Wait::IssuedInFuture) {
            sooner(&mut next_change_ms, held.due_at_ms(), env);
        }
        // An unchecked grant is answered `waiting` even when it has ended meanwhile, so whether
        // it has ended is looked at here and not read from the answer.
        let can_count = held.grant().is_some_and(|grant| {
            !replaced.contains_key(grant.id())
                && live.get(grant.id()).is_some_and(|rows| !rows.is_empty())
                && !expired(grant, env)
                && entry.phase.can_count(grant, env.now_ms)
        });
        let outcome = match (&entry.phase, &held.body) {
            (Phase::Unsettled(wait), _) => unsettled(*wait),
            (Phase::Refused { reason, .. }, _) => Outcome::because(result::State::Refused, reason),
            (_, Body::Removal(_)) => Outcome::of(result::State::Applied),
            (_, Body::Deny(deny)) => {
                if !denied.in_force.contains(&*held.id) {
                    Outcome::of(result::State::Removed)
                } else if deny.payload.is_none() {
                    Outcome::because(result::State::Waiting, "guard_unavailable")
                } else {
                    Outcome::of(result::State::Applied)
                }
            }
            (_, Body::Lift(lift)) => {
                let here = lift.lifts.iter().all(|entry| {
                    denied
                        .here
                        .contains(&(entry.deny_id.as_str(), entry.deny_digest.as_str()))
                });
                if here {
                    Outcome::of(result::State::Applied)
                } else {
                    Outcome::because(result::State::Waiting, "deny_unknown")
                }
            }
            (_, Body::Grant(grant)) => {
                let rows = live.remove(grant.id()).unwrap_or_default();
                if let Some((_, by)) = replaced.get(grant.id()) {
                    Outcome {
                        superseded_by: Some((*by).into()),
                        ..Outcome::of(result::State::Superseded)
                    }
                } else if rows.is_empty() {
                    Outcome::of(result::State::Removed)
                } else if expired(grant, env) {
                    Outcome::of(result::State::Expired)
                } else {
                    if let Some(end) = grant.expires_at_ms() {
                        sooner(&mut next_change_ms, end, env);
                    }
                    if grant.has_groups() {
                        Outcome::because(result::State::Waiting, "guard_unavailable")
                    } else if let Some(reason) = not_yet.get(grant.id()) {
                        Outcome::because(result::State::Refused, *reason)
                    } else if let (Phase::Verified, Some(reason)) =
                        (&entry.phase, tap_waits_for(grant, env))
                    {
                        // The module knows the rows, so only a tapped grant is still here.
                        Outcome::because(result::State::Waiting, reason)
                    } else {
                        giving.push((&**grant, rows));
                        Outcome::of(result::State::Applied)
                    }
                }
            }
        };
        if let (Some(grant), Some(reason), true) = (held.grant(), &outcome.reason, can_count) {
            waiting.push(Waiting {
                id: grant.id().into(),
                digest: grant.digest().into(),
                payload: grant.payload().clone(),
                reason: reason.clone(),
                proven: entry.phase.proven(),
            });
        }
        outcomes.push((held.clone(), outcome));
    }

    let paused = env.awaits_first_book || env.hold.is_some() || !state.has_caught_up(env);
    Evaluation {
        in_effect: InEffect {
            rows: join(&giving, paused),
            denies: denied.denies,
            unread_denies: denied.unread,
        },
        outcomes,
        waiting,
        next_change_ms,
    }
}

pub(crate) fn draft_counts_from<R: Rules>(
    rules: &R,
    state: &State,
    env: &Env<'_>,
    replaces: &[GrantId],
    payloads: impl Iterator<Item = Option<GrantPayload>>,
) -> Vec<Option<u64>> {
    let cancels = Cancels::collect(state, env, |entry| {
        entry.phase == Phase::Accepted || entry.no_is_due(env)
    });
    let mut accepted = HashMap::new();
    // Only removals by grant id can reach a draft through an earlier replacement.
    if !cancels.grants.is_empty() && !replaces.is_empty() {
        accepted.extend(state.records.values().filter_map(|entry| {
            let grant = entry.held.grant().filter(|_| entry.held.counts_here(env))?;
            // A step can accept a previously checked grant before following what it replaces.
            (entry.accepted() || review_pending(rules, entry, grant, env) == Some(Review::Known))
                .then_some((grant.id(), grant))
        }));
    }
    let ancestors = cancels.cancelled_ancestors(replaces, &accepted);
    payloads
        .map(|payload| {
            let payload = payload?;
            let row = payload.rows().first()?;
            let subject = removal_subject(row);
            row.actions()
                .iter()
                .filter_map(|action| {
                    cancels
                        .removals_after(env.now_ms, &ancestors, &subject, row.row_key(), &action.id)
                        .max()
                })
                .max()
        })
        .collect()
}

fn review_pending<R: Rules>(
    rules: &R,
    entry: &Entry,
    grant: &Grant,
    env: &Env<'_>,
) -> Option<Review> {
    if entry.phase != Phase::Verified || grant.has_groups() {
        return None;
    }
    let review = rules.review(grant);
    // The setting matters only before acceptance. A stricter one takes nothing away later.
    if review == Review::Known && entry.tapped && tap_waits_for(grant, env).is_some() {
        return None;
    }
    Some(review)
}

fn apply_review(entry: &mut Entry, not_yet: &mut HashMap<String, &'static str>, review: Review) {
    let accepted = entry.accepted();
    not_yet.remove(&*entry.held.id);
    match review {
        Review::Known => entry.phase = Phase::Accepted,
        Review::NotYet(reason) => {
            not_yet.insert(entry.held.id.to_string(), reason);
        }
        Review::Never(reason) => {
            entry.phase = Phase::Refused {
                reason: reason.into(),
                accepted,
            };
        }
    }
}

/// Why a tap isn't enough for this grant here and now, or `None` when it is.
///
/// Only an everyday grant may ever say `needs_check`, because the person's surfaces offer to
/// confirm one that does. Otherwise whoever holds nothing but a device's second key could put any
/// permission in front of the person. A later version may call more of them everyday, so the
/// others wait for that and aren't refused.
fn tap_waits_for(grant: &Grant, env: &Env<'_>) -> Option<&'static str> {
    if !everyday(grant.payload()) {
        return Some("guard_unavailable");
    }
    match env.tap {
        Tap::Allowed => None,
        Tap::NeedsCheck => Some("needs_check"),
        Tap::Unknown => Some("guard_unavailable"),
    }
}

fn unsettled(wait: Wait) -> Outcome {
    match wait {
        Wait::IssuedInFuture => Outcome::because(result::State::Refused, "issued_in_future"),
        Wait::KeyBookMissing => Outcome::because(result::State::Waiting, "guard_unavailable"),
        Wait::SignerUnknown => Outcome::because(result::State::Waiting, "signer_unknown"),
        Wait::SignerRemoved => Outcome::because(result::State::Refused, "signer_removed"),
    }
}

fn expired(grant: &Grant, env: &Env<'_>) -> bool {
    grant.expires_at_ms().is_some_and(|end| env.now_ms >= end)
}

fn sooner(next: &mut Option<u64>, at_ms: u64, env: &Env<'_>) {
    if at_ms > env.now_ms {
        *next = Some(next.map_or(at_ms, |earlier| earlier.min(at_ms)));
    }
}

/// Replaced grant to its replacement. Of several, the earliest one is named.
fn replacements<'a>(accepted: &HashMap<&'a str, &'a Grant>) -> HashMap<&'a str, (u64, &'a str)> {
    let mut replaced = HashMap::new();
    for grant in accepted.values() {
        for id in grant.payload().replaces() {
            let by = (grant.issued_at_ms(), grant.id());
            let first = replaced.entry(id.as_str()).or_insert(by);
            *first = (*first).min(by);
        }
    }
    replaced
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Target<'a> {
    Grant(&'a str),
    Subject(&'a str),
}

/// What removals name, with the time of the latest removal that names it.
///
/// This gives the same result as `cortexkit_fleet_records::effective`, which compares every
/// grant with every removal. Both numbers only grow over the years, so here each action
/// takes a few lookups instead, however many removals there are.
struct Cancels<'a> {
    latest: HashMap<(Target<'a>, Option<&'a str>, Option<&'a str>), u64>,
    grants: HashSet<&'a str>,
}

impl<'a> Cancels<'a> {
    fn collect(state: &'a State, env: &Env<'_>, counts: impl Fn(&Entry) -> bool) -> Self {
        let delivered = state
            .records
            .values()
            .filter(|entry| counts(entry))
            .map(|entry| &entry.held);
        // A removal made here counts before it has a signature: the person who made it sits at
        // this computer and must not have to wait for the network.
        let own = state.own.values().map(|own| &own.held);
        let mut cancels = Self {
            latest: HashMap::new(),
            grants: HashSet::new(),
        };
        for held in delivered.chain(own).filter(|held| held.counts_here(env)) {
            let Body::Removal(what) = &held.body else {
                continue;
            };
            for cancel in what {
                let (target, row_key, action_id) = match cancel {
                    Cancel::Grant {
                        grant_id,
                        row_key,
                        action_id,
                    } => {
                        cancels.grants.insert(grant_id);
                        (Target::Grant(grant_id), row_key, action_id)
                    }
                    Cancel::Subject {
                        subject,
                        row_key,
                        action_id,
                    } => (Target::Subject(subject), row_key, action_id),
                };
                let latest = cancels
                    .latest
                    .entry((target, row_key.as_deref(), action_id.as_deref()))
                    .or_default();
                *latest = (*latest).max(held.issued_at_ms);
            }
        }
        cancels
    }

    /// The latest removal of this row and action that names the target.
    fn latest(&self, target: Target<'_>, row_key: &str, action_id: &str) -> Option<u64> {
        [
            (None, None),
            (Some(row_key), None),
            (None, Some(action_id)),
            (Some(row_key), Some(action_id)),
        ]
        .into_iter()
        .filter_map(|(row, action)| self.latest.get(&(target, row, action)).copied())
        .max()
    }

    /// Removals that take this action from a grant issued at `issued_at_ms`.
    /// A removal by the grant's own id is separate: it reaches that grant whatever the date.
    fn removals_after<'q>(
        &'q self,
        issued_at_ms: u64,
        ancestors: &'q [&str],
        subject: &'q str,
        row_key: &'q str,
        action: &'q str,
    ) -> impl Iterator<Item = u64> + 'q {
        ancestors
            .iter()
            .map(|id| Target::Grant(id))
            .chain([Target::Subject(subject)])
            .filter_map(move |target| self.latest(target, row_key, action))
            .filter(move |&removed_at| issued_at_ms < removed_at)
    }

    fn surviving(&self, grant: &Grant, accepted: &HashMap<&str, &Grant>) -> Vec<LiveRow> {
        let ancestors = self.cancelled_ancestors(grant.payload().replaces(), accepted);
        let mut live = Vec::new();
        for (index, row) in grant.payload().rows().iter().enumerate() {
            // Whoever removes a grant by its id means that very grant, whatever the clocks
            // say. A subject, or a grant that this one replaced, is taken away only from
            // grants that were given before the removal.
            let cancelled = |action: &str| {
                self.latest(Target::Grant(grant.id()), row.row_key(), action)
                    .is_some()
                    || self
                        .removals_after(
                            grant.issued_at_ms(),
                            &ancestors,
                            &grant.subjects[index],
                            row.row_key(),
                            action,
                        )
                        .next()
                        .is_some()
            };
            let actions: Vec<usize> = row
                .actions()
                .iter()
                .enumerate()
                .filter(|(_, action)| !cancelled(&action.id))
                .map(|(index, _)| index)
                .collect();
            // Which actions a group holds isn't known here, but a removal of the whole row
            // reaches them, too. No action has an empty id.
            let groups_live = !row.groups().is_empty() && !cancelled("");
            if !actions.is_empty() || groups_live {
                live.push((index, actions));
            }
        }
        live
    }

    /// The grants that this one replaced, directly or not, as far as a removal names them.
    fn cancelled_ancestors<'g>(
        &self,
        replaces: &'g [GrantId],
        accepted: &HashMap<&str, &'g Grant>,
    ) -> Vec<&'g str> {
        // A grant that never counted here hands nothing on, but its own removal still does.
        let mut seen = HashSet::new();
        let mut pending: Vec<&str> = Vec::new();
        if !self.grants.is_empty() {
            pending.extend(replaces.iter().map(String::as_str));
        }
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                if let Some(replaced) = accepted.get(id) {
                    pending.extend(replaced.payload().replaces().iter().map(String::as_str));
                }
            }
        }
        seen.retain(|id| self.grants.contains(id));
        seen.into_iter().collect()
    }
}

/// The denies of one fleet, whichever is the current one.
pub(crate) fn denies_kept(state: &State, fleet_id: &str, env: &Env<'_>) -> DeniesKept {
    let there = Env {
        fleet_id: Some(fleet_id),
        ..*env
    };
    let Denied { denies, unread, .. } = Denied::collect(state, &there);
    DeniesKept { denies, unread }
}

/// The denies on this computer, as far as somebody has vouched for them.
struct Denied<'a> {
    /// The id and digest of each deny that is here. One that nobody could check yet isn't in
    /// it: such a container must not change what is said about a proven lift.
    here: HashSet<(&'a str, &'a str)>,
    in_force: BTreeSet<String>,
    /// What is in force and can be read, sorted by id.
    denies: Vec<DenyInForce>,
    /// The ids of what is in force and can't be read, sorted.
    unread: Vec<String>,
}

impl<'a> Denied<'a> {
    fn collect(state: &'a State, env: &Env<'_>) -> Self {
        // As with removals, what a person says here counts before it has a signature. While its
        // signed container waits for a check, both forms are here, and they count once.
        let own = state.own.values().map(|own| (&own.held, true));
        let delivered = state
            .records
            .values()
            .filter(|entry| entry.phase.proven())
            .map(|entry| (&entry.held, entry.phase == Phase::Accepted));
        let mut here = HashSet::new();
        let mut counting = BTreeMap::new();
        let mut lifts = Vec::new();
        for (held, counts) in delivered
            .chain(own)
            .filter(|(held, _)| held.counts_here(env))
        {
            match &held.body {
                Body::Deny(deny) => {
                    here.insert((&*held.id, held.digest.as_str()));
                    if counts {
                        counting.insert(&*held.id, (held, deny));
                    }
                }
                Body::Lift(lift) if counts => lifts.push(lift.clone()),
                _ => {}
            }
        }
        let records: Vec<_> = counting
            .values()
            .map(|(_, deny)| deny.record.clone())
            .collect();
        let in_force = denies_in_force(&records, &lifts);
        let mut denies = Vec::new();
        let mut unread = Vec::new();
        for (id, (held, deny)) in counting {
            if !in_force.contains(id) {
                continue;
            }
            match &deny.payload {
                Some(payload) => denies.push(DenyInForce {
                    id: id.into(),
                    digest: held.digest.clone(),
                    payload: payload.clone(),
                }),
                None => unread.push(id.into()),
            }
        }
        Self {
            here,
            in_force,
            denies,
            unread,
        }
    }
}

/// Joins equal rows of several grants.
///
/// Two grants can share a row key and still allow different things: the key doesn't hold the
/// destination, the methods or the resource's words. Such rows stay apart, and so do actions
/// that other grants give, because a row's expiry has to be right for each of its actions.
fn join(giving: &[(&Grant, Vec<LiveRow>)], paused: bool) -> Vec<Row> {
    let mut by_key = BTreeMap::<&str, Vec<(usize, &PayloadRow, &[usize])>>::new();
    for (grant_index, (grant, live)) in giving.iter().enumerate() {
        for (row_index, actions) in live {
            let row = &grant.payload().rows()[*row_index];
            by_key
                .entry(row.row_key())
                .or_default()
                .push((grant_index, row, actions));
        }
    }
    let mut rows = Vec::new();
    for sources in by_key.into_values() {
        let single = sources.len() == 1;
        let mut variants = BTreeMap::<String, (&PayloadRow, BTreeMap<String, Given<'_>>)>::new();
        for (grant_index, row, actions) in sources {
            let variant = if single {
                String::new()
            } else {
                json(&(row.holder(), row.subject(), row.resource(), row.methods()))
            };
            let (_, given) = variants
                .entry(variant)
                .or_insert_with(|| (row, BTreeMap::new()));
            for action in actions.iter().map(|&index| &row.actions()[index]) {
                let key = if single {
                    action.id.clone()
                } else {
                    json(action)
                };
                given
                    .entry(key)
                    .or_insert_with(|| Given {
                        action,
                        by: Vec::new(),
                    })
                    .by
                    .push(grant_index);
            }
        }
        for (row, given) in variants.into_values() {
            let mut same_grants = BTreeMap::<Vec<usize>, Vec<Action>>::new();
            for Given { action, by } in given.into_values() {
                same_grants.entry(by).or_default().push(action.clone());
            }
            for (by, actions) in same_grants {
                let grants: Vec<&Grant> = by.iter().map(|&index| giving[index].0).collect();
                rows.push(Row {
                    row_key: row.row_key().into(),
                    holder: row.holder().clone(),
                    subject: row.subject().clone(),
                    resource: row.resource().cloned(),
                    methods: row.methods().map(<[String]>::to_vec),
                    actions,
                    // One grant without an end is enough to keep the row for good.
                    expires_at_ms: grants
                        .iter()
                        .map(|grant| grant.expires_at_ms())
                        .collect::<Option<Vec<_>>>()
                        .and_then(|ends| ends.into_iter().max()),
                    grants: grants
                        .iter()
                        .map(|grant| GrantRef {
                            id: grant.id().into(),
                            digest: grant.digest().into(),
                        })
                        .collect(),
                    paused,
                });
            }
        }
    }
    rows
}

struct Given<'a> {
    action: &'a Action,
    by: Vec<usize>,
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("payload parts are plain JSON values")
}
