//! Conditional writes that name the bucket their decision was based on.

use std::error::Error as _;

use async_nats::{
    header::{NATS_EXPECTED_LAST_SUBJECT_SEQUENCE, NATS_EXPECTED_STREAM},
    jetstream::{
        self,
        context::{GetStreamErrorKind, PublishError, PublishErrorKind},
        kv, stream, ErrorCode,
    },
    HeaderMap, HeaderValue,
};
use bytes::Bytes;
use cortexkit_bus_naming::federation::HUB_API_PREFIX;
use cortexkit_bus_nats::NatsConnection;
use cortexkit_bus_trait::BusError;

use super::{current_installed, hub_request, HubBucket};
use crate::{
    buckets::validate_key, credentials::HUB_DOMAIN, BucketEntry, ConnectionPin, Error, HubRef,
    InstalledConnection, Result,
};

/// Where a hub key was read or written: the hub, that particular creation of
/// the bucket, the key, and its revision there.
///
/// The hub is named by [`HubRef`] (the pin of the hub's certificate key, plus
/// this computer's hub configuration generation), and the bucket by the
/// creation time the hub reports for it. An absent key has a position too, so
/// "I read this key and it wasn't there" is tied to the bucket that was read.
///
/// Get one from [`HubBucket::read`] or from the previous conditional write. It
/// stays valid across reconnects, for as long as the hub serves that bucket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BucketPosition {
    bucket: BucketIdentity,
    key: String,
    /// The key's last revision, which is its delete marker's for a deleted key.
    /// Zero if the bucket holds nothing for the key.
    revision: u64,
    present: bool,
}

impl BucketPosition {
    /// The key this position belongs to.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The key's revision in its bucket, or zero if the key was never written.
    /// The number alone doesn't identify a value; compare positions instead.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether both positions come from the same creation of the same bucket on
    /// the same hub. A decision that rests on several keys, above all on absent
    /// ones, holds only if this is true for all of them.
    pub fn is_in_same_bucket(&self, other: &Self) -> bool {
        self.bucket == other.bucket
    }

    /// The same bucket and key at a revision the hub may never have reached.
    #[cfg(test)]
    pub(crate) fn at_revision(mut self, revision: u64) -> Self {
        self.revision = revision;
        self
    }
}

/// The result of [`HubBucket::read`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BucketRead {
    /// The latest value, or `None` for an absent or deleted key.
    pub entry: Option<BucketEntry>,
    /// Pass this to a conditional write that depends on `entry`.
    pub position: BucketPosition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BucketIdentity {
    hub: HubRef,
    name: String,
    /// Nanoseconds since the Unix epoch, as reported by the hub.
    created_at: i128,
}

impl HubBucket {
    /// Reads a key together with its [`BucketPosition`], including when the key
    /// is absent or deleted.
    ///
    /// Returns [`Error::NoBucketIdentity`] if the hub credential doesn't name
    /// the hub (an older ck-bus), or if the bucket mirrors another one, because
    /// writes then go to a bucket whose creation time this one doesn't show.
    /// A refusal for permission returns `Error::Bus(BusError::Denied)`; it isn't retryable as sent.
    pub async fn read(&self, key: &str) -> Result<BucketRead> {
        validate_key(key)?;
        let InstalledConnection {
            connection, hub, ..
        } = self.installed()?;
        let client = connection.client();
        let socket = || {
            let info = client.server_info();
            (info.server_id, info.client_id)
        };
        let before = socket();
        // The identity is read before the key. If the bucket is recreated in
        // between, the position names the old one and later writes refuse it.
        let store = self.store_on(connection.clone()).await?;
        let bucket = self.identity(hub, store.store.stream.cached_info())?;
        let entry = store.latest(key).await?;
        if socket() != before {
            return Err(
                BusError::unavailable("the hub connection was replaced during the read").into(),
            );
        }
        let revision = entry.as_ref().map_or(0, |entry| entry.revision);
        let entry = entry
            .filter(|entry| entry.operation == kv::Operation::Put)
            .map(|entry| BucketEntry {
                value: entry.value,
                revision,
            });
        Ok(BucketRead {
            position: BucketPosition {
                bucket,
                key: key.into(),
                revision,
                present: entry.is_some(),
            },
            entry,
        })
    }

    /// Writes `value` only if the key is still exactly as `position` saw it, in
    /// the same bucket on the same hub, and returns the key's new position.
    /// If the position is an absence, the key must still be absent.
    ///
    /// - [`Error::BucketReplaced`]: the position is from another bucket. Read
    ///   again and decide again.
    /// - [`Error::WrongLastRevision`]: the key changed in the same bucket.
    /// - [`Error::WriteOutcomeUnknown`]: no answer arrived, so the value may or
    ///   may not have been stored. The client never repeats the write.
    ///
    /// Any other error means that nothing was written. A refusal for permission
    /// returns `Error::Bus(BusError::Denied)`; it isn't retryable as sent.
    ///
    /// # What remains possible
    ///
    /// The bucket is checked immediately before the write, on the same
    /// connection. If that connection drops in between, the write is not sent on
    /// its replacement. The hub can't do both in one step, though: no NATS
    /// publish condition names a bucket's creation. The write carries the
    /// bucket's name (`Nats-Expected-Stream`) and the key's revision
    /// (`Nats-Expected-Last-Subject-Sequence`), which the hub checks as it
    /// stores the value. So the write can still land in another bucket if,
    /// within that one round trip, the bucket is deleted and recreated, or the
    /// local bus server is switched to another hub without dropping this
    /// connection, and the key there has the same revision or is absent too.
    /// The returned position names the bucket that was checked, so the next
    /// conditional write detects the change.
    ///
    /// A hub restored from a backup can keep its identity and the bucket's
    /// creation time. The bucket is refused while its last revision is below
    /// the position's, but not after new writes have passed that revision.
    pub async fn update_at(
        &self,
        position: &BucketPosition,
        value: impl Into<Bytes>,
    ) -> Result<BucketPosition> {
        let checked = self.check(position).await?;
        checked.write(Some(value.into())).await
    }

    /// Writes `value` only if `position` is an absence and the key is still
    /// absent in the same bucket. A position of an existing value returns
    /// [`Error::KeyExists`] without contacting the hub.
    ///
    /// If the key was written since, even if it was then deleted again, this
    /// returns [`Error::WrongLastRevision`]. See [`Self::update_at`] for the
    /// other errors and for what remains possible.
    pub async fn create_at(
        &self,
        position: &BucketPosition,
        value: impl Into<Bytes>,
    ) -> Result<BucketPosition> {
        if position.present {
            return Err(Error::KeyExists);
        }
        self.update_at(position, value).await
    }

    /// Stores a delete marker only if the key is still exactly as `position`
    /// saw it, and returns the position of the resulting absence.
    /// See [`Self::update_at`] for the errors and for what remains possible.
    pub async fn delete_at(&self, position: &BucketPosition) -> Result<BucketPosition> {
        self.check(position).await?.write(None).await
    }

    fn installed(&self) -> Result<InstalledConnection> {
        current_installed(self.managed()?.as_ref(), &self.manager)
    }

    fn identity(&self, hub: Option<HubRef>, info: &stream::Info) -> Result<BucketIdentity> {
        let unidentified = |reason| Error::NoBucketIdentity {
            bucket: self.name.clone(),
            reason,
        };
        if info.config.mirror.is_some() {
            return Err(unidentified("it mirrors another bucket"));
        }
        Ok(BucketIdentity {
            hub: hub.ok_or_else(|| unidentified("the hub credential does not name the hub"))?,
            name: self.name.clone(),
            created_at: info.created.unix_timestamp_nanos(),
        })
    }

    /// Confirms that the hub still serves the position's bucket. The result can
    /// write only on the connection that confirmed it.
    pub(crate) async fn check<'a>(
        &self,
        position: &'a BucketPosition,
    ) -> Result<CheckedBucket<'a>> {
        let InstalledConnection {
            connection,
            hub,
            diagnostics,
        } = self.installed()?;
        // Pin before asking, so the answer can't come from an earlier connection.
        let pin = ConnectionPin::new(diagnostics);
        let replaced = || Error::BucketReplaced {
            bucket: self.name.clone(),
        };
        if position.bucket.name != self.name
            || hub.as_ref().is_some_and(|hub| *hub != position.bucket.hub)
        {
            return Err(replaced());
        }
        let context = jetstream::with_domain(connection.client(), HUB_DOMAIN);
        let stream = format!("KV_{}", self.name);
        let subject = format!("{HUB_API_PREFIX}.STREAM.INFO.{stream}");
        let info = hub_request(&connection, &subject, async {
            context
                .get_stream(&stream)
                .await
                .map(|stream| stream.cached_info().clone())
                .map_err(|error| match error.kind() {
                    GetStreamErrorKind::JetStream(server)
                        if server.error_code() == ErrorCode::STREAM_NOT_FOUND =>
                    {
                        replaced()
                    }
                    _ => Error::Nats(error.to_string()),
                })
        })
        .await?;
        if self.identity(hub, &info)? != position.bucket
            || info.state.last_sequence < position.revision
        {
            return Err(replaced());
        }
        Ok(CheckedBucket {
            pin,
            connection,
            context,
            position,
        })
    }
}

/// A bucket that was just confirmed, tied to the connection that confirmed it.
pub(crate) struct CheckedBucket<'a> {
    pin: ConnectionPin,
    connection: NatsConnection,
    context: jetstream::Context,
    position: &'a BucketPosition,
}

impl CheckedBucket<'_> {
    /// Stores a value, or a delete marker for `None`, sending it at most once.
    pub(crate) async fn write(mut self, value: Option<Bytes>) -> Result<BucketPosition> {
        let BucketPosition {
            bucket,
            key,
            revision,
            ..
        } = self.position;
        if self.pin.connection_replaced() {
            return Err(BusError::unavailable(
                "the hub connection was replaced before the write was sent",
            )
            .into());
        }
        let present = value.is_some();
        let mut headers = HeaderMap::new();
        headers.insert(NATS_EXPECTED_STREAM, format!("KV_{}", bucket.name));
        headers.insert(
            NATS_EXPECTED_LAST_SUBJECT_SEQUENCE,
            HeaderValue::from(*revision),
        );
        if !present {
            headers.insert("KV-Operation", "DEL");
        }
        let subject = format!("{HUB_API_PREFIX}.$KV.{}.{key}", bucket.name);
        let (pin, context) = (&mut self.pin, &self.context);
        let stored = hub_request(&self.connection, &subject, async {
            pin.unanswered = true;
            let sent = context
                .publish_with_headers(subject.clone(), headers, value.unwrap_or_default())
                .await;
            let reply = match sent {
                Ok(reply) => reply,
                Err(error) => {
                    pin.unanswered = false;
                    return Err(Error::Nats(error.to_string()));
                }
            };
            let refusal = match reply.await {
                Ok(ack) => {
                    pin.unanswered = false;
                    return Ok(ack.sequence);
                }
                Err(error) => refusal(&error, &bucket.name),
            };
            pin.unanswered = refusal.is_none();
            Err(refusal.unwrap_or_else(|| Error::WriteOutcomeUnknown {
                bucket: bucket.name.clone(),
                key: key.clone(),
            }))
        })
        .await?;
        Ok(BucketPosition {
            revision: stored,
            present,
            ..self.position.clone()
        })
    }
}

/// The error for a write the hub answered with a refusal, or `None` if the
/// reply was lost or unreadable and the value may have been stored.
fn refusal(error: &PublishError, bucket: &str) -> Option<Error> {
    let code = error
        .source()
        .and_then(|source| source.downcast_ref::<jetstream::Error>())
        .map(jetstream::Error::error_code);
    match (error.kind(), code) {
        // A clustered hub uses the second code when another write to the key
        // is still being stored.
        (PublishErrorKind::WrongLastSequence, _)
        | (_, Some(ErrorCode::STREAM_WRONG_LAST_SEQUENCE_CONSTANT)) => {
            Some(Error::WrongLastRevision)
        }
        (_, Some(ErrorCode::STREAM_NOT_MATCH)) => Some(Error::BucketReplaced {
            bucket: bucket.into(),
        }),
        // Without a responder no stream received the write.
        (PublishErrorKind::StreamNotFound, _) | (_, Some(_)) => {
            Some(Error::Nats(error.to_string()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_write_replies_are_split_into_refusals_and_unknown_outcomes() {
        let answered = |code: u64| {
            let error: jetstream::Error =
                serde_json::from_value(serde_json::json!({"code": 400, "err_code": code})).unwrap();
            refusal(
                &PublishError::with_source(PublishErrorKind::Other, error),
                "fixture",
            )
        };
        assert!(matches!(answered(10164), Some(Error::WrongLastRevision)));
        assert!(matches!(
            answered(10060),
            Some(Error::BucketReplaced { bucket }) if bucket == "fixture"
        ));
        assert!(matches!(answered(10077), Some(Error::Nats(_))));

        let unreadable = serde_json::from_str::<jetstream::Error>("{").unwrap_err();
        for lost in [
            PublishError::new(PublishErrorKind::TimedOut),
            PublishError::new(PublishErrorKind::BrokenPipe),
            PublishError::with_source(PublishErrorKind::Other, unreadable),
        ] {
            assert!(refusal(&lost, "fixture").is_none(), "{lost}");
        }
    }
}
