use std::{
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_nats::{ClientError, ConnectErrorKind, Event, ServerError};
use cortexkit_bus_nats::NatsConnectionEvent;
use tokio::{sync::watch, time::Instant};

use crate::ConnectionState;

const FIRST_REPORT: Duration = Duration::from_secs(60);
const REPORT_INTERVAL: Duration = Duration::from_secs(600);
/// The server's `-ERR` text when a connection's user JWT expires; async-nats
/// 0.50 has no variant for it, so it arrives as `ServerError::Other`.
const CREDENTIAL_EXPIRED: &str = "User Authentication Expired";
const PERMISSIONS_VIOLATION: &str = "Permissions Violation";

struct Outage {
    server: String,
    started: Instant,
    since_unix_ms: u64,
    next_report: Instant,
    failed_retries: u64,
    credential_reconnect: bool,
}

/// Shared by a managed connection and its replacements, since async-nats can
/// use up its reconnect budget before the first long-outage report is due.
pub(crate) struct OutageLog {
    outages: watch::Sender<Option<Outage>>,
    connection_state: watch::Sender<ConnectionState>,
}

impl OutageLog {
    pub(crate) fn new() -> Self {
        Self {
            outages: watch::Sender::new(None),
            connection_state: watch::Sender::new(ConnectionState::Connected),
        }
    }

    pub(crate) fn connection_state(&self) -> watch::Receiver<ConnectionState> {
        self.connection_state.subscribe()
    }

    fn publish_state(&self, next: ConnectionState) {
        self.connection_state.send_if_modified(|state| {
            if *state == next {
                return false;
            }
            *state = next;
            true
        });
    }

    fn publish_outage(&self, outage: &Outage) {
        self.publish_state(ConnectionState::Reconnecting {
            since_unix_ms: outage.since_unix_ms,
        });
    }

    fn disconnected(&self, server: &str, credential_reconnect: bool) {
        self.outages.send_if_modified(|state| {
            if state.is_some() {
                return false;
            }
            let now = Instant::now();
            if credential_reconnect {
                tracing::debug!("bus connection to {server} lost; reconnecting");
            } else {
                tracing::warn!("bus connection to {server} lost; reconnecting");
            }
            let outage = Outage {
                server: server.to_owned(),
                started: now,
                since_unix_ms: unix_ms(),
                next_report: now + FIRST_REPORT,
                failed_retries: 0,
                credential_reconnect,
            };
            // An expired JWT normally redials successfully with its renewed
            // credential. Publish this outage only once the redial fails.
            if !credential_reconnect {
                self.publish_outage(&outage);
            }
            *state = Some(outage);
            true
        });
    }

    /// Opens an outage for a client that has never connected, so the retries
    /// that follow are counted rather than each logged, the same as during a
    /// reconnect, and the first success logs one "restored" line. No
    /// `Disconnected` event opens one for it, because there was never a
    /// connection to lose. The failed attempt has already logged its own line,
    /// so this logs nothing.
    pub(crate) fn unreachable_at_start(&self, server: &str) {
        self.outages.send_if_modified(|state| {
            if state.is_some() {
                return false;
            }
            let now = Instant::now();
            let outage = Outage {
                server: server.to_owned(),
                started: now,
                since_unix_ms: unix_ms(),
                next_report: now + FIRST_REPORT,
                failed_retries: 0,
                credential_reconnect: false,
            };
            self.publish_outage(&outage);
            *state = Some(outage);
            true
        });
    }

    fn connected(&self, server: &str) {
        self.outages.send_if_modified(|state| {
            let Some(outage) = state.take() else {
                return false;
            };
            self.publish_state(ConnectionState::Connected);
            let elapsed = outage.started.elapsed();
            let outage_ms = elapsed.as_millis() as u64;
            if outage.credential_reconnect && elapsed < FIRST_REPORT {
                tracing::debug!(
                    outage_ms,
                    reported_failed_retries = outage.failed_retries,
                    "bus connection to {server} restored"
                );
            } else {
                tracing::info!(
                    outage_ms,
                    reported_failed_retries = outage.failed_retries,
                    "bus connection to {server} restored"
                );
            }
            true
        });
    }

    fn retry_failed(&self) -> bool {
        // A failed retry does not change the next report's deadline.
        let mut counted = false;
        self.outages.send_if_modified(|state| {
            if let Some(outage) = state {
                outage.failed_retries += 1;
                self.publish_outage(outage);
                counted = true;
            }
            false
        });
        counted
    }

    fn ended(&self, server: &str) {
        self.disconnected(server, false);
        if let Some(outage) = self.outages.borrow().as_ref() {
            self.publish_outage(outage);
        }
    }

    pub(crate) async fn report_long_outages(&self) {
        let mut outages = self.outages.subscribe();
        loop {
            let deadline = outages.borrow_and_update().as_ref().map(|s| s.next_report);
            if let Some(deadline) = deadline {
                tokio::select! {
                    biased;
                    _ = outages.changed() => continue,
                    () = tokio::time::sleep_until(deadline) => {}
                }
                self.outages.send_if_modified(|state| {
                    let now = Instant::now();
                    let Some(outage) = state.as_mut().filter(|s| s.next_report <= now) else {
                        return false;
                    };
                    tracing::error!(
                        outage_ms = (now - outage.started).as_millis() as u64,
                        reported_failed_retries = outage.failed_retries,
                        "bus connection to {} is still down; reconnecting",
                        outage.server
                    );
                    outage.next_report = now + REPORT_INTERVAL;
                    true
                });
            } else {
                let _ = outages.changed().await;
            }
        }
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Initial,
    Connected,
    Disconnected,
    Finished,
}

#[derive(Default)]
struct ObservationState {
    status: Status,
    ready: bool,
    credential_expired: bool,
}

#[derive(Default)]
pub(crate) struct ConnectionObservation(Mutex<ObservationState>);

impl ConnectionObservation {
    pub(crate) fn observe(
        &self,
        event: NatsConnectionEvent<'_>,
        log: &OutageLog,
        server: &str,
        stale: bool,
    ) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stale {
            return;
        }
        // async-nats queues the server error before the disconnect callback.
        // Only use the cause for the immediately following event on this connection.
        let credential_expired = std::mem::take(&mut state.credential_expired);
        match event {
            NatsConnectionEvent::ConnectFailed(error) => {
                let kind = error.kind();
                let in_outage = log.retry_failed();
                if !transient_kind(kind) || !in_outage {
                    tracing::error!(server, %kind, "bus connection attempt failed");
                }
            }
            NatsConnectionEvent::Event(event) => match event {
                Event::Disconnected if state.status != Status::Finished => {
                    state.status = Status::Disconnected;
                    log.disconnected(server, credential_expired);
                }
                Event::Connected if state.status != Status::Finished => {
                    if state.ready && state.status == Status::Disconnected {
                        log.connected(server);
                    }
                    state.status = Status::Connected;
                }
                Event::ServerError(ServerError::Other(reason))
                    if reason.eq_ignore_ascii_case(CREDENTIAL_EXPIRED) =>
                {
                    // ck-bus signs each user JWT for a short life and renews it
                    // before then, but NATS cannot re-authenticate a live
                    // connection: the server closes it when the JWT it connected
                    // with expires, and the client redials with the renewed one.
                    // That's expected and recovers on its own, so it logs at
                    // debug, where it doesn't bury real errors.
                    state.credential_expired =
                        matches!(state.status, Status::Initial | Status::Connected);
                    tracing::debug!(
                        server,
                        "bus connection credential expired; reconnecting with the renewed one"
                    );
                }
                Event::ServerError(ServerError::Other(reason))
                    if reason
                        .get(..PERMISSIONS_VIOLATION.len())
                        .is_some_and(|prefix| {
                            prefix.eq_ignore_ascii_case(PERMISSIONS_VIOLATION)
                        }) =>
                {
                    let subject = reason
                        .split_once('"')
                        .and_then(|(_, rest)| rest.split_once('"'))
                        .map(|(subject, _)| subject)
                        .filter(|subject| !subject.is_empty());
                    if let Some(subject) = subject {
                        tracing::warn!(server, subject, "bus permission refused");
                    } else {
                        tracing::warn!(server, reason, "bus permission refused");
                    }
                }
                Event::ServerError(error) => tracing::error!(server, %error, "bus server error"),
                Event::ClientError(error) => {
                    let folded = match error {
                        ClientError::Other(kind) => {
                            let in_outage = state.status != Status::Finished && log.retry_failed();
                            transient_retry(kind) && (in_outage || state.status == Status::Finished)
                        }
                        // The manager keeps reconnecting even after this handler gives up.
                        ClientError::MaxReconnects => {
                            state.status == Status::Finished || log.outages.borrow().is_some()
                        }
                        _ => false,
                    };
                    if !folded {
                        tracing::error!(server, %error, "bus client error");
                    }
                }
                Event::SlowConsumer(subscription) => {
                    tracing::warn!(server, subscription, "slow bus consumer")
                }
                Event::LameDuckMode => tracing::warn!(server, "bus server entered lame-duck mode"),
                Event::Closed if state.status != Status::Finished => {
                    state.status = Status::Disconnected;
                    log.ended(server);
                }
                Event::Connected | Event::Disconnected | Event::Closed | Event::Draining => {}
            },
            _ => {}
        }
    }

    pub(crate) fn ready(&self, log: &OutageLog, server: &str) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Initial Connected is sent for every dial, including replacements the
        // manager rejects. End the outage only when a replacement is ready.
        state.ready = true;
        if matches!(state.status, Status::Initial | Status::Connected) {
            log.connected(server);
        }
    }

    pub(crate) fn finish(&self, ended: Option<(&OutageLog, &str)>) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((log, server)) = ended {
            // A handler can exit before its queued Disconnected is delivered.
            log.ended(server);
        }
        state.status = Status::Finished;
    }

    pub(crate) fn retire(&self, log: &OutageLog, server: &str) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        log.disconnected(server, state.credential_expired);
        state.status = Status::Finished;
    }
}

fn transient_kind(kind: ConnectErrorKind) -> bool {
    matches!(kind, ConnectErrorKind::Io | ConnectErrorKind::TimedOut)
}

fn transient_retry(kind: &str) -> bool {
    // async-nats 0.50 puts only ConnectErrorKind's Display text in Other for
    // reconnect failures; unknown strings must stay visible.
    [ConnectErrorKind::Io, ConnectErrorKind::TimedOut]
        .iter()
        .any(|transient| *kind == transient.to_string())
}

#[cfg(test)]
mod tests;
