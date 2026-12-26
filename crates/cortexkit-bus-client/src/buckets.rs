use std::{future::Future, time::Duration};

use async_nats::jetstream::{
    self,
    consumer::{push, AckPolicy, DeliverPolicy},
    context::GetStreamErrorKind,
    kv,
    stream::ConsumerErrorKind,
    ErrorCode,
};
use async_nats::{header::NATS_LAST_CONSUMER, StatusCode, Subscriber};
use bytes::Bytes;
use cortexkit_bus_naming::{ModuleBucket, MODULE_BUCKETS};
use cortexkit_bus_nats::NatsConnection;
use futures_util::StreamExt;

use crate::{binding::ConnectionBinding, hub::hub_request, BusClient, Error, Result};

pub(crate) const WATCH_IDLE_HEARTBEAT: Duration = Duration::from_secs(5);

/// A current value and its bucket-wide JetStream revision.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BucketEntry {
    pub value: Bytes,
    pub revision: u64,
}

/// A snapshot/live change, a snapshot boundary, or a bucket availability notice.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BucketItem {
    Put {
        key: String,
        revision: u64,
        value: Bytes,
    },
    Delete {
        key: String,
        revision: u64,
    },
    CaughtUp,
    /// An open watch found the bucket stream missing while rebinding.
    /// Only returned with [`BucketWatch::report_missing`], once per disappearance.
    /// Call [`BucketWatch::next`] again to wait for the bucket to return; a
    /// replacement stream still yields [`Error::BucketReset`] before its snapshot.
    Missing,
}

/// A declared module bucket. Keep its BusClient alive for credential upkeep.
#[derive(Clone)]
pub struct Bucket {
    binding: ConnectionBinding,
    name: String,
    declaration: &'static ModuleBucket,
    module: String,
}

impl Bucket {
    pub(crate) fn attach(client: &BusClient, owner: &str, bucket: &str) -> Result<Self> {
        let declaration = MODULE_BUCKETS
            .iter()
            .find(|entry| entry.owner == owner && entry.name == bucket)
            .ok_or_else(|| Error::BucketNotDeclared {
                owner: owner.into(),
                bucket: bucket.into(),
            })?;
        let name = client.names.module_bucket_name(owner, bucket)?;
        if client.module != declaration.owner
            && !declaration.readers.contains(&client.module.as_str())
        {
            return Err(Error::BucketNotReadable {
                module: client.module.clone(),
                bucket: name,
            });
        }
        Ok(Self {
            binding: ConnectionBinding::new(client),
            name,
            declaration,
            module: client.module.clone(),
        })
    }

    fn require_owner(&self) -> Result<()> {
        if self.module != self.declaration.owner {
            return Err(Error::BucketNotOwned {
                module: self.module.clone(),
                bucket: self.name.clone(),
            });
        }
        Ok(())
    }

    async fn store(&self) -> Result<kv::Store> {
        jetstream::new(self.binding.snapshot().client())
            .get_key_value(&self.name)
            .await
            .map_err(|error| Error::Nats(error.to_string()))
    }

    /// Gets the latest value; absent and deleted keys both return None.
    pub async fn get(&self, key: &str) -> Result<Option<BucketEntry>> {
        get_entry(&self.store().await?, key).await
    }

    /// Writes as the declared owner, refusing oversized values before any request.
    pub async fn put(&self, key: &str, value: impl Into<Bytes>) -> Result<u64> {
        self.require_owner()?;
        let value = value.into();
        if value.len() > self.declaration.max_value_bytes as usize {
            return Err(Error::BucketValueTooLarge {
                size: value.len(),
                cap: self.declaration.max_value_bytes,
            });
        }
        self.store()
            .await?
            .put(key, value)
            .await
            .map_err(|error| Error::Nats(error.to_string()))
    }

    /// Stores a retained delete marker and returns its publish acknowledgement's revision.
    pub async fn delete(&self, key: &str) -> Result<u64> {
        self.require_owner()?;
        validate_key(key)?;
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("KV-Operation", "DEL");
        // Store::delete discards the acknowledgement; publishing the same marker
        // directly preserves its revision without a racing read-back.
        let ack = jetstream::new(self.binding.snapshot().client())
            .publish_with_headers(format!("$KV.{}.{key}", self.name), headers, Bytes::new())
            .await
            .map_err(|error| Error::Nats(error.to_string()))?
            .await
            .map_err(|error| Error::Nats(error.to_string()))?;
        Ok(ack.sequence)
    }

    /// Delivers current entries, one CaughtUp marker (even when empty), then changes.
    /// Uses only unnamed ephemeral consumers; dropped watches release their slots
    /// after the server's 30-second inactivity threshold, not immediately.
    /// New watches fail immediately with WatchCapacity when all slots are full.
    /// An existing watch rebinding after credential reissue logs once and retries
    /// capacity with 1-to-5-second backoff for at most 60 seconds, then returns
    /// WatchCapacity if no slot became available. Terminal maintenance interrupts
    /// that wait with the same transport error as EventReader.
    ///
    /// After reconnecting to the same bucket, delivers each key whose latest
    /// retained revision is newer than the last delivered revision.
    /// Intermediate values overwritten while disconnected are not delivered;
    /// readers needing every change must use an event stream, not a bucket.
    /// Delete markers remain the key's latest entry and survive reconnects.
    /// Owners must use delete, never purge: removing a marker hides the deletion.
    /// If the bucket is replaced, see [`Error::BucketReset`].
    /// Keep the BusClient alive; terminal renewal ends next() with Error::Transport,
    /// just as EventReader does.
    pub async fn watch(&self) -> Result<BucketWatch> {
        BucketWatch::open(self.binding.clone(), self.name.clone(), None, None).await
    }
}

pub(crate) async fn get_entry(store: &kv::Store, key: &str) -> Result<Option<BucketEntry>> {
    Ok(store
        .entry(key)
        .await
        .map_err(|error| Error::Nats(error.to_string()))?
        .filter(|entry| entry.operation == kv::Operation::Put)
        .map(|entry| BucketEntry {
            value: entry.value,
            revision: entry.revision,
        }))
}

// Match async-nats KV's key grammar when publishing delete markers directly.
pub(crate) fn validate_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key.starts_with('.')
        || key.ends_with('.')
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-/_=.".contains(&byte))
    {
        return Err(Error::Nats("invalid KV key".into()));
    }
    Ok(())
}

fn watch_key<'a>(subject: &'a str, bucket: &str) -> Option<&'a str> {
    let key = subject.strip_prefix(&format!("$KV.{bucket}."))?;
    validate_key(key).ok()?;
    Some(key)
}

/// The delivery inbox of a watch's consumer, read directly.
///
/// The consumer doesn't use acknowledgements, so the server never repeats a
/// change that got lost on the way, for example while a computer's own message
/// bus reconnects to the hub. Every idle heartbeat names the consumer's last
/// delivery; async-nats's plain push reader skips that, so the loss would show
/// only with the next change, however late.
pub(crate) struct WatchSubscription {
    pub(crate) subscriber: Subscriber,
    context: jetstream::Context,
    client: async_nats::Client,
    stream: String,
    pub(crate) consumer: String,
    heartbeat_deadline: Option<tokio::time::Instant>,
}

enum WatchRead {
    Message(Box<jetstream::Message>),
    /// The consumer delivered something that never arrived.
    Lost,
    /// Two heartbeat intervals passed without a word from the consumer.
    Silent,
    Closed,
}

impl WatchSubscription {
    /// Returns the next data message. `last_sequence` is the consumer sequence
    /// of the last one that was accepted. Cancelling this loses no message.
    async fn read(&mut self, last_sequence: u64) -> WatchRead {
        loop {
            let deadline = *self
                .heartbeat_deadline
                .get_or_insert_with(|| tokio::time::Instant::now() + WATCH_IDLE_HEARTBEAT * 2);
            let message = tokio::select! {
                biased;
                message = self.subscriber.next() => message,
                () = tokio::time::sleep_until(deadline) => return WatchRead::Silent,
            };
            let Some(message) = message else {
                return WatchRead::Closed;
            };
            self.heartbeat_deadline = None;
            match message.status {
                None => {
                    return WatchRead::Message(Box::new(jetstream::Message {
                        message,
                        context: self.context.clone(),
                    }))
                }
                Some(StatusCode::IDLE_HEARTBEAT) => {
                    // A flow control request has the same status and waits for an empty reply.
                    if let Some(reply) = message.reply {
                        let client = self.client.clone();
                        tokio::spawn(async move { client.publish(reply, Bytes::new()).await.ok() });
                    }
                    let delivered = message
                        .headers
                        .as_ref()
                        .and_then(|headers| headers.get_last(NATS_LAST_CONSUMER));
                    if delivered.is_some_and(|sequence| {
                        sequence.as_str().parse() != Ok::<u64, _>(last_sequence)
                    }) {
                        return WatchRead::Lost;
                    }
                }
                Some(_) => {}
            }
        }
    }
}

struct BoundWatch {
    subscription: WatchSubscription,
    empty: bool,
    created_at: i128,
    reset: bool,
}

/// A revision-resuming snapshot and live watch. Cancellation of next() is safe.
/// Origin and subject checks run before sequence bookkeeping so forged pushes
/// cannot change the resume point or inject bucket changes.
pub struct BucketWatch {
    binding: ConnectionBinding,
    name: String,
    domain: Option<&'static str>,
    prefix: Option<String>,
    pub(crate) subscription: Option<WatchSubscription>,
    stream_created_at: Option<i128>,
    consumer_sequence: u64,
    revision: u64,
    caught_up: bool,
    marker_pending: bool,
    forged_warning_logged: bool,
    report_missing: bool,
    missing_retry: Option<(tokio::time::Instant, Duration)>,
}

impl BucketWatch {
    pub(crate) async fn open(
        binding: ConnectionBinding,
        name: String,
        domain: Option<&'static str>,
        prefix: Option<&str>,
    ) -> Result<Self> {
        let prefix = if let Some(prefix) = prefix {
            let prefix = prefix.strip_suffix('.').unwrap_or(prefix);
            validate_key(prefix)?;
            if prefix.contains("..") {
                return Err(Error::Nats("invalid KV watch prefix".into()));
            }
            Some(format!("{prefix}."))
        } else {
            None
        };
        let mut watch = Self {
            binding,
            name,
            domain,
            prefix,
            subscription: None,
            stream_created_at: None,
            consumer_sequence: 0,
            revision: 0,
            caught_up: false,
            marker_pending: false,
            forged_warning_logged: false,
            report_missing: false,
            missing_retry: None,
        };
        let _ = watch.bind().await?;
        Ok(watch)
    }

    /// Opt in to one [`BucketItem::Missing`] when a rebind first finds the
    /// bucket stream missing. By default an open watch waits without yielding
    /// an item, and opening a watch on a missing bucket still fails.
    ///
    /// After `Missing`, [`Self::next`] keeps retrying with backoff and can
    /// rebind sooner if the connection changes. A replacement stream still
    /// yields [`Error::BucketReset`], then its entries and [`BucketItem::CaughtUp`].
    /// Once the watch rebinds, a later disappearance can report `Missing` again.
    /// This also applies to watches opened through the hub.
    pub fn report_missing(mut self) -> Self {
        self.report_missing = true;
        self
    }

    async fn bind(&mut self) -> Result<Option<BucketItem>> {
        // Drop the old inbox before opening another consumer. Module grants do
        // not include consumer deletion; the server reaps inactive consumers.
        self.subscription = None;
        let name = self.name.as_str();
        let prefix = self.prefix.as_deref();
        let (domain, created_at, revision) = (self.domain, self.stream_created_at, self.revision);
        let opened = created_at.is_some();
        let bound = loop {
            if let Some((deadline, _)) = self.missing_retry {
                tokio::select! {
                    biased;
                    changed = self.binding.changed() => { changed?; }
                    () = tokio::time::sleep_until(deadline) => {}
                }
            }
            let bound = bind_watch(&mut self.binding, name, opened, |connection| {
                open_bucket_subscription(connection, name, domain, prefix, created_at, revision)
            })
            .await?;
            if let Some(bound) = bound {
                break bound;
            }
            let first_missing = self.missing_retry.is_none();
            let delay = if let Some((_, delay)) = self.missing_retry {
                (delay * 2).min(Duration::from_secs(5))
            } else {
                tracing::warn!(
                    bucket = name,
                    "bucket watch bucket is missing; waiting for it to return"
                );
                Duration::from_secs(1)
            };
            self.missing_retry = Some((tokio::time::Instant::now() + delay, delay));
            // Return the notice in the same poll that starts the backoff so
            // cancellation cannot consume the transition without delivering it.
            if first_missing && self.report_missing {
                return Ok(Some(BucketItem::Missing));
            }
        };
        self.missing_retry = None;
        self.stream_created_at = Some(bound.created_at);
        self.subscription = Some(bound.subscription);
        self.consumer_sequence = 0;
        if bound.reset {
            self.revision = 0;
            self.caught_up = false;
        }
        self.marker_pending = !self.caught_up && bound.empty;
        if bound.reset {
            return Err(Error::BucketReset {
                bucket: name.into(),
            });
        }
        Ok(None)
    }

    /// Returns one change, snapshot boundary, or opt-in [`BucketItem::Missing`]
    /// notice, never acknowledging writes.
    /// On [`Error::BucketReset`], clear the old state and call `next` again.
    /// Current entries from the replacement bucket come before a fresh
    /// [`BucketItem::CaughtUp`], even when the new bucket is empty.
    /// If the connection closes during a hub outage, an open watch waits for
    /// the replacement connection instead of returning [`Error::HubUnavailable`]
    /// with the outage reason.
    /// A hub permission refusal returns `Error::Bus(BusError::Denied)` and requires a grant change to retry.
    pub async fn next(&mut self) -> Result<BucketItem> {
        loop {
            if self.binding.has_changed() || self.subscription.is_none() {
                if let Some(item) = self.bind().await? {
                    return Ok(item);
                }
            }
            tokio::select! {
                biased;
                changed = self.binding.changed() => { changed?; self.subscription = None; }
                () = std::future::ready(()), if self.marker_pending => {
                    self.marker_pending = false;
                    self.caught_up = true;
                    return Ok(BucketItem::CaughtUp);
                }
                read = self.subscription.as_mut().expect("bound watch").read(self.consumer_sequence) => {
                    let message = match read {
                        WatchRead::Message(message) => message,
                        // Rebind on the same connection; the stream info tells us
                        // whether the last verified revision is still usable.
                        WatchRead::Silent => {
                            self.subscription = None;
                            continue;
                        }
                        WatchRead::Lost => {
                            tracing::warn!(
                                bucket = self.name,
                                revision = self.revision,
                                "bucket watch lost a delivery; reading again after its last revision"
                            );
                            self.subscription = None;
                            continue;
                        }
                        WatchRead::Closed => {
                            // A connection that closed for good ends the watch;
                            // resume on its replacement after the last revision.
                            self.binding.recover(Error::Nats("bucket watch closed".into())).await?;
                            self.subscription = None;
                            continue;
                        }
                    };
                    let verified = message.info().ok().and_then(|info| {
                        let key = watch_key(message.subject.as_str(), &self.name)?;
                        if self.prefix.as_ref().is_some_and(|prefix| !key.starts_with(prefix)) {
                            return None;
                        }
                        let subscription = self.subscription.as_ref().expect("bound watch");
                        if info.stream != subscription.stream || info.consumer != subscription.consumer {
                            return None;
                        }
                        Some((info, key.to_owned()))
                    });
                    let Some((info, key)) = verified else {
                        self.binding.drop_forged(
                            &mut self.forged_warning_logged,
                            &format!("$KV.{}.{prefix}<valid-key>", self.name, prefix = self.prefix.as_deref().unwrap_or("")),
                            message.subject.as_str(),
                        );
                        continue;
                    };
                    if info.consumer_sequence != self.consumer_sequence + 1 {
                        self.subscription = None;
                        continue;
                    }
                    self.consumer_sequence = info.consumer_sequence;
                    if !self.caught_up && info.pending == 0 { self.marker_pending = true; }
                    if !advance_revision(&mut self.revision, info.stream_sequence) { continue; }
                    let revision = info.stream_sequence;
                    let deleted = message.headers.as_ref().and_then(|headers| headers.get("KV-Operation"))
                        .is_some_and(|operation| matches!(operation.as_str(), "DEL" | "PURGE"));
                    return Ok(if deleted { BucketItem::Delete { key, revision } } else {
                        BucketItem::Put { key, revision, value: message.payload.clone() }
                    });
                }
            }
        }
    }
}

async fn open_bucket_subscription(
    connection: NatsConnection,
    name: &str,
    domain: Option<&str>,
    prefix: Option<&str>,
    previous_created_at: Option<i128>,
    revision: u64,
) -> Result<Option<BoundWatch>> {
    let client = connection.client();
    let context = match domain {
        Some(domain) => jetstream::with_domain(client.clone(), domain),
        None => jetstream::new(client.clone()),
    };
    let stream_name = format!("KV_{name}");
    let request = async {
        match context.get_stream(&stream_name).await {
            Ok(stream) => Ok(Some(stream)),
            Err(error)
                if previous_created_at.is_some()
                    && matches!(error.kind(), GetStreamErrorKind::JetStream(server)
                    if server.error_code() == ErrorCode::STREAM_NOT_FOUND) =>
            {
                Ok(None)
            }
            Err(error) => Err(Error::Nats(error.to_string())),
        }
    };
    let stream = if let Some(domain) = domain {
        let subject = format!("$JS.{domain}.API.STREAM.INFO.{stream_name}");
        hub_request(&connection, &subject, request).await?
    } else {
        request.await?
    };
    let Some(stream) = stream else {
        return Ok(None);
    };
    let info = stream.cached_info();
    let created_at = info.created.unix_timestamp_nanos();
    let reset = previous_created_at.is_some_and(|previous| previous != created_at)
        || info.state.last_sequence < revision;
    // Subscribe first, so that no delivery can come before there is a reader.
    let deliver_subject = client.new_inbox();
    let subscriber = client
        .subscribe(deliver_subject.clone())
        .await
        .map_err(|error| Error::Nats(error.to_string()))?;
    let request = async {
        context
            .create_consumer_on_stream(
                push::Config {
                    deliver_subject,
                    filter_subject: format!("$KV.{name}.{}>", prefix.unwrap_or("")),
                    deliver_policy: if reset || revision == 0 {
                        DeliverPolicy::LastPerSubject
                    } else {
                        DeliverPolicy::ByStartSequence {
                            start_sequence: revision + 1,
                        }
                    },
                    ack_policy: AckPolicy::None,
                    max_deliver: 1,
                    max_ack_pending: 0,
                    flow_control: true,
                    idle_heartbeat: WATCH_IDLE_HEARTBEAT,
                    inactive_threshold: Duration::from_secs(30),
                    num_replicas: 1,
                    memory_storage: true,
                    ..Default::default()
                },
                &stream_name,
            )
            .await
            .map_err(|error| consumer_error(name, error))
    };
    let consumer = if let Some(domain) = domain {
        let subject = format!("$JS.{domain}.API.CONSUMER.CREATE.{stream_name}");
        hub_request(&connection, &subject, request).await?
    } else {
        request.await?
    };
    let info = consumer.cached_info();
    Ok(Some(BoundWatch {
        // The server can start delivering before it answers. An entry it has
        // already sent is no longer pending there, but nobody has read it here.
        empty: info.num_pending == 0 && info.delivered.consumer_sequence == 0,
        created_at,
        reset,
        subscription: WatchSubscription {
            stream: info.stream_name.clone(),
            consumer: info.name.clone(),
            subscriber,
            context,
            client,
            heartbeat_deadline: None,
        },
    }))
}

pub(crate) async fn bind_watch<T, F, Fut>(
    binding: &mut ConnectionBinding,
    bucket: &str,
    retry_capacity: bool,
    mut open: F,
) -> Result<T>
where
    F: FnMut(NatsConnection) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut deadline = None;
    let mut delay = Duration::from_secs(1);
    loop {
        let attempt = binding.bind(&mut open);
        let result = if let Some(deadline) = deadline {
            tokio::time::timeout_at(deadline, attempt)
                .await
                .unwrap_or_else(|_| {
                    Err(Error::WatchCapacity {
                        bucket: bucket.into(),
                    })
                })
        } else {
            attempt.await
        };
        match result {
            Err(Error::WatchCapacity { .. }) if retry_capacity => {
                let deadline = *deadline.get_or_insert_with(|| {
                    #[cfg(test)]
                    {
                        binding.bucket_watch_capacity_warnings += 1;
                    }
                    tracing::warn!(
                        bucket,
                        "waiting for bucket watch consumer capacity during rebind"
                    );
                    tokio::time::Instant::now() + Duration::from_secs(60)
                });
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(Error::WatchCapacity {
                        bucket: bucket.into(),
                    });
                }
                tokio::select! {
                    biased;
                    changed = binding.changed() => { changed?; }
                    () = tokio::time::sleep(delay.min(remaining)) => {}
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            result => return result,
        }
    }
}

fn advance_revision(last: &mut u64, revision: u64) -> bool {
    if revision <= *last {
        return false;
    }
    *last = revision;
    true
}

fn consumer_error(bucket: &str, error: jetstream::stream::ConsumerError) -> Error {
    if matches!(error.kind(), ConsumerErrorKind::JetStream(ref server)
        if server.error_code() == jetstream::ErrorCode::MAXIMUM_CONSUMERS_LIMIT)
    {
        Error::WatchCapacity {
            bucket: bucket.into(),
        }
    } else {
        Error::Nats(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bucket_revision_deduplication() {
        let mut last = 12;
        assert!(!super::advance_revision(&mut last, 12));
        assert!(!super::advance_revision(&mut last, 11));
        assert_eq!(last, 12);
        assert!(super::advance_revision(&mut last, 15));
        assert_eq!(last, 15);
    }
}
