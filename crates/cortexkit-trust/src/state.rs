use std::{fmt, io};

use crate::successor::{changed_keys, still_contradicting};
use crate::{
    check_successor, verify, KeyId, Refusal, RefusalKind, TrustError, TrustRoot, VerifiedKeyList,
};

#[derive(Debug)]
pub enum Loaded {
    Empty,
    Record(Vec<u8>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Replace {
    Written,
    LostRace,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    Busy,
    Damaged,
    Io(io::Error),
    /// The list doesn't follow a list that only the store could compare it with.
    /// The state returns the contained error to its caller unchanged.
    Refused(TrustError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A backend error may carry paths or internal data. Do not copy it into a refusal.
        f.write_str(match self {
            Self::Busy => "busy",
            Self::Damaged => "local_state_damaged",
            Self::Io(_) => "store_io",
            Self::Refused(error) => return error.fmt(f),
        })
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// How many lists that contradict the stored one are kept for later comparison.
pub(crate) const MAX_CONFLICTS: usize = 4;

pub trait KeyListStore {
    /// Empty only when no record has ever been persisted. A lost or damaged record is an error.
    fn load(&self) -> Result<Loaded, StoreError>;

    /// Atomically replace only if the stored digest still matches `expected` (`None` is empty).
    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError>;

    /// Read the stored document digest without verifying the record. A matching revision is
    /// only a fast path for callers that already verified that digest.
    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError>;

    /// Replace a damaged record with `next`, atomically with every other write.
    ///
    /// `current` is the list the caller holds in memory, and `conflicts` are the
    /// contradicting lists it has refused. The store compares `next` with them and with
    /// everything it can still read, and returns [`StoreError::Refused`] with the
    /// matching error if `next` doesn't follow one of them. It returns
    /// [`Replace::LostRace`] without writing if the record is sound and fits what the
    /// caller holds: then the normal [`replace`](Self::replace) applies.
    ///
    /// The default refuses, so a store that can't repair stays damaged.
    fn repair(
        &self,
        current: Option<&VerifiedKeyList>,
        conflicts: &[VerifiedKeyList],
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        let _ = (current, conflicts, next);
        Err(StoreError::Damaged)
    }

    /// The envelopes of the lists kept by [`keep_conflict`](Self::keep_conflict). They
    /// stay until [`replace`](Self::replace) has stored a list that follows them all.
    /// One that is lost or damaged is an error.
    ///
    /// The default has none. A state still remembers the lists it refused itself, but
    /// other states and later runs of the program don't learn of them.
    fn conflicts(&self) -> Result<Vec<Vec<u8>>, StoreError> {
        Ok(Vec::new())
    }

    /// Keep a list that has the stored sequence but another digest, beside the record.
    ///
    /// At most four different ones are kept; a further one is ignored and is not an
    /// error. Returns [`Replace::LostRace`] if the stored record no longer has that
    /// sequence or now is this very list. The default keeps nothing.
    fn keep_conflict(&self, refused: &VerifiedKeyList) -> Result<Replace, StoreError> {
        let _ = refused;
        Ok(Replace::Written)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Accepted {
    Advanced { changed_keys: Vec<KeyId> },
    Unchanged,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reloaded {
    Advanced { changed_keys: Vec<KeyId> },
    Unchanged,
}

pub struct KeyListState<S> {
    root: TrustRoot,
    store: S,
    current: Option<VerifiedKeyList>,
    /// Refused lists that contradict one seen in the store. The next list must follow them.
    conflicts: Vec<VerifiedKeyList>,
    /// The store said that it is damaged, or it contradicts what this state knows.
    damaged: bool,
    /// Set when reading or writing the store failed, and cleared only by a full read
    /// of the store that succeeds. Until then the store may hold a newer list although
    /// its revision still names the current one.
    io_failure: Option<IoFailure>,
}

/// Which kind of store access failed. The greater one matters more.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum IoFailure {
    Read,
    /// Part of the write may have reached the store.
    Write,
}

/// What the store holds, checked against what this state already knows.
struct Observed {
    list: Option<VerifiedKeyList>,
    conflicts: Vec<VerifiedKeyList>,
}

impl<S: KeyListStore> KeyListState<S> {
    pub fn open(root: TrustRoot, store: S, bundled: &[&[u8]]) -> Result<Self, TrustError> {
        let mut state = Self::new(root, store)?;
        let observed = state.read_checked(None).map_err(store_error)?;
        state.install(observed);
        for bytes in bundled {
            match state.accept(bytes) {
                Ok(_) | Err(TrustError::OlderList) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(state)
    }

    /// Open a store that may be damaged, so that [`repair`](Self::repair) can be called.
    ///
    /// Use it after [`open`](Self::open) failed with [`TrustError::LocalStateDamaged`].
    /// If the store is damaged, [`current`](Self::current) of the returned state keeps
    /// failing with `LocalStateDamaged` until a repair succeeds. If the store is sound,
    /// the state is the same as from `open` without bundled lists. A busy store or an
    /// unusable root is still an error.
    pub fn open_for_repair(root: TrustRoot, store: S) -> Result<Self, TrustError> {
        let mut state = Self::new(root, store)?;
        match state.reload() {
            Ok(_) | Err(TrustError::LocalStateDamaged) => Ok(state),
            Err(error) => Err(error),
        }
    }

    fn new(root: TrustRoot, store: S) -> Result<Self, TrustError> {
        crate::document::validate_key(&root.public_key)?;
        Ok(Self {
            root,
            store,
            current: None,
            conflicts: Vec::new(),
            damaged: false,
            io_failure: None,
        })
    }

    /// The list in use, or `None` if the store has never held one. Doesn't access the
    /// store: call [`reload`](Self::reload) first to see what other writers stored.
    ///
    /// Fails with [`RefusalKind::LocalStateDamaged`] in two cases:
    ///
    /// - The store is damaged, until [`repair`](Self::repair) succeeds or a later read
    ///   finds the store sound.
    /// - Writing to the store failed, so the store may already hold a newer list than
    ///   this state. The next `reload`, [`accept`](Self::accept) or `repair` that
    ///   succeeds ends this. No repair is needed.
    ///
    /// After a failed read, or while the store is busy, the list that was in use stays
    /// in use. If there is none yet, a failed read is refused in the same way, because
    /// `None` would claim that the store is empty.
    pub fn current(&self) -> Result<Option<&VerifiedKeyList>, Refusal> {
        let unknown = match self.io_failure {
            Some(IoFailure::Write) => true,
            Some(IoFailure::Read) => self.current.is_none(),
            None => false,
        };
        if self.damaged || unknown {
            Err(Refusal {
                kind: RefusalKind::LocalStateDamaged,
                key: None,
            })
        } else {
            Ok(self.current.as_ref())
        }
    }

    /// Store and use a newer list. The current list stays in use after an error, unless
    /// the store is damaged or writing to it failed; see [`current`](Self::current).
    ///
    /// A list with the stored sequence but other contents is refused with
    /// [`TrustError::ConflictingList`] and remembered, up to four different ones: a
    /// later list must be a valid successor of the current list and of each of them.
    pub fn accept(&mut self, candidate: &[u8]) -> Result<Accepted, TrustError> {
        let candidate = verify(candidate, &self.root)?;
        self.accept_verified(&candidate)
    }

    /// Replace a damaged store with a list that is at least as new as everything
    /// still known about it.
    ///
    /// Call this only after `open`, `accept`, `reload` or `current` reported
    /// [`TrustError::LocalStateDamaged`]. `min_seq` is the highest sequence the caller
    /// knows from a place other than this store, such as its own signed release list or
    /// the lists shipped with the program; a lower candidate is refused with
    /// [`TrustError::OlderList`]. The candidate must also be a valid successor (see
    /// [`check_successor`]) of the list this state holds, of the contradicting lists it
    /// has refused and of whatever the store can still read. Otherwise the matching error
    /// is returned and the store stays damaged.
    ///
    /// If the store isn't damaged, this is `accept` with the `min_seq` check. If it
    /// can't be repaired, for example because its files aren't owner-only, the result
    /// is `LocalStateDamaged` again.
    pub fn repair(&mut self, candidate: &[u8], min_seq: u64) -> Result<Accepted, TrustError> {
        let candidate = verify(candidate, &self.root)?;
        if candidate.seq() < min_seq {
            return Err(TrustError::OlderList);
        }
        match self.accept_verified(&candidate) {
            Err(TrustError::LocalStateDamaged) => (),
            result => return result,
        }
        match self
            .store
            .repair(self.current.as_ref(), &self.conflicts, &candidate)
        {
            Ok(Replace::Written) => Ok(accepted(self.install(Observed {
                list: Some(candidate),
                conflicts: Vec::new(),
            }))),
            // Another writer repaired the store first. One attempt is enough: a write
            // that keeps failing on a sound store must not loop here.
            Ok(Replace::LostRace) => self.accept_verified(&candidate),
            Err(error) => {
                let error = self.store_failure(error, IoFailure::Write);
                if error == TrustError::ConflictingList && self.conflicts.len() < MAX_CONFLICTS {
                    self.remember(candidate);
                }
                Err(error)
            }
        }
    }

    fn accept_verified(&mut self, candidate: &VerifiedKeyList) -> Result<Accepted, TrustError> {
        // Even a replay must read the durable record, not trust a stale revision or snapshot.
        let mut observed = self.observe_current()?;
        loop {
            if let Some(prev) = &observed.list {
                match check_successor(prev, candidate) {
                    Err(TrustError::ConflictingList) => {
                        let kept = self.store.keep_conflict(candidate);
                        if matches!(kept, Ok(Replace::LostRace)) {
                            observed = self.refresh_observation(observed.list.as_ref())?;
                            continue;
                        }
                        // Even if the store couldn't keep it, this process has seen it.
                        if observed.conflicts.len() < MAX_CONFLICTS {
                            self.remember(candidate.clone());
                        }
                        return Err(match kept {
                            Ok(_) => TrustError::ConflictingList,
                            Err(error) => self.store_failure(error, IoFailure::Write),
                        });
                    }
                    result => result?,
                }
                if prev.seq() == candidate.seq() {
                    return Ok(accepted(self.install(observed)));
                }
            }
            for refused in &observed.conflicts {
                check_successor(refused, candidate)?;
            }
            let expected = observed.list.as_ref().map(VerifiedKeyList::document_digest);
            match self.store.replace(expected, candidate) {
                Ok(Replace::Written) => {
                    let changed_keys = changed_keys(self.current.as_ref(), Some(candidate));
                    self.current = Some(candidate.clone());
                    self.conflicts.clear();
                    self.damaged = false;
                    self.io_failure = None;
                    return Ok(Accepted::Advanced { changed_keys });
                }
                Ok(Replace::LostRace) => {
                    observed = self.refresh_observation(observed.list.as_ref())?
                }
                Err(error) => return Err(self.store_failure(error, IoFailure::Write)),
            }
        }
    }

    /// Follow another writer without fetching. An unchanged revision avoids loading the
    /// envelope, except after an error of the store: then the whole store is read again.
    pub fn reload(&mut self) -> Result<Reloaded, TrustError> {
        // A write that failed half way can leave a newer list beside the old revision.
        if !self.damaged && self.io_failure.is_none() && self.current.is_some() {
            match self.store.revision() {
                Ok(revision)
                    if revision.as_ref()
                        == self.current.as_ref().map(VerifiedKeyList::document_digest) =>
                {
                    return Ok(Reloaded::Unchanged)
                }
                Ok(_) => (),
                Err(error) => return Err(self.store_failure(error, IoFailure::Read)),
            }
        }
        let observed = self.observe_current()?;
        Ok(self.install(observed))
    }

    fn observe_current(&mut self) -> Result<Observed, TrustError> {
        let current = self.current.clone();
        self.refresh_observation(current.as_ref())
    }

    fn remember(&mut self, refused: VerifiedKeyList) {
        if !contains(&self.conflicts, &refused) {
            self.conflicts.push(refused);
        }
    }

    fn install(&mut self, observed: Observed) -> Reloaded {
        let Observed { list, conflicts } = observed;
        let previous = self.current.as_ref().map(VerifiedKeyList::document_digest);
        let next = list.as_ref().map(VerifiedKeyList::document_digest);
        let result = if previous == next {
            Reloaded::Unchanged
        } else {
            Reloaded::Advanced {
                changed_keys: changed_keys(self.current.as_ref(), list.as_ref()),
            }
        };
        self.current = list;
        self.conflicts = conflicts;
        self.damaged = false;
        self.io_failure = None;
        result
    }

    fn refresh_observation(
        &mut self,
        previous: Option<&VerifiedKeyList>,
    ) -> Result<Observed, TrustError> {
        let observed = self
            .read_checked(previous)
            .map_err(|error| self.store_failure(error, IoFailure::Read))?;
        // A caller that refuses its candidate doesn't install what was read. If that is
        // the current list, nothing newer is left to look for. Otherwise the next reload
        // must still report the change.
        let digest = |list: &VerifiedKeyList| *list.document_digest();
        if observed.list.as_ref().map(digest) == self.current.as_ref().map(digest) {
            self.io_failure = None;
        }
        // Keep them even if the caller doesn't install the list: the files may be
        // damaged before the next read.
        for refused in &observed.conflicts {
            self.remember(refused.clone());
        }
        Ok(observed)
    }

    fn read_checked(&self, previous: Option<&VerifiedKeyList>) -> Result<Observed, StoreError> {
        let mut refused = self.conflicts.clone();
        // Read these before the record: if another writer stores a newer list in between,
        // that list follows them. In the other order, they could belong to a newer record
        // than the one read, and would look like damage.
        for bytes in self.store.conflicts()? {
            let list = verify(&bytes, &self.root).map_err(|_| StoreError::Damaged)?;
            if !contains(&refused, &list) {
                refused.push(list);
            }
        }
        match self.store.load()? {
            Loaded::Empty if previous.is_none() && refused.is_empty() => Ok(Observed {
                list: None,
                conflicts: refused,
            }),
            Loaded::Empty => Err(StoreError::Damaged),
            Loaded::Record(bytes) => {
                let list = verify(&bytes, &self.root).map_err(|_| StoreError::Damaged)?;
                if let Some(previous) = previous {
                    check_successor(previous, &list).map_err(|_| StoreError::Damaged)?;
                }
                let conflicts =
                    still_contradicting(&refused, &list).map_err(|_| StoreError::Damaged)?;
                Ok(Observed {
                    list: Some(list),
                    conflicts,
                })
            }
        }
    }

    /// Record why the store failed. `access` is what was tried.
    fn store_failure(&mut self, error: StoreError, access: IoFailure) -> TrustError {
        // The caller gets the same error for both, but an I/O error doesn't show that
        // the stored list is damaged, only that this state must look again.
        let io_failed = matches!(error, StoreError::Io(_));
        let error = store_error(error);
        if io_failed {
            self.io_failure = self.io_failure.max(Some(access));
        } else {
            self.damaged |= error == TrustError::LocalStateDamaged;
        }
        error
    }
}

pub(crate) fn contains(lists: &[VerifiedKeyList], list: &VerifiedKeyList) -> bool {
    lists
        .iter()
        .any(|other| other.document_digest() == list.document_digest())
}

fn store_error(error: StoreError) -> TrustError {
    match error {
        StoreError::Busy => TrustError::Busy,
        StoreError::Damaged | StoreError::Io(_) => TrustError::LocalStateDamaged,
        StoreError::Refused(error) => error,
    }
}

fn accepted(reloaded: Reloaded) -> Accepted {
    match reloaded {
        Reloaded::Advanced { changed_keys } => Accepted::Advanced { changed_keys },
        Reloaded::Unchanged => Accepted::Unchanged,
    }
}
