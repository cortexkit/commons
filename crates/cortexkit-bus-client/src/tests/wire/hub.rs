mod login;
mod positions;

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use async_nats::jetstream::{self, kv};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use subc_protocol::ErrorBody;
use tokio::sync::Notify;

use super::{FakeSubc, Server};
use crate::{
    credentials::{cached_manager, module_refusal, CredentialManager, CredentialTransport},
    BusClient, BusClientOptions, ConnectionState, Error, HubClient, HubRef, HubUnavailableReason,
    Result,
};

const BOX: &str = "0123456789abcdef0123456789abcdef";
const MODULE: &str = "test_module";
const PREFIX: &str = "ckdel.0123456789abcdef0123456789abcdef.test_module";
const TIMEOUT: Duration = Duration::from_secs(5);
const HUB_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Default)]
struct HubIssuer {
    url: String,
    reissue_url: Mutex<Option<String>>,
    calls: Mutex<Vec<(String, Value)>>,
    issued: Mutex<usize>,
    fields: Vec<(&'static str, Value)>,
    issue_refusal: Option<ErrorBody>,
    reissue_refusal: Mutex<Option<ErrorBody>>,
    reissue_fields: Vec<(&'static str, Value)>,
    renew_refusal: Option<&'static str>,
    sign_refusal: Mutex<Option<&'static str>>,
    renew_fields: Vec<(&'static str, Value)>,
    renew_now: bool,
    server_nonce: Option<&'static str>,
    signing_gate: SigningGate,
}

#[derive(Default)]
struct SigningGate {
    hold_next_sign: AtomicBool,
    started: Notify,
    release: Notify,
}

fn hub_unavailable(detail: Option<Value>) -> ErrorBody {
    ErrorBody {
        code: "hub_unavailable".into(),
        message: "hub is unavailable".into(),
        detail,
    }
}

#[async_trait]
impl CredentialTransport for HubIssuer {
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        // The key can be replaced while a signature is held back below.
        let issued_at_call = *self.issued.lock().unwrap();
        let gate = &self.signing_gate;
        if method == "ckbus.nonce_sign" && gate.hold_next_sign.swap(false, Ordering::Relaxed) {
            gate.started.notify_one();
            gate.release.notified().await;
        }
        let mut calls = self.calls.lock().unwrap();
        let mut issued_count = self.issued.lock().unwrap();
        let issued = *issued_count;
        calls.push((method.to_owned(), params.clone()));
        let exp = super::super::expiry();
        match method {
            "ckbus.hub_credential" => {
                assert_eq!(params, json!({}));
                let refusal = if issued == 0 {
                    self.issue_refusal.clone()
                } else {
                    self.reissue_refusal.lock().unwrap().clone()
                };
                if let Some(body) = refusal {
                    return Err(module_refusal(body.code, body.detail.as_ref()));
                }
                let reissue_url = self.reissue_url.lock().unwrap();
                let url = if issued == 0 {
                    &self.url
                } else {
                    reissue_url.as_ref().unwrap_or(&self.url)
                };
                let mut reply = json!({
                    "jwt": format!("hub-jwt-{issued}"), "credential_public": format!("UHUB{issued}"),
                    "exp": if issued == 0 && self.renew_now { exp - 780 } else { exp }, "acct": format!("fed_{BOX}"),
                    "domain": "hub", "box_id": BOX, "inbox_prefix": PREFIX, "server_url": url,
                });
                for (name, value) in &self.fields {
                    reply[*name] = value.clone();
                }
                if issued > 0 {
                    for (name, value) in &self.reissue_fields {
                        reply[*name] = value.clone();
                    }
                }
                *issued_count += 1;
                Ok(reply)
            }
            "ckbus.hub_credential_renew" => {
                assert_eq!(
                    params,
                    json!({"credential_public": format!("UHUB{}", issued - 1)})
                );
                if let Some(code) = self.renew_refusal {
                    return Err(module_refusal(code.to_owned(), None));
                }
                let mut reply = json!({"jwt": "hub-renewed-jwt", "exp": exp, "credential_public": params["credential_public"]});
                for (name, value) in &self.renew_fields {
                    reply[*name] = value.clone();
                }
                Ok(reply)
            }
            "ckbus.nonce_sign" => {
                assert_eq!(
                    params,
                    json!({"credential_public": format!("UHUB{}", issued_at_call - 1),
                        "nonce_b64": STANDARD.encode(self.server_nonce.unwrap_or("server-nonce"))})
                );
                if let Some(code) = self.sign_refusal.lock().unwrap().take() {
                    return Err(module_refusal(code.to_owned(), None));
                }
                Ok(json!({"signature_b64": STANDARD.encode([42; 64])}))
            }
            _ => panic!("unexpected method {method}"),
        }
    }
}

async fn wait_for_refused_reissues(
    issuer: &HubIssuer,
    changes: &tokio::sync::watch::Receiver<u64>,
    retries: usize,
) {
    tokio::time::timeout(TIMEOUT, async {
        loop {
            let reissues = issuer
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "ckbus.hub_credential")
                .skip(1)
                .count();
            if reissues >= retries {
                break;
            }
            assert!(
                changes.has_changed().is_ok(),
                "maintenance stopped during a transient hub outage"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("maintenance retries the refused hub credential");
}

struct HubBucketRig {
    _broker: Broker,
    _directory: tempfile::TempDir,
    admin: async_nats::Client,
    context: jetstream::Context,
    hub: HubClient,
    manager: Arc<CredentialManager>,
    issuer: Arc<HubIssuer>,
}

struct Broker(std::process::Child);

impl Drop for Broker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn connect_hub(issuer: Arc<HubIssuer>) -> (Arc<CredentialManager>, HubClient) {
    let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
    let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
        .await
        .unwrap();
    (manager, hub)
}

async fn hub_bucket_rig() -> Option<HubBucketRig> {
    hub_bucket_rig_with_denies(&[]).await
}

async fn hub_bucket_rig_with_denies(denies: &[&str]) -> Option<HubBucketRig> {
    use std::process::{Command, Stdio};

    let Some(binary) = std::env::var_os("CK_NATS_SERVER_BIN") else {
        assert_ne!(
            std::env::var("CK_REQUIRE_NATS_SERVER").as_deref(),
            Ok("1"),
            "NATS binary required"
        );
        eprintln!("nats-server-absent: hub bucket live test skipped");
        return None;
    };
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("hub.conf");
    // The mock issuer supplies no real credentials. Assign their connection a
    // test user with the requested denies; keep the admin connection unrestricted.
    std::fs::write(
        &config,
        format!(
            "listen: \"127.0.0.1:-1\"\nports_file_dir: {}\njetstream {{ domain: hub, store_dir: {} }}\n\
             no_auth_user: module\nauthorization {{ users: [\n\
               {{ user: admin, password: fixture }},\n\
               {{ user: module, permissions: {{ publish: {{ deny: {} }} }} }}\n\
             ] }}\n",
            json!(directory.path()),
            json!(directory.path().join("store")),
            json!(denies),
        ),
    )
    .unwrap();
    let mut broker = Broker(
        Command::new(binary)
            .arg("-c")
            .arg(config)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let url = tokio::time::timeout(TIMEOUT, async {
        let suffix = format!("_{}.ports", broker.0.id());
        loop {
            for entry in std::fs::read_dir(directory.path()).unwrap() {
                let entry = entry.unwrap();
                if entry.file_name().to_string_lossy().ends_with(&suffix) {
                    if let Ok(ports) =
                        serde_json::from_slice::<Value>(&std::fs::read(entry.path()).unwrap())
                    {
                        return ports["nats"][0].as_str().unwrap().to_owned();
                    }
                }
            }
            assert!(
                broker.0.try_wait().unwrap().is_none(),
                "hub broker exited before listening"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("hub broker did not listen");
    let issuer = Arc::new(HubIssuer {
        url: url.clone(),
        server_nonce: Some(""),
        fields: vec![("hub", json!({"id": HUB_ID, "generation": "1"}))],
        ..Default::default()
    });
    let (manager, hub) = connect_hub(issuer.clone()).await;
    let admin =
        async_nats::ConnectOptions::with_user_and_password("admin".into(), "fixture".into())
            .connect(url)
            .await
            .unwrap();
    let context = jetstream::with_domain(admin.clone(), "hub");
    Some(HubBucketRig {
        _broker: broker,
        _directory: directory,
        admin,
        context,
        hub,
        manager,
        issuer,
    })
}

/// The server may send the snapshot before it answers the request for the consumer, and that
/// answer then says that nothing is pending any more.
#[tokio::test]
async fn a_bucket_watch_reads_an_entry_that_was_sent_before_its_consumer_was_confirmed() {
    let server = Server::start().await;
    let manager = CredentialManager::start(FakeSubc::new(&server.url))
        .await
        .unwrap();
    let module = BusClient::connect_manager(manager, BusClientOptions::new("occipital").unwrap())
        .await
        .unwrap();
    let (_, hub) = connect_hub(Arc::new(HubIssuer {
        url: server.url.clone(),
        ..Default::default()
    }))
    .await;
    for mut watch in [
        module
            .bucket("aft", "views")
            .unwrap()
            .watch()
            .await
            .unwrap(),
        hub.watch_bucket("hub-fixture").await.unwrap(),
    ] {
        let mut items = Vec::new();
        for _ in 0..2 {
            let item = tokio::time::timeout(TIMEOUT, watch.next()).await.unwrap();
            items.push(item.unwrap());
        }
        assert_eq!(
            items,
            [
                crate::BucketItem::Put {
                    key: "only".into(),
                    revision: 1,
                    value: "value".into(),
                },
                crate::BucketItem::CaughtUp,
            ]
        );
    }
}

/// A delivery can get lost while a computer's own bus reconnects to the hub, and
/// its consumer lives on. Nobody writes to the bucket again here, so only the
/// consumer's heartbeat can tell the watch.
#[tokio::test]
async fn hub_bucket_watch_live_recovers_a_lost_delivery_without_another_write() {
    use futures_util::StreamExt;

    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let bucket = rig
        .context
        .create_key_value(kv::Config {
            bucket: "hub-fixture".into(),
            history: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    bucket.put("role", "first".into()).await.unwrap();
    let mut watch = rig.hub.watch_bucket("hub-fixture").await.unwrap();
    assert!(matches!(
        watch.next().await.unwrap(),
        crate::BucketItem::Put { revision: 1, .. }
    ));
    assert_eq!(watch.next().await.unwrap(), crate::BucketItem::CaughtUp);

    assert_eq!(bucket.put("role", "renewed".into()).await.unwrap(), 2);
    // Take the delivery out of the inbox behind the watch's back.
    let inbox = &mut watch.subscription.as_mut().unwrap().subscriber;
    let lost = tokio::time::timeout(TIMEOUT, async {
        loop {
            let message = inbox.next().await.unwrap();
            if message.status.is_none() {
                break message;
            }
        }
    })
    .await
    .expect("the consumer delivers the renewed value");
    assert_eq!(lost.payload, "renewed");

    assert_eq!(
        tokio::time::timeout(crate::buckets::WATCH_IDLE_HEARTBEAT * 2, watch.next())
            .await
            .expect("one heartbeat is enough to notice the loss")
            .unwrap(),
        crate::BucketItem::Put {
            key: "role".into(),
            revision: 2,
            value: "renewed".into(),
        }
    );

    // A quiet watch in step keeps its consumer.
    let consumer = watch.subscription.as_ref().unwrap().consumer.clone();
    assert!(
        tokio::time::timeout(crate::buckets::WATCH_IDLE_HEARTBEAT * 3, watch.next())
            .await
            .is_err()
    );
    assert_eq!(watch.subscription.as_ref().unwrap().consumer, consumer);
}

#[tokio::test]
async fn hub_bucket_watch_live_history_origin_and_reset() {
    use async_nats::jetstream::consumer::push;
    use futures_util::StreamExt;

    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let HubBucketRig {
        admin,
        context,
        hub,
        issuer,
        manager,
        ..
    } = &rig;
    let config = kv::Config {
        bucket: "hub-fixture".into(),
        history: 1,
        ..Default::default()
    };
    let bucket = context.create_key_value(config.clone()).await.unwrap();
    bucket
        .put("record.old", "overwritten".into())
        .await
        .unwrap();
    assert_eq!(
        bucket.put("record.old", "latest old".into()).await.unwrap(),
        2
    );
    bucket
        .put("record", "not a descendant".into())
        .await
        .unwrap();
    bucket
        .put("records.old", "different namespace".into())
        .await
        .unwrap();
    let hub_bucket = hub.bucket(&config.bucket);
    let mut watch = hub_bucket.watch(Some("record.")).await.unwrap();
    assert_eq!(
        tokio::time::timeout(TIMEOUT, watch.next())
            .await
            .unwrap()
            .unwrap(),
        crate::BucketItem::Put {
            key: "record.old".into(),
            revision: 2,
            value: "latest old".into(),
        }
    );
    assert_eq!(watch.next().await.unwrap(), crate::BucketItem::CaughtUp);

    let stream = context.get_stream(&bucket.stream_name).await.unwrap();
    let consumer = stream.consumers().next().await.unwrap().unwrap();
    let inbox = consumer.config.deliver_subject.unwrap();
    let mut observed = admin.subscribe(inbox.clone()).await.unwrap();
    let foreign = context
        .create_key_value(kv::Config {
            bucket: "foreign-fixture".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    context
        .create_consumer_on_stream(
            push::Config {
                deliver_subject: inbox,
                ack_policy: jetstream::consumer::AckPolicy::None,
                ..Default::default()
            },
            &foreign.stream_name,
        )
        .await
        .unwrap();
    foreign
        .put("record.unrelated", "foreign value".into())
        .await
        .unwrap();
    tokio::time::timeout(TIMEOUT, async {
        while observed.next().await.unwrap().subject.as_str()
            != "$KV.foreign-fixture.record.unrelated"
        {}
    })
    .await
    .expect("expected a foreign delivery on the watch inbox");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), watch.next())
            .await
            .is_err(),
        "the hub watch must discard foreign subjects"
    );

    context.delete_key_value(&config.bucket).await.unwrap();
    let name = config.bucket.clone();
    let new_bucket = context.create_key_value(config).await.unwrap();
    new_bucket
        .put("record.new", "overwritten".into())
        .await
        .unwrap();
    // The replacement reaches the same revision, so only the creation time
    // distinguishes it from the original stream.
    assert_eq!(
        new_bucket
            .put("record.new", "latest new".into())
            .await
            .unwrap(),
        2
    );
    let reset = tokio::time::timeout(Duration::from_secs(20), watch.next())
        .await
        .expect("hub watch should signal the bucket reset");
    assert!(
        matches!(&reset, Err(Error::BucketReset { bucket }) if bucket == &name),
        "{reset:?}"
    );
    assert_eq!(
        tokio::time::timeout(TIMEOUT, watch.next())
            .await
            .unwrap()
            .unwrap(),
        crate::BucketItem::Put {
            key: "record.new".into(),
            revision: 2,
            value: "latest new".into(),
        }
    );
    assert_eq!(watch.next().await.unwrap(), crate::BucketItem::CaughtUp);

    let old = hub.client().unwrap();
    let mut changes = hub.connection_changes();
    *issuer.reissue_refusal.lock().unwrap() = Some(hub_unavailable(None));
    assert!(matches!(
        manager.reissue("UHUB0").await,
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    assert!(matches!(
        hub.watch_bucket(&name).await,
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    assert!(matches!(
        hub_bucket.get("record.old").await,
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    assert!(matches!(
        hub_bucket.put("record.old", "unavailable").await,
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    tokio::time::timeout(TIMEOUT, async {
        while old.flush().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the original connection closes during hub recovery");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), watch.next())
            .await
            .is_err(),
        "the open watch must wait for the replacement"
    );

    new_bucket
        .put("other.during_outage", "ignored".into())
        .await
        .unwrap();
    assert_eq!(
        new_bucket
            .put("record.during_outage", "latest".into())
            .await
            .unwrap(),
        4
    );
    *issuer.reissue_refusal.lock().unwrap() = None;
    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(hub.watch_bucket(&name).await.is_ok());
    let mut no_match = hub_bucket.watch(Some("missing")).await.unwrap();
    assert_eq!(
        tokio::time::timeout(TIMEOUT, no_match.next())
            .await
            .unwrap()
            .unwrap(),
        crate::BucketItem::CaughtUp
    );
    let mut no_trailing_dot = hub_bucket.watch(Some("record")).await.unwrap();
    assert!(matches!(
        tokio::time::timeout(TIMEOUT, no_trailing_dot.next()).await.unwrap().unwrap(),
        crate::BucketItem::Put { key, .. } if key == "record.new"
    ));
    assert_eq!(
        tokio::time::timeout(TIMEOUT, watch.next())
            .await
            .unwrap()
            .unwrap(),
        crate::BucketItem::Put {
            key: "record.during_outage".into(),
            revision: 4,
            value: "latest".into(),
        }
    );
}

#[tokio::test]
async fn hub_bucket_live_creates_compares_updates_and_republishes() {
    use crate::{BucketEntry, CreateOutcome};

    let Some(rig) = hub_bucket_rig().await else {
        return;
    };
    let config = kv::Config {
        bucket: "hub-records-fixture".into(),
        history: 1,
        ..Default::default()
    };
    let admin = rig.context.create_key_value(config.clone()).await.unwrap();
    let bucket = rig.hub.bucket(&config.bucket);
    let key = "record.id";
    assert_eq!(bucket.get(key).await.unwrap(), None);

    let revision = bucket.create(key, "first").await.unwrap();
    assert!(matches!(
        bucket.create(key, "second").await,
        Err(Error::KeyExists)
    ));
    assert_eq!(
        bucket.create_or_same(key, "first").await.unwrap(),
        CreateOutcome::AlreadyPresent { revision }
    );
    assert_eq!(
        bucket.create_or_same(key, "second").await.unwrap(),
        CreateOutcome::Conflict {
            stored_revision: revision
        }
    );
    assert_eq!(
        bucket.get(key).await.unwrap(),
        Some(BucketEntry {
            value: "first".into(),
            revision
        })
    );

    let updated = bucket.update(key, "second", revision).await.unwrap();
    assert!(updated > revision);
    assert!(matches!(
        bucket.update(key, "stale", revision).await,
        Err(Error::WrongLastRevision)
    ));
    assert_eq!(
        bucket.get(key).await.unwrap(),
        Some(BucketEntry {
            value: "second".into(),
            revision: updated
        })
    );

    let put = bucket.put(key, "latest").await.unwrap();
    assert!(put > updated);
    assert_eq!(
        bucket.get(key).await.unwrap(),
        Some(BucketEntry {
            value: "latest".into(),
            revision: put
        })
    );

    admin.delete(key).await.unwrap();
    assert_eq!(bucket.get(key).await.unwrap(), None);
    let CreateOutcome::Created { revision: restored } =
        bucket.create_or_same(key, "restored").await.unwrap()
    else {
        panic!("a delete marker must not prevent republishing");
    };
    assert!(restored > put);
    assert_eq!(
        bucket.get(key).await.unwrap(),
        Some(BucketEntry {
            value: "restored".into(),
            revision: restored
        })
    );
}

#[tokio::test]
async fn hub_bucket_live_returns_matching_denials_without_waiting_for_timeout() {
    // The local hub maps domain-qualified publishes before checking permissions.
    const INFO: &str = "$JS.API.STREAM.INFO.KV_hub-hidden";
    const GET: &str = "$JS.API.DIRECT.GET.KV_hub-denied.$KV.hub-denied.record.id";
    const PUT: &str = "$KV.hub-denied.record.id";
    const WATCH: &str = "$JS.API.CONSUMER.CREATE.KV_hub-denied";
    let Some(rig) = hub_bucket_rig_with_denies(&[INFO, GET, PUT, WATCH]).await else {
        return;
    };
    rig.context
        .create_key_value(kv::Config {
            bucket: "hub-denied".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let bucket = rig.hub.bucket("hub-denied");
    assert_prompt_denial(rig.hub.bucket("hub-hidden").get("record.id"), INFO).await;
    assert_prompt_denial(bucket.get("record.id"), GET).await;
    assert_prompt_denial(bucket.read("record.id"), GET).await;
    assert_prompt_denial(bucket.put("record.id", "value"), PUT).await;
    assert_prompt_denial(bucket.watch(None), WATCH).await;
    assert_prompt_denial(bucket.create("record.id", "value"), PUT).await;
    assert_prompt_denial(bucket.create_or_same("record.id", "value"), PUT).await;
    assert_prompt_denial(bucket.update("record.id", "value", 1), PUT).await;
}

async fn assert_prompt_denial<T>(
    request: impl std::future::Future<Output = Result<T>>,
    expected: &str,
) {
    use cortexkit_bus_trait::BusError;

    let result = tokio::time::timeout(Duration::from_secs(2), request)
        .await
        .unwrap_or_else(|_| panic!("expected a denial for {expected} before the NATS timeout"));
    let error = result.err().expect("operation should have been denied");
    assert!(
        matches!(&error, Error::Bus(BusError::Denied { subject, reason, .. })
            if subject == expected && reason.contains("Permissions Violation")),
        "expected a denial for {expected}, got {error:?}"
    );
}

#[tokio::test]
async fn hub_bucket_live_ignores_denial_for_another_key() {
    use cortexkit_bus_trait::PermissionViolationSource;
    use futures_util::StreamExt;

    const DENIED: &str = "$KV.hub-pending.record.other";
    let Some(rig) = hub_bucket_rig_with_denies(&[DENIED]).await else {
        return;
    };
    // Let the server store the put but hold its acknowledgement until after
    // the unrelated violation is delivered on the same connection.
    rig.context
        .create_stream(jetstream::stream::Config {
            name: "KV_hub-pending".into(),
            subjects: vec!["$KV.hub-pending.>".into()],
            max_messages_per_subject: 1,
            no_ack: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let mut puts = rig
        .admin
        .subscribe("$KV.hub-pending.record.id")
        .await
        .unwrap();
    rig.admin.flush().await.unwrap();
    let connection = rig.hub.connection().unwrap();
    let mut violations = connection.permission_violations();
    let bucket = rig.hub.bucket("hub-pending");
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(bucket.put("record.id", "value"), async {
            let request = puts.next().await.unwrap();
            connection
                .client()
                .publish(DENIED, "unrelated".into())
                .await
                .unwrap();
            let violation = violations.next_violation().await.unwrap().unwrap();
            assert_eq!(violation.subject, DENIED);
            let ack = json!({"stream": "KV_hub-pending", "seq": 1});
            rig.admin
                .publish(request.reply.unwrap(), ack.to_string().into())
                .await
                .unwrap();
        })
    })
    .await
    .expect("the put and unrelated permission event should both complete");
    assert_eq!(result.unwrap(), 1);
}

#[tokio::test]
async fn hub_bucket_live_watch_reports_denial_on_rebind() {
    const DENIED: &str = "$JS.API.CONSUMER.CREATE.KV_hub-rebind";
    let Some(initial) = hub_bucket_rig().await else {
        return;
    };
    let replacement = hub_bucket_rig_with_denies(&[DENIED]).await.unwrap();
    for rig in [&initial, &replacement] {
        rig.context
            .create_key_value(kv::Config {
                bucket: "hub-rebind".into(),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    let mut watch = initial.hub.watch_bucket("hub-rebind").await.unwrap();
    assert_eq!(watch.next().await.unwrap(), crate::BucketItem::CaughtUp);

    *initial.issuer.reissue_url.lock().unwrap() = Some(replacement.issuer.url.clone());
    let mut changes = initial.hub.connection_changes();
    initial.manager.reissue("UHUB0").await.unwrap();
    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert_prompt_denial(watch.next(), DENIED).await;
}

#[tokio::test]
async fn hub_obtains_connects_and_renews_with_hub_domain_and_inbox() {
    let server = Server::start().await;
    let issuer = Arc::new(HubIssuer {
        url: server.url.clone(),
        renew_now: true,
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
        .await
        .unwrap();
    let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
        .await
        .unwrap();
    assert_eq!(hub.box_id().as_ref().map(|id| id.as_str()), Some(BOX));
    assert_eq!(hub.hub(), None);
    let raw = hub.client().unwrap();
    let context = hub.jetstream().unwrap();
    assert!(raw.new_inbox().starts_with(&format!("{PREFIX}.")));

    // The fake server sends a PubAck-shaped reply to this management request.
    // The subject, not the response body, is what establishes the domain.
    assert!(context.get_stream("HUB_FIXTURE").await.is_err());
    let ack = context
        .publish("hub.fixture", "fact".into())
        .await
        .unwrap()
        .await
        .unwrap();
    assert_eq!(ack.sequence, 17);
    {
        let observed = server.observed.lock().unwrap();
        assert!(observed
            .publishes
            .iter()
            .any(|(subject, _)| subject == "$JS.hub.API.STREAM.INFO.HUB_FIXTURE"));
        assert!(observed
            .subscriptions
            .iter()
            .any(|subject| subject.starts_with(&format!("{PREFIX}."))));
        assert_eq!(observed.auth[0]["jwt"], "hub-jwt-0");
    }

    tokio::time::timeout(TIMEOUT, async {
        while manager.credential().await.jwt != "hub-renewed-jwt" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("maintenance renews the short lease");
    raw.force_reconnect().await.unwrap();
    server.wait_for(|seen| seen.auth.len() >= 2).await;
    assert_eq!(
        server.observed.lock().unwrap().auth[1]["jwt"],
        "hub-renewed-jwt"
    );
    assert_eq!(hub.box_id().as_ref().map(|id| id.as_str()), Some(BOX));
    assert!(!hub.connection_changes().has_changed().unwrap());
}

#[tokio::test]
async fn hub_credential_exposes_hub_reference() {
    let server = Server::start().await;
    let issuer = Arc::new(HubIssuer {
        url: server.url.clone(),
        fields: vec![(
            "hub",
            json!({"id": HUB_ID, "generation": "18446744073709551615"}),
        )],
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
    let hub = HubClient::connect_manager(manager, TIMEOUT, TIMEOUT)
        .await
        .unwrap();

    let reference: HubRef = hub.hub().expect("credential names the hub");
    assert_eq!(reference.id(), HUB_ID);
    assert_eq!(reference.generation(), u64::MAX);
}

#[tokio::test]
async fn hub_credential_refuses_malformed_hub_reference() {
    for (hub, field) in [
        (Value::Null, "hub"),
        (json!({"id": "0123", "generation": "1"}), "hub.id"),
        (
            json!({"id": HUB_ID.to_ascii_uppercase(), "generation": "1"}),
            "hub.id",
        ),
        (json!({"id": "g".repeat(64), "generation": "1"}), "hub.id"),
        (json!({"generation": "1"}), "hub.id"),
        (json!({"id": HUB_ID}), "hub.generation"),
        (json!({"id": HUB_ID, "generation": 1}), "hub.generation"),
        (json!({"id": HUB_ID, "generation": "one"}), "hub.generation"),
        (json!({"id": HUB_ID, "generation": "+1"}), "hub.generation"),
        (
            json!({"id": HUB_ID, "generation": "18446744073709551616"}),
            "hub.generation",
        ),
    ] {
        let issuer = Arc::new(HubIssuer {
            url: "nats://127.0.0.1:4222".into(),
            fields: vec![("hub", hub.clone())],
            ..Default::default()
        });
        assert!(
            matches!(CredentialManager::start_hub(issuer, MODULE).await, Err(Error::Reply(reason)) if reason.contains(field)),
            "expected an error naming {field} for {hub}"
        );
    }
}

#[tokio::test]
async fn hub_credential_renewal_notifies_a_ready_connection_when_hub_changes() {
    let new_id = "f".repeat(64);
    for (id, generation) in [(new_id.as_str(), 1), (HUB_ID, 2)] {
        let server = Server::start().await;
        let issuer = Arc::new(HubIssuer {
            url: server.url.clone(),
            fields: vec![("hub", json!({"id": HUB_ID, "generation": "1"}))],
            renew_fields: vec![(
                "hub",
                json!({"id": id, "generation": generation.to_string()}),
            )],
            ..Default::default()
        });
        let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
            .await
            .unwrap();
        let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
            .await
            .unwrap();
        let mut revisions = manager.revisions();
        let mut connections = hub.connection_changes();
        let state = hub.connection_state();
        let initial = hub.hub().unwrap();
        assert_eq!((initial.id(), initial.generation()), (HUB_ID, 1));

        // Block replacement authentication so the renewed credential and the
        // last installed connection can be inspected separately.
        let gate = &issuer.signing_gate;
        gate.hold_next_sign.store(true, Ordering::Relaxed);
        manager.renew().await.unwrap();

        tokio::time::timeout(TIMEOUT, revisions.changed())
            .await
            .expect("changed hub advances the credential revision")
            .unwrap();
        assert_eq!(revisions.borrow().number, 1);
        tokio::time::timeout(TIMEOUT, gate.started.notified())
            .await
            .expect("replacement requests a nonce signature");
        assert_eq!(
            hub.hub(),
            Some(initial),
            "hub() must keep reporting the installed hub while replacement is blocked"
        );
        assert!(!connections.has_changed().unwrap());
        gate.release.notify_one();

        tokio::time::timeout(TIMEOUT, connections.changed())
            .await
            .expect("changed hub notifies once the connection is ready")
            .unwrap();
        assert_eq!(*connections.borrow(), 1);
        assert_eq!(*state.borrow(), ConnectionState::Connected);
        let installed = hub.hub().unwrap();
        assert_eq!((installed.id(), installed.generation()), (id, generation));
        assert_eq!(
            server.observed.lock().unwrap().auth[1]["jwt"],
            "hub-renewed-jwt"
        );
    }
}

#[tokio::test]
async fn hub_credential_renewal_without_a_hub_change_keeps_the_revision() {
    let hub = json!({"id": HUB_ID, "generation": "1"});
    for renew_fields in [vec![], vec![("hub", hub.clone())]] {
        let issuer = Arc::new(HubIssuer {
            url: "nats://127.0.0.1:4222".into(),
            fields: vec![("hub", hub.clone())],
            renew_fields,
            ..Default::default()
        });
        let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
        let revisions = manager.revisions();
        let initial = manager.revision().hub.unwrap();

        manager.renew().await.unwrap();

        assert_eq!(manager.credential().await.jwt, "hub-renewed-jwt");
        assert_eq!(manager.revision().hub, Some(initial));
        assert!(!revisions.has_changed().unwrap());
    }
}

async fn first_issue_refusal(body: ErrorBody) -> Error {
    let issuer = Arc::new(HubIssuer {
        issue_refusal: Some(body),
        ..Default::default()
    });
    let result = tokio::time::timeout(
        TIMEOUT,
        CredentialManager::start_hub(issuer.clone(), MODULE),
    )
    .await
    .expect("initial hub refusals are not retried");
    assert_eq!(issuer.calls.lock().unwrap().len(), 1);
    result.err().expect("hub issuance is refused")
}

#[tokio::test]
async fn hub_first_issue_refusals_are_typed_and_not_retried() {
    let error = first_issue_refusal(ErrorBody::new("hub_not_granted", "not granted")).await;
    assert!(matches!(error, Error::HubNotGranted), "{error:?}");

    let error = first_issue_refusal(
        ErrorBody::new("ckbus_not_ready", "not ready").with_detail(json!({"reason": "not_set_up"})),
    )
    .await;
    assert!(
        matches!(&error, Error::Refused(code) if code == "ckbus_not_ready"),
        "{error:?}"
    );
}

#[tokio::test]
async fn hub_first_issue_preserves_recognized_unavailable_reasons() {
    use HubUnavailableReason::{Moving, NotSetUp, Unreachable};
    for (wire, reason) in [
        ("not_set_up", NotSetUp),
        ("unreachable", Unreachable),
        ("moving", Moving),
    ] {
        assert_eq!(reason.as_str(), wire);
        let error = first_issue_refusal(hub_unavailable(Some(json!({"reason": wire})))).await;
        assert!(
            matches!(error, Error::HubUnavailable(actual) if actual == reason),
            "{wire}: {error:?}"
        );
    }
}

#[tokio::test]
async fn hub_first_issue_without_detail_defaults_to_unreachable() {
    let error = first_issue_refusal(hub_unavailable(None)).await;
    assert!(
        matches!(
            error,
            Error::HubUnavailable(HubUnavailableReason::Unreachable)
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn hub_first_issue_without_recognized_reason_defaults_to_unreachable() {
    for detail in [json!({}), json!({"reason": "future_reason"})] {
        let error = first_issue_refusal(hub_unavailable(Some(detail.clone()))).await;
        assert!(
            matches!(
                error,
                Error::HubUnavailable(HubUnavailableReason::Unreachable)
            ),
            "{detail}: {error:?}"
        );
    }
}

#[tokio::test]
async fn hub_not_granted_is_sticky_after_renewal_or_nonce_sign() {
    let server = Server::start().await;
    for renewal in [true, false] {
        let issuer = Arc::new(HubIssuer {
            url: server.url.clone(),
            renew_now: renewal,
            renew_refusal: renewal.then_some("hub_not_granted"),
            ..Default::default()
        });
        let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
            .await
            .unwrap();
        let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
            .await
            .unwrap();
        let mut changes = hub.connection_changes();
        if !renewal {
            *issuer.sign_refusal.lock().unwrap() = Some("hub_not_granted");
            hub.client().unwrap().force_reconnect().await.unwrap();
        }
        assert!(tokio::time::timeout(TIMEOUT, changes.changed())
            .await
            .unwrap()
            .is_err());
        assert!(matches!(hub.client(), Err(Error::HubNotGranted)));
        assert!(matches!(manager.renew().await, Err(Error::HubNotGranted)));
        assert!(matches!(
            manager.reissue("UHUB0").await,
            Err(Error::HubNotGranted)
        ));
        assert!(matches!(
            manager.sign("UHUB0", vec![]).await,
            Err(Error::HubNotGranted)
        ));
        let calls = issuer.calls.lock().unwrap();
        assert_eq!(
            calls
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            [
                "ckbus.hub_credential",
                "ckbus.nonce_sign",
                if renewal {
                    "ckbus.hub_credential_renew"
                } else {
                    "ckbus.nonce_sign"
                }
            ]
        );
    }
}

#[tokio::test]
async fn hub_recovers_from_unavailable_renewal_or_nonce_sign() {
    let server = Server::start().await;
    for renewal in [true, false] {
        let issuer = Arc::new(HubIssuer {
            url: server.url.clone(),
            renew_now: renewal,
            renew_refusal: renewal.then_some("hub_unavailable"),
            reissue_refusal: Mutex::new(Some(hub_unavailable(None))),
            ..Default::default()
        });
        let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
            .await
            .unwrap();
        let hub = HubClient::connect_manager(manager, TIMEOUT, TIMEOUT)
            .await
            .unwrap();
        let mut changes = hub.connection_changes();
        if !renewal {
            *issuer.sign_refusal.lock().unwrap() = Some("hub_unavailable");
            hub.client().unwrap().force_reconnect().await.unwrap();
        }
        wait_for_refused_reissues(&issuer, &changes, 2).await;
        assert!(matches!(
            hub.client(),
            Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
        ));
        assert!(!changes.has_changed().unwrap());
        *issuer.reissue_refusal.lock().unwrap() = None;

        tokio::time::timeout(TIMEOUT, changes.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*changes.borrow(), 1);
        hub.client().unwrap().flush().await.unwrap();
    }
}

#[tokio::test]
async fn hub_issue_refuses_mismatched_domain_account_box_or_module_prefix() {
    for (field, value, expected) in [
        (
            "domain",
            json!("leaf"),
            "expected hub credential domain to be hub",
        ),
        (
            "domain",
            Value::Null,
            "expected hub credential domain to be hub",
        ),
        (
            "box_id",
            json!("0123456789ABCDEF0123456789ABCDEF"),
            "missing or invalid hub credential box id",
        ),
        (
            "box_id",
            Value::Null,
            "missing or invalid hub credential box id",
        ),
        (
            "box_id",
            json!("fedcba9876543210fedcba9876543210"),
            "hub credential inbox prefix does not match its box and module",
        ),
        (
            "inbox_prefix",
            json!("ckdel.0123456789abcdef0123456789abcdef.other_module"),
            "hub credential inbox prefix does not match its box and module",
        ),
        (
            "inbox_prefix",
            json!("_INBOX.UHUB0"),
            "hub credential inbox prefix does not match its box and module",
        ),
        (
            "acct",
            json!("fed_fedcba9876543210fedcba9876543210"),
            "hub credential account does not match its box",
        ),
        (
            "acct",
            json!(format!("box_{BOX}")),
            "hub credential account does not match its box",
        ),
    ] {
        let issuer = Arc::new(HubIssuer {
            url: "nats://127.0.0.1:4222".into(),
            fields: vec![(field, value.clone())],
            ..Default::default()
        });
        let result = CredentialManager::start_hub(issuer, MODULE).await;
        assert!(
            matches!(result, Err(Error::Reply(reason)) if reason == expected),
            "{field}: {value}"
        );
    }
}

#[tokio::test]
async fn hub_renewal_refuses_changed_metadata_but_accepts_matching_echoes() {
    for (field, value, expected) in [
        (
            "domain",
            json!("leaf"),
            "renewal changed the hub credential domain",
        ),
        (
            "inbox_prefix",
            json!("ckdel.0123456789abcdef0123456789abcdef.other_module"),
            "renewal changed the inbox prefix",
        ),
        (
            "inbox_prefix",
            Value::Null,
            "renewal changed the inbox prefix",
        ),
        (
            "hub",
            json!({"id": HUB_ID, "generation": "bad"}),
            "missing or invalid hub.generation",
        ),
    ] {
        let issuer = Arc::new(HubIssuer {
            url: "nats://127.0.0.1:4222".into(),
            renew_fields: vec![(field, value.clone())],
            ..Default::default()
        });
        let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
        assert!(
            matches!(manager.renew().await, Err(Error::Reply(reason)) if reason == expected),
            "{field}: {value}"
        );
        assert_eq!(manager.credential().await.jwt, "hub-jwt-0");
    }
    let issuer = Arc::new(HubIssuer {
        url: "nats://127.0.0.1:4222".into(),
        renew_fields: vec![
            ("domain", json!("hub")),
            ("box_id", json!(BOX)),
            ("inbox_prefix", json!(PREFIX)),
        ],
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
    manager.renew().await.unwrap();
    assert_eq!(manager.credential().await.jwt, "hub-renewed-jwt");
}

#[tokio::test]
async fn hub_box_id_is_unchanged_when_renewal_refuses_a_different_box() {
    let server = Server::start().await;
    let issuer = Arc::new(HubIssuer {
        url: server.url.clone(),
        renew_fields: vec![("box_id", json!("fedcba9876543210fedcba9876543210"))],
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer, MODULE).await.unwrap();
    let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
        .await
        .unwrap();

    assert!(matches!(
        manager.renew().await,
        Err(Error::Reply("renewal changed the hub credential box id"))
    ));
    assert_eq!(manager.credential().await.jwt, "hub-jwt-0");
    assert_eq!(hub.box_id().as_ref().map(|id| id.as_str()), Some(BOX));
}

#[tokio::test]
async fn hub_and_box_replacements_are_independent() {
    let server = Server::start().await;
    let box_manager = cached_manager(FakeSubc::new(&server.url), MODULE, false)
        .await
        .unwrap();
    let bus =
        BusClient::connect_manager(box_manager.clone(), BusClientOptions::new(MODULE).unwrap())
            .await
            .unwrap();
    let hub_manager = cached_manager(
        Arc::new(HubIssuer {
            url: server.url.clone(),
            ..Default::default()
        }),
        MODULE,
        true,
    )
    .await
    .unwrap();
    let hub = HubClient::connect_manager(hub_manager.clone(), TIMEOUT, TIMEOUT)
        .await
        .unwrap();
    let mut box_changes = bus.connection_changes();
    let mut hub_changes = hub.connection_changes();
    let old_hub = hub.client().unwrap();

    box_manager.reissue("UKEY0").await.unwrap();
    tokio::time::timeout(TIMEOUT, box_changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bus.inbox_prefix(), "_INBOX.UKEY1");
    assert!(!hub_changes.has_changed().unwrap());
    old_hub.flush().await.unwrap();
    let new_box = bus.connection().client();

    hub_manager.reissue("UHUB0").await.unwrap();
    tokio::time::timeout(TIMEOUT, hub_changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hub.box_id().as_ref().map(|id| id.as_str()), Some(BOX));
    assert_eq!(*hub_changes.borrow(), 1);
    assert!(!box_changes.has_changed().unwrap());
    new_box.flush().await.unwrap();
    let raw = hub.client().unwrap();
    raw.publish("hub.fixture.core", "fact".into())
        .await
        .unwrap();
    raw.flush().await.unwrap();
    server
        .wait_for(|seen| seen.publishes.iter().any(|(s, _)| s == "hub.fixture.core"))
        .await;
    {
        let observed = server.observed.lock().unwrap();
        let jwts: Vec<_> = observed
            .auth
            .iter()
            .map(|auth| auth["jwt"].as_str().unwrap())
            .collect();
        assert_eq!(jwts, ["jwt-0", "hub-jwt-0", "jwt-1", "hub-jwt-1"]);
    }

    tokio::time::timeout(TIMEOUT, async {
        while old_hub.flush().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the replaced hub connection must close");
}

/// The computer changes its hub. The message bus ends the old connection, says
/// that the key is superseded, and has no new key until the move is done.
#[tokio::test]
async fn hub_change_moves_a_live_connection_to_the_new_hub() {
    use HubUnavailableReason::Moving;
    let old = Server::start().await;
    let new = Server::start().await;
    let new_id = "f".repeat(64);
    let issuer = Arc::new(HubIssuer {
        url: old.url.clone(),
        reissue_url: Mutex::new(Some(new.url.clone())),
        reissue_fields: vec![("hub", json!({"id": new_id, "generation": "1"}))],
        fields: vec![("hub", json!({"id": HUB_ID, "generation": "3"}))],
        reissue_refusal: Mutex::new(Some(hub_unavailable(Some(json!({"reason": "moving"}))))),
        ..Default::default()
    });
    let (_manager, hub) = connect_hub(issuer.clone()).await;
    let mut changes = hub.connection_changes();
    assert_eq!(hub.hub().unwrap().id(), HUB_ID);

    *issuer.sign_refusal.lock().unwrap() = Some("ckbus_credential_superseded");
    hub.client().unwrap().force_reconnect().await.unwrap();
    wait_for_refused_reissues(&issuer, &changes, 2).await;
    assert!(matches!(hub.client(), Err(Error::HubUnavailable(Moving))));
    assert!(!changes.has_changed().unwrap());
    assert!(new.observed.lock().unwrap().auth.is_empty());

    *issuer.reissue_refusal.lock().unwrap() = None;
    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .expect("the client connects to the new hub by itself")
        .unwrap();
    hub.client().unwrap().flush().await.unwrap();
    assert_eq!(hub.hub().unwrap().id(), new_id);
    let observed = new.observed.lock().unwrap();
    assert_eq!(observed.auth.len(), 1);
    assert_eq!(observed.auth[0]["jwt"], "hub-jwt-1");
}

#[tokio::test]
async fn hub_recovers_when_nonce_reissue_is_unavailable_after_connection_ends() {
    use HubUnavailableReason::{NotSetUp, Unreachable};
    let server = Server::start().await;
    let issuer = Arc::new(HubIssuer {
        url: server.url.clone(),
        reissue_refusal: Mutex::new(Some(hub_unavailable(Some(json!({"reason": "not_set_up"}))))),
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
        .await
        .unwrap();
    let hub = HubClient::connect_manager(manager.clone(), TIMEOUT, TIMEOUT)
        .await
        .unwrap();
    let mut changes = hub.connection_changes();
    let raw = hub.client().unwrap();

    *issuer.sign_refusal.lock().unwrap() = Some("ckbus_credential_revoked");
    raw.drain().await.unwrap();
    tokio::time::timeout(TIMEOUT, async {
        while !matches!(hub.client(), Err(Error::HubUnavailable(NotSetUp))) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("hub reports the nonce reissue refusal");
    assert!(matches!(hub.client(), Err(Error::HubUnavailable(NotSetUp))));
    assert!(matches!(
        hub.jetstream(),
        Err(Error::HubUnavailable(NotSetUp))
    ));
    assert!(matches!(
        hub.watch_bucket("fixture").await,
        Err(Error::HubUnavailable(NotSetUp))
    ));
    wait_for_refused_reissues(&issuer, &changes, 2).await;
    assert!(!changes.has_changed().unwrap());
    *issuer.reissue_refusal.lock().unwrap() =
        Some(hub_unavailable(Some(json!({"reason": "unreachable"}))));
    assert!(matches!(
        manager.reissue("UHUB0").await,
        Err(Error::HubUnavailable(Unreachable))
    ));
    assert!(matches!(
        hub.client(),
        Err(Error::HubUnavailable(Unreachable))
    ));
    assert!(matches!(
        hub.watch_bucket("fixture").await,
        Err(Error::HubUnavailable(Unreachable))
    ));
    assert!(!changes.has_changed().unwrap());
    *issuer.reissue_refusal.lock().unwrap() = None;

    tokio::time::timeout(TIMEOUT, changes.changed())
        .await
        .expect("maintenance publishes the recovered connection")
        .expect("maintenance remains alive");
    assert_eq!(*changes.borrow(), 1);
    hub.client().unwrap().flush().await.unwrap();
    assert!(hub.jetstream().is_ok());
    assert_eq!(server.observed.lock().unwrap().auth[1]["jwt"], "hub-jwt-1");
}
