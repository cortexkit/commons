//! A store with only the methods that a store written for 0.1.0 has.

use std::cell::RefCell;
use std::rc::Rc;

use cortexkit_trust::{Accepted, KeyListState, KeyListStore, Loaded, Replace, StoreError};

use super::*;

#[derive(Clone, Default)]
struct PlainStore(Rc<RefCell<Option<Vec<u8>>>>);

impl PlainStore {
    fn digest(&self) -> Option<[u8; 32]> {
        let record = self.0.borrow();
        let envelope: Value = serde_json::from_slice(record.as_ref()?).ok()?;
        Some(Sha256::digest(envelope["document"].as_str()?).into())
    }
}

impl KeyListStore for PlainStore {
    fn load(&self) -> Result<Loaded, StoreError> {
        Ok(match &*self.0.borrow() {
            Some(bytes) => Loaded::Record(bytes.clone()),
            None => Loaded::Empty,
        })
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        if self.digest().as_ref() != expected {
            return Ok(Replace::LostRace);
        }
        *self.0.borrow_mut() = Some(next.envelope_bytes().to_vec());
        Ok(Replace::Written)
    }

    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self.digest())
    }
}

#[test]
fn plain_store_without_a_repair_stays_damaged() {
    let f = Fixture::new();
    let store = PlainStore::default();
    let list = f.list(1, &[entry("peer-check")]);
    // A sound store needs no repair, so the missing method doesn't matter.
    let mut state = KeyListState::open(f.root.clone(), store.clone(), &[]).unwrap();
    assert!(state.repair(list.envelope_bytes(), 1).is_ok());
    *store.0.borrow_mut() = Some(b"garbage".to_vec());
    assert_eq!(
        state.repair(list.envelope_bytes(), 1),
        Err(TrustError::LocalStateDamaged)
    );
    assert_eq!(
        state.current().unwrap_err().kind,
        RefusalKind::LocalStateDamaged
    );
    assert_eq!(*store.0.borrow(), Some(b"garbage".to_vec()));
}

#[test]
fn plain_store_conflicts_are_remembered_until_the_program_restarts() {
    let f = Fixture::new();
    let c = Contradiction::new();
    let store = PlainStore::default();
    let bundle = c.retiring(&f, 2, &[0]);
    let open =
        || KeyListState::open(f.root.clone(), store.clone(), &[bundle.envelope_bytes()]).unwrap();
    let mut state = open();
    for n in [1, 2, 2, 3, 4, 5] {
        assert_eq!(
            state.accept(c.retiring(&f, 2, &[n]).envelope_bytes()),
            Err(TrustError::ConflictingList)
        );
    }
    assert_eq!(
        state.current().unwrap().unwrap().document_digest(),
        bundle.document_digest()
    );
    assert_eq!(
        state.accept(bundle.envelope_bytes()),
        Ok(Accepted::Unchanged)
    );
    for missing in 1..5 {
        let retired: Vec<_> = (0..5).filter(|n| *n != missing).collect();
        assert_eq!(
            state.accept(c.retiring(&f, 3, &retired).envelope_bytes()),
            Err(TrustError::StateRegressed),
            "{missing}"
        );
    }
    let without_memory = c.retiring(&f, 3, &[0]);
    let mut restarted = open();
    restarted.accept(without_memory.envelope_bytes()).unwrap();
    // The other state wrote a list that ignores what this one refused.
    assert_eq!(state.reload(), Err(TrustError::LocalStateDamaged));

    // The fifth contradicting list was refused, but not remembered.
    *store.0.borrow_mut() = Some(bundle.envelope_bytes().to_vec());
    state
        .accept(c.retiring(&f, 3, &[0, 1, 2, 3, 4]).envelope_bytes())
        .unwrap();
    // The new list replaced them all, so there is room again.
    assert_eq!(
        state.accept(c.retiring(&f, 3, &[0, 1, 2, 3, 4, 5]).envelope_bytes()),
        Err(TrustError::ConflictingList)
    );
    assert_eq!(
        state.accept(c.retiring(&f, 4, &[0, 1, 2, 3, 4]).envelope_bytes()),
        Err(TrustError::StateRegressed)
    );
}
