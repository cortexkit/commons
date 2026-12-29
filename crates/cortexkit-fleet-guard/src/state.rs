use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use cortexkit_fleet_records::{fingerprint, result, Kind};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::{
    held::{Body, Grant, Held, SignedBy},
    Answer, Env, Refusal,
};

/// The highest number that a stored [`State`] carries. A later version that has to remember
/// something else raises it, and this version then refuses the state as a whole.
///
/// A state has this number only while it holds a proven grant that a device signed with its
/// second key. Otherwise it has a smaller number and the very form that an older version writes,
/// so that a module can still go back to one.
pub const STATE_FORMAT: u64 = 3;
/// The number of a state with a deny or a lift, the form of 0.3.0 and 0.3.1.
const FORMAT_WITH_DENIES: u64 = 2;
/// The number of a state without either, the form of the versions before 0.3.
const FIRST_FORMAT: u64 = 1;

/// The most verified grants a state takes in.
pub const MAX_GRANTS: usize = 16_384;
/// The most bytes that the containers of verified grants may have together.
pub const MAX_GRANT_BYTES: usize = 32 * 1024 * 1024;
/// The most removals a state takes in: delivered and verified ones, and this computer's own.
pub const MAX_REMOVALS: usize = 16_384;
/// The most bytes that those removals may have together.
pub const MAX_REMOVAL_BYTES: usize = 16 * 1024 * 1024;
/// The most denies and lifts a state takes in together: delivered and verified ones, and this
/// computer's own.
pub const MAX_DENIES: usize = 4_096;
/// The most bytes that those denies and lifts may have together.
pub const MAX_DENY_BYTES: usize = 8 * 1024 * 1024;
/// The most removals that one signer may have in a state, a quarter of all. It doesn't hold
/// for this computer's own.
pub const MAX_REMOVALS_PER_SIGNER: usize = MAX_REMOVALS / 4;
/// The most bytes that the removals of one signer may have together.
pub const MAX_REMOVAL_BYTES_PER_SIGNER: usize = MAX_REMOVAL_BYTES / 4;
/// The most denies and lifts that one signer may have in a state, a quarter of all. It doesn't
/// hold for this computer's own.
pub const MAX_DENIES_PER_SIGNER: usize = MAX_DENIES / 4;
/// The most bytes that the denies and lifts of one signer may have together.
pub const MAX_DENY_BYTES_PER_SIGNER: usize = MAX_DENY_BYTES / 4;
/// How many of [`MAX_REMOVALS`] only this computer's own removals can use, the last eighth. So
/// a person can still take a permission away here when others have used up the rest.
pub const REMOVALS_KEPT_FOR_OWN: usize = MAX_REMOVALS / 8;
/// How many of [`MAX_REMOVAL_BYTES`] only this computer's own removals can use.
pub const REMOVAL_BYTES_KEPT_FOR_OWN: usize = MAX_REMOVAL_BYTES / 8;
/// How many of [`MAX_DENIES`] only this computer's own denies can use, the last eighth.
pub const DENIES_KEPT_FOR_OWN: usize = MAX_DENIES / 8;
/// How many of [`MAX_DENY_BYTES`] only this computer's own denies can use.
pub const DENY_BYTES_KEPT_FOR_OWN: usize = MAX_DENY_BYTES / 8;
/// The most containers whose signature couldn't be checked yet, or that turned out to be good
/// and found no room among the proven ones.
pub const MAX_UNVERIFIED: usize = 1_024;
/// The most bytes that those containers may have together.
pub const MAX_UNVERIFIED_BYTES: usize = 8 * 1024 * 1024;

/// What a record waits for before it can be settled. When copies of one record wait for
/// different reasons, the smallest one is the record's, so that their order doesn't matter.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Wait {
    /// For its own time: it's dated further ahead than its kind may be, see
    /// [`Held::due_at_ms`]. The only one of these that comes after the signature check, so such a
    /// record is proven.
    IssuedInFuture,
    /// Nobody can check it now. A record with a good signature that finds no room among the
    /// proven ones waits as this, too: the next look at it decides anew.
    KeyBookMissing,
    SignerUnknown,
    /// The signing device was removed after it signed. Another device may have signed the
    /// same record, so this rules out the copy and not the record.
    SignerRemoved,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Phase {
    Unsettled(Wait),
    /// A grant with a good signature that arrived in time, and that isn't accepted yet: its rows
    /// don't make sense, or it was signed after a tap and that isn't enough here.
    Verified,
    /// A removal or a deny that counts, a lift whose signer is good now, or a grant whose rows
    /// made sense here at least once. Only from then on does a grant's `replaces` count, and it
    /// counts for good.
    ///
    /// A lift is the only one of them that goes back to [`Self::Unsettled`], see
    /// [`Entry::open`].
    Accepted,
    /// Final. `accepted` says whether the grant had replaced others before.
    Refused {
        reason: String,
        accepted: bool,
    },
}

impl Phase {
    /// Whether a trusted key made the signature. Until then the record can be anybody's.
    pub fn proven(&self) -> bool {
        matches!(self, Self::Unsettled(Wait::IssuedInFuture)) || !matches!(self, Self::Unsettled(_))
    }

    /// Whether a grant in this phase counts or still can, as far as that depends on its
    /// signature and its own times. A removal, a replacement or its expiry can end it anyway.
    pub fn can_count(&self, grant: &Grant, now_ms: u64) -> bool {
        match self {
            Self::Verified | Self::Accepted => true,
            Self::Refused { .. } | Self::Unsettled(Wait::SignerRemoved) => false,
            // The length of the delivery time is checked only once the record is due.
            Self::Unsettled(Wait::IssuedInFuture) => !grant.window_too_long(),
            Self::Unsettled(Wait::KeyBookMissing | Wait::SignerUnknown) => grant.provable(now_ms),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    pub state: result::State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    pub held: Arc<Held>,
    pub phase: Phase,
    /// Whether the proven container of a grant has the signature of a device's second key, the
    /// one that signs after a tap. Never set while no container is proven.
    pub tapped: bool,
    /// Where the containers stand in the order of arrival. Several exist only while none of
    /// them is proven: a copy that turns out to be forged must not have displaced the real one.
    ///
    /// Beside a proven tapped one, which then is the first here, there can be others that
    /// nobody could check yet. One of them may be the same grant after a check of the person,
    /// and that must not get lost because the keys were away when it came.
    pub arrivals: Vec<u64>,
    /// The last answer that was taken over for reporting.
    pub answered: Option<Outcome>,
}

impl Entry {
    /// A removal or deny whose time has come and whose one container was already checked.
    pub fn no_is_due(&self, env: &Env<'_>) -> bool {
        self.phase == Phase::Unsettled(Wait::IssuedInFuture)
            && self.held.is_no()
            && self.held.counts_here(env)
            && self.held.due_at_ms() <= env.now_ms
            // Version 0.1.0 kept several containers here. Only keys can say which is good.
            && self.arrivals.len() == 1
    }

    /// Whether the record is proven and counted here at least once.
    pub fn accepted(&self) -> bool {
        matches!(
            self.phase,
            Phase::Accepted | Phase::Refused { accepted: true, .. }
        )
    }

    /// Whether a signature still has to be looked at. For a lift that never ends: when its
    /// device turns out to have been removed before the lift's date, it stops counting.
    pub fn open(&self) -> bool {
        matches!(self.phase, Phase::Unsettled(_))
            || self.held.kind() == Kind::DenyLift
            || (self.tapped && self.arrivals.len() > 1)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Container {
    pub id: Arc<str>,
    pub text: Arc<str>,
    pub signed_by: SignedBy,
}

/// A removal or a deny made on this computer. It leaves when its signed container arrives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OwnRecord {
    pub held: Arc<Held>,
    pub record: Arc<str>,
    /// The canonical payload of a deny. A removal has none.
    pub payload: Option<Arc<str>>,
    pub signed: bool,
}

impl OwnRecord {
    pub fn bytes(&self) -> usize {
        self.record.len() + self.payload.as_ref().map_or(0, |payload| payload.len())
    }
}

/// Everything the guard has to remember, to be saved as one value.
///
/// It's serializable, holds its own format number and refuses to be read when it doesn't
/// know the number or finds something damaged. Keep it as it is: the JSON form belongs to
/// this crate and is described in `CONTRACT.md` only as far as a store has to know it.
/// [`Default`] is the state of a guard that never ran.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub(crate) next_arrival: u64,
    pub(crate) mark_base: Option<String>,
    /// What the guard last caught up with. Permissions of any other fleet, and all of them
    /// after a restore, are paused.
    pub(crate) caught_up: Option<CaughtUp>,
    pub(crate) records: BTreeMap<Arc<str>, Entry>,
    pub(crate) containers: BTreeMap<u64, Container>,
    pub(crate) own: BTreeMap<Arc<str>, OwnRecord>,
}

/// The fleet that the guard has caught up with, and during which membership of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CaughtUp {
    pub fleet: String,
    /// `None` while the carrier has named none.
    pub membership: Option<String>,
}

impl CaughtUp {
    /// Versions before 0.3.9 read a state with an unknown member as damaged, and a module that
    /// goes back to one would lose all its shared permissions. So both ids share the member that
    /// they know. They take it for another fleet, pause, and catch up once more.
    fn to_stored(&self) -> String {
        match &self.membership {
            Some(membership) => format!("{}\n{membership}", self.fleet),
            None => self.fleet.clone(),
        }
    }

    fn from_stored(text: &str) -> Self {
        let (fleet, membership) = match text.split_once('\n') {
            Some((fleet, membership)) => (fleet, Some(membership.to_owned())),
            None => (text, None),
        };
        Self {
            fleet: fleet.to_owned(),
            membership,
        }
    }
}

/// What stands in the mark file beside the store, see [`crate::MARK_FILE`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mark(String);

impl Mark {
    /// Reads the content of the mark file. `None` for anything that isn't a mark: a damaged
    /// file counts like a missing one.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_end_matches(['\r', '\n']);
        (text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Mark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How full a state is, see [`State::usage`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Usage {
    /// Proven grants, also those that have ended.
    pub grants: PartUsage,
    /// Proven removals, and the ones made on this computer.
    pub removals: PartUsage,
    /// Proven denies and lifts, and the denies made on this computer.
    pub denies: PartUsage,
    /// Containers whose signature couldn't be checked yet, and good ones that found no room in
    /// `removals` or `denies` when they were checked. Several can belong to one record.
    pub unverified: PartUsage,
}

/// How full one part is. When either number would go over its limit, the part refuses the next
/// record as [`Refusal::StateFull`].
///
/// Removals and denies that others signed are refused earlier: one signer gets a quarter of the
/// part, see [`MAX_REMOVALS_PER_SIGNER`], and the last eighth is only for this computer's own,
/// see [`REMOVALS_KEPT_FOR_OWN`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct PartUsage {
    pub records: usize,
    pub max_records: usize,
    pub bytes: usize,
    pub max_bytes: usize,
}

impl PartUsage {
    fn empty(max_records: usize, max_bytes: usize) -> Self {
        Self {
            records: 0,
            max_records,
            bytes: 0,
            max_bytes,
        }
    }

    fn add(&mut self, bytes: usize) {
        self.records += 1;
        self.bytes += bytes;
    }

    fn take_out(&mut self, bytes: usize) {
        self.records -= 1;
        self.bytes -= bytes;
    }

    /// Whether one more fits when this much of the part is kept for others.
    fn fits(&self, bytes: usize, kept_records: usize, kept_bytes: usize) -> bool {
        self.records + 1 + kept_records <= self.max_records
            && self.bytes + bytes + kept_bytes <= self.max_bytes
    }
}

impl Usage {
    /// Containers whose signature couldn't be checked yet have limits of their own, and so do
    /// grants: neither can take up the room of a removal or a deny.
    fn part(&mut self, kind: Kind, proven: bool) -> &mut PartUsage {
        match kind {
            _ if !proven => &mut self.unverified,
            Kind::Revoke => &mut self.removals,
            Kind::Deny | Kind::DenyLift => &mut self.denies,
            _ => &mut self.grants,
        }
    }
}

/// Which limits hold for something that comes into a state.
#[derive(Clone, Copy)]
pub(crate) enum Place<'a> {
    /// A container whose signature can't be checked now.
    Unverified,
    /// A record that this computer made or signed. It may use a part to its end.
    Own,
    /// A proven container that somebody else signed.
    Delivered(&'a SignedBy),
}

/// What the proven containers of one signer take of the two parts that everybody shares.
struct Share {
    removals: PartUsage,
    denies: PartUsage,
}

/// How much room is taken, in all and by each signer. Counting it walks through the whole state.
/// So a step that looks at many records counts once and then keeps the numbers up to date.
pub(crate) struct Room {
    usage: Usage,
    shares: BTreeMap<SignedBy, Share>,
}

impl Room {
    fn empty() -> Self {
        Self {
            usage: Usage {
                grants: PartUsage::empty(MAX_GRANTS, MAX_GRANT_BYTES),
                removals: PartUsage::empty(MAX_REMOVALS, MAX_REMOVAL_BYTES),
                denies: PartUsage::empty(MAX_DENIES, MAX_DENY_BYTES),
                unverified: PartUsage::empty(MAX_UNVERIFIED, MAX_UNVERIFIED_BYTES),
            },
            shares: BTreeMap::new(),
        }
    }

    /// The share of a signer in the part of this kind. Grants have none.
    fn share(&mut self, signer: &SignedBy, kind: Kind) -> Option<&mut PartUsage> {
        if !matches!(kind, Kind::Revoke | Kind::Deny | Kind::DenyLift) {
            return None;
        }
        if !self.shares.contains_key(signer) {
            let share = Share {
                removals: PartUsage::empty(MAX_REMOVALS_PER_SIGNER, MAX_REMOVAL_BYTES_PER_SIGNER),
                denies: PartUsage::empty(MAX_DENIES_PER_SIGNER, MAX_DENY_BYTES_PER_SIGNER),
            };
            self.shares.insert(signer.clone(), share);
        }
        let share = self.shares.get_mut(signer)?;
        Some(match kind {
            Kind::Revoke => &mut share.removals,
            _ => &mut share.denies,
        })
    }

    /// Changes the numbers by what one entry takes.
    fn count_entry(&mut self, state: &State, entry: &Entry, change: fn(&mut PartUsage, usize)) {
        let kind = entry.held.kind();
        for (index, arrival) in entry.arrivals.iter().enumerate() {
            let Some(container) = state.containers.get(arrival) else {
                continue;
            };
            // What stands beside a proven container is unchecked.
            let proven = entry.phase.proven() && index == 0;
            let bytes = container.text.len();
            change(self.usage.part(kind, proven), bytes);
            if proven {
                if let Some(share) = self.share(&container.signed_by, kind) {
                    change(share, bytes);
                }
            }
        }
    }

    fn count_own(&mut self, own: &OwnRecord, change: fn(&mut PartUsage, usize)) {
        change(self.usage.part(own.held.kind(), true), own.bytes());
    }

    /// Changes the numbers by all that is here under one id.
    fn count_id(&mut self, state: &State, id: &str, change: fn(&mut PartUsage, usize)) {
        if let Some(entry) = state.records.get(id) {
            self.count_entry(state, entry, change);
        }
        if let Some(own) = state.own.get(id) {
            self.count_own(own, change);
        }
    }

    /// Call it before something under this id changes, and [`Self::put_back`] afterwards.
    pub fn take_out(&mut self, state: &State, id: &str) {
        self.count_id(state, id, PartUsage::take_out);
    }

    pub fn put_back(&mut self, state: &State, id: &str) {
        self.count_id(state, id, PartUsage::add);
    }

    /// Whether one more fits.
    pub fn fits(&mut self, kind: Kind, place: Place<'_>, bytes: usize) -> bool {
        let (kept_records, kept_bytes) = match (place, kind) {
            (Place::Delivered(_), Kind::Revoke) => {
                (REMOVALS_KEPT_FOR_OWN, REMOVAL_BYTES_KEPT_FOR_OWN)
            }
            (Place::Delivered(_), Kind::Deny | Kind::DenyLift) => {
                (DENIES_KEPT_FOR_OWN, DENY_BYTES_KEPT_FOR_OWN)
            }
            _ => (0, 0),
        };
        let proven = !matches!(place, Place::Unverified);
        let part = self.usage.part(kind, proven);
        if !part.fits(bytes, kept_records, kept_bytes) {
            return false;
        }
        let Place::Delivered(signer) = place else {
            return true;
        };
        self.share(signer, kind)
            .is_none_or(|share| share.fits(bytes, 0, 0))
    }
}

impl State {
    /// What the mark file has to say once this state is saved, or `None` before
    /// [`crate::Guard::opened`] ran for the first time.
    ///
    /// It follows from a random number, from what took permissions away, and from what ended a
    /// deny: the removals, the denies, the lifts that count, and the accepted grants that
    /// replace others. So a state that was restored from before one of them has another mark
    /// than the file, while the order in which they came makes no difference.
    ///
    /// Removals, denies and lifts that don't count yet, because their signature couldn't be
    /// checked or because they wait for room, are in it as well. They were acknowledged, so
    /// nobody brings them again by himself.
    pub fn mark(&self) -> Option<Mark> {
        let base = self.mark_base.as_ref()?;
        let taking_away = self
            .records
            .values()
            .filter(|entry| {
                entry.accepted()
                    && entry
                        .held
                        .grant()
                        .is_none_or(|grant| !grant.payload().replaces().is_empty())
            })
            .map(|entry| &entry.held)
            .chain(self.own.values().map(|own| &own.held))
            // An own record and its signed container can be here at the same time.
            .map(|held| (&*held.id, held.digest.as_str(), None));
        // Of an unchecked record each container is named, not only the record. Any of them can
        // turn out to be forged. A state from before the genuine one came holds the same id and
        // digest, and with a mark of just these two nobody would notice that it's missing.
        let unchecked = self
            .records
            .values()
            .filter(|entry| !entry.phase.proven() && entry.held.grant().is_none())
            .flat_map(|entry| {
                let containers = entry.arrivals.iter();
                containers.filter_map(|arrival| {
                    let text = &self.containers.get(arrival)?.text;
                    let container = fingerprint(text.as_bytes());
                    Some((&*entry.held.id, entry.held.digest.as_str(), Some(container)))
                })
            });
        let mut hash = Sha256::new();
        hash.update(base);
        for (id, digest, container) in taking_away.chain(unchecked).collect::<BTreeSet<_>>() {
            hash.update(id);
            hash.update(digest);
            if let Some(container) = container {
                // Everything else in here is hex, so this word can't be read as part of an id.
                hash.update("unchecked");
                hash.update(container);
            }
        }
        Some(Mark(format!("{:x}", hash.finalize())))
    }

    /// Whether the guard has caught up with the current fleet, and this computer has belonged to
    /// it ever since, as far as anybody can tell.
    pub(crate) fn has_caught_up(&self, env: &Env<'_>) -> bool {
        self.caught_up.as_ref().is_some_and(|last| {
            let known = last.membership.as_deref().zip(env.membership());
            env.fleet() == Some(&*last.fleet) && known.is_none_or(|(then, now)| then == now)
        })
    }

    /// Gives the state another [`Self::mark`] when a hold or a change of fleet pauses it, so
    /// that a state from before the change is noticed when it's restored. It needs no new random
    /// number: a restored state can get to the same mark only by starting this pause itself.
    pub(crate) fn pause_mark(&mut self, reason: &str) {
        if let Some(base) = &mut self.mark_base {
            let mut hash = Sha256::new();
            hash.update(reason);
            hash.update(&*base);
            *base = format!("{:x}", hash.finalize())[..32].to_owned();
        }
    }

    pub(crate) fn insert(
        &mut self,
        held: Held,
        phase: Phase,
        tapped: bool,
        container: &str,
        signed_by: SignedBy,
    ) {
        let id = held.id.clone();
        let arrival = self.arrive(&id, container, signed_by);
        self.records.insert(
            id,
            Entry {
                held: held.into(),
                phase,
                tapped,
                arrivals: vec![arrival],
                answered: None,
            },
        );
    }

    fn arrive(&mut self, id: &Arc<str>, container: &str, signed_by: SignedBy) -> u64 {
        let arrival = self.next_arrival;
        self.next_arrival += 1;
        self.containers.insert(
            arrival,
            Container {
                id: id.clone(),
                text: container.into(),
                signed_by,
            },
        );
        arrival
    }

    /// Adds another copy of a record while its signature isn't checked yet, or beside a proven
    /// tapped grant.
    pub(crate) fn add_copy(&mut self, id: &str, container: &str, signed_by: SignedBy) {
        let Some(id) = self.records.get(id).map(|entry| entry.held.id.clone()) else {
            return;
        };
        let arrival = self.arrive(&id, container, signed_by);
        if let Some(entry) = self.records.get_mut(&id) {
            entry.arrivals.push(arrival);
        }
    }

    pub(crate) fn has_copy(&self, entry: &Entry, container: &str) -> bool {
        entry.arrivals.iter().any(|arrival| {
            self.containers
                .get(arrival)
                .is_some_and(|held| &*held.text == container)
        })
    }

    pub(crate) fn drop_record(&mut self, id: &str) {
        if let Some(entry) = self.records.remove(id) {
            for arrival in entry.arrivals {
                self.containers.remove(&arrival);
            }
        }
    }

    /// Drops the grants that nobody has vouched for and whose delivery time has ended: even
    /// with the right key they couldn't count any more. Otherwise records of a signer who
    /// never becomes known would fill the room of the unverified for good. Of a proven grant, only
    /// the unchecked containers beside it go.
    pub(crate) fn drop_unverifiable(&mut self, now_ms: u64) {
        let containers = &mut self.containers;
        self.records.retain(|_, entry| {
            let late = entry
                .held
                .grant()
                .is_some_and(|grant| now_ms > grant.deliver_until_ms);
            let proven = usize::from(entry.phase.proven());
            if late && entry.arrivals.len() > proven {
                for arrival in entry.arrivals.drain(proven..) {
                    containers.remove(&arrival);
                }
            }
            !entry.arrivals.is_empty()
        });
    }

    /// How much of its room each part of this state has used up, whatever fleet the records
    /// belong to.
    ///
    /// A module can report it in its health while there's still room, for example from three
    /// quarters on. At the limit new permissions are refused as `state_full`.
    pub fn usage(&self) -> Usage {
        self.room().usage
    }

    /// Counts everything that is here.
    pub(crate) fn room(&self) -> Room {
        let mut room = Room::empty();
        for entry in self.records.values() {
            room.count_entry(self, entry, PartUsage::add);
        }
        for own in self.own.values() {
            room.count_own(own, PartUsage::add);
        }
        room
    }

    /// Refuses what finds no room.
    pub(crate) fn check_room(
        &self,
        kind: Kind,
        place: Place<'_>,
        bytes: usize,
    ) -> Result<(), Refusal> {
        if self.room().fits(kind, place, bytes) {
            Ok(())
        } else {
            Err(Refusal::StateFull)
        }
    }
}

impl State {
    fn format(&self) -> u64 {
        let new = |held: &Held| matches!(held.kind(), Kind::Deny | Kind::DenyLift);
        if self.records.values().any(|entry| entry.tapped) {
            STATE_FORMAT
        } else if self.records.values().any(|entry| new(&entry.held))
            || self.own.values().any(|own| new(&own.held))
        {
            FORMAT_WITH_DENIES
        } else {
            FIRST_FORMAT
        }
    }
}

impl Outcome {
    pub fn of(state: result::State) -> Self {
        Self {
            state,
            reason: None,
            superseded_by: None,
        }
    }

    pub fn because(state: result::State, reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Self::of(state)
        }
    }

    pub fn answer(self, held: &Held) -> Answer {
        Answer {
            record_id: held.id.to_string(),
            record_digest: held.digest.clone(),
            state: self.state,
            reason: self.reason,
            superseded_by: self.superseded_by,
        }
    }
}

// The stored form. Records are kept as the delivered text, so the facts beside them are read
// from that text again on every load and can't drift away from it.

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: u64,
    next_arrival: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caught_up: Option<String>,
    records: Vec<StoredEntry>,
    own_removals: Vec<StoredOwn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    own_denies: Vec<StoredOwn>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredEntry {
    phase: Phase,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tapped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answered: Option<Outcome>,
    containers: Vec<StoredContainer>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredContainer {
    arrival: u64,
    container: Arc<str>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredOwn {
    record: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<Arc<str>>,
    signed: bool,
}

impl Serialize for State {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let own = |kind: Kind| {
            self.own
                .values()
                .filter(|own| own.held.kind() == kind)
                .map(|own| StoredOwn {
                    record: own.record.clone(),
                    payload: own.payload.clone(),
                    signed: own.signed,
                })
                .collect()
        };
        Stored {
            format: self.format(),
            next_arrival: self.next_arrival,
            mark_base: self.mark_base.clone(),
            caught_up: self.caught_up.as_ref().map(CaughtUp::to_stored),
            records: self
                .records
                .values()
                .map(|entry| StoredEntry {
                    phase: entry.phase.clone(),
                    tapped: entry.tapped,
                    answered: entry.answered.clone(),
                    containers: entry
                        .arrivals
                        .iter()
                        .filter_map(|&arrival| {
                            Some(StoredContainer {
                                arrival,
                                container: self.containers.get(&arrival)?.text.clone(),
                            })
                        })
                        .collect(),
                })
                .collect(),
            own_removals: own(Kind::Revoke),
            own_denies: own(Kind::Deny),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for State {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // The number is looked at before anything else, wherever it stands in the object: a
        // state of a later version may use the same member names with another meaning.
        let value = serde_json::Value::deserialize(deserializer)?;
        match value.get("format") {
            Some(format)
                if format
                    .as_u64()
                    .is_some_and(|number| (FIRST_FORMAT..=STATE_FORMAT).contains(&number)) => {}
            Some(format) => {
                return Err(D::Error::custom(format!(
                    "fleet guard state has format {format}, but this version reads only \
                     {FIRST_FORMAT} to {STATE_FORMAT}"
                )))
            }
            None => return Err(D::Error::custom("fleet guard state has no format number")),
        }
        let stored: Stored = serde_json::from_value(value).map_err(damaged)?;
        stored.restore().map_err(damaged)
    }
}

fn damaged<E: serde::de::Error>(cause: impl fmt::Display) -> E {
    E::custom(format!("fleet guard state is damaged: {cause}"))
}

impl Stored {
    fn restore(self) -> Result<State, String> {
        let mut state = State {
            next_arrival: self.next_arrival,
            mark_base: self.mark_base,
            caught_up: self.caught_up.as_deref().map(CaughtUp::from_stored),
            ..State::default()
        };
        for entry in self.records {
            state.restore_entry(entry)?;
        }
        for own in self.own_removals {
            state.restore_own(own, Kind::Revoke)?;
        }
        for own in self.own_denies {
            state.restore_own(own, Kind::Deny)?;
        }
        let needed = state.format();
        if needed > self.format {
            return Err(format!(
                "format {} can't hold what only format {needed} has",
                self.format
            ));
        }
        Ok(state)
    }
}

impl State {
    fn restore_own(&mut self, own: StoredOwn, kind: Kind) -> Result<(), String> {
        let held = Held::from_own(&own.record, own.payload.as_deref())
            .ok()
            .filter(|held| held.kind() == kind)
            .filter(|_| own.payload.is_some() == (kind == Kind::Deny))
            .ok_or("a record of this computer can't be read")?;
        let id = held.id.clone();
        let known = self.own.insert(
            id.clone(),
            OwnRecord {
                held: held.into(),
                record: own.record,
                payload: own.payload,
                signed: own.signed,
            },
        );
        if known.is_some() {
            return Err(format!("record {id} of this computer occurs twice"));
        }
        Ok(())
    }

    fn restore_entry(&mut self, entry: StoredEntry) -> Result<(), String> {
        let mut held: Option<Held> = None;
        let mut arrivals = Vec::with_capacity(entry.containers.len());
        for StoredContainer { arrival, container } in entry.containers {
            let read = Held::from_stored(&container)
                .map_err(|refusal| format!("a container can't be read ({refusal})"))?;
            if held.as_ref().is_some_and(|held| *held != read) {
                return Err(format!(
                    "record {} has containers of another record",
                    read.id
                ));
            }
            let signed_by = SignedBy::read(&container).map_err(|refusal| {
                format!("the signer of a container can't be read ({refusal})")
            })?;
            let id = read.id.clone();
            held.get_or_insert(read);
            let taken = self.containers.insert(
                arrival,
                Container {
                    id,
                    text: container,
                    signed_by,
                },
            );
            if taken.is_some() || arrival >= self.next_arrival {
                return Err(format!("arrival number {arrival} is wrong"));
            }
            arrivals.push(arrival);
        }
        let held = held.ok_or("a record has no container")?;
        let fits = match (&held.body, &entry.phase) {
            (_, Phase::Unsettled(_)) => true,
            (Body::Grant(_), _) => true,
            (_, phase) => *phase == Phase::Accepted,
        };
        if !fits {
            return Err(format!("record {} has the phase of a grant", held.id));
        }
        if entry.tapped && !(held.grant().is_some() && entry.phase.proven()) {
            return Err(format!("record {} can't be a proven tapped grant", held.id));
        }
        let id = held.id.clone();
        let known = self.records.insert(
            id.clone(),
            Entry {
                held: held.into(),
                phase: entry.phase,
                tapped: entry.tapped,
                arrivals,
                answered: entry.answered,
            },
        );
        if known.is_some() {
            return Err(format!("record {id} occurs twice"));
        }
        Ok(())
    }
}
