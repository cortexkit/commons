use std::{fmt, io};

use crate::successor::changed_keys;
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
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A backend error may carry paths or internal data. Do not copy it into a refusal.
        f.write_str(match self {
            Self::Busy => "busy",
            Self::Damaged => "local_state_damaged",
            Self::Io(_) => "store_io",
        })
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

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
    damaged: bool,
}

impl<S: KeyListStore> KeyListState<S> {
    pub fn open(root: TrustRoot, store: S, bundled: &[&[u8]]) -> Result<Self, TrustError> {
        crate::document::validate_key(&root.public_key)?;
        let mut state = Self {
            root,
            store,
            current: None,
            damaged: false,
        };
        state.current = state.read_checked(None)?;
        for bytes in bundled {
            match state.accept(bytes) {
                Ok(_) | Err(TrustError::OlderList) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(state)
    }

    pub fn current(&self) -> Result<Option<&VerifiedKeyList>, Refusal> {
        if self.damaged {
            Err(Refusal {
                kind: RefusalKind::LocalStateDamaged,
                key: None,
            })
        } else {
            Ok(self.current.as_ref())
        }
    }

    pub fn accept(&mut self, candidate: &[u8]) -> Result<Accepted, TrustError> {
        let candidate = verify(candidate, &self.root)?;
        // Even a replay must read the durable record, not trust a stale revision or snapshot.
        let mut observed = self.observe_current()?;
        loop {
            if let Some(prev) = &observed {
                check_successor(prev, &candidate)?;
                if prev.seq() == candidate.seq() {
                    return Ok(match self.install(observed) {
                        Reloaded::Advanced { changed_keys } => Accepted::Advanced { changed_keys },
                        Reloaded::Unchanged => Accepted::Unchanged,
                    });
                }
            }
            let expected = observed.as_ref().map(VerifiedKeyList::document_digest);
            match self.store.replace(expected, &candidate) {
                Ok(Replace::Written) => {
                    let changed_keys = changed_keys(self.current.as_ref(), Some(&candidate));
                    self.current = Some(candidate);
                    self.damaged = false;
                    return Ok(Accepted::Advanced { changed_keys });
                }
                Ok(Replace::LostRace) => observed = self.refresh_observation(observed.as_ref())?,
                Err(error) => return Err(self.store_failure(error)),
            }
        }
    }

    /// Follow another writer without fetching. An unchanged revision avoids loading the envelope.
    pub fn reload(&mut self) -> Result<Reloaded, TrustError> {
        if !self.damaged && self.current.is_some() {
            match self.store.revision() {
                Ok(revision)
                    if revision.as_ref()
                        == self.current.as_ref().map(VerifiedKeyList::document_digest) =>
                {
                    return Ok(Reloaded::Unchanged)
                }
                Ok(_) => (),
                Err(error) => return Err(self.store_failure(error)),
            }
        }
        let observed = self.observe_current()?;
        Ok(self.install(observed))
    }

    fn observe_current(&mut self) -> Result<Option<VerifiedKeyList>, TrustError> {
        self.read_checked(self.current.as_ref())
            .inspect_err(|&error| self.damaged |= error == TrustError::LocalStateDamaged)
    }

    fn install(&mut self, observed: Option<VerifiedKeyList>) -> Reloaded {
        let previous = self.current.as_ref().map(VerifiedKeyList::document_digest);
        let next = observed.as_ref().map(VerifiedKeyList::document_digest);
        let result = if previous == next {
            Reloaded::Unchanged
        } else {
            Reloaded::Advanced {
                changed_keys: changed_keys(self.current.as_ref(), observed.as_ref()),
            }
        };
        self.current = observed;
        self.damaged = false;
        result
    }

    fn refresh_observation(
        &mut self,
        previous: Option<&VerifiedKeyList>,
    ) -> Result<Option<VerifiedKeyList>, TrustError> {
        self.read_checked(previous)
            .inspect_err(|&error| self.damaged |= error == TrustError::LocalStateDamaged)
    }

    fn read_checked(
        &self,
        previous: Option<&VerifiedKeyList>,
    ) -> Result<Option<VerifiedKeyList>, TrustError> {
        let damaged = TrustError::LocalStateDamaged;
        match self.store.load().map_err(store_error)? {
            Loaded::Empty if previous.is_none() => Ok(None),
            Loaded::Empty => Err(damaged),
            Loaded::Record(bytes) => {
                let list = verify(&bytes, &self.root).map_err(|_| damaged)?;
                if let Some(previous) = previous {
                    check_successor(previous, &list).map_err(|_| damaged)?;
                }
                Ok(Some(list))
            }
        }
    }

    fn store_failure(&mut self, error: StoreError) -> TrustError {
        let error = store_error(error);
        self.damaged |= error == TrustError::LocalStateDamaged;
        error
    }
}

fn store_error(error: StoreError) -> TrustError {
    match error {
        StoreError::Busy => TrustError::Busy,
        StoreError::Damaged | StoreError::Io(_) => TrustError::LocalStateDamaged,
    }
}
