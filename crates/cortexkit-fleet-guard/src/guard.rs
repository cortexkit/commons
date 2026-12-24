use cortexkit_fleet_records::{self as records, Kind, Refusal as WireRefusal};

use crate::{
    effect::{evaluate, Evaluation},
    held::{Grant, Held, KINDS},
    state::{Phase, State, Wait},
    Answer, Env, InEffect, Mark, OwnKind, Page, PageLimit, Record, RecordToSign, Refusal, Step,
    Waiting,
};

/// What only the module can say about a grant.
pub trait Rules {
    /// The module's id as it stands in the records that it issues and enforces.
    const ISSUER: &'static str;

    /// Whether these rows make sense on this computer now: known subjects, known actions, the
    /// same words as in the module's own definitions.
    ///
    /// Asked at every step that works out what's in effect, for each grant that hasn't
    /// ended. It has to say the same for the same grant as long as the module itself hasn't
    /// changed, and it must not save anything.
    fn review(&self, grant: &Grant) -> Review;
}

/// The reason is a short, stable code that a person's app can turn into a sentence. It
/// travels in a signed result, so it must not hold anything private.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Review {
    /// The rows make sense and count.
    Known,
    /// They don't now, but may later. Answered `refused` with the reason, and asked again.
    NotYet(&'static str),
    /// They never will. Answered `refused` with the reason, for good.
    Never(&'static str),
}

/// The guard itself. It keeps nothing: every call takes the old [`State`] and gives a new one.
///
/// The module calls one step at a time and always in this order: call, save `state` and
/// `in_effect` together, and only then send the reply and the answers.
#[derive(Clone, Debug)]
pub struct Guard<R> {
    pub(crate) rules: R,
}

impl<R: Rules> Guard<R> {
    pub fn new(rules: R) -> Self {
        Self { rules }
    }

    pub fn rules(&self) -> &R {
        &self.rules
    }

    /// Takes in one signed container. The same record can come any number of times, over any
    /// way, and is answered the same.
    pub fn record_deliver(
        &self,
        old: &State,
        container: &[u8],
        env: &Env<'_>,
    ) -> Result<Step<()>, Refusal> {
        let text = std::str::from_utf8(container).map_err(|_| Refusal::RecordUndecodable)?;
        let held = Held::from_delivery(text, R::ISSUER, env)?;
        let id = held.id.clone();
        // Stored lifts are looked at before the container, or a good container of a lift would
        // be thrown away for one whose device has just turned out to be removed.
        let mut next = begin(old, env);

        let own = next.own.get(&id);
        if own.is_some_and(|own| own.held.digest != held.digest) {
            return Err(Refusal::RecordConflict);
        }
        let known = next.records.get(&id);
        let same = known.is_some_and(|entry| entry.held.digest == held.digest);
        if known.is_some_and(|entry| entry.phase.proven()) {
            if !same {
                return Err(Refusal::RecordConflict);
            }
            // What was proven once isn't proven again, and another copy adds nothing. Only a
            // record that was dated ahead may have become due meanwhile.
            settle(&mut next, &id, env);
            return Ok(self.finish(old, next, Some(&id), (), env));
        }

        let phase = check(text, &held, env)?;
        let proven = phase.proven();
        if known.is_some() && !same && !proven {
            // Nobody can say yet which of the two is genuine. A final refusal would tell the
            // carrier not to bring this one again, and if the other one turned out to be the
            // false one, a genuine removal would be lost.
            return Err(Refusal::RecordUnsettled);
        }
        if known.is_some_and(|entry| next.has_copy(entry, text)) {
            // It keeps its place in the order of arrival, also when it can be verified now.
            settle(&mut next, &id, env);
            return Ok(self.finish(old, next, Some(&id), (), env));
        }
        // The proven signed form of an own record takes the place of the one that already
        // counts, so there's always room for it. An unchecked one can be anybody's: without
        // the limit, false copies under that id could fill the state.
        if own.is_none() || !proven {
            let fits = |state: &State| state.check_room(held.kind(), proven, text.len());
            if !proven && fits(&next).is_err() {
                next.drop_unverifiable(env.now_ms);
            }
            fits(&next)?;
        }
        let same = next.records.contains_key(&id) && same;
        if same && !proven {
            next.add_copy(&id, text);
            settle(&mut next, &id, env);
        } else {
            // A signature that holds outranks whatever else came under this id unproven.
            next.drop_record(&id);
            next.insert(held, phase, text);
            release_own(&mut next, &id);
        }
        Ok(self.finish(old, next, Some(&id), (), env))
    }

    /// The containers that this computer can hand back, as they came: all removals, then all
    /// denies, all lifts, and the grants that may still be delivered. Each of the four is in
    /// the order of arrival.
    ///
    /// Without a current fleet there's nothing to hand out. A page holds at least one
    /// container, also when that one is larger than `limit.bytes`.
    pub fn records_held(
        &self,
        state: &State,
        cursor: Option<&str>,
        limit: PageLimit,
        env: &Env<'_>,
    ) -> Result<Page, Refusal> {
        let (first_kind, from) = match cursor {
            None => (0, 0),
            Some(cursor) => position(cursor).ok_or(Refusal::CursorInvalid)?,
        };
        let handed_out = KINDS
            .iter()
            .enumerate()
            .skip(first_kind)
            .flat_map(|(at, kind)| {
                let from = if at == first_kind { from } else { 0 };
                state
                    .containers
                    .range(from..)
                    .filter(move |(_, container)| {
                        state.records.get(&container.id).is_some_and(|entry| {
                            entry.held.kind() == *kind
                                && entry.held.counts_here(env)
                                && entry
                                    .held
                                    .grant()
                                    .is_none_or(|grant| env.now_ms <= grant.deliver_until_ms)
                        })
                    })
                    .map(move |(arrival, container)| (at, arrival, container))
            });
        let mut page = Page {
            containers: Vec::new(),
            next_cursor: None,
        };
        let mut bytes = 0;
        let mut last = None;
        for (at, arrival, container) in handed_out {
            bytes += container.text.len();
            if !page.containers.is_empty()
                && (page.containers.len() >= limit.containers || bytes > limit.bytes)
            {
                page.next_cursor = last;
                break;
            }
            page.containers.push(container.text.as_bytes().to_vec());
            last = Some(cursor_after(at, *arrival));
        }
        Ok(page)
    }

    /// The signed container of one grant or one deny of the current fleet, as it was delivered.
    /// `None` for an id that the state doesn't hold, and for the id of a removal or a lift.
    ///
    /// It also gives one whose delivery time has ended, that counts no more, or that waits, so
    /// that a device can sign the same permission anew, or lift the deny.
    ///
    /// **Look at [`Record::proven`].** When it's `false`, nobody has checked the signature yet,
    /// and the container can be anybody's. Of several such containers, the first one comes.
    pub fn record(&self, state: &State, id: &str, env: &Env<'_>) -> Option<Record> {
        let entry = state.records.get(id)?;
        let given = matches!(entry.held.kind(), Kind::Grant | Kind::Deny);
        if !given || !entry.held.in_current_fleet(env) {
            return None;
        }
        let container = state.containers.get(entry.arrivals.first()?)?;
        Some(Record {
            container: container.text.as_bytes().to_vec(),
            digest: entry.held.digest.clone(),
            proven: entry.phase.proven(),
        })
    }

    /// The grants of the current fleet for this computer that don't count now and still can,
    /// sorted by id. One that is replaced, removed, expired or refused for good isn't here,
    /// and neither is an unchecked one that no key can help any more.
    ///
    /// **Look at [`Waiting::proven`].** When it's `false`, nobody has checked the signature
    /// yet, and the payload is only the claim of whoever sent it. Never show it as something
    /// that the person approved, and never offer to confirm it.
    ///
    /// Containers are checked again only by a step. So call [`Self::recheck`] first when the
    /// keys, the fleet, the time or the module itself have changed.
    pub fn waiting(&self, state: &State, env: &Env<'_>) -> Vec<Waiting> {
        evaluate(&self.rules, &mut state.clone(), env).waiting
    }

    /// Everything that the fleet had for this computer has been delivered.
    ///
    /// Ends the pause when `fleet_id` is the current fleet. A message about another fleet can
    /// still be on its way while the fleet changes, and one without an id could be about any:
    /// both change nothing. `through` is the carrier's own position. The guard doesn't compare
    /// it, because positions of different fleets have nothing in common.
    pub fn records_caught_up(
        &self,
        old: &State,
        _through: u64,
        fleet_id: Option<&str>,
        env: &Env<'_>,
    ) -> Result<Step<()>, Refusal> {
        let mut next = begin(old, env);
        if let Some(fleet) = env.fleet().filter(|current| fleet_id == Some(current)) {
            next.caught_up = Some(fleet.into());
        }
        Ok(self.finish(old, next, None, (), env))
    }

    /// Looks at everything again: after an installation or an update, after new keys or
    /// another fleet, and when the time from [`Self::next_expiry`] has come.
    pub fn recheck(&self, old: &State, env: &Env<'_>) -> Step<()> {
        let mut next = old.clone();
        settle_all(&mut next, env);
        self.finish(old, next, None, (), env)
    }

    /// When `recheck` has to run at the latest: at the next expiry, or when a record that is
    /// dated ahead starts to count. `None` when time alone changes nothing.
    pub fn next_expiry(&self, state: &State, env: &Env<'_>) -> Option<u64> {
        evaluate(&self.rules, &mut state.clone(), env).next_change_ms
    }

    /// Whether permissions from records are paused, so that a catch-up is still needed.
    /// `false` without a current fleet: there's nobody to catch up with.
    pub fn paused(&self, state: &State, env: &Env<'_>) -> bool {
        env.fleet()
            .is_some_and(|fleet| state.caught_up.as_deref() != Some(fleet))
    }

    /// Has to be the first step after a start. `mark` is the content of the mark file, or
    /// `None` when the file is missing or damaged.
    ///
    /// A state that was restored from a backup lacks the removals that came after it, and
    /// nothing inside it can tell. The file beside it isn't in the backup, so the two differ
    /// then, and everything from records pauses until the guard has caught up. The new state
    /// has a new mark: save the state first, then write [`State::mark`] to the file.
    pub fn opened(
        &self,
        old: &State,
        mark: Option<&Mark>,
        env: &Env<'_>,
        random: &mut dyn FnMut(&mut [u8]),
    ) -> Step<()> {
        let mut next = old.clone();
        let expected = old.mark();
        if expected.is_none() || expected.as_ref() != mark {
            next.mark_base = Some(crate::prepare::random_id(random));
            next.caught_up = None;
            // The carrier may have been told something newer than what this state remembers.
            for entry in next.records.values_mut() {
                entry.answered = None;
            }
        }
        settle_all(&mut next, env);
        self.finish(old, next, None, (), env)
    }

    /// The carrier has taken this answer over, so it isn't repeated until it changes.
    pub fn answered(&self, old: &State, answer: &Answer) -> Step<()> {
        let mut next = old.clone();
        if let Some(entry) = next.records.get_mut(answer.record_id.as_str()) {
            if entry.held.digest == answer.record_digest {
                entry.answered = Some(answer.outcome());
            }
        }
        quiet(old, next)
    }

    /// The carrier has taken this own removal or deny over for signing. It keeps counting here:
    /// only its signed container, once delivered, takes its place.
    pub fn signed(&self, old: &State, id: &str) -> Step<()> {
        let mut next = old.clone();
        if let Some(own) = next.own.get_mut(id) {
            own.signed = true;
        }
        quiet(old, next)
    }

    /// The own removals, and then the own denies, that the carrier hasn't taken over yet, for
    /// the current fleet. Send the bytes exactly as they are, again and again, until
    /// [`Self::signed`] is called.
    pub fn records_to_sign(&self, state: &State, env: &Env<'_>) -> Vec<RecordToSign> {
        let mut records: Vec<_> = state
            .own
            .values()
            .filter(|own| !own.signed && own.held.counts_here(env))
            .map(|own| RecordToSign {
                kind: match own.held.kind() {
                    Kind::Deny => OwnKind::Deny,
                    _ => OwnKind::Removal,
                },
                id: own.held.id.to_string(),
                record: own.record.as_bytes().to_vec(),
                payload: own.payload.as_ref().map(|text| text.as_bytes().to_vec()),
            })
            .collect();
        records.sort_by_key(|own| own.kind == OwnKind::Deny);
        records
    }

    pub(crate) fn finish<T>(
        &self,
        old: &State,
        mut next: State,
        delivered: Option<&str>,
        reply: T,
        env: &Env<'_>,
    ) -> Step<T> {
        let Evaluation {
            in_effect,
            outcomes,
            ..
        } = evaluate(&self.rules, &mut next, env);
        let answers = outcomes
            .into_iter()
            .filter(|(held, outcome)| {
                let told = next
                    .records
                    .get(&held.id)
                    .and_then(|entry| entry.answered.as_ref());
                delivered == Some(&held.id) || told != Some(outcome)
            })
            .map(|(held, outcome)| outcome.answer(&held))
            .collect();
        Step {
            state: (next != *old).then_some(next),
            in_effect: Some(in_effect),
            answers,
            reply,
        }
    }
}

/// The cursor of a page whose last container has this kind and this place in the arrivals.
fn cursor_after(kind: usize, arrival: u64) -> String {
    format!("{kind}.{arrival}")
}

/// Where the page after this cursor begins. `None` for any text that no page gave, also for
/// another spelling of the same numbers.
fn position(cursor: &str) -> Option<(usize, u64)> {
    let (kind, arrival) = cursor.split_once('.')?;
    let (kind, arrival) = (kind.parse().ok()?, arrival.parse().ok()?);
    if kind >= KINDS.len() || cursor_after(kind, arrival) != cursor {
        return None;
    }
    Some((kind, arrival.checked_add(1)?))
}

/// The new state of a step that doesn't look at everything again. With keys, the lifts are
/// looked at even so: a deny has to count again in the very step in which its lift stops
/// counting.
pub(crate) fn begin(old: &State, env: &Env<'_>) -> State {
    let mut next = old.clone();
    if env.keys.is_some() {
        settle_each(&mut next, env, |held| held.kind() == Kind::DenyLift);
    }
    next
}

/// A step that touches bookkeeping only, so that permissions can't have changed.
fn quiet(old: &State, next: State) -> Step<()> {
    Step {
        state: (next != *old).then_some(next),
        in_effect: None::<InEffect>,
        answers: Vec::new(),
        reply: (),
    }
}

/// The checks that need the keys. A refusal means that this copy proves nothing.
fn check(container: &str, held: &Held, env: &Env<'_>) -> Result<Phase, Refusal> {
    let (Some(keys), Some(fleet_id)) = (env.keys, env.fleet()) else {
        return Ok(Phase::Unsettled(Wait::KeyBookMissing));
    };
    let refused = |reason: &str| Phase::Refused {
        reason: reason.into(),
        accepted: false,
    };
    let verified = records::verify(
        container.as_bytes(),
        &records::Context {
            expected_kinds: KINDS,
            fleet_id,
            machine_id: env.machine_id,
            now_ms: env.now_ms,
            keys,
            // The end of the delivery time is checked below, once everything else holds.
            first_apply: false,
        },
    );
    match verified {
        Ok(_) => Ok(match held.grant() {
            None => Phase::Accepted,
            Some(grant) if env.now_ms > grant.deliver_until_ms => refused("window_ended"),
            Some(_) => Phase::Verified,
        }),
        Err(WireRefusal::SignerUnknown) => Ok(Phase::Unsettled(Wait::SignerUnknown)),
        Err(WireRefusal::SignerRemoved) => Ok(Phase::Unsettled(Wait::SignerRemoved)),
        Err(WireRefusal::IssuedInFuture) => Ok(Phase::Unsettled(Wait::IssuedInFuture)),
        Err(WireRefusal::WindowTooLong) => Ok(refused("window_too_long")),
        Err(WireRefusal::SignatureInvalid) => Err(Refusal::SignatureInvalid),
        Err(
            WireRefusal::PayloadMissing
            | WireRefusal::PayloadNotCanonical
            | WireRefusal::PayloadDigestMismatch,
        ) => Err(Refusal::PayloadMismatch),
        // The checks without a key ran before, with the same bytes and the same `Env`.
        Err(_) => Err(Refusal::RecordUndecodable),
    }
}

/// Checks the copies of one open record again. The first one that holds stays alone; copies
/// with a bad signature go, and with the last of them the record.
fn settle(state: &mut State, id: &str, env: &Env<'_>) {
    let Some(entry) = state.records.get(id).filter(|entry| entry.open()) else {
        return;
    };
    // What was proven stays proven while the key book is away.
    if env.keys.is_none() && entry.phase.proven() {
        return;
    }
    let held = entry.held.clone();
    let mut wait = None;
    let mut settled = None;
    let mut forged = Vec::new();
    for &arrival in &entry.arrivals {
        let Some(container) = state.containers.get(&arrival) else {
            continue;
        };
        match check(&container.text, &held, env) {
            // A copy that is only dated ahead has a good signature, so it's settled, too.
            Ok(Phase::Unsettled(next)) if next != Wait::IssuedInFuture => {
                wait = Some(wait.map_or(next, |other: Wait| other.min(next)));
            }
            Ok(phase) => {
                settled = Some((arrival, phase));
                break;
            }
            Err(_) => forged.push(arrival),
        }
    }
    let keep = |arrival: &u64| match &settled {
        Some((settled, _)) => arrival == settled,
        None => !forged.contains(arrival),
    };
    let (stay, go): (Vec<u64>, Vec<u64>) = entry.arrivals.iter().partition(|a| keep(a));
    let phase = settled
        .map(|(_, phase)| phase)
        .or(wait.map(Phase::Unsettled));
    let Some(phase) = phase else {
        state.drop_record(id);
        return;
    };
    for arrival in go {
        state.containers.remove(&arrival);
    }
    if let Some(entry) = state.records.get_mut(id) {
        entry.arrivals = stay;
        entry.phase = phase;
    }
    release_own(state, id);
}

fn settle_all(state: &mut State, env: &Env<'_>) {
    settle_each(state, env, |_| true);
}

fn settle_each(state: &mut State, env: &Env<'_>, which: impl Fn(&Held) -> bool) {
    let open: Vec<_> = state
        .records
        .values()
        // With another fleet or on another computer the check would fail for a reason that
        // says nothing about the record.
        .filter(|entry| entry.open() && which(&entry.held) && entry.held.counts_here(env))
        .map(|entry| entry.held.id.clone())
        .collect();
    for id in open {
        settle(state, &id, env);
    }
}

/// Lets go of an own record once its signed container counts.
fn release_own(state: &mut State, id: &str) {
    if state.records.get(id).is_some_and(|entry| entry.accepted()) {
        state.own.remove(id);
    }
}
