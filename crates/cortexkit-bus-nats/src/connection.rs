use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_nats::{
    Client, ClientError, ConnectError, ConnectOptions, Event, Subscriber, ToServerAddrs,
};
use async_trait::async_trait;
use cortexkit_bus_trait::{
    AsyncPermissionViolation, BusError, BusResult, PermissionViolationSource,
};
use tokio::sync::{broadcast, watch};

use crate::error::{
    map_connect_error, map_operation_error, permission_violation,
    wait_for_subscription_permission_violation,
};
use crate::{NatsRegister, NatsStream, NatsWorkQueue, INBOX_ROOT};

const EVENT_BUFFER: usize = 128;

#[derive(Debug, Clone)]
pub struct ConnectConfig {
    pub credential_public: String,
    pub request_timeout: Duration,
}

impl ConnectConfig {
    pub fn new(credential_public: impl Into<String>) -> BusResult<Self> {
        let credential_public = credential_public.into();
        validate_credential_public(&credential_public)?;
        Ok(Self {
            credential_public,
            request_timeout: Duration::from_secs(2),
        })
    }

    pub fn inbox_prefix(&self) -> String {
        format!("{INBOX_ROOT}.{}", self.credential_public)
    }
}

/// What [`NatsConnection::close`] observed before returning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseOutcome {
    /// The connection's handler has exited: closure was observed, or the
    /// command channel was already gone. This does not by itself confirm a
    /// graceful drain; a configured reconnect limit can also end a connection.
    /// The underlying NATS connection, shared by every clone and every handle
    /// built from it, accepts no new NATS operations. Local accessors and
    /// already-buffered register watch results may still succeed.
    Closed,
    /// Closure was not confirmed in time, usually because the connection is
    /// disconnected and reconnecting. A background task keeps trying to queue
    /// the drain, and the drain runs if the connection reconnects and resumes
    /// processing commands.
    Pending,
}

/// The current state of the underlying NATS connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NatsConnectionState {
    /// The client is connected to a NATS server.
    Connected,
    /// The client is disconnected and may reconnect automatically.
    Disconnected,
    /// The connection has ended and will not reconnect.
    Closed,
}

/// A diagnostic observed while establishing or using a NATS connection.
#[derive(Debug)]
#[non_exhaustive]
pub enum NatsConnectionEvent<'a> {
    /// An event from the underlying client's event callback.
    Event(&'a Event),
    /// The initial connection failed before the client could deliver events.
    ConnectFailed(&'a ConnectError),
}

type EventObserver = Arc<dyn Fn(NatsConnectionEvent<'_>) + Send + Sync>;

struct CloseStateOnDrop(watch::Sender<NatsConnectionState>);

impl Drop for CloseStateOnDrop {
    fn drop(&mut self) {
        self.0.send_if_modified(|state| {
            if *state == NatsConnectionState::Closed {
                return false;
            }
            *state = NatsConnectionState::Closed;
            true
        });
    }
}

#[derive(Clone)]
pub struct NatsConnection {
    client: Client,
    events: broadcast::Sender<Event>,
    connection_state: watch::Sender<NatsConnectionState>,
    request_timeout: Duration,
    inbox_prefix: String,
    forged_deliveries_dropped: Arc<AtomicU64>,
    /// The last revision that a register watch accepted. Only it tells a test
    /// that the watch has read an entry, and not just that one was sent.
    #[cfg(test)]
    pub(crate) accepted_revision: watch::Sender<u64>,
}

impl NatsConnection {
    pub async fn connect<A: ToServerAddrs>(
        addrs: A,
        options: ConnectOptions,
        config: ConnectConfig,
    ) -> BusResult<Self> {
        let inbox_prefix = config.inbox_prefix();
        Self::connect_inner(addrs, options, config, Some(inbox_prefix), None).await
    }

    /// Connects using a supplied prefix for request replies and pushed deliveries.
    ///
    /// The prefix must contain nonempty, dot-separated subject tokens, without
    /// wildcards or whitespace. The caller is responsible for obtaining a prefix
    /// that the server permits this credential to subscribe to.
    pub async fn connect_with_inbox_prefix<A: ToServerAddrs>(
        addrs: A,
        options: ConnectOptions,
        config: ConnectConfig,
        inbox_prefix: impl Into<String>,
    ) -> BusResult<Self> {
        let inbox_prefix = inbox_prefix.into();
        validate_inbox_prefix(&inbox_prefix)?;
        Self::connect_inner(addrs, options, config, Some(inbox_prefix), None).await
    }

    /// Connects with an observer installed before the first connection attempt.
    ///
    /// Pass `None` to use the credential-scoped inbox prefix, or supply a prefix
    /// as in [`Self::connect_with_inbox_prefix`]. The observer runs inline with
    /// event delivery (or before returning an initial connection error), so it
    /// should return promptly. State watchers and permission-violation readers
    /// continue to receive their usual updates.
    pub async fn connect_observed<A: ToServerAddrs>(
        addrs: A,
        options: ConnectOptions,
        config: ConnectConfig,
        inbox_prefix: Option<String>,
        observer: impl Fn(NatsConnectionEvent<'_>) + Send + Sync + 'static,
    ) -> BusResult<Self> {
        let inbox_prefix = inbox_prefix.unwrap_or_else(|| config.inbox_prefix());
        validate_inbox_prefix(&inbox_prefix)?;
        Self::connect_inner(
            addrs,
            options,
            config,
            Some(inbox_prefix),
            Some(Arc::new(observer)),
        )
        .await
    }

    async fn connect_inner<A: ToServerAddrs>(
        addrs: A,
        options: ConnectOptions,
        config: ConnectConfig,
        custom_inbox_prefix: Option<String>,
        observer: Option<EventObserver>,
    ) -> BusResult<Self> {
        validate_credential_public(&config.credential_public)?;
        let set_inbox_prefix = custom_inbox_prefix.is_some();
        let inbox_prefix = custom_inbox_prefix.unwrap_or_else(|| config.inbox_prefix());
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let event_sender = events.clone();
        let (connection_state, _) = watch::channel(NatsConnectionState::Connected);
        // async-nats drops its event callback after the handler exits and the
        // event queue drains. It doesn't emit Closed on reconnect exhaustion,
        // and the bounded queue can drop even the MaxReconnects event.
        let close_state = Arc::new(CloseStateOnDrop(connection_state.clone()));
        let event_observer = observer.clone();
        let options = options.event_callback(move |event| {
            let event_sender = event_sender.clone();
            let close_state = close_state.clone();
            let observer = event_observer.clone();
            async move {
                if let Some(observer) = observer {
                    observer(NatsConnectionEvent::Event(&event));
                }
                match &event {
                    Event::Connected => {
                        close_state.0.send_replace(NatsConnectionState::Connected);
                    }
                    Event::Disconnected => {
                        close_state
                            .0
                            .send_replace(NatsConnectionState::Disconnected);
                    }
                    Event::Closed | Event::ClientError(ClientError::MaxReconnects) => {
                        close_state.0.send_replace(NatsConnectionState::Closed);
                    }
                    _ => {}
                }
                let _ = event_sender.send(event);
            }
        });
        let options = if set_inbox_prefix {
            options.custom_inbox_prefix(&inbox_prefix)
        } else {
            options
        };
        let client = options.connect(addrs).await.map_err(|error| {
            if let Some(observer) = observer {
                observer(NatsConnectionEvent::ConnectFailed(&error));
            }
            map_connect_error(error)
        })?;
        Ok(Self {
            client,
            events,
            connection_state,
            request_timeout: config.request_timeout,
            inbox_prefix,
            forged_deliveries_dropped: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            accepted_revision: watch::channel(0).0,
        })
    }

    pub fn client(&self) -> Client {
        self.client.clone()
    }

    pub fn inbox_prefix(&self) -> &str {
        &self.inbox_prefix
    }

    /// Watches the latest state of the underlying NATS connection without polling.
    ///
    /// [`NatsConnectionState::Connected`] means the client is connected to a
    /// server and is the initial state after connecting. A lost connection sets
    /// [`NatsConnectionState::Disconnected`], followed by `Connected` when
    /// async-nats reconnects on its own. [`NatsConnectionState::Closed`] means
    /// the connection has ended, for example by draining or exhausting its
    /// configured reconnect attempts. It is final and will not reconnect.
    ///
    /// Slow readers retain the latest state, but may skip intermediate states.
    /// Await [`watch::Receiver::changed`] to observe updates, including while
    /// another operation is waiting for messages.
    pub fn connection_state(&self) -> watch::Receiver<NatsConnectionState> {
        self.connection_state.subscribe()
    }

    /// How many deliveries register watches, stream cursors and work queues
    /// on this connection have dropped because they did not match the bound
    /// JetStream consumer and subject filter.
    ///
    /// Drops are counted before decoding. The count is shared by every clone.
    pub fn forged_deliveries_dropped(&self) -> u64 {
        self.forged_deliveries_dropped.load(Ordering::Relaxed)
    }

    pub(crate) fn record_forged_delivery(&self) {
        self.forged_deliveries_dropped
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn permission_violations(&self) -> NatsPermissionViolations {
        NatsPermissionViolations {
            receiver: self.events.subscribe(),
        }
    }

    pub fn stream(&self, stream: impl Into<String>) -> NatsStream {
        NatsStream::new(self.clone(), stream.into(), self.request_timeout)
    }

    pub async fn register(&self, bucket: impl Into<String>) -> BusResult<NatsRegister> {
        NatsRegister::bind(self.clone(), bucket.into()).await
    }

    pub async fn work_queue(
        &self,
        stream: impl Into<String>,
        durable: impl Into<String>,
    ) -> BusResult<NatsWorkQueue> {
        NatsWorkQueue::bind(
            self.clone(),
            stream.into(),
            durable.into(),
            self.request_timeout,
        )
        .await
    }

    pub async fn subscribe(&self, subject: &str) -> BusResult<Subscriber> {
        let mut events = self.events.subscribe();
        let subscriber = self
            .client
            .subscribe(subject.to_owned())
            .await
            .map_err(|error| map_operation_error(subject, error, &mut events))?;
        // A flush that the client accepts in the moment in which it gives up the
        // connection is never answered.
        tokio::time::timeout(self.request_timeout, self.client.flush())
            .await
            .map_err(|_| {
                map_operation_error(subject, "the server didn't answer in time", &mut events)
            })?
            .map_err(|error| map_operation_error(subject, error, &mut events))?;
        // Read only this receiver's copy; other operations still observe their
        // own permission events through the connection's broadcast.
        if let Some(violation) = wait_for_subscription_permission_violation(
            &mut events,
            subject,
            Duration::from_millis(100),
        )
        .await
        {
            return Err(violation.as_denied());
        }
        Ok(subscriber)
    }

    /// Requests a connection-wide drain and waits for the connection to close.
    ///
    /// Draining unsubscribes every subscription, flushes queued messages and
    /// closes the connection without reconnecting. The underlying connection is
    /// shared by every clone of this one and every handle built from it.
    ///
    /// It waits for closure for `deadline`, then makes one final probe that can
    /// take up to another 50 ms, and returns [`CloseOutcome::Pending`] if
    /// closure is still unconfirmed.
    ///
    /// While async-nats is reconnecting it processes no client commands, so
    /// this call can't make a queued drain run sooner. With unlimited
    /// reconnects (the default), a client that can never reconnect keeps
    /// retrying for the life of its runtime; a configured reconnect limit ends
    /// it without draining. So a caller replacing a connection must keep the old
    /// one able to authenticate, through its configured auth options or auth
    /// callback, for the drain to complete after an outage. `close` doesn't
    /// refresh credentials.
    pub async fn close(&self, deadline: Duration) -> BusResult<CloseOutcome> {
        // Subscribe before requesting the drain to avoid a subscribe-after-
        // drain race. A `Closed` event emitted earlier, or dropped, is caught
        // by the enqueue checks instead.
        let mut events = self.events.subscribe();
        // Keep the drain's enqueue attempt alive after this call returns, even
        // while it waits for room in a full command queue.
        let client = self.client.clone();
        let mut queued = Some(tokio::spawn(async move { client.drain().await.is_ok() }));
        let closed = async {
            loop {
                tokio::select! {
                    result = async { queued.as_mut().expect("guarded by is_some").await }, if queued.is_some() => {
                        queued = None;
                        // Only a refused enqueue means the command channel is
                        // gone. A failed task proves nothing about the
                        // connection, so keep waiting for the event.
                        if let Ok(false) = result {
                            return true;
                        }
                    }
                    event = events.recv() => match event {
                        Ok(Event::Closed) => return true,
                        // A lagging receiver may have dropped `Closed`; the
                        // final probe covers that case.
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return false,
                    },
                }
            }
        };
        if let Ok(true) = tokio::time::timeout(deadline, closed).await {
            return Ok(CloseOutcome::Closed);
        }
        // Once the connection's handler has exited, a drain is refused at once
        // because its command channel is gone. A live connection accepts it,
        // which is harmless, or keeps it waiting behind a full queue.
        match tokio::time::timeout(Duration::from_millis(50), self.client.drain()).await {
            Ok(Err(_)) => Ok(CloseOutcome::Closed),
            _ => Ok(CloseOutcome::Pending),
        }
    }

    pub(crate) fn jetstream(&self) -> async_nats::jetstream::Context {
        async_nats::jetstream::new(self.client.clone())
    }

    #[cfg(test)]
    pub(crate) async fn request(
        &self,
        subject: &str,
        payload: bytes::Bytes,
    ) -> BusResult<async_nats::Message> {
        let mut events = self.events.subscribe();
        self.client
            .request(subject.to_owned(), payload)
            .await
            .map_err(|error| map_operation_error(subject, error, &mut events))
    }

    pub(crate) fn event_receiver(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    #[cfg(test)]
    pub(crate) async fn connect_with_library_default<A: ToServerAddrs>(
        addrs: A,
        options: ConnectOptions,
        config: ConnectConfig,
    ) -> BusResult<Self> {
        Self::connect_inner(addrs, options, config, None, None).await
    }
}

pub struct NatsPermissionViolations {
    receiver: broadcast::Receiver<Event>,
}

#[async_trait]
impl PermissionViolationSource for NatsPermissionViolations {
    async fn next_violation(&mut self) -> BusResult<Option<AsyncPermissionViolation>> {
        loop {
            match self.receiver.recv().await {
                Ok(event) => {
                    if let Some(violation) = permission_violation(&event) {
                        return Ok(Some(violation));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return Ok(None),
            }
        }
    }
}

fn validate_credential_public(value: &str) -> BusResult<()> {
    if value.is_empty()
        || value
            .bytes()
            .any(|byte| byte == b'.' || byte == b'*' || byte == b'>' || byte.is_ascii_whitespace())
    {
        return Err(BusError::denied(
            format!("{INBOX_ROOT}.{value}"),
            "credential public key is not a valid inbox subject token",
        ));
    }
    Ok(())
}

fn validate_inbox_prefix(value: &str) -> BusResult<()> {
    if value.split('.').any(str::is_empty)
        || value.chars().any(|character| {
            matches!(character, '*' | '>') || character.is_whitespace() || character.is_control()
        })
    {
        return Err(BusError::denied(
            value,
            "inbox prefix must contain nonempty subject tokens without wildcards or whitespace",
        ));
    }
    Ok(())
}
