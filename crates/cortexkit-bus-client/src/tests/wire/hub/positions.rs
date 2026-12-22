//! Conditional writes by position, against real nats-servers.

use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use async_nats::{
    connection::State,
    jetstream::{self, kv},
};
use cortexkit_bus_trait::BusError;
use serde_json::{json, Value};

use super::{connect_hub, hub_bucket_rig, HubBucketRig, HubIssuer, HUB_ID, TIMEOUT};
use crate::{tests::reconnect_live::Proxy, Error, HubBucket, HubClient, Result};

const BUCKET: &str = "hub-positions";
const KEY: &str = "record.id";

impl HubBucketRig {
    async fn create_bucket(&self) -> kv::Store {
        self.context
            .create_key_value(kv::Config {
                bucket: BUCKET.into(),
                history: 1,
                ..Default::default()
            })
            .await
            .unwrap()
    }

    async fn recreate_bucket(&self) -> kv::Store {
        self.context.delete_key_value(BUCKET).await.unwrap();
        self.create_bucket().await
    }

    /// Creates the bucket with `value` as the key's first revision.
    async fn seed(&self, value: &'static str) -> kv::Store {
        let store = self.create_bucket().await;
        assert_eq!(store.put(KEY, value.into()).await.unwrap(), 1);
        store
    }

    fn issuer(&self, url: &str, renewed_hub: Option<Value>) -> Arc<HubIssuer> {
        Arc::new(HubIssuer {
            url: url.into(),
            server_nonce: Some(""),
            fields: vec![("hub", json!({"id": HUB_ID, "generation": "1"}))],
            renew_fields: renewed_hub.into_iter().map(|hub| ("hub", hub)).collect(),
            ..Default::default()
        })
    }

    fn port(&self) -> u16 {
        self.issuer.url.rsplit_once(':').unwrap().1.parse().unwrap()
    }
}

/// Asserts the key's value and that nothing else was ever stored, so a refused
/// or repeated write shows up as an extra revision.
async fn assert_stored(store: &kv::Store, value: &'static str, revision: u64) {
    let entry = store.entry(KEY).await.unwrap().unwrap();
    assert_eq!(
        (entry.value.as_ref(), entry.revision),
        (value.as_bytes(), revision)
    );
    let mut stream = store.stream.clone();
    assert_eq!(stream.info().await.unwrap().state.last_sequence, revision);
}

fn assert_replaced<T: std::fmt::Debug>(result: Result<T>) {
    assert!(
        matches!(&result, Err(Error::BucketReplaced { bucket }) if bucket == BUCKET),
        "{result:?}"
    );
}

async fn assert_all_writes_replaced(bucket: &HubBucket, position: &crate::BucketPosition) {
    assert_replaced(bucket.update_at(position, "decision").await);
    assert_replaced(bucket.delete_at(position).await);
}

async fn replacement(hub: &HubClient, replace: impl std::future::Future<Output = ()>) {
    let mut changes = hub.connection_changes();
    // The receiver still reports an earlier replacement until it is read.
    changes.borrow_and_update();
    replace.await;
    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .expect("a replacement connection is installed")
        .unwrap();
}

#[tokio::test]
async fn hub_position_live_refuses_a_recreated_bucket_at_the_same_revision() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    rig.seed("read").await;
    let bucket = rig.hub.bucket(BUCKET);
    let read = bucket.read(KEY).await.unwrap();
    let entry = read.entry.unwrap();
    assert_eq!((entry.value.as_ref(), entry.revision), (&b"read"[..], 1));
    assert_eq!((read.position.key(), read.position.revision()), (KEY, 1));

    rig.context.delete_key_value(BUCKET).await.unwrap();
    assert_all_writes_replaced(&bucket, &read.position).await;
    let store = rig.seed("never read").await;
    assert_all_writes_replaced(&bucket, &read.position).await;
    assert_stored(&store, "never read", 1).await;

    let read = bucket.read(KEY).await.unwrap();
    bucket.update_at(&read.position, "decided").await.unwrap();
    assert_stored(&store, "decided", 2).await;
    // The older method compares only the number, as its documentation says.
    bucket.update(KEY, "by number", 2).await.unwrap();
    assert_stored(&store, "by number", 3).await;
}

#[tokio::test]
async fn hub_position_live_absence_belongs_to_the_bucket_that_was_read() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    rig.create_bucket().await;
    let bucket = rig.hub.bucket(BUCKET);
    let read = bucket.read(KEY).await.unwrap();
    assert_eq!((read.entry, read.position.revision()), (None, 0));

    let store = rig.recreate_bucket().await;
    assert_replaced(bucket.create_at(&read.position, "decision").await);
    assert_all_writes_replaced(&bucket, &read.position).await;
    assert_eq!(store.entry(KEY).await.unwrap(), None);

    let absent = bucket.read(KEY).await.unwrap().position;
    let created = bucket.create_at(&absent, "created").await.unwrap();
    assert_stored(&store, "created", 1).await;
    assert!(matches!(
        bucket.create_at(&created, "present").await,
        Err(Error::KeyExists)
    ));
    assert!(matches!(
        bucket.create_at(&absent, "written since").await,
        Err(Error::WrongLastRevision)
    ));

    // A deleted key is absent at its marker's revision, whether the position
    // comes from the delete or from reading the key afterwards.
    let deleted = bucket.delete_at(&created).await.unwrap();
    let read = bucket.read(KEY).await.unwrap();
    assert_eq!((read.entry, &read.position), (None, &deleted));
    assert!(matches!(
        bucket.create_at(&absent, "deleted since").await,
        Err(Error::WrongLastRevision)
    ));
    let restored = bucket.create_at(&deleted, "restored").await.unwrap();
    assert_eq!(restored, bucket.read(KEY).await.unwrap().position);
    assert_stored(&store, "restored", 3).await;
}

#[tokio::test]
async fn hub_position_live_refuses_a_bucket_that_is_behind_the_position() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    // A hub restored from a backup keeps the bucket's creation time but has
    // lost its newest revisions, so the position is ahead of the bucket.
    let store = rig.seed("restored").await;
    let bucket = rig.hub.bucket(BUCKET);
    let position = bucket.read(KEY).await.unwrap().position;
    assert_all_writes_replaced(&bucket, &position.clone().at_revision(2)).await;
    assert_stored(&store, "restored", 1).await;
    bucket.update_at(&position, "decided").await.unwrap();
}

#[tokio::test]
async fn hub_position_live_reports_an_ordinary_conflict_as_a_conflict() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let store = rig.seed("read").await;
    let bucket = rig.hub.bucket(BUCKET);
    let position = bucket.read(KEY).await.unwrap().position;
    store.put(KEY, "someone else's".into()).await.unwrap();
    assert!(matches!(
        bucket.update_at(&position, "stale").await,
        Err(Error::WrongLastRevision)
    ));
    assert!(matches!(
        bucket.delete_at(&position).await,
        Err(Error::WrongLastRevision)
    ));
    assert_stored(&store, "someone else's", 2).await;

    // The returned position is good for the next write without another read.
    let position = bucket.read(KEY).await.unwrap().position;
    let position = bucket.update_at(&position, "first").await.unwrap();
    let position = bucket.update_at(&position, "second").await.unwrap();
    assert_eq!(position.revision(), 4);
    assert_stored(&store, "second", 4).await;
}

#[tokio::test]
async fn hub_position_live_refuses_another_hub_after_the_connection_is_swapped() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let other = hub_bucket_rig().await.unwrap();
    let store = rig.seed("read").await;
    let other_store = other.seed("never read").await;
    let bucket = rig.hub.bucket(BUCKET);
    let position = bucket.read(KEY).await.unwrap().position;

    // A new connection to the same hub leaves the position valid.
    replacement(&rig.hub, async {
        rig.manager.reissue("UHUB0").await.unwrap();
    })
    .await;
    assert_eq!(bucket.read(KEY).await.unwrap().position, position);

    // Both hubs give the same name here, so the bucket's creation time decides.
    *rig.issuer.reissue_url.lock().unwrap() = Some(other.issuer.url.clone());
    replacement(&rig.hub, async {
        rig.manager.reissue("UHUB1").await.unwrap();
    })
    .await;
    assert_all_writes_replaced(&bucket, &position).await;
    assert_stored(&other_store, "never read", 1).await;
    assert_stored(&store, "read", 1).await;
}

#[tokio::test]
async fn hub_position_live_refuses_another_hub_identity_for_the_same_bucket() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let store = rig.seed("read").await;
    for (id, generation) in [("f".repeat(64), "1"), (HUB_ID.into(), "2")] {
        // The server and bucket stay the same, so only the hub's name differs.
        let issuer = rig.issuer(
            &rig.issuer.url,
            Some(json!({"id": id, "generation": generation})),
        );
        let (manager, hub) = connect_hub(issuer).await;
        let bucket = hub.bucket(BUCKET);
        let position = bucket.read(KEY).await.unwrap().position;
        replacement(&hub, async { manager.renew().await.unwrap() }).await;
        assert_all_writes_replaced(&bucket, &position).await;
    }
    assert_stored(&store, "read", 1).await;
}

#[tokio::test]
async fn hub_position_live_never_sends_a_checked_write_on_a_reconnected_socket() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let other = hub_bucket_rig().await.unwrap();
    let store = rig.seed("read").await;
    let other_store = other.seed("never read").await;
    let proxy = Proxy::start(rig.port()).await;
    let (_manager, hub) = connect_hub(rig.issuer(&proxy.url, None)).await;
    let bucket = hub.bucket(BUCKET);
    let position = bucket.read(KEY).await.unwrap().position;

    let checked = bucket.check(&position).await.unwrap();
    let client = hub.client().unwrap();
    proxy.upstream.store(other.port(), Ordering::SeqCst);
    let mut changes = hub.connection_changes();
    proxy.down();
    tokio::time::timeout(TIMEOUT, async {
        while client.connection_state() == State::Connected {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the client notices the outage");

    // The write is queued while the client has no connection. The address then
    // answers again, but leads to the other hub.
    let (result, ()) = tokio::join!(checked.write(Some("decision".into())), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        proxy.up();
    });
    assert!(
        matches!(&result, Err(Error::WriteOutcomeUnknown { bucket, key })
            if bucket == BUCKET && key == KEY),
        "{result:?}"
    );
    assert_stored(&other_store, "never read", 1).await;
    assert_stored(&store, "read", 1).await;

    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .expect("maintenance replaces the connection that refused to reconnect")
        .unwrap();
    assert_all_writes_replaced(&bucket, &position).await;
    let position = bucket.read(KEY).await.unwrap().position;
    bucket.update_at(&position, "decided").await.unwrap();
    assert_stored(&other_store, "decided", 2).await;
}

#[tokio::test]
async fn hub_position_live_does_not_send_a_checked_write_after_replacement() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let store = rig.seed("read").await;
    let bucket = rig.hub.bucket(BUCKET);
    let position = bucket.read(KEY).await.unwrap().position;
    let checked = bucket.check(&position).await.unwrap();
    replacement(&rig.hub, async {
        rig.manager.reissue("UHUB0").await.unwrap();
    })
    .await;
    let result = checked.write(Some("decision".into())).await;
    assert!(
        matches!(&result, Err(Error::Bus(BusError::Unavailable { .. }))),
        "{result:?}"
    );
    assert_stored(&store, "read", 1).await;
}

#[tokio::test]
async fn hub_position_live_reports_a_lost_reply_as_unknown_and_sends_once() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    // The server stores what this bucket receives but never acknowledges it.
    rig.context
        .create_stream(jetstream::stream::Config {
            name: format!("KV_{BUCKET}"),
            subjects: vec![format!("$KV.{BUCKET}.>")],
            max_messages_per_subject: 1,
            no_ack: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let store = rig.context.get_key_value(BUCKET).await.unwrap();
    let bucket = rig.hub.bucket(BUCKET);
    let absent = bucket.read(KEY).await.unwrap().position;
    let result = tokio::time::timeout(TIMEOUT * 2, bucket.create_at(&absent, "decision"))
        .await
        .expect("a lost reply is reported once the request times out");
    assert!(
        matches!(&result, Err(Error::WriteOutcomeUnknown { bucket, key })
            if bucket == BUCKET && key == KEY),
        "{result:?}"
    );
    assert_stored(&store, "decision", 1).await;
}

#[tokio::test]
async fn hub_position_live_refuses_buckets_it_cannot_identify() {
    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    rig.seed("read").await;
    rig.context
        .create_key_value(kv::Config {
            bucket: "hub-mirror".into(),
            mirror: Some(jetstream::stream::Source {
                name: format!("KV_{BUCKET}"),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let unnamed = Arc::new(HubIssuer {
        url: rig.issuer.url.clone(),
        server_nonce: Some(""),
        ..Default::default()
    });
    let (_manager, unnamed) = connect_hub(unnamed).await;
    for bucket in [rig.hub.bucket("hub-mirror"), unnamed.bucket(BUCKET)] {
        let result = bucket.read(KEY).await;
        assert!(
            matches!(&result, Err(Error::NoBucketIdentity { .. })),
            "{result:?}"
        );
    }
    let position = rig.hub.bucket(BUCKET).read(KEY).await.unwrap().position;
    assert!(matches!(
        unnamed
            .bucket(BUCKET)
            .update_at(&position, "decision")
            .await,
        Err(Error::NoBucketIdentity { .. })
    ));
}
