use cortexkit_fleet_records::{self as records, Computers, Kind, Refusal as WireRefusal};
use sha2::{Digest, Sha256};

use crate::{
    effect::{denies_kept, evaluate, Evaluation},
    held::{Grant, Held, SignedBy, KINDS},
    state::{CaughtUp, Container, Entry, OwnRecord, Phase, Place, Room, State, Wait},
    Answer, DeniesKept, Env, InEffect, InventoryPage, Mark, OwnKind, Page, PageLimit, Record,
    RecordToSign, Refusal, Step, Waiting,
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
        let held = match Held::from_delivery(text, R::ISSUER, env) {
            Err(Refusal::WrongComputer) => return self.own_signed_for_others(old, text, env),
            read => read?,
        };
        let signed_by = SignedBy::read(text)?;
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
            // What was proven once isn't proven again, and another copy adds nothing, unless a
            // tap proved it. Only a record that was dated ahead may have become due meanwhile.
            keep_beside(&mut next, &held, text, signed_by, env)?;
            settle(&mut next, &id, env, &mut None);
            return Ok(self.finish(old, next, Some(&id), (), env));
        }

        let found = check(text, &held, env)?;
        let proven = found.phase.proven();
        if known.is_some() && !same && !proven {
            // Nobody can say yet which of the two is genuine. A final refusal would tell the
            // carrier not to bring this one again, and if the other one turned out to be the
            // false one, a genuine removal would be lost.
            return Err(Refusal::RecordUnsettled);
        }
        if known.is_some_and(|entry| next.has_copy(entry, text)) {
            // It keeps its place in the order of arrival, also when it can be verified now.
            settle(&mut next, &id, env, &mut None);
            if proven && next.records.get(&id).is_some_and(|e| !e.phase.proven()) {
                // The signature is good, and there's still no room for the record to count.
                return Err(Refusal::StateFull);
            }
            return Ok(self.finish(old, next, Some(&id), (), env));
        }
        let place = if proven {
            signed_by.place(env)
        } else {
            Place::Unverified
        };
        // The signed form of an own record takes the place of the one that already counts, so
        // there's always room for it. An unchecked one can be anybody's: without the limit,
        // false copies under that id could fill the state. And one that another device signed
        // can be padded, so it needs room like everything from that device.
        if own.is_none() || !matches!(place, Place::Own) {
            make_room(&mut next, held.kind(), place, text.len(), env)?;
        }
        let same = next.records.contains_key(&id) && same;
        if same && (!proven || found.tapped) {
            // After a tap, too: a copy that waits here may have the signature of a first key.
            next.add_copy(&id, text, signed_by);
            settle(&mut next, &id, env, &mut None);
        } else {
            // A signature that holds outranks whatever else came under this id unproven.
            next.drop_record(&id);
            next.insert(held, found.phase, found.tapped, text, signed_by);
            release_own(&mut next, &id);
        }
        Ok(self.finish(old, next, Some(&id), (), env))
    }

    /// The signed form of an own removal or deny that names other computers only.
    ///
    /// The guard has such a record when its state came from another computer. It never counts
    /// here, so its container isn't kept either. Without this, the record would wait for ever
    /// for a signature that is refused as another computer's, and a recovery would never see
    /// the end of [`Self::records_to_sign`].
    fn own_signed_for_others(
        &self,
        old: &State,
        text: &str,
        env: &Env<'_>,
    ) -> Result<Step<()>, Refusal> {
        let held = Held::from_stored(text)?;
        let Computers::Listed(computers) = &held.computers else {
            return Err(Refusal::WrongComputer);
        };
        let own = old.own.get(&held.id);
        let (true, Some(addressed)) = (
            own.is_some_and(|own| own.held.digest == held.digest),
            computers.first(),
        ) else {
            return Err(Refusal::WrongComputer);
        };
        let there = Env {
            machine_id: addressed,
            ..*env
        };
        match check(text, &held, &there)?.phase {
            Phase::Accepted => {}
            // Nobody can say yet whether the signature is good, so the record goes on waiting.
            _ => return Err(Refusal::RecordUnsettled),
        }
        let mut next = begin(old, env);
        next.own.remove(&held.id);
        Ok(self.finish(old, next, None, (), env))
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
        Ok(page(
            handed_out(state, env, first_kind, from),
            limit,
            |(kind, arrival)| cursor_after(kind, arrival),
        ))
    }

    /// A page of the recovery inventory, with the snapshot of the whole answer. Pass that
    /// snapshot and the returned cursor to read the next page. Callers authorize the request
    /// and check the hold and fleet before calling this method.
    ///
    /// The snapshot is SHA-256. Each input field starts with its byte length as an eight-byte
    /// big-endian integer. The fields are the fleet (empty for none) and computer, then each
    /// container in page order as `container`, kind, id, and the lowercase hex SHA-256 of its
    /// exact bytes. After these comes each own removal or deny still awaiting its signed
    /// container, in id order, as `own`, kind, id, and the lowercase hex digest of the record.
    /// The kind is the signed record's kind string.
    pub fn inventory(
        &self,
        state: &State,
        snapshot: Option<&str>,
        cursor: Option<&str>,
        limit: PageLimit,
        env: &Env<'_>,
    ) -> Result<InventoryPage, Refusal> {
        let all = || handed_out(state, env, 0, 0);
        let mut hash = Sha256::new();
        let mut field = |text: &str| {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text);
        };
        field(env.fleet().unwrap_or_default());
        field(env.machine_id);
        let mut count = 0;
        for ((at, _), container) in all() {
            field("container");
            field(kind_name(KINDS[at]));
            field(&container.id);
            field(&records::fingerprint(container.text.as_bytes()));
            count += 1;
        }
        let mut to_sign = 0;
        for own in own_in_fleet(state, env) {
            field("own");
            field(kind_name(own.held.kind()));
            field(&own.held.id);
            field(&own.held.digest);
            to_sign += 1;
        }
        let current = format!("{:x}", hash.finalize());
        if snapshot.is_some_and(|previous| previous != current) {
            return Err(Refusal::SnapshotChanged);
        }
        let from = match cursor {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix("inventory.")
                .and_then(|text| text.parse::<usize>().ok())
                .filter(|&from| from != 0 && from < count && inventory_cursor(from) == cursor)
                .ok_or(Refusal::CursorInvalid)?,
        };
        // The cursor addresses the ordered answer, not the state's arrival slots. The same
        // containers can occupy different slots after a restore without changing the snapshot.
        let Page {
            containers,
            next_cursor,
        } = page(
            all()
                .enumerate()
                .skip(from)
                .map(|(index, (_, container))| (index, container)),
            limit,
            |index| inventory_cursor(index + 1),
        );
        Ok(InventoryPage {
            snapshot: current,
            containers,
            next_cursor,
            to_sign,
        })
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
    /// Offer to confirm only an entry whose reason is `needs_check`.
    ///
    /// Containers are checked again only by a step. So call [`Self::recheck`] first when the
    /// keys, the fleet, the time, [`Env::tap`] or the module itself have changed.
    pub fn waiting(&self, state: &State, env: &Env<'_>) -> Vec<Waiting> {
        evaluate(&self.rules, &mut state.clone(), env).waiting
    }

    /// The denies that are in force in the fleet `fleet_id`, also when the computer belongs to
    /// another one by now, or to none.
    ///
    /// For a computer that moves to another account and keeps its work: the module turns them
    /// into denies of its own, because [`InEffect::denies`] names only those of the current
    /// fleet.
    #[must_use]
    pub fn denies_kept(&self, state: &State, fleet_id: &str, env: &Env<'_>) -> DeniesKept {
        denies_kept(state, fleet_id, env)
    }

    /// Everything that the fleet had for this computer has been delivered.
    ///
    /// Ends the pause when `fleet_id` is the current fleet and there's no hold. A message about
    /// another fleet can still be on its way while the fleet changes, and one without an id
    /// could be about any: neither ends the pause. `through` is the carrier's own position. The
    /// guard doesn't compare it, because positions of different fleets have nothing in common.
    pub fn records_caught_up(
        &self,
        old: &State,
        _through: u64,
        fleet_id: Option<&str>,
        env: &Env<'_>,
    ) -> Result<Step<()>, Refusal> {
        let mut next = begin(old, env);
        if let Some(fleet) = env
            .fleet()
            .filter(|current| env.hold.is_none() && fleet_id == Some(current))
        {
            let known = next.caught_up.take().and_then(|last| last.membership);
            next.caught_up = Some(CaughtUp {
                fleet: fleet.into(),
                membership: env.membership().map(str::to_owned).or(known),
            });
        }
        Ok(self.finish(old, next, None, (), env))
    }

    /// Looks at everything again: after an installation or an update, after new keys, another
    /// fleet or another setting for [`Env::tap`], and when the time from [`Self::next_expiry`]
    /// has come.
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
    /// This does not include the pause until the first book of this run.
    pub fn paused(&self, state: &State, env: &Env<'_>) -> bool {
        env.fleet().is_some() && (env.hold.is_some() || !state.has_caught_up(env))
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
    /// [`Self::signed`] is called. During a hold, send even the ones taken over before: the
    /// carrier may have lost its queue, so keep sending until the signed container comes back.
    pub fn records_to_sign(&self, state: &State, env: &Env<'_>) -> Vec<RecordToSign> {
        let mut records: Vec<_> = own_in_fleet(state, env)
            .filter(|own| env.hold.is_some() || (!own.signed && own.held.counts_here(env)))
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
        // A hold and time away from the fleet both mean that removals may be missing.
        if next.caught_up.is_some() && (env.hold.is_some() || !next.has_caught_up(env)) {
            next.caught_up = None;
            next.pause_mark(if env.hold.is_some() {
                "held"
            } else {
                "left the fleet"
            });
        }
        // The first membership that is heard of. Whether it's the one during which the guard
        // caught up can't be known, and pausing for that would stop every computer once.
        if let Some(last) = &mut next.caught_up {
            if last.membership.is_none() {
                last.membership = env.membership().map(str::to_owned);
            }
        }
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

/// Both reads hand back the same containers, even when a hold pauses their grants.
fn handed_out<'a>(
    state: &'a State,
    env: &'a Env<'a>,
    first_kind: usize,
    from: u64,
) -> impl Iterator<Item = ((usize, u64), &'a Container)> {
    KINDS
        .iter()
        .enumerate()
        .skip(first_kind)
        .flat_map(move |(at, kind)| {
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
                .map(move |(&arrival, container)| ((at, arrival), container))
        })
}

fn page<'a, T>(
    containers: impl Iterator<Item = (T, &'a Container)>,
    limit: PageLimit,
    cursor_after: impl Fn(T) -> String,
) -> Page {
    let mut page = Page {
        containers: Vec::new(),
        next_cursor: None,
    };
    let mut bytes = 0;
    let mut last = None;
    for (at, container) in containers {
        bytes += container.text.len();
        if !page.containers.is_empty()
            && (page.containers.len() >= limit.containers || bytes > limit.bytes)
        {
            page.next_cursor = last.map(cursor_after);
            break;
        }
        page.containers.push(container.text.as_bytes().to_vec());
        last = Some(at);
    }
    page
}

fn own_in_fleet<'a>(state: &'a State, env: &'a Env<'a>) -> impl Iterator<Item = &'a OwnRecord> {
    state
        .own
        .values()
        .filter(move |own| own.held.in_current_fleet(env))
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Revoke => "fleet-revoke/v1",
        Kind::Deny => "fleet-deny/v1",
        Kind::DenyLift => "fleet-deny-lift/v1",
        Kind::Grant => "fleet-grant/v1",
        _ => unreachable!("the guard holds no other kinds"),
    }
}

fn inventory_cursor(from: usize) -> String {
    format!("inventory.{from}")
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

/// The new state of a step that doesn't look at everything again. Removals and denies whose time
/// has come count even so. With keys, the lifts are looked at as well: a deny has to count again
/// in the very step in which its lift stops counting.
pub(crate) fn begin(old: &State, env: &Env<'_>) -> State {
    let mut next = old.clone();
    count_due(&mut next, env);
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

/// The reason of a grant that was proven only after its delivery time.
const WINDOW_ENDED: &str = "window_ended";

/// What the keys say about one container.
struct Checked {
    phase: Phase,
    /// Whether a device's second key proved it.
    tapped: bool,
}

impl Checked {
    fn of(entry: &Entry) -> Self {
        Self {
            phase: entry.phase.clone(),
            tapped: entry.tapped,
        }
    }

    /// Whether this container takes the place of a proven one of the same grant. A signature
    /// that was made after a check of the person is worth more than one after a tap, unless it
    /// came too late and the other one didn't.
    fn outranks(&self, other: &Self) -> bool {
        self.phase.proven()
            && !self.tapped
            && other.tapped
            && (!self.too_late() || other.too_late())
    }

    fn too_late(&self) -> bool {
        matches!(&self.phase, Phase::Refused { reason, .. } if reason == WINDOW_ENDED)
    }
}

/// The checks that need the keys. A refusal means that this copy proves nothing.
fn check(container: &str, held: &Held, env: &Env<'_>) -> Result<Checked, Refusal> {
    let (Some(keys), Some(fleet_id)) = (env.keys, env.fleet()) else {
        return Ok(Checked {
            phase: Phase::Unsettled(Wait::KeyBookMissing),
            tapped: false,
        });
    };
    let refused = |reason: &str| Phase::Refused {
        reason: reason.into(),
        accepted: false,
    };
    let context = records::Context {
        expected_kinds: KINDS,
        fleet_id,
        machine_id: env.machine_id,
        now_ms: env.now_ms,
        keys,
        // The end of the delivery time is checked below, once everything else holds.
        first_apply: false,
    };
    let mut verified = records::verify(container.as_bytes(), &context);
    // A second key signs nothing but grants, so nothing else is tried with it.
    let tapped = verified == Err(WireRefusal::SignerUnknown) && held.grant().is_some();
    if tapped {
        verified = records::verify_tapped(container.as_bytes(), &context);
    }
    let phase = match verified {
        Ok(_) => match held.grant() {
            None => Phase::Accepted,
            Some(grant) if env.now_ms > grant.deliver_until_ms => refused(WINDOW_ENDED),
            Some(_) => Phase::Verified,
        },
        Err(WireRefusal::SignerUnknown) => Phase::Unsettled(Wait::SignerUnknown),
        // A list of grants is never signed with a second key, so its signer stays unknown.
        Err(WireRefusal::SignerFormRefused) if tapped => Phase::Unsettled(Wait::SignerUnknown),
        Err(WireRefusal::SignerRemoved) => Phase::Unsettled(Wait::SignerRemoved),
        Err(WireRefusal::IssuedInFuture) => Phase::Unsettled(Wait::IssuedInFuture),
        Err(WireRefusal::WindowTooLong) => refused("window_too_long"),
        Err(WireRefusal::SignatureInvalid) => return Err(Refusal::SignatureInvalid),
        Err(
            WireRefusal::PayloadMissing
            | WireRefusal::PayloadNotCanonical
            | WireRefusal::PayloadDigestMismatch,
        ) => return Err(Refusal::PayloadMismatch),
        // The checks without a key ran before, with the same bytes and the same `Env`.
        Err(_) => return Err(Refusal::RecordUndecodable),
    };
    Ok(Checked {
        tapped: tapped && phase.proven(),
        phase,
    })
}

/// Refuses a container that finds no room. Unchecked grants whose delivery time has ended make
/// way for another unchecked container.
fn make_room(
    state: &mut State,
    kind: Kind,
    place: Place<'_>,
    bytes: usize,
    env: &Env<'_>,
) -> Result<(), Refusal> {
    let found = state.check_room(kind, place, bytes);
    if found.is_err() && matches!(place, Place::Unverified) {
        state.drop_unverifiable(env.now_ms);
        return state.check_room(kind, place, bytes);
    }
    found
}

/// Puts another container beside a proven tapped grant if a first key signed it, or if that
/// can't be told yet. The next look at the record decides whether it takes over. Beside any
/// other proven record it does nothing.
fn keep_beside(
    state: &mut State,
    held: &Held,
    container: &str,
    signed_by: SignedBy,
    env: &Env<'_>,
) -> Result<(), Refusal> {
    let Some(entry) = state.records.get(&held.id).filter(|entry| entry.tapped) else {
        return Ok(());
    };
    if state.has_copy(entry, container) {
        return Ok(());
    }
    match check(container, held, env) {
        // It gets the place of the tapped one, so there's always room for it.
        Ok(found) if found.outranks(&Checked::of(entry)) => {}
        Ok(Checked {
            phase: Phase::Unsettled(Wait::KeyBookMissing | Wait::SignerUnknown),
            ..
        }) => make_room(state, held.kind(), Place::Unverified, container.len(), env)?,
        // The record itself is proven, so a copy that proves nothing isn't worth a refusal.
        _ => return Ok(()),
    }
    state.add_copy(&held.id, container, signed_by);
    Ok(())
}

/// Checks the copies of one open record again. The first one that holds stays alone; copies
/// with a bad signature go, and with the last of them the record.
///
/// One that a second key signed gives way to one that a first key signed, and until that comes,
/// the copies of a signer who isn't known yet stay beside it.
///
/// A removal, a deny or a lift that turns out to be good needs room, like one that is good on
/// arrival. Without it the record stays among the unchecked ones and is looked at again at the
/// next step: it was acknowledged, so it mustn't be dropped, and if it counted, one device could
/// fill the room of all others with records that it sends while the keys are away.
///
/// `room` is counted when it's needed for the first time, and then holds for the records after
/// this one as well.
fn settle(state: &mut State, id: &str, env: &Env<'_>, room: &mut Option<Room>) {
    let Some(entry) = state.records.get(id).filter(|entry| entry.open()) else {
        return;
    };
    // What was proven stays proven while the key book is away.
    if env.keys.is_none() && entry.phase.proven() {
        return;
    }
    let held = entry.held.clone();
    let mut copies = &entry.arrivals[..];
    let mut best = None;
    // A tapped grant that is settled isn't checked again, only what came beside it.
    let settled = entry.tapped && !matches!(entry.phase, Phase::Unsettled(_));
    if let (true, [proven, beside @ ..]) = (settled, copies) {
        best = Some((*proven, Checked::of(entry)));
        copies = beside;
    }
    let mut waiting = Vec::new();
    for &arrival in copies {
        let Some(container) = state.containers.get(&arrival) else {
            continue;
        };
        match check(&container.text, &held, env) {
            Ok(Checked {
                // A copy that is only dated ahead has a good signature, so it's proven, too.
                phase: Phase::Unsettled(wait),
                ..
            }) if wait != Wait::IssuedInFuture => waiting.push((arrival, wait)),
            Ok(found)
                if found.phase.proven()
                    && !entry.phase.proven()
                    && !finds_room(state, &held, container, env, room) =>
            {
                waiting.push((arrival, Wait::KeyBookMissing));
            }
            Ok(found) => {
                if best.as_ref().is_none_or(|(_, other)| found.outranks(other)) {
                    let alone = !found.tapped;
                    best = Some((arrival, found));
                    if alone {
                        break;
                    }
                }
            }
            Err(_) => {}
        }
    }
    let decided = match best {
        Some((arrival, found)) => {
            let mut stay = vec![arrival];
            if found.tapped {
                // A removed device can't approve this grant any more.
                waiting.retain(|(_, wait)| *wait != Wait::SignerRemoved);
                stay.extend(waiting.iter().map(|(arrival, _)| *arrival));
            }
            // Another container of the same grant changes nothing about what is settled. If it
            // was accepted, what it replaced must not come back.
            let phase = if settled {
                entry.phase.clone()
            } else {
                found.phase
            };
            Some((phase, found.tapped, stay))
        }
        None => waiting.iter().map(|(_, wait)| *wait).min().map(|wait| {
            let stay = waiting.iter().map(|(arrival, _)| *arrival).collect();
            (Phase::Unsettled(wait), false, stay)
        }),
    };
    if let Some(room) = room {
        room.take_out(state, id);
    }
    match decided {
        Some((phase, tapped, stay)) => {
            keep_only(state, id, phase, tapped, stay);
            release_own(state, id);
        }
        None => state.drop_record(id),
    }
    if let Some(room) = room {
        room.put_back(state, id);
    }
}

/// Writes down what the check of an open record found: which of its containers stay, the
/// proven one first.
fn keep_only(state: &mut State, id: &str, phase: Phase, tapped: bool, stay: Vec<u64>) {
    if let Some(entry) = state.records.get_mut(id) {
        for arrival in std::mem::take(&mut entry.arrivals) {
            if !stay.contains(&arrival) {
                state.containers.remove(&arrival);
            }
        }
        entry.phase = phase;
        entry.tapped = tapped;
        entry.arrivals = stay;
    }
}

/// Whether a container that has just turned out to be good can move to the proven ones.
fn finds_room(
    state: &State,
    held: &Held,
    container: &Container,
    env: &Env<'_>,
    room: &mut Option<Room>,
) -> bool {
    let place = container.signed_by.place(env);
    // For a grant there's always room, and the signed form of an own record takes the place of
    // the one that already counts.
    if held.grant().is_some() || (matches!(place, Place::Own) && state.own.contains_key(&held.id)) {
        return true;
    }
    room.get_or_insert_with(|| state.room())
        .fits(held.kind(), place, container.text.len())
}

/// Lets each removal and each deny count that waited only for its time, when that has come.
///
/// Their signature was good when they came, so this needs no keys. A state that version 0.3.4 or
/// older saved can hold such a record although its time has come for this version. It must count
/// at the first step after the update, and at a start the keys often aren't there yet.
fn count_due(state: &mut State, env: &Env<'_>) {
    let due: Vec<_> = state
        .records
        .values()
        .filter(|entry| entry.no_is_due(env))
        .map(|entry| entry.held.id.clone())
        .collect();
    for id in due {
        if let Some(entry) = state.records.get_mut(&id) {
            entry.phase = Phase::Accepted;
        }
        release_own(state, &id);
    }
}

fn settle_all(state: &mut State, env: &Env<'_>) {
    count_due(state, env);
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
    let mut room = None;
    for id in open {
        settle(state, &id, env, &mut room);
    }
}

/// Lets go of an own record once its signed container counts.
fn release_own(state: &mut State, id: &str) {
    if state.records.get(id).is_some_and(|entry| entry.accepted()) {
        state.own.remove(id);
    }
}
