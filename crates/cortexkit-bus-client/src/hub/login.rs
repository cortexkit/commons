use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use cortexkit_bus_naming::federation::BoxId;
use subc_client_rs::SubcConsumer;
use tokio::{runtime::Handle, sync::watch, task::JoinHandle};

use crate::{
    credentials::{self, CredentialManager, REPLACED_CREDENTIAL},
    recover_hub_credential, renew_credentials, BusClientOptions, Error, HubRef, Result,
    INITIAL_CONNECTION_BACKOFF,
};

/// A module's hub login, without a NATS connection.
///
/// Keep the login and the Tokio runtime that opened it alive for credential
/// renewal, recovery, and authentication. The runtime driving the NATS
/// connection can end without stopping credential upkeep.
pub struct HubLogin {
    manager: Arc<CredentialManager>,
    runtime: Handle,
    box_id: Option<BoxId>,
    changes: watch::Receiver<u64>,
    upkeep: JoinHandle<()>,
}

/// The address, authentication, and permissions for dialing the hub.
#[non_exhaustive]
pub struct HubDial {
    /// The hub's NATS address.
    pub address: async_nats::ServerAddr,
    /// Authentication only; all other settings are async-nats defaults.
    /// Set [`Self::inbox_prefix`] on these options and prevent reconnection if
    /// a request must not outlive its original connection.
    pub options: async_nats::ConnectOptions,
    /// The inbox prefix the hub permits. Set it with
    /// [`async_nats::ConnectOptions::custom_inbox_prefix`] before connecting.
    pub inbox_prefix: String,
    /// When the server closes a connection authenticated with the current lease.
    /// Call [`HubLogin::dial`] again before or after this time. If the lease is
    /// renewed between this snapshot and authentication, the callback uses the
    /// newer JWT for the same key.
    pub expires_at: SystemTime,
    /// The hub named by the credential, if supplied.
    pub hub: Option<HubRef>,
}

impl HubLogin {
    /// Requests a hub credential over the module's existing daemon route, with
    /// the same issuance errors as [`crate::HubClient::connect`]. Does not contact NATS.
    ///
    /// Signing and background upkeep run on the Tokio runtime that calls `open`.
    pub async fn open(subc: Arc<SubcConsumer>, opts: BusClientOptions) -> Result<Self> {
        let runtime = Handle::current();
        let manager = credentials::module_manager(subc, &opts, true).await?;
        let mut revisions = manager.revisions();
        let box_id = manager.available_credential().await?.box_id();
        let (changes, receiver) = watch::channel(0u64);
        let kept = manager.clone();
        let upkeep = runtime.spawn(async move {
            tokio::select! {
                () = renew_credentials(&kept, SystemTime::now) => {}
                () = recover_login(&kept) => {}
                () = async {
                    while revisions.changed().await.is_ok() {
                        changes.send_modify(|number| *number += 1);
                    }
                } => {}
            }
        });
        Ok(Self {
            manager,
            runtime,
            box_id,
            changes: receiver,
            upkeep,
        })
    }

    /// Returns the canonical box id supplied by the hub credential.
    pub fn box_id(&self) -> Option<BoxId> {
        self.box_id.clone()
    }

    /// Checks the last known grant and hub availability without a network call.
    /// Returns [`Error::HubUnavailable`] or [`Error::HubNotGranted`] on a known
    /// refusal; success does not promise that NATS is reachable.
    pub fn check(&self) -> Result<()> {
        self.manager.revision().check_hub_availability()
    }

    /// Notifies when a credential is replaced, the hub changes, or the hub
    /// becomes unavailable or recovers. Read [`Self::check`] or [`Self::dial`]
    /// after a notification for the latest state. The watch closes when
    /// upkeep stops.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.clone()
    }

    /// Returns a snapshot for dialing, without a network request. Reports a
    /// known hub refusal like [`Self::check`]. If the signing key is replaced
    /// before authentication, async-nats returns an authentication error;
    /// call `dial` again for the new key.
    ///
    /// Set the returned inbox prefix and prevent reconnection if pending
    /// requests must not survive the connection. In async-nats,
    /// `max_reconnects(0)` does not disable reconnection.
    pub async fn dial(&self) -> Result<HubDial> {
        let credential = self.manager.available_credential().await?;
        let address = credential
            .server_url
            .parse()
            .map_err(|_| Error::Reply("invalid hub NATS address"))?;
        let expires_at = UNIX_EPOCH
            .checked_add(std::time::Duration::from_secs(credential.exp))
            .ok_or(Error::Reply("hub credential expiration out of range"))?;
        let manager = self.manager.clone();
        let runtime = self.runtime.clone();
        let public = credential.credential_public;
        let options = async_nats::ConnectOptions::with_auth_callback(move |nonce| {
            let manager = manager.clone();
            let public = public.clone();
            let runtime = runtime.clone();
            async move {
                // A signing call can open a daemon route and start its reader.
                // Neither may depend on the lifetime of the NATS runtime.
                let task = runtime.spawn(async move { manager.authenticate(&public, nonce).await });
                match task.await {
                    Ok(Ok(auth)) => Ok(auth),
                    Ok(Err(Error::Reply(REPLACED_CREDENTIAL))) => {
                        Err(async_nats::AuthError::new(REPLACED_CREDENTIAL))
                    }
                    Ok(Err(_)) => Err(async_nats::AuthError::new("hub authentication failed")),
                    Err(_) => Err(async_nats::AuthError::new("hub signing task stopped")),
                }
            }
        });
        Ok(HubDial {
            address,
            options,
            inbox_prefix: credential.inbox_prefix,
            expires_at,
            hub: credential.hub,
        })
    }
}

impl Drop for HubLogin {
    fn drop(&mut self) {
        self.upkeep.abort();
    }
}

async fn recover_login(manager: &CredentialManager) {
    let mut revisions = manager.revisions();
    let mut backoff = INITIAL_CONNECTION_BACKOFF;
    loop {
        let revision = revisions.borrow_and_update().clone();
        if revision.check_hub_grant().is_err() {
            return;
        }
        if revision.hub_unavailable().is_none() {
            backoff = INITIAL_CONNECTION_BACKOFF;
            if revisions.changed().await.is_err() {
                return;
            }
            continue;
        }
        let credential = manager.credential().await;
        if revisions.has_changed().unwrap_or(false) {
            continue;
        }
        if !recover_hub_credential(
            manager,
            &credential.credential_public,
            &mut revisions,
            &mut backoff,
        )
        .await
        {
            return;
        }
    }
}
