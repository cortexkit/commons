use async_trait::async_trait;

use crate::BusResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterValue {
    pub value: Vec<u8>,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterEntry {
    pub key: String,
    pub value: Vec<u8>,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub key: String,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterUpdate {
    Put(RegisterEntry),
    Delete(Tombstone),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// One event contains the complete, possibly empty, connection snapshot.
    Snapshot {
        entries: Vec<RegisterEntry>,
        revision: Revision,
    },
    Update(RegisterUpdate),
}

#[async_trait]
pub trait RegisterWatch: Send {
    async fn next(&mut self) -> BusResult<WatchEvent>;

    /// True only after this watch delivered its snapshot on this connection.
    fn has_snapshot(&self) -> bool;
}

#[async_trait]
pub trait Register: Send + Sync {
    type Watch: RegisterWatch;

    async fn put(&self, key: &str, value: Vec<u8>) -> BusResult<Revision>;
    async fn get(&self, key: &str) -> BusResult<RegisterValue>;
    async fn delete(&self, key: &str) -> BusResult<Tombstone>;

    /// Watches the keys that `prefix` selects: a snapshot of their current
    /// values first, then later updates to them. A key that was deleted before
    /// the snapshot is only missing from it, without an update.
    ///
    /// The updates lead to the current value of each key, but they aren't its
    /// history. A backend may leave out an update that a newer one to the same
    /// key has replaced, for example while its connection was lost. A reader
    /// that needs every change uses a [`Stream`](crate::Stream).
    ///
    /// - An empty prefix selects every key.
    /// - A prefix that ends with a dot selects every key below it: `module.`
    ///   selects `module.a` and `module.a.b`, but not `module`.
    /// - Any other prefix is one whole key: `module` selects neither
    ///   `module.a` nor `modules`.
    ///
    /// `*` and `>` have no meaning that every backend shares.
    ///
    /// A key that is missing from the snapshot was absent when it was taken. A
    /// backend that can't read the whole snapshot, for example because its
    /// connection ends, fails with [`BusError::Unavailable`](crate::BusError)
    /// instead of delivering a part of it.
    async fn watch(&self, prefix: &str) -> BusResult<Self::Watch>;
}
