use std::{sync::Arc, time::Duration};

use async_nats::jetstream;
use cortexkit_bus_naming::federation::BoxId;
use subc_client_rs::SubcConsumer;
use tokio::sync::watch;

use crate::{
    binding::ConnectionBinding,
    credentials::{self, CredentialManager, HUB_DOMAIN},
    BucketWatch, BusClientOptions, ConnectionState, Error, HubRef, ManagedConnection, Result,
};

/// A module's separate federation-account connection to the hub.
///
/// Opening a [`crate::BusClient`] does not request a hub credential. Open a
/// `HubClient` only when the module needs the hub. Dropping it stops its
/// credential maintenance without affecting the box connection.
pub struct HubClient {
    managed: ManagedConnection,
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
            managed,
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
        let stopped = self.managed.changes.has_changed().is_err();
        self.manager
            .revision()
            .check_hub_connection(*self.managed.changes.borrow())?;
        if stopped {
            return Err(Error::Reply("hub credential maintenance stopped"));
        }
        Ok(self.managed.snapshot().client())
    }

    /// Returns a JetStream context on the current connection, in the `hub`
    /// domain. Like [`Self::client`], it must be reopened after replacement.
    /// Returns [`Error::HubUnavailable`] with the latest reason during recovery.
    pub fn jetstream(&self) -> Result<jetstream::Context> {
        Ok(jetstream::with_domain(self.client()?, HUB_DOMAIN))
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
        self.client()?;
        BucketWatch::open(
            ConnectionBinding::from_managed(&self.managed),
            bucket.to_owned(),
            Some(HUB_DOMAIN),
        )
        .await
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
