use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use async_nats::jetstream::{self, kv};
use bytes::Bytes;
use cortexkit_bus_naming::federation::BoxId;
use subc_client_rs::SubcConsumer;
use tokio::sync::watch;

use crate::{
    binding::ConnectionBinding,
    buckets::get_entry,
    credentials::{self, CredentialManager, HUB_DOMAIN},
    BucketEntry, BucketWatch, BusClientOptions, ConnectionState, Error, HubRef, ManagedConnection,
    Result,
};

/// A module's separate federation-account connection to the hub.
///
/// Opening a [`crate::BusClient`] does not request a hub credential. Open a
/// `HubClient` only when the module needs the hub. Dropping it stops its
/// credential maintenance without affecting the box connection.
pub struct HubClient {
    managed: Arc<ManagedConnection>,
    manager: Arc<CredentialManager>,
    box_id: Option<BoxId>,
}

impl HubClient {
    /// Requests a hub credential over the module's existing daemon route.
    ///
    /// An initial [`Error::HubUnavailable`] carries the reason and is not
    /// retried. Retry when the module next needs the hub; an established client
    /// recovers in the background. [`Error::HubNotGranted`] is terminal.
    pub async fn connect(subc: Arc<SubcConsumer>, opts: BusClientOptions) -> Result<Self> {
        let manager = credentials::module_manager(subc, &opts, true).await?;
        Self::connect_manager(manager, opts.request_timeout, opts.startup_grace).await
    }

    pub(crate) async fn connect_manager(
        manager: Arc<CredentialManager>,
        timeout: Duration,
        startup_grace: Duration,
    ) -> Result<Self> {
        let box_id = manager.credential().await.box_id();
        let managed = ManagedConnection::connect(manager.clone(), timeout, startup_grace).await?;
        Ok(Self {
            managed: Arc::new(managed),
            manager,
            box_id,
        })
    }

    /// Returns the computer's box id as supplied by the hub credential.
    ///
    /// Modules must never derive this id themselves. A valid hub credential
    /// always supplies a canonical box id, and renewal and reissue cannot
    /// change it.
    pub fn box_id(&self) -> Option<BoxId> {
        self.box_id.clone()
    }

    /// Returns the hub the current connection reaches, or `None` if the
    /// credential used for that connection did not name a hub.
    ///
    /// The hub reference changes only when a replacement connection is
    /// installed and [`Self::connection_changes`] notifies. Read it after
    /// connecting at startup and after each notification. If [`HubRef::id`]
    /// differs from the id you last seeded, re-send your module's share of the
    /// data to the new hub.
    pub fn hub(&self) -> Option<HubRef> {
        self.managed.hub()
    }

    /// Returns the current raw NATS client for core publishes. A held snapshot
    /// does not follow credential replacements; get a new one after a change.
    /// Returns [`Error::HubUnavailable`] with the latest reason until recovery
    /// installs a replacement.
    pub fn client(&self) -> Result<async_nats::Client> {
        current_client(&self.managed, &self.manager)
    }

    /// Returns a JetStream context on the current connection, in the `hub`
    /// domain. Like [`Self::client`], it must be reopened after replacement.
    /// Returns [`Error::HubUnavailable`] with the latest reason during recovery.
    pub fn jetstream(&self) -> Result<jetstream::Context> {
        Ok(jetstream::with_domain(self.client()?, HUB_DOMAIN))
    }

    /// Returns a handle to an existing named hub KV bucket, without a network request.
    /// Keep the hub client alive; each operation uses its current connection and grants.
    pub fn bucket(&self, name: &str) -> HubBucket {
        HubBucket {
            managed: Arc::downgrade(&self.managed),
            manager: self.manager.clone(),
            name: name.into(),
        }
    }

    /// Watches an existing named KV bucket in the `hub` JetStream domain.
    /// Delivers its current entries, then a [`crate::BucketItem::CaughtUp`]
    /// boundary and live changes. A replacement bucket yields
    /// [`Error::BucketReset`] before its new snapshot. The hub credential must
    /// allow stream info and consumer creation for this bucket. Keep the hub
    /// client alive for credential upkeep and automatic rebinding.
    /// Opening a watch returns [`Error::HubUnavailable`] with the latest reason
    /// during recovery; an already-open watch waits for a replacement connection
    /// if it loses its connection.
    pub async fn watch_bucket(&self, bucket: &str) -> Result<BucketWatch> {
        self.bucket(bucket).watch(None).await
    }

    /// Watches the current hub connection state, including reconnects that
    /// reuse the same credential. The outage timestamp stays fixed until recovery.
    pub fn connection_state(&self) -> watch::Receiver<ConnectionState> {
        self.managed.outages.connection_state()
    }

    /// Notifies after a replacement connection is ready, including after a
    /// renewal that names a different hub reference. The receiver closes
    /// when maintenance stops, including after [`Error::HubNotGranted`].
    /// During [`Error::HubUnavailable`] it stays open and notifies once the
    /// recovered connection is ready. Use [`Self::client`] for a fresh snapshot
    /// or to check the latest refusal and its reason.
    pub fn connection_changes(&self) -> watch::Receiver<u64> {
        self.managed.changes.clone()
    }
}

fn current_client(
    managed: &ManagedConnection,
    manager: &CredentialManager,
) -> Result<async_nats::Client> {
    let stopped = managed.changes.has_changed().is_err();
    manager
        .revision()
        .check_hub_connection(*managed.changes.borrow())?;
    if stopped {
        return Err(Error::Reply("hub credential maintenance stopped"));
    }
    Ok(managed.snapshot().client())
}

/// A named KV bucket in the hub JetStream domain.
/// Operations require a live [`HubClient`] and the corresponding hub grants.
#[derive(Clone)]
pub struct HubBucket {
    managed: Weak<ManagedConnection>,
    manager: Arc<CredentialManager>,
    name: String,
}

/// Outcome of an idempotent [`HubBucket::create_or_same`] operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CreateOutcome {
    /// A new entry was written at this revision.
    Created { revision: u64 },
    /// The entry already held exactly these bytes.
    AlreadyPresent { revision: u64 },
    /// The entry held different bytes and was not overwritten.
    Conflict { stored_revision: u64 },
}

impl HubBucket {
    fn managed(&self) -> Result<Arc<ManagedConnection>> {
        self.managed
            .upgrade()
            .ok_or(Error::Reply("hub credential maintenance stopped"))
    }

    async fn store(&self) -> Result<kv::Store> {
        let client = current_client(self.managed()?.as_ref(), &self.manager)?;
        jetstream::with_domain(client, HUB_DOMAIN)
            .get_key_value(&self.name)
            .await
            .map_err(|error| Error::Nats(error.to_string()))
    }

    /// Gets the latest value and its revision. Absent and deleted keys return `None`.
    pub async fn get(&self, key: &str) -> Result<Option<BucketEntry>> {
        get_entry(&self.store().await?, key).await
    }

    /// Writes only if the key is absent or deleted, returning the new revision.
    /// An existing value is not overwritten and returns [`Error::KeyExists`].
    pub async fn create(&self, key: &str, value: impl Into<Bytes>) -> Result<u64> {
        create_entry(&self.store().await?, key, value.into()).await
    }

    /// Writes only if the key's latest revision is `expected_revision`.
    /// Returns the new revision or [`Error::WrongLastRevision`]; it does not retry.
    pub async fn update(
        &self,
        key: &str,
        value: impl Into<Bytes>,
        expected_revision: u64,
    ) -> Result<u64> {
        self.store()
            .await?
            .update(key, value.into(), expected_revision)
            .await
            .map_err(|error| match error.kind() {
                kv::UpdateErrorKind::WrongLastRevision => Error::WrongLastRevision,
                _ => Error::Nats(error.to_string()),
            })
    }

    /// Writes unconditionally and returns the new revision.
    pub async fn put(&self, key: &str, value: impl Into<Bytes>) -> Result<u64> {
        self.store()
            .await?
            .put(key, value.into())
            .await
            .map_err(|error| Error::Nats(error.to_string()))
    }

    /// Watches all keys with `None`, or descendants of a dotted namespace with
    /// `Some(prefix)`. For example, `grant` and `grant.` both match `grant.id`,
    /// but not `grant` or `grants.id`.
    /// Delivers the matching snapshot, then [`crate::BucketItem::CaughtUp`] and
    /// live changes. On reconnect the watch resumes after the last delivered
    /// revision; a replacement bucket yields [`Error::BucketReset`].
    pub async fn watch(&self, prefix: Option<&str>) -> Result<BucketWatch> {
        let binding = {
            let managed = self.managed()?;
            current_client(&managed, &self.manager)?;
            ConnectionBinding::from_managed(&managed)
        };
        BucketWatch::open(binding, self.name.clone(), Some(HUB_DOMAIN), prefix).await
    }

    /// Creates an absent or deleted key. On [`Error::KeyExists`], compares the
    /// stored bytes without overwriting them. Returns `KeyExists` if the value
    /// disappears before it can be compared.
    pub async fn create_or_same(
        &self,
        key: &str,
        value: impl Into<Bytes>,
    ) -> Result<CreateOutcome> {
        let store = self.store().await?;
        let value = value.into();
        match create_entry(&store, key, value.clone()).await {
            Ok(revision) => Ok(CreateOutcome::Created { revision }),
            Err(Error::KeyExists) => {
                let entry = get_entry(&store, key).await?.ok_or(Error::KeyExists)?;
                Ok(if entry.value == value {
                    CreateOutcome::AlreadyPresent {
                        revision: entry.revision,
                    }
                } else {
                    CreateOutcome::Conflict {
                        stored_revision: entry.revision,
                    }
                })
            }
            Err(error) => Err(error),
        }
    }
}

async fn create_entry(store: &kv::Store, key: &str, value: Bytes) -> Result<u64> {
    // Revision zero means the key has never been written. NATS uses the same
    // wrong-last-sequence code (10071) for a failed create and a stale update.
    match store.update(key, value.clone(), 0).await {
        Ok(revision) => return Ok(revision),
        Err(error) if error.kind() == kv::UpdateErrorKind::WrongLastRevision => {}
        Err(error) => return Err(Error::Nats(error.to_string())),
    }
    let entry = store
        .entry(key)
        .await
        .map_err(|error| Error::Nats(error.to_string()))?
        .filter(|entry| {
            matches!(
                entry.operation,
                kv::Operation::Delete | kv::Operation::Purge
            )
        })
        .ok_or(Error::KeyExists)?;
    // Replace a delete marker only at its revision, so a concurrent write wins.
    store
        .update(key, value, entry.revision)
        .await
        .map_err(|error| match error.kind() {
            kv::UpdateErrorKind::WrongLastRevision => Error::KeyExists,
            _ => Error::Nats(error.to_string()),
        })
}
