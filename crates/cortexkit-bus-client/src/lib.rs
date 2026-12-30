#![doc = include_str!("../README.md")]

mod binding;
mod buckets;
mod credentials;
mod events;
mod hub;
mod live;
mod outage;

pub use buckets::{Bucket, BucketEntry, BucketItem, BucketWatch};
pub use credentials::HubRef;
pub use events::{
    EventDelivery, EventItem, EventReader, MalformedDelivery, MalformedReason, Pending,
};
pub use hub::{BucketPosition, BucketRead, CreateOutcome, HubBucket, HubClient, HubDial, HubLogin};
pub use live::LiveHints;

use std::{
    error::Error as _,
    io,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, RwLock,
    },
    time::{Duration, SystemTime},
};

use bytes::Bytes;
use cortexkit_bus_naming::{validate_token, AccountNames, TokenKind};
use cortexkit_bus_nats::{ConnectConfig, NatsConnection, NatsConnectionEvent};
use cortexkit_bus_trait::{BusError, ContentDigest, Headers, PublishReceipt, Stream};

/// The header carrying a body's SHA-256, spelled as the NATS codec writes it
/// for claim checks.
const CONTENT_DIGEST_HEADER: &str = "Ck-Content-Digest";
use subc_client_rs::SubcConsumer;
use tokio::sync::{oneshot, watch};

use credentials::{CredentialManager, REPLACED_CREDENTIAL};
use outage::{ConnectionObservation, OutageLog};

/// `EnvFilter` directives that replace async-nats connector diagnostics with
/// this client's outage and error logs. Other async-nats warnings and errors
/// remain enabled. See the crate's Logging section to restore connector details.
pub const ASYNC_NATS_LOG_DIRECTIVE: &str = "async_nats=warn,async_nats::connector=off";

/// Why a hub credential or connection is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HubUnavailableReason {
    /// This computer has no hub configured.
    NotSetUp,
    /// A configured hub cannot be reached or issue a credential right now.
    /// Also used when ck-bus does not supply a recognized reason.
    Unreachable,
    /// A hub move is in progress.
    Moving,
}

impl HubUnavailableReason {
    /// Returns the reason's wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotSetUp => "not_set_up",
            Self::Unreachable => "unreachable",
            Self::Moving => "moving",
        }
    }
}

/// Errors contain refusal codes, not credential JWTs or nonce signatures.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("ck-bus refused the request: {0}")]
    Refused(String),
    /// The hub is unavailable for the given reason. Retry initial connect when
    /// needed; an established hub client recovers in the background.
    #[error("ck-bus refused the hub credential: hub_unavailable")]
    HubUnavailable(HubUnavailableReason),
    /// This module is not allowed to use the hub. Do not retry.
    #[error("ck-bus refused the hub credential: hub_not_granted")]
    HubNotGranted,
    /// The daemon refused to open a route to ck-bus; the request was not sent.
    #[error("ck-bus route refused: {code} ({verdict})", verdict = match expected_back {
        Some(true) => "ck-bus is expected back after restart",
        Some(false) => "ck-bus requires operator action",
        None => "unknown whether ck-bus is expected back",
    })]
    RouteRefused {
        /// The daemon's refusal code.
        code: String,
        /// `Some(true)` means ck-bus is restarting and a later retry may work.
        /// `Some(false)` means ck-bus will not return without operator action;
        /// callers can watch the daemon's module catalog for ck-bus to become
        /// available instead of polling the route.
        /// `None` means the daemon gave no usable verdict.
        expected_back: Option<bool>,
    },
    #[error("ck-bus request failed: {0}")]
    Transport(String),
    #[error("invalid ck-bus reply: {0}")]
    Reply(&'static str),
    #[error(transparent)]
    Naming(#[from] cortexkit_bus_naming::NamingError),
    #[error(transparent)]
    Bus(#[from] cortexkit_bus_trait::BusError),
    #[error("NATS operation failed: {0}")]
    Nats(String),
    #[error("event body is {size} bytes; the maximum is 4096 bytes")]
    EventBodyTooLarge { size: usize },
    #[error("durable {durable} is not owned by module {module}")]
    DurableNotOwned { durable: String, module: String },
    #[error("module bucket {owner}.{bucket} is not declared")]
    BucketNotDeclared { owner: String, bucket: String },
    #[error("module {module} may not read bucket {bucket}")]
    BucketNotReadable { module: String, bucket: String },
    #[error("module {module} does not own bucket {bucket}")]
    BucketNotOwned { module: String, bucket: String },
    #[error("bucket value is {size} bytes; the maximum is {cap} bytes")]
    BucketValueTooLarge { size: usize, cap: u32 },
    /// A hub KV create refused to replace an existing value.
    #[error("bucket key already exists")]
    KeyExists,
    /// A hub KV update's expected revision did not match. Read the key to get
    /// its latest revision; the server does not return it as a structured field.
    #[error("bucket key has a different revision")]
    WrongLastRevision,
    /// The [`BucketPosition`] did not come from the bucket the hub serves now:
    /// the bucket was deleted, recreated or rolled back, or this computer's hub
    /// configuration changed. Nothing was written. Read the key again and
    /// decide again; the current value may be one the caller has never seen.
    #[error("bucket {bucket} is not the bucket this position was read from")]
    BucketReplaced { bucket: String },
    /// The hub bucket can't be told apart from another bucket with the same
    /// name, so no [`BucketPosition`] can name it. Nothing was written.
    #[error("bucket {bucket} cannot be identified: {reason}")]
    NoBucketIdentity {
        bucket: String,
        reason: &'static str,
    },
    /// A conditional write was handed to the connection, but no answer arrived.
    /// It may or may not have been stored, and the client did not repeat it.
    /// Read the key to find out.
    #[error("the outcome of writing key {key} in bucket {bucket} is unknown")]
    WriteOutcomeUnknown { bucket: String, key: String },
    #[error("bucket {bucket} has no watch consumer slots available")]
    WatchCapacity { bucket: String },
    /// The watch has switched to a replacement bucket. Clear the old entries
    /// and revisions, then read the new snapshot on the same watch.
    #[error("bucket {bucket} was reset")]
    BucketReset { bucket: String },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Options for one module's bus connection.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct BusClientOptions {
    module: String,
    pub request_timeout: Duration,
    /// Time allowed for the first NATS connection, including retries while
    /// the server is unreachable. Defaults to 60 seconds. Set to zero to
    /// disable startup backoff and use the normal per-attempt timeout.
    pub startup_grace: Duration,
}

impl BusClientOptions {
    pub fn new(module: impl Into<String>) -> Result<Self> {
        let module = module.into();
        validate_token(TokenKind::ModuleId, &module)?;
        Ok(Self {
            module,
            request_timeout: Duration::from_secs(5),
            startup_grace: Duration::from_secs(60),
        })
    }
}

/// A module's current connection and the task that maintains its credentials.
pub struct BusClient {
    managed: ManagedConnection,
    names: AccountNames,
    module: String,
}

/// The state of an established module bus connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// The bus is connected.
    Connected,
    /// The client is trying to restore the connection.
    Reconnecting {
        /// Milliseconds since the Unix epoch when this outage began.
        since_unix_ms: u64,
    },
}

struct ManagedConnection {
    installed: Arc<RwLock<InstalledConnection>>,
    changes: watch::Receiver<u64>,
    outages: Arc<OutageLog>,
    task: tokio::task::JoinHandle<()>,
    forged_deliveries_dropped: Arc<AtomicU64>,
}

#[derive(Clone)]
struct InstalledConnection {
    connection: NatsConnection,
    hub: Option<HubRef>,
    diagnostics: Arc<ConnectionDiagnostics>,
}

impl Drop for ManagedConnection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl BusClient {
    /// Issues a credential for the module identity that the subc daemon
    /// authenticates from the module's launch nonce.
    pub async fn connect(subc: Arc<SubcConsumer>, opts: BusClientOptions) -> Result<Self> {
        let manager = credentials::module_manager(subc, &opts, false).await?;
        Self::connect_manager(manager, opts).await
    }

    async fn connect_manager(
        manager: Arc<CredentialManager>,
        opts: BusClientOptions,
    ) -> Result<Self> {
        let initial = manager.credential().await;
        let names = AccountNames::derive(&initial.acct)?;
        let managed =
            ManagedConnection::connect(manager, opts.request_timeout, opts.startup_grace).await?;
        Ok(Self {
            managed,
            names,
            module: opts.module,
        })
    }
}

impl ManagedConnection {
    async fn connect(
        manager: Arc<CredentialManager>,
        timeout: Duration,
        startup_grace: Duration,
    ) -> Result<Self> {
        let outages = Arc::new(OutageLog::new());
        let mut revisions = manager.revisions();
        let mut last_error = None;
        let startup = async {
            let mut backoff = INITIAL_CONNECTION_BACKOFF;
            loop {
                let revision = revisions.borrow_and_update().clone();
                revision.check_hub_availability()?;
                let credential = manager.credential().await;
                match connect_current(manager.clone(), &credential, timeout, &outages).await {
                    Ok((connection, lifetime)) if !revisions.has_changed().unwrap_or(false) => {
                        lifetime.ready(&outages);
                        let recovered_at = revision.recovered_at();
                        let installed = InstalledConnection {
                            connection,
                            hub: revision.hub,
                            diagnostics: lifetime.diagnostics.clone(),
                        };
                        return Ok((installed, lifetime, recovered_at));
                    }
                    Ok((connection, mut lifetime)) => {
                        lifetime.retire(&connection).await;
                    }
                    Err(failure) => {
                        manager.revision().check_hub_availability()?;
                        let credential_changed = manager.credential().await.credential_public
                            != credential.credential_public;
                        if !credential_changed && (!failure.unreachable || startup_grace.is_zero())
                        {
                            return Err(failure.error);
                        }
                        last_error = Some(failure.error);
                        if failure.unreachable {
                            outages.unreachable_at_start(&credential.server_url);
                        }
                        if !credential_changed {
                            tokio::select! {
                                result = revisions.wait_for(|latest| latest.check_hub_availability().is_err()) => {
                                    // The manager owns the watch sender throughout startup.
                                    result.expect("manager owns revision sender").check_hub_availability()?;
                                }
                                () = wait_for_connection_retry(&mut backoff) => {}
                            }
                        }
                    }
                }
            }
        };
        let (installed, lifetime, recovered_at) = if startup_grace.is_zero() {
            startup.await?
        } else {
            match tokio::time::timeout(startup_grace, startup).await {
                Ok(result) => result?,
                Err(_) => {
                    manager.revision().check_hub_availability()?;
                    return Err(last_error.unwrap_or_else(|| {
                        BusError::unavailable(async_nats::ConnectErrorKind::TimedOut.to_string())
                            .into()
                    }));
                }
            }
        };
        let installed = Arc::new(RwLock::new(installed));
        let shared = installed.clone();
        let (changes, receiver) = watch::channel(recovered_at);
        let task_outages = outages.clone();
        let task = tokio::spawn(async move {
            // Renewal is a request to ck-bus that can wait or retry while
            // async-nats has already given up on the connection. Run both
            // side by side, so a lost connection is replaced at once and a
            // replacement never cancels a renewal that is still in flight.
            tokio::select! {
                () = renew_credentials(&manager, SystemTime::now) => {}
                () = replace_connections(&manager, &shared, &changes, revisions, lifetime, timeout, &task_outages) => {}
                () = task_outages.report_long_outages() => {}
            }
            if manager.revision().check_hub_grant().is_err() {
                let _ = snapshot(&shared).close(Duration::from_millis(50)).await;
            }
        });
        Ok(Self {
            installed,
            changes: receiver,
            outages,
            task,
            forged_deliveries_dropped: Arc::new(AtomicU64::new(0)),
        })
    }

    fn snapshot(&self) -> NatsConnection {
        snapshot(&self.installed)
    }

    fn hub(&self) -> Option<HubRef> {
        self.installed().hub
    }

    /// The connection and the hub it reaches, read together so that a
    /// replacement can't pair one connection with the other's hub.
    fn installed(&self) -> InstalledConnection {
        self.installed
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

fn snapshot(installed: &RwLock<InstalledConnection>) -> NatsConnection {
    installed
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .connection
        .clone()
}

async fn renew_credentials(manager: &CredentialManager, now: impl Fn() -> SystemTime) {
    const WALL_CLOCK_CHECK_INTERVAL: Duration = Duration::from_secs(30);

    let mut revisions = manager.revisions();
    let mut retry = None;
    loop {
        let revision = revisions.borrow_and_update().clone();
        if revision.check_hub_grant().is_err() {
            return;
        }
        if revision.hub_unavailable().is_some() {
            // Hub recovery is reissuing the credential. Do not keep
            // trying to renew the old lease while ck-bus cannot reach the hub.
            retry = None;
            if revisions.changed().await.is_err() {
                return;
            }
            continue;
        }
        let (exp, lease_revision) = manager.renewal_schedule().await;
        let retry_delay = retry.take().filter(|(lease, _)| *lease == lease_revision);
        let wait = async {
            if let Some((_, delay)) = retry_delay {
                tokio::time::sleep(delay).await;
                return;
            }
            // The JWT uses wall time, but the monotonic timer can stop during
            // suspend. Recheck wall time after every bounded sleep.
            loop {
                let remaining = credentials::renewal_delay(exp, now());
                if remaining.is_zero() {
                    break;
                }
                tokio::time::sleep(remaining.min(WALL_CLOCK_CHECK_INTERVAL)).await;
            }
        };
        tokio::select! {
            result = revisions.changed() => {
                if result.is_err() { return; }
                continue;
            }
            () = wait => {}
        }
        if let Err(error) = manager.renew_lease(lease_revision).await {
            if matches!(error, Error::HubUnavailable(_)) {
                continue;
            }
            if matches!(error, Error::HubNotGranted) {
                return;
            }
            if credentials::transient(&error)
                || matches!(error, Error::Transport(_) | Error::RouteRefused { .. })
            {
                retry = Some((lease_revision, Duration::from_secs(5)));
                continue;
            }
            // A terminal refusal (notably generation_not_live) must not cause
            // issuance under a dead generation.
            let refusal_code = match &error {
                Error::Refused(code) => code.as_str(),
                _ => "client_renewal_error",
            };
            tracing::warn!(
                refusal_code,
                "bus credential maintenance stopped; reconnect or report degraded"
            );
            return;
        }
    }
}

const INITIAL_CONNECTION_BACKOFF: Duration = Duration::from_millis(250);

async fn wait_for_connection_retry(backoff: &mut Duration) {
    tokio::time::sleep(*backoff).await;
    *backoff = (*backoff * 2).min(Duration::from_secs(30));
}

async fn recover_hub_credential(
    manager: &CredentialManager,
    public: &str,
    revisions: &mut watch::Receiver<credentials::CredentialRevision>,
    backoff: &mut Duration,
) -> bool {
    if manager.reissue(public).await.is_ok() {
        return true;
    }
    // Changes in the outage reason should not bypass the retry pause. A
    // denied grant, on the other hand, means there is nothing left to retry.
    tokio::select! {
        _ = revisions.wait_for(|latest| latest.check_hub_grant().is_err()) => false,
        () = wait_for_connection_retry(backoff) => true,
    }
}

async fn replace_connections(
    manager: &Arc<CredentialManager>,
    installed: &RwLock<InstalledConnection>,
    changes: &watch::Sender<u64>,
    mut revisions: watch::Receiver<credentials::CredentialRevision>,
    mut lifetime: ConnectionLifetime,
    timeout: Duration,
    outages: &Arc<OutageLog>,
) {
    loop {
        let credential_changed = tokio::select! {
            result = revisions.changed() => {
                if result.is_err() || manager.revision().check_hub_grant().is_err() { return; }
                true
            }
            _ = &mut lifetime.ended => {
                let diagnostics = &lifetime.diagnostics;
                diagnostics.observation.finish(Some((outages, &diagnostics.server_url)));
                false
            }
        };
        // Only a superseded connection gets the "errors are expected" line;
        // an exhausted reconnect budget does not end an ongoing outage.
        if credential_changed || lifetime.diagnostics.stale.load(Ordering::Relaxed) {
            lifetime.log_retirement();
        }
        if credential_changed {
            lifetime.retire_active(&snapshot(installed), outages).await;
        }

        let mut backoff = INITIAL_CONNECTION_BACKOFF;
        loop {
            let revision = revisions.borrow_and_update().clone();
            if revision.check_hub_grant().is_err() {
                return;
            }
            let credential = manager.credential().await;
            if revisions.has_changed().unwrap_or(false) {
                continue;
            }
            if revision.hub_unavailable().is_some() {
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
                continue;
            }
            if let Ok((replacement, mut replacement_lifetime)) =
                connect_current(manager.clone(), &credential, timeout, outages).await
            {
                if revisions.has_changed().unwrap_or(false) {
                    replacement_lifetime.retire(&replacement).await;
                    continue;
                }
                *installed
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = InstalledConnection {
                    connection: replacement,
                    hub: revision.hub,
                    diagnostics: replacement_lifetime.diagnostics.clone(),
                };
                replacement_lifetime.ready(outages);
                lifetime = replacement_lifetime;
                changes.send_replace(revision.number);
                break;
            }

            let recovering_hub = matches!(
                manager.revision().check_hub_connection(*changes.borrow()),
                Err(Error::HubUnavailable(_))
            );
            tokio::select! {
                // A new key normally wakes replacement immediately. During a
                // hub outage, do not reset backoff on failed authentication
                // with a newly issued key, or issue and connect can spin.
                result = revisions.wait_for(|latest| {
                    latest.check_hub_grant().is_err()
                        || (!recovering_hub && latest.number != revision.number)
                }) => {
                    if !matches!(result, Ok(latest) if latest.check_hub_grant().is_ok()) { return; }
                    backoff = INITIAL_CONNECTION_BACKOFF;
                }
                () = wait_for_connection_retry(&mut backoff) => {}
            }
        }
    }
}

impl BusClient {
    /// Returns a snapshot. A re-issue does not change an already held snapshot.
    pub fn connection(&self) -> NatsConnection {
        self.managed.snapshot()
    }

    /// Watches the current connection state, including reconnects that reuse
    /// the same credential. The outage timestamp stays fixed until recovery.
    pub fn connection_state(&self) -> watch::Receiver<ConnectionState> {
        self.managed.outages.connection_state()
    }

    /// Changes only after a replacement connection with its issued inbox prefix is ready.
    /// Reopen raw subscriptions and durable pulls when this receiver changes;
    /// [`EventReader`] handles its own rebinding automatically.
    ///
    /// If credential maintenance can no longer renew or re-issue, its task ends
    /// and drops the sender. The receiver's `changed()` then returns `Err` once
    /// any unseen change has been consumed. Reconnect with [`BusClient::connect`]
    /// or report the module as degraded when the change stream closes.
    pub fn connection_changes(&self) -> watch::Receiver<u64> {
        self.managed.changes.clone()
    }

    pub fn acct(&self) -> &str {
        self.names.account()
    }

    /// Returns the computer's box id as supplied by the bus module's account.
    ///
    /// Modules must never derive this id themselves. Returns `None` unless the
    /// account is `box_` followed by a canonical 32-character box id.
    pub fn box_id(&self) -> Option<cortexkit_bus_naming::federation::BoxId> {
        credentials::box_id(self.acct())
    }

    /// Returns the inbox prefix used by the current connection.
    ///
    /// A per-credential prefix changes after credential re-issue; a module's
    /// `ckdel` prefix stays stable. Use [`Self::connection_changes`] to observe
    /// replacements, or [`NatsConnection::inbox_prefix`] for a held snapshot.
    pub fn inbox_prefix(&self) -> String {
        self.connection().inbox_prefix().to_owned()
    }

    /// Counts deliveries that live hints, bucket watches and event readers
    /// discarded because their origin or subject could not be verified.
    pub fn forged_deliveries_dropped(&self) -> u64 {
        self.managed
            .forged_deliveries_dropped
            .load(Ordering::Relaxed)
    }

    /// Attaches to an existing EVENT durable owned by this module.
    ///
    /// ck-bus provisions durables; this method never creates or changes one.
    /// The name must follow bus-naming's `m_{module}[_suffix]` owner rule, and
    /// the durable must have at least one subject filter.
    /// The reader rebinds automatically after credential re-issue. Nothing is
    /// acknowledged automatically: commit your own transaction before `ack()`.
    pub async fn event_reader(&self, durable: &str) -> Result<EventReader> {
        EventReader::attach(self, durable).await
    }

    /// Opens a declared module bucket for its owner or a declared reader.
    /// Does not provision buckets or change their limits.
    pub fn bucket(&self, owner_module: &str, bucket: &str) -> Result<Bucket> {
        Bucket::attach(self, owner_module, bucket)
    }

    /// Stores an event using the fact's own id for JetStream deduplication.
    ///
    /// Event bodies carry ids, counters and enums, not large content. Bodies
    /// larger than 4 KiB are refused; retrieve large content through its owner's
    /// own call instead.
    /// A non-empty body is sent with its SHA-256 as `Ck-Content-Digest`, so a
    /// reader can check the bytes it received. An empty body is sent without one,
    /// because an empty payload with a digest is the claim-check shape.
    /// Inline bodies reach every reader whose durable matches the subject, with
    /// no per-reader visibility check; reserve them for pointers and facts every
    /// declared reader may see. Flow triggers must use [`Self::publish_claim_check`],
    /// the `cortexkit_bus_trait::Stream::publish` claim-check path (empty payload plus
    /// content digest), with the publisher serving the body under the reading
    /// flow's own scope to check which agent may see it. The flow engine refuses
    /// inline trigger bodies.
    pub async fn publish_event(
        &self,
        event: &str,
        version: u32,
        qualifier: Option<&str>,
        msg_id: &str,
        body: impl Into<Bytes>,
    ) -> Result<PublishReceipt> {
        let body = body.into();
        if body.len() > 4096 {
            return Err(Error::EventBodyTooLarge { size: body.len() });
        }
        let subject = self.event_subject(event, version, qualifier)?;
        let mut headers = async_nats::HeaderMap::new();
        headers.insert(async_nats::header::NATS_MESSAGE_ID, msg_id);
        if !body.is_empty() {
            headers.insert(
                CONTENT_DIGEST_HEADER,
                ContentDigest::of_bytes(&body).to_string().as_str(),
            );
        }
        let ack = async_nats::jetstream::new(self.connection().client())
            .publish_with_headers(subject, headers, body)
            .await
            .map_err(|error| Error::Nats(error.to_string()))?
            .await
            .map_err(|error| Error::Nats(error.to_string()))?;
        Ok(PublishReceipt::new(ack.sequence, ack.duplicate))
    }

    /// Publishes an empty-payload claim check carrying the body's content digest.
    /// Store the body before publishing and serve it through the publisher's own
    /// `events_get` query under the reading flow's scope. This is the event shape
    /// for triggering flows; inline bodies cannot be used as flow triggers.
    /// The NATS codec writes Nats-Msg-Id and Ck-Content-Digest and refuses caller
    /// headers spelling either reserved name, including case variants.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_claim_check(
        &self,
        event: &str,
        version: u32,
        qualifier: Option<&str>,
        msg_id: &str,
        digest: ContentDigest,
        headers: Headers,
    ) -> Result<PublishReceipt> {
        let subject = self.event_subject(event, version, qualifier)?;
        self.connection()
            .stream(&self.names.streams().event)
            .publish(&subject, msg_id, digest, headers)
            .await
            .map_err(Error::from)
    }

    fn event_subject(&self, event: &str, version: u32, qualifier: Option<&str>) -> Result<String> {
        Ok(match qualifier {
            Some(reader) => {
                self.names
                    .event_subject_with_reader(&self.module, event, version, reader)?
            }
            None => self.names.event_subject(&self.module, event, version)?,
        })
    }

    /// Publishes an ephemeral, versioned hint, not a stored fact.
    pub async fn live_hint(&self, kind: &str, version: u32, body: impl Into<Bytes>) -> Result<()> {
        let subject = self.names.live_subject(&self.module, kind, version)?;
        self.connection()
            .client()
            .publish(subject, body.into())
            .await
            .map_err(|error| Error::Nats(error.to_string()))
    }

    /// Subscribes to one exact live-hint subject and verifies every delivery's
    /// subject before yielding it, so a JetStream push cannot inject bucket data.
    pub async fn live_hints(&self, module: &str, name: &str, version: u32) -> Result<LiveHints> {
        LiveHints::attach(self, module, name, version).await
    }
}

/// How many reconnect attempts async-nats makes after a connection drops before
/// it gives up and ends the connection for good.
///
/// async-nats waits nothing before the first attempt, then 2 ms doubling up to
/// a 4 s cap, so twenty attempts span about 36 s for a current credential:
/// a ck-bus restart of about 30 s rides through on the same connection.
const MAX_RECONNECTS: usize = 20;

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

struct ConnectionDiagnostics {
    stale: AtomicBool,
    dial_unreachable: AtomicBool,
    /// Conditional writes that must reach the server over the TCP connection
    /// that is open now. See [`ConnectionPin`].
    pinned_writes: AtomicUsize,
    id: u64,
    server_url: String,
    observation: ConnectionObservation,
}

impl ConnectionDiagnostics {
    fn log_stale_auth_refusal(&self) {
        tracing::debug!(
            connection_id = self.id,
            server = %self.server_url,
            "retired bus connection refused authentication"
        );
    }
}

/// Keeps a conditional write on the TCP connection that checked its bucket.
///
/// async-nats keeps commands queued across a reconnect and sends them on the
/// new connection, which may lead to another server than the one that answered
/// the check. A queued publish can't be withdrawn, so while a pin exists the
/// client refuses to reconnect. The connection then ends, which discards its
/// queue, and maintenance opens a replacement.
struct ConnectionPin {
    diagnostics: Arc<ConnectionDiagnostics>,
    /// Set while a write may still be in the queue. Dropping the pin in that
    /// state, after a timeout or a cancelled call, leaves the count raised, so
    /// a later reconnect can't deliver the abandoned write either.
    unanswered: bool,
}

impl ConnectionPin {
    fn new(diagnostics: Arc<ConnectionDiagnostics>) -> Self {
        diagnostics.pinned_writes.fetch_add(1, Ordering::SeqCst);
        Self {
            diagnostics,
            unanswered: false,
        }
    }

    fn connection_replaced(&self) -> bool {
        self.diagnostics.stale.load(Ordering::SeqCst)
    }
}

impl Drop for ConnectionPin {
    fn drop(&mut self) {
        if !self.unanswered {
            self.diagnostics
                .pinned_writes
                .fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct ConnectionLifetime {
    diagnostics: Arc<ConnectionDiagnostics>,
    ended: oneshot::Receiver<()>,
}

impl ConnectionLifetime {
    fn ready(&self, outages: &OutageLog) {
        self.diagnostics
            .observation
            .ready(outages, &self.diagnostics.server_url);
    }

    fn log_retirement(&self) {
        tracing::info!(
            connection_id = self.diagnostics.id,
            server = %self.diagnostics.server_url,
            "retiring bus connection for replacement; brief async-nats reconnect and auth errors for it are expected"
        );
    }

    async fn retire(&mut self, connection: &NatsConnection) {
        self.diagnostics.stale.store(true, Ordering::Relaxed);
        self.diagnostics.observation.finish(None);
        self.close(connection).await;
    }

    async fn retire_active(&mut self, connection: &NatsConnection, outages: &OutageLog) {
        self.diagnostics.stale.store(true, Ordering::Relaxed);
        self.diagnostics
            .observation
            .retire(outages, &self.diagnostics.server_url);
        self.close(connection).await;
    }

    async fn close(&mut self, connection: &NatsConnection) {
        // A connected handler can drain; a reconnecting one can't read that
        // command. It skips further backoff now that its key can never sign.
        let closed = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = connection.close(Duration::from_millis(50)).await;
            let _ = (&mut self.ended).await;
        })
        .await;
        if closed.is_err() {
            tracing::debug!(
                connection_id = self.diagnostics.id,
                server = %self.diagnostics.server_url,
                "retired bus connection did not close in time; replacing it anyway"
            );
        }
    }
}

#[derive(Debug)]
struct DialFailure {
    error: Error,
    unreachable: bool,
}

fn server_unreachable(error: &async_nats::ConnectError) -> bool {
    match error.kind() {
        async_nats::ConnectErrorKind::TimedOut => true,
        // async-nats also uses Io for server error replies and invalid
        // handshakes. Only retry I/O errors that indicate a lost network path.
        async_nats::ConnectErrorKind::Io => error
            .source()
            .and_then(|source| source.downcast_ref::<io::Error>())
            .is_some_and(|source| {
                matches!(
                    source.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::NetworkUnreachable
                        | io::ErrorKind::HostUnreachable
                        | io::ErrorKind::TimedOut
                )
            }),
        _ => false,
    }
}

async fn connect_current(
    manager: Arc<CredentialManager>,
    credential: &credentials::Credential,
    timeout: Duration,
    outages: &Arc<OutageLog>,
) -> std::result::Result<(NatsConnection, ConnectionLifetime), DialFailure> {
    let public = credential.credential_public.clone();
    let diagnostics = Arc::new(ConnectionDiagnostics {
        stale: AtomicBool::new(false),
        dial_unreachable: AtomicBool::new(false),
        pinned_writes: AtomicUsize::new(0),
        id: NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed),
        server_url: credential.server_url.clone(),
        observation: ConnectionObservation::default(),
    });
    let auth_diagnostics = diagnostics.clone();
    let delay_diagnostics = diagnostics.clone();
    let (handler, ended) = oneshot::channel();
    let options = async_nats::ConnectOptions::with_auth_callback(move |nonce| {
        let manager = manager.clone();
        let public = public.clone();
        let diagnostics = auth_diagnostics.clone();
        async move {
            // The previous TCP connection is already gone when this runs, so
            // a pinned write would be sent on one that never checked its bucket.
            if diagnostics.pinned_writes.load(Ordering::SeqCst) > 0 {
                diagnostics.stale.store(true, Ordering::SeqCst);
            }
            if diagnostics.stale.load(Ordering::Relaxed) {
                diagnostics.log_stale_auth_refusal();
                return Err(async_nats::AuthError::new(Error::Reply(
                    REPLACED_CREDENTIAL,
                )));
            }
            // The spawned nonce-signing request future only needs to be Send;
            // async-nats also requires the callback future to be Sync.
            let signing_diagnostics = diagnostics.clone();
            let task = tokio::spawn(async move {
                let stale = &signing_diagnostics.stale;
                let auth = manager
                    .authenticate(&public, nonce)
                    .await
                    .inspect_err(|error| {
                        if matches!(error, Error::Reply(REPLACED_CREDENTIAL)) {
                            stale.store(true, Ordering::Relaxed);
                        }
                    })?;
                if stale.load(Ordering::Relaxed) {
                    return Err(Error::Reply(REPLACED_CREDENTIAL));
                }
                Ok(auth)
            });
            let result = task
                .await
                .map_err(async_nats::AuthError::new)
                .and_then(|result| result.map_err(async_nats::AuthError::new));
            if result.is_err() && diagnostics.stale.load(Ordering::Relaxed) {
                diagnostics.log_stale_auth_refusal();
            }
            result
        }
    })
    .reconnect_delay_callback(move |attempts| {
        // The handler owns this callback, so dropping it wakes the supervisor
        // even when async-nats exits without emitting Closed (MaxReconnects).
        let _handler = &handler;
        if delay_diagnostics.stale.load(Ordering::Relaxed) || attempts <= 1 {
            Duration::ZERO
        } else {
            // Match async-nats 0.50's default delay for a current credential.
            Duration::from_millis((1 << (attempts - 1).min(12)).min(4000))
        }
    })
    .connection_timeout(timeout)
    .request_timeout(Some(timeout))
    .max_reconnects(MAX_RECONNECTS);
    let mut config =
        ConnectConfig::new(&credential.credential_public).map_err(|error| DialFailure {
            error: error.into(),
            unreachable: false,
        })?;
    config.request_timeout = timeout;
    let inbox_prefix =
        (credential.inbox_prefix != config.inbox_prefix()).then(|| credential.inbox_prefix.clone());
    let observation = diagnostics.clone();
    let outages = Arc::downgrade(outages);
    let connection = NatsConnection::connect_observed(
        credential.server_url.as_str(),
        options,
        config,
        inbox_prefix,
        move |event| {
            if let NatsConnectionEvent::ConnectFailed(error) = &event {
                observation
                    .dial_unreachable
                    .store(server_unreachable(error), Ordering::Relaxed);
            }
            if let Some(outages) = outages.upgrade() {
                observation.observation.observe(
                    event,
                    &outages,
                    &observation.server_url,
                    observation.stale.load(Ordering::Relaxed),
                );
            }
        },
    )
    .await
    .map_err(|error| DialFailure {
        error: error.into(),
        unreachable: diagnostics.dial_unreachable.load(Ordering::Relaxed),
    })?;
    Ok((connection, ConnectionLifetime { diagnostics, ended }))
}

#[cfg(test)]
mod tests;
