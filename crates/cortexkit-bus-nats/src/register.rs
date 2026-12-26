use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use async_nats::jetstream::kv::{self, DeleteError, DeleteErrorKind, Operation};
use async_nats::HeaderMap;
use async_trait::async_trait;
use bytes::Bytes;
use cortexkit_bus_trait::{
    BusError, BusResult, Register, RegisterEntry, RegisterUpdate, RegisterValue, RegisterWatch,
    Revision, Tombstone, WatchEvent,
};
use tokio::time::Instant;

use crate::error::map_operation_error;
use crate::kv_watch::{is_valid_key, KvChange, KvDeliveries, KV_OPERATION};
use crate::NatsConnection;

/// How long opening a watch waits for each further entry of its snapshot. The
/// wait starts again with every entry, so an outage doesn't hold the caller up
/// for as long as a large bucket on a slow link may take.
const SNAPSHOT_ENTRY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long opening a watch may take in all. While a bucket changes faster than
/// it can be read, there is always a further entry.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct NatsRegister {
    connection: NatsConnection,
    bucket: String,
    store: kv::Store,
}

impl NatsRegister {
    pub(crate) async fn bind(connection: NatsConnection, bucket: String) -> BusResult<Self> {
        let mut events = connection.event_receiver();
        let store = connection
            .jetstream()
            .get_key_value(bucket.clone())
            .await
            .map_err(|error| map_operation_error(&bucket, error, &mut events))?;
        Ok(Self {
            connection,
            bucket,
            store,
        })
    }

    pub fn bucket_name(&self) -> &str {
        &self.bucket
    }

    /// Stores the same delete marker as `kv::Store::delete` and returns its
    /// revision. The store's own method discards the acknowledgement that names
    /// it, and by the time of a later read, another writer may have put a new
    /// value.
    async fn publish_delete_marker(&self, key: &str) -> Result<u64, DeleteError> {
        if !is_valid_key(key) {
            return Err(DeleteError::new(DeleteErrorKind::InvalidKey));
        }
        let prefix = self.store.put_prefix.as_ref().unwrap_or(&self.store.prefix);
        let mut headers = HeaderMap::new();
        headers.insert(KV_OPERATION, "DEL");
        let ack = self
            .connection
            .jetstream()
            .publish_with_headers(format!("{prefix}{key}"), headers, Bytes::new())
            .await?
            .await?;
        Ok(ack.sequence)
    }
}

/// A JetStream register watch. Use [`Self::next_change`] to distinguish a
/// replacement bucket from a transient outage. [`RegisterWatch::next`] reports
/// a reset as unavailable with the reason `register watch bucket {bucket} reset`.
pub struct NatsRegisterWatch {
    deliveries: KvDeliveries,
    first: Option<WatchEvent>,
    buffered: VecDeque<RegisterUpdate>,
    has_snapshot: bool,
}

/// An entry or snapshot from a register watch, or notice of a new bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NatsRegisterWatchChange {
    Event(WatchEvent),
    /// Discard previously held entries and revisions. The following updates
    /// start with the replacement bucket's current entries, then live changes.
    BucketReset {
        bucket: String,
    },
}

fn reset_unavailable(bucket: &str) -> BusError {
    BusError::unavailable(format!("register watch bucket {bucket} reset"))
}

#[async_trait]
impl Register for NatsRegister {
    type Watch = NatsRegisterWatch;

    async fn put(&self, key: &str, value: Vec<u8>) -> BusResult<Revision> {
        let mut events = self.connection.event_receiver();
        self.store
            .put(key, Bytes::from(value))
            .await
            .map(Revision)
            .map_err(|error| map_operation_error(key, error, &mut events))
    }

    async fn get(&self, key: &str) -> BusResult<RegisterValue> {
        let mut events = self.connection.event_receiver();
        let entry = self
            .store
            .entry(key.to_owned())
            .await
            .map_err(|error| map_operation_error(key, error, &mut events))?
            .filter(|entry| entry.operation == Operation::Put)
            .ok_or_else(|| BusError::absent(format!("register key {key}")))?;
        Ok(RegisterValue {
            value: entry.value.to_vec(),
            revision: Revision(entry.revision),
        })
    }

    async fn delete(&self, key: &str) -> BusResult<Tombstone> {
        let mut events = self.connection.event_receiver();
        let revision = self
            .publish_delete_marker(key)
            .await
            .map_err(|error| map_operation_error(key, error, &mut events))?;
        Ok(Tombstone {
            key: key.to_owned(),
            revision: Revision(revision),
        })
    }

    async fn watch(&self, prefix: &str) -> BusResult<Self::Watch> {
        let deadline = Instant::now() + SNAPSHOT_TIMEOUT;
        let mut events = self.connection.event_receiver();
        // The same consumer filters async-nats's `watch_many_with_history`
        // and `watch_with_history` create, delivering the latest revision of
        // every matching key first.
        let opened = if prefix.is_empty() {
            KvDeliveries::open(self.connection.clone(), &self.store, ">".to_owned(), true)
                .await
                .map_err(|error| map_operation_error(&self.bucket, error, &mut events))
        } else {
            let pattern = if prefix.ends_with('.') {
                format!("{prefix}>")
            } else {
                prefix.to_owned()
            };
            KvDeliveries::open(self.connection.clone(), &self.store, pattern, false)
                .await
                .map_err(|error| map_operation_error(prefix, error, &mut events))
        };
        let mut watch = opened?;

        // Only the consumer knows whether more entries are on their way. A gap
        // between two deliveries looks the same as the end of the snapshot, and
        // readers take a key that is missing from the snapshot as absent.
        //
        // A key that is written while the snapshot is read arrives again. Only
        // its last revision is current, and keeping the others would take memory
        // for as long as the writing goes on.
        let mut latest = HashMap::new();
        let mut entry_deadline = Instant::now() + SNAPSHOT_ENTRY_TIMEOUT;
        while !watch.seen_current() {
            let timed_out = || {
                BusError::unavailable("register watch timed out before its snapshot was complete")
            };
            // An entry that is already there wins against a deadline that has
            // passed, so the timeout alone wouldn't stop a steady flow of them.
            if Instant::now() >= deadline {
                return Err(timed_out());
            }
            let next = tokio::time::timeout_at(deadline.min(entry_deadline), watch.next())
                .await
                .map_err(|_| timed_out())?;
            match next? {
                Some(KvChange::Entry(entry)) => {
                    latest.insert(entry.key.clone(), entry);
                    entry_deadline = Instant::now() + SNAPSHOT_ENTRY_TIMEOUT;
                }
                Some(KvChange::SnapshotRestarted) => latest.clear(),
                Some(KvChange::BucketReset { bucket }) => return Err(reset_unavailable(&bucket)),
                None => return Err(BusError::unavailable("register watch ended")),
            }
        }
        let mut changes: Vec<_> = latest.into_values().collect();
        changes.sort_unstable_by_key(|entry| entry.revision);

        let mut snapshot = Vec::new();
        let mut buffered = VecDeque::new();
        let mut revision = 0;
        for entry in changes {
            revision = revision.max(entry.revision);
            match entry.operation {
                Operation::Put => snapshot.push(RegisterEntry {
                    key: entry.key,
                    value: entry.value.to_vec(),
                    revision: Revision(entry.revision),
                }),
                Operation::Delete | Operation::Purge => {
                    buffered.push_back(RegisterUpdate::Delete(Tombstone {
                        key: entry.key,
                        revision: Revision(entry.revision),
                    }));
                }
            }
        }

        Ok(NatsRegisterWatch {
            deliveries: watch,
            first: Some(WatchEvent::Snapshot {
                entries: snapshot,
                revision: Revision(revision),
            }),
            buffered,
            has_snapshot: false,
        })
    }
}

impl NatsRegisterWatch {
    /// Reads the next snapshot, update or reset without ending the watch on
    /// reset. Resume reading on the same watch after clearing the old state.
    pub async fn next_change(&mut self) -> BusResult<NatsRegisterWatchChange> {
        if let Some(first) = self.first.take() {
            self.has_snapshot = true;
            return Ok(NatsRegisterWatchChange::Event(first));
        }
        if let Some(update) = self.buffered.pop_front() {
            return Ok(NatsRegisterWatchChange::Event(WatchEvent::Update(update)));
        }
        let entry = loop {
            match self.deliveries.next().await? {
                Some(KvChange::Entry(entry)) => break entry,
                // Only a watch that is still opening restarts its snapshot.
                Some(KvChange::SnapshotRestarted) => {}
                Some(KvChange::BucketReset { bucket }) => {
                    return Ok(NatsRegisterWatchChange::BucketReset { bucket });
                }
                None => return Err(BusError::unavailable("register watch ended")),
            }
        };
        let update = match entry.operation {
            Operation::Put => RegisterUpdate::Put(RegisterEntry {
                key: entry.key,
                value: entry.value.to_vec(),
                revision: Revision(entry.revision),
            }),
            Operation::Delete | Operation::Purge => RegisterUpdate::Delete(Tombstone {
                key: entry.key,
                revision: Revision(entry.revision),
            }),
        };
        Ok(NatsRegisterWatchChange::Event(WatchEvent::Update(update)))
    }
}

#[async_trait]
impl RegisterWatch for NatsRegisterWatch {
    async fn next(&mut self) -> BusResult<WatchEvent> {
        match self.next_change().await? {
            NatsRegisterWatchChange::Event(event) => Ok(event),
            NatsRegisterWatchChange::BucketReset { bucket } => Err(reset_unavailable(&bucket)),
        }
    }

    fn has_snapshot(&self) -> bool {
        self.has_snapshot
    }
}
