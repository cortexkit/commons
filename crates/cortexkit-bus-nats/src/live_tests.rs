use std::env;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::consumer::{pull, AckPolicy};
use async_nats::jetstream::{kv, stream};
use async_nats::ConnectOptions;
use bytes::Bytes;
use cortexkit_bus_naming::{
    delivery_authority_permissions, participant_permissions, AccountNames, AllowEntry, Operation,
    Principal, PINNED_GOLDEN_FIXTURE,
};
use cortexkit_bus_trait::{
    check_register_watch_prefixes, terminally_dispose, terminally_dispose_cursor, BusError,
    ClaimOutcome, ContentDigest, DeadLetterRecord, DeliveryFamily, DurableOwner, Headers, Register,
    RegisterUpdate, RegisterWatch, Stream, StreamCursor, StreamDelivery, WatchEvent, WorkQueue,
};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::{sleep, Instant};

use crate::{CloseOutcome, ConnectConfig, NatsConnection, NatsConnectionState, Pulled};

const ADMIN_PUBLIC: &str = "UADMIN";
const PARTICIPANT_PUBLIC: &str = "UPARTICIPANT";
const DELIVERY_AUTHORITY_MODULE: &str = PINNED_GOLDEN_FIXTURE.delivery_authority_module;

/// Writes a server configuration file from the port and the store directory.
type RenderConfig<'a> = dyn Fn(u16, &TempDir) -> String + 'a;

struct TestServer {
    child: Child,
    _directory: TempDir,
    url: String,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl TestServer {
    async fn open() -> Option<Self> {
        Self::start(None).await
    }

    async fn with_participant_permissions() -> Option<Self> {
        Self::start(Some(&permission_config)).await
    }

    /// A server whose configuration file `render` writes from the port and
    /// the store directory; it may capture data, such as per-user grants.
    async fn with_config(render: &RenderConfig<'_>) -> Option<Self> {
        Self::start(Some(render)).await
    }

    async fn start(config: Option<&RenderConfig<'_>>) -> Option<Self> {
        Self::start_on(config, None).await
    }

    /// `first_port` forces the first attempt's port, so a test can hand the
    /// server a port that is already taken.
    async fn start_on(config: Option<&RenderConfig<'_>>, first_port: Option<u16>) -> Option<Self> {
        let required = env::var("CK_REQUIRE_NATS_SERVER").as_deref() == Ok("1");
        let binary = env::var_os("CK_NATS_SERVER_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("nats-server"));
        let version = match Command::new(&binary).arg("--version").output() {
            Ok(output) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).into_owned()
            }
            Ok(output) => {
                return Self::unavailable(
                    required,
                    &format!("{} --version exited {}", binary.display(), output.status),
                );
            }
            Err(error) => {
                return Self::unavailable(required, &format!("{}: {error}", binary.display()));
            }
        };
        if !server_at_least_2_10(&version) {
            return Self::unavailable(
                required,
                &format!("nats-server-too-old: observed {}", version.trim()),
            );
        }

        // The port is found by binding and releasing it, so a test running in
        // parallel can be handed the same port before this server binds it.
        // This server then exits on the bind failure while a plain connect
        // probe reaches the other test's server, and the test's first real
        // connect is refused once that other server stops. nats-server writes
        // `<name>_<pid>.ports` only after its own listeners are up, so the
        // file from this child's pid proves the port is this server's. A child
        // that exits first lost the port and is retried on a fresh one.
        let mut forced = first_port;
        for _ in 0..5 {
            let port = match forced.take() {
                Some(port) => port,
                None => {
                    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve loopback port");
                    listener.local_addr().expect("reserved address").port()
                }
            };
            // The server's store lives under the process temp root; TempDir
            // removes it when the guard drops, which is on every exit path.
            let directory = tempfile::Builder::new()
                .prefix("cortexkit-bus-nats-")
                .tempdir()
                .expect("temporary NATS directory");
            let ports_dir = directory.path().join("ports");
            std::fs::create_dir(&ports_dir).expect("ports file directory");
            let mut command = Command::new(&binary);
            if let Some(render) = config {
                let config_path = directory.path().join("nats.conf");
                std::fs::write(&config_path, render(port, &directory)).expect("write NATS config");
                command.arg("-c").arg(config_path);
            } else {
                command
                    .arg("--jetstream")
                    .arg("--store_dir")
                    .arg(directory.path().join("store"))
                    .arg("--port")
                    .arg(port.to_string());
            }
            command.arg("--ports_file_dir").arg(&ports_dir);
            let mut child = command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start nats-server");
            let suffix = format!("_{}.ports", child.id());
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if ports_file_written(&ports_dir, &suffix) {
                    return Some(Self {
                        child,
                        _directory: directory,
                        url: format!("127.0.0.1:{port}"),
                    });
                }
                if child.try_wait().expect("poll nats-server").is_some() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "nats-server did not listen in time"
                );
                sleep(Duration::from_millis(20)).await;
            }
        }
        panic!("nats-server lost its port to another process five times in a row");
    }

    fn unavailable(required: bool, reason: &str) -> Option<Self> {
        assert!(
            !required,
            "CK_REQUIRE_NATS_SERVER=1 but no suitable nats-server >= 2.10 is available: {reason}"
        );
        eprintln!("nats-server-absent: skipped ({reason})");
        None
    }
}

fn ports_file_written(directory: &std::path::Path, suffix: &str) -> bool {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(suffix))
        })
        .unwrap_or(false)
}

/// A port a parallel test's server already holds must not become this
/// fixture's URL: this server exits on the bind failure, and a probe would
/// reach the other server, which goes away when its test ends.
#[tokio::test]
async fn a_port_taken_before_the_server_binds_is_retried() {
    let Some(holder) = TestServer::open().await else {
        return;
    };
    let taken = holder
        .url
        .rsplit(':')
        .next()
        .and_then(|port| port.parse::<u16>().ok())
        .expect("holder port");
    let server = TestServer::start_on(None, Some(taken))
        .await
        .expect("the server was available a moment ago");
    assert_ne!(server.url, holder.url);
    drop(holder);
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    drop(admin);
}

#[test]
#[should_panic(expected = "CK_REQUIRE_NATS_SERVER=1")]
fn unavailable_required_server_panics_instead_of_skipping() {
    let _ = TestServer::unavailable(true, "server unavailable in this fixture");
}

fn permission_config(port: u16, directory: &TempDir) -> String {
    let store_path = directory.path().join("store");
    let store = store_path.display();
    format!(
        r#"
port: {port}
jetstream {{ store_dir: "{store}" }}
authorization {{
  users: [
    {{ user: "admin", password: "admin" }},
    {{
      user: "participant",
      password: "participant",
      permissions: {{
        publish: {{ allow: [
          "$JS.API.CONSUMER.INFO.CK_BOX_ROOM.c_agent",
          "$JS.API.CONSUMER.INFO.CK_BOX_WAKE.c_agent",
          "$JS.API.CONSUMER.INFO.CK_BOX_PEER.c_agent",
          "$JS.API.CONSUMER.INFO.CK_BOX_EFFECT.c_agent"
        ] }},
        subscribe: {{ allow: ["_INBOX.{PARTICIPANT_PUBLIC}.>"] }}
      }}
    }}
  ]
}}
"#
    )
}

fn server_at_least_2_10(version: &str) -> bool {
    let Some(version) = version
        .split_whitespace()
        .find_map(|word| word.strip_prefix('v'))
    else {
        return false;
    };
    let mut parts = version.split('.');
    let major = parts.next().and_then(|part| part.parse::<u32>().ok());
    let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
    matches!((major, minor), (Some(major), Some(minor)) if major > 2 || major == 2 && minor >= 10)
}

async fn connect(url: &str, credential_public: &str) -> NatsConnection {
    NatsConnection::connect(
        url,
        ConnectOptions::new().request_timeout(Some(Duration::from_millis(300))),
        ConnectConfig::new(credential_public).expect("valid fixture public key"),
    )
    .await
    .expect("connect to fixture")
}

async fn connect_admin(url: &str) -> NatsConnection {
    NatsConnection::connect(
        url,
        ConnectOptions::with_user_and_password("admin".into(), "admin".into())
            .request_timeout(Some(Duration::from_millis(300))),
        ConnectConfig::new(ADMIN_PUBLIC).expect("valid admin public key"),
    )
    .await
    .expect("connect admin")
}

async fn create_stream_and_consumer(
    connection: &NatsConnection,
    stream_name: &str,
    subject: &str,
    filter_subject: &str,
    durable: &str,
    max_deliver: i64,
    ack_wait: Duration,
) {
    let stream = connection
        .jetstream()
        .create_stream(stream::Config {
            name: stream_name.into(),
            subjects: vec![subject.into()],
            storage: stream::StorageType::File,
            ..Default::default()
        })
        .await
        .expect("create stream");
    stream
        .create_consumer(pull::Config {
            durable_name: Some(durable.into()),
            ack_policy: AckPolicy::Explicit,
            ack_wait,
            max_deliver,
            filter_subject: filter_subject.into(),
            ..Default::default()
        })
        .await
        .expect("create durable consumer");
}

async fn next_claim(queue: &crate::NatsWorkQueue) -> ClaimOutcome {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match queue.claim().await.expect("claim work item") {
            ClaimOutcome::Empty if Instant::now() < deadline => {
                sleep(Duration::from_millis(20)).await
            }
            outcome => return outcome,
        }
    }
}

fn digest(value: &str) -> ContentDigest {
    ContentDigest::of_bytes(value.as_bytes())
}

#[tokio::test]
async fn publish_reports_jetstream_duplicates() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let subject = "ck.box.peer.agent.s.deliver";
    create_stream_and_consumer(
        &admin,
        "CK_BOX_PEER",
        subject,
        subject,
        "c_agent",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let stream = admin.stream("CK_BOX_PEER");
    let first = stream
        .publish(subject, "same-id", digest("first"), Headers::new())
        .await
        .unwrap();
    let duplicate = stream
        .publish(subject, "same-id", digest("second"), Headers::new())
        .await
        .unwrap();
    assert!(!first.duplicate());
    assert!(duplicate.duplicate());
    assert_eq!(duplicate.stream_sequence(), first.stream_sequence());
    let mut cursor = stream.consumer(DurableOwner::Agent("agent")).await.unwrap();
    let delivery = cursor.next().await.unwrap().unwrap();
    assert_eq!(delivery.stream_seq, first.stream_sequence());
    assert_eq!(delivery.message.digest, digest("first"));
    cursor.ack().await.unwrap();
    let info = admin
        .jetstream()
        .get_stream("CK_BOX_PEER")
        .await
        .unwrap()
        .info()
        .await
        .unwrap()
        .clone();
    assert_eq!(info.state.messages, 1);
}

#[tokio::test]
async fn pull_cursor_can_term_undecodable_delivery() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let subject = "ck.box.peer.agent.s.deliver";
    create_stream_and_consumer(
        &admin,
        "CK_BOX_PEER",
        subject,
        subject,
        "c_agent",
        -1,
        Duration::from_millis(75),
    )
    .await;
    let mut consumer = admin
        .jetstream()
        .get_consumer_from_stream::<pull::Config, _, _>("c_agent", "CK_BOX_PEER")
        .await
        .expect("get durable info");
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(
        crate::codec::CONTENT_DIGEST_HEADER,
        digest("bad").to_string(),
    );
    let malformed = admin
        .jetstream()
        .publish_with_headers(subject, headers, Bytes::new())
        .await
        .expect("publish without Nats-Msg-Id")
        .await
        .expect("store malformed message");
    let stream = admin.stream("CK_BOX_PEER");
    let mut cursor = stream
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind reader cursor");

    let missing_id = BusError::absent("header Nats-Msg-Id");
    assert_eq!(cursor.next().await.unwrap_err(), missing_id);
    assert_eq!(
        cursor.ack().await.unwrap_err(),
        BusError::absent("in-flight stream delivery")
    );
    assert_eq!(consumer.info().await.unwrap().num_ack_pending, 1);

    let pulled = cursor
        .next_or_undecodable()
        .await
        .expect("pull after ack wait")
        .expect("redelivery of the malformed message");
    let Pulled::Undecodable(undecodable) = pulled else {
        panic!("expected an undecodable message, got {pulled:?}");
    };
    assert_eq!(undecodable.stream_seq, malformed.sequence);
    assert_eq!(undecodable.delivery_count, 2);
    assert_eq!(undecodable.subject, subject);
    assert_eq!(undecodable.error, missing_id);
    cursor
        .term(Some("missing_message_id"))
        .await
        .expect("terminate the undecodable message");
    assert_eq!(consumer.info().await.unwrap().num_ack_pending, 0);

    let genuine = stream
        .publish(subject, "genuine", digest("genuine"), Headers::new())
        .await
        .expect("store following genuine message");
    let pulled = cursor.next_or_undecodable().await.unwrap().unwrap();
    let Pulled::Delivery(delivery) = pulled else {
        panic!("expected a decoded delivery, got {pulled:?}");
    };
    assert_eq!(delivery.stream_seq, genuine.stream_sequence());
    assert_eq!(delivery.message.id, "genuine");
    cursor.ack().await.unwrap();
}

#[tokio::test]
async fn pull_cursor_expires_empty_fetch_at_configured_duration() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let subject = "ck.box.peer.agent.s.deliver";
    create_stream_and_consumer(
        &admin,
        "CK_BOX_PEER",
        subject,
        subject,
        "c_agent",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let expires = Duration::from_millis(75);
    let mut cursor = admin
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind reader cursor")
        .with_pull_expires(expires);
    let started = Instant::now();
    // The default fetch expires at the connection timeout (2 seconds).
    let delivery = tokio::time::timeout(Duration::from_secs(1), cursor.next())
        .await
        .expect("empty fetch should finish before the default expiry")
        .expect("pull from empty durable");
    assert!(delivery.is_none());
    assert!(started.elapsed() >= expires, "empty fetch returned early");

    let mut cursor = cursor.with_pull_expires(Duration::ZERO);
    assert!(tokio::time::timeout(Duration::from_secs(1), cursor.next())
        .await
        .expect("zero expiry should be clamped to a bounded fetch")
        .expect("pull with clamped expiry")
        .is_none());
}

#[tokio::test]
async fn pull_cursor_drops_forged_inbox_delivery_without_replying() {
    use futures_util::StreamExt;

    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let reader = connect(&server.url, "UREADER").await;
    let subject = "ck.box.peer.agent.s.deliver";
    create_stream_and_consumer(
        &admin,
        "CK_BOX_PEER",
        subject,
        subject,
        "c_agent",
        -1,
        // The client ends its first pull in the background. Until the server has
        // heard of it, it can still send the genuine message there, where nobody
        // listens any more. It sends it again after this time, and the second
        // pull has to be open then.
        Duration::from_secs(2),
    )
    .await;
    create_stream_and_consumer(
        &admin,
        "CK_FOREIGN",
        "foreign.deliver",
        "foreign.deliver",
        "foreign",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let forged_receipt = admin
        .stream("CK_FOREIGN")
        .publish(
            "foreign.deliver",
            "forged",
            digest("forged"),
            Headers::new(),
        )
        .await
        .expect("store a well-formed foreign delivery");
    assert!(!forged_receipt.duplicate());

    let mut cursor = reader
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind reader cursor")
        // On a busy computer the genuine message can arrive after the usual pull
        // has run out.
        .with_pull_expires(Duration::from_secs(20));
    let client = admin.client();
    let mut pulls = client
        .subscribe("$JS.API.CONSUMER.MSG.NEXT.CK_BOX_PEER.c_agent")
        .await
        .expect("observe pull requests");
    let mut foreign_replies = client
        .subscribe("$JS.ACK.CK_FOREIGN.>")
        .await
        .expect("observe any attempt to settle the forged delivery");
    // A flush only hands the subscriptions to the socket. The answer to a later request on
    // the same connection shows that the server has them: otherwise the cursor's first pull,
    // on another connection, can get there first and is never seen here.
    admin
        .jetstream()
        .query_account()
        .await
        .expect("the server has both subscriptions");
    let dropped_before = reader.forged_deliveries_dropped();

    let delivery = {
        let pull = cursor.next();
        tokio::pin!(pull);
        let inject = async {
            let inbox = pulls.next().await.unwrap().reply.unwrap();
            // The foreign server delivery carries valid headers and its own
            // stream's ack metadata onto the target cursor's actual inbox.
            client
                .publish_with_reply(
                    "$JS.API.CONSUMER.MSG.NEXT.CK_FOREIGN.foreign",
                    inbox.clone(),
                    Bytes::from_static(br#"{"batch":1,"no_wait":true}"#),
                )
                .await
                .expect("deliver the foreign message into the cursor inbox");
            client.flush().await.expect("flush the foreign pull");

            let retry_inbox = pulls.next().await.unwrap().reply.unwrap();
            assert_ne!(retry_inbox, inbox, "the cursor must issue a fresh pull");
            reader
                .client()
                .flush()
                .await
                .expect("flush reader commands");
            let receipt = admin
                .stream("CK_BOX_PEER")
                .publish(subject, "genuine", digest("genuine"), Headers::new())
                .await
                .expect("publish genuine delivery after the retry");
            assert!(!receipt.duplicate());
        };
        // If the original pull accepts the foreign delivery, fail on its
        // message ID rather than waiting for a retry that will never happen.
        tokio::select! {
            delivery = &mut pull => delivery,
            () = inject => pull.await,
        }
        .expect("pull succeeds")
        .expect("delivery")
    };
    assert_eq!(delivery.message.id, "genuine");
    assert_eq!(reader.forged_deliveries_dropped(), dropped_before + 1);
    cursor.ack().await.expect("ack only the genuine delivery");
    assert!(
        tokio::time::timeout(Duration::from_millis(100), foreign_replies.next())
            .await
            .is_err(),
        "the forged delivery's reply subject must receive nothing"
    );
}

#[tokio::test]
async fn unfiltered_cursor_requires_stream_info_but_filtered_cursor_does_not() {
    let grant = [
        AllowEntry {
            principal: Principal::Participant,
            operation: Operation::Publish,
            subject: "$JS.API.CONSUMER.INFO.CK_FILTERED.c_agent".into(),
        },
        AllowEntry {
            principal: Principal::Participant,
            operation: Operation::Publish,
            subject: "$JS.API.CONSUMER.INFO.CK_UNFILTERED.c_agent".into(),
        },
        AllowEntry {
            principal: Principal::Participant,
            operation: Operation::Subscribe,
            subject: "_INBOX.UREADER.>".into(),
        },
    ];
    let render =
        |port: u16, directory: &TempDir| grant_users_config(port, directory, &[("reader", &grant)]);
    let Some(server) = TestServer::with_config(&render).await else {
        return;
    };
    let admin = connect_admin(&server.url).await;
    create_stream_and_consumer(
        &admin,
        "CK_FILTERED",
        "filtered.one",
        "filtered.one",
        "c_agent",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let unfiltered = admin
        .jetstream()
        .create_stream(stream::Config {
            name: "CK_UNFILTERED".into(),
            subjects: vec!["events.one".into(), "events.two".into()],
            storage: stream::StorageType::File,
            ..Default::default()
        })
        .await
        .expect("create unfiltered stream");
    unfiltered
        .create_consumer(pull::Config {
            durable_name: Some("c_agent".into()),
            ack_policy: AckPolicy::Explicit,
            ack_wait: Duration::from_secs(30),
            max_deliver: -1,
            ..Default::default()
        })
        .await
        .expect("create unfiltered durable");

    let reader = connect_user(&server.url, "reader", "UREADER").await;
    reader
        .stream("CK_FILTERED")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("a filtered durable needs no stream-info permission");
    let error = reader
        .stream("CK_UNFILTERED")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .err()
        .expect("an unfiltered durable must fail closed without stream info");
    let BusError::Denied { subject, reason } = error else {
        panic!("missing stream-info permission must be denied: {error:?}");
    };
    assert_eq!(subject, "$JS.API.STREAM.INFO.CK_UNFILTERED");
    for expected in [
        "c_agent",
        "CK_UNFILTERED",
        "$JS.API.STREAM.INFO.CK_UNFILTERED",
        "permission",
    ] {
        assert!(
            reason.contains(expected),
            "bind error must name {expected}: {reason}"
        );
    }

    let receipt = admin
        .stream("CK_UNFILTERED")
        .publish("events.two", "genuine", digest("genuine"), Headers::new())
        .await
        .expect("publish to the stream's second subject");
    assert!(!receipt.duplicate());
    let mut cursor = admin
        .stream("CK_UNFILTERED")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("stream-info permission binds an unfiltered durable");
    let delivery = cursor.next().await.expect("pull").expect("delivery");
    assert_eq!(delivery.message.subject, "events.two");
    assert_eq!(delivery.message.id, "genuine");
    cursor.ack().await.expect("ack genuine delivery");
}

#[tokio::test]
async fn configured_connection_generates_only_credential_scoped_inboxes() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let connection = connect(&server.url, "UCREDENTIAL").await;
    assert!(connection
        .client()
        .new_inbox()
        .as_str()
        .starts_with("_INBOX.UCREDENTIAL."));
}

#[tokio::test]
async fn durable_cursor_survives_restart_and_credential_rekey() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    create_stream_and_consumer(
        &admin,
        "CK_BOX_PEER",
        "ck.box.peer.agent.*.deliver",
        "ck.box.peer.agent.*.deliver",
        "c_agent",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let publisher = admin.stream("CK_BOX_PEER");

    assert!(!publisher
        .publish(
            "ck.box.peer.agent.s.deliver",
            "m1",
            digest("m1"),
            Headers::new(),
        )
        .await
        .expect("publish first")
        .duplicate());
    let original = connect(&server.url, "UORIGINAL").await;
    let mut cursor = original
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind original cursor");
    let first = cursor
        .next()
        .await
        .expect("next first")
        .expect("first item");
    assert_eq!(first.message.id, "m1");
    cursor.ack().await.expect("ack first");
    drop(cursor);
    drop(original);

    assert!(!publisher
        .publish(
            "ck.box.peer.agent.s.deliver",
            "m2",
            digest("m2"),
            Headers::new(),
        )
        .await
        .expect("publish second")
        .duplicate());
    let restarted = connect(&server.url, "UORIGINAL").await;
    let mut cursor = restarted
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind after restart");
    let second = cursor
        .next()
        .await
        .expect("next second")
        .expect("second item");
    assert_eq!(second.message.id, "m2");
    cursor.ack().await.expect("ack second");
    drop(cursor);
    drop(restarted);

    assert!(!publisher
        .publish(
            "ck.box.peer.agent.s.deliver",
            "m3",
            digest("m3"),
            Headers::new(),
        )
        .await
        .expect("publish third")
        .duplicate());
    let rekeyed = connect(&server.url, "UREKEYED").await;
    let mut cursor = rekeyed
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind after re-key");
    let third = cursor
        .next()
        .await
        .expect("next third")
        .expect("third item");
    assert_eq!(third.message.id, "m3");
    assert!(third.stream_seq > second.stream_seq);
    cursor.ack().await.expect("ack third");
}

#[tokio::test]
async fn register_round_trips_absence_revisions_snapshot_and_updates() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    admin
        .jetstream()
        .create_key_value(kv::Config {
            bucket: "CK_BOX_CENSUS".into(),
            history: 1,
            ..Default::default()
        })
        .await
        .expect("create census bucket");
    let register = admin
        .register("CK_BOX_CENSUS")
        .await
        .expect("bind census bucket");
    assert!(matches!(
        register.get("missing").await,
        Err(BusError::Absent { .. })
    ));
    let first_revision = register
        .put("module.a", Vec::new())
        .await
        .expect("put empty value");
    let empty = register.get("module.a").await.expect("get empty value");
    assert!(empty.value.is_empty());
    assert_eq!(empty.revision, first_revision);

    let mut watch = register.watch("module.").await.expect("watch prefix");
    assert!(!watch.has_snapshot());
    let snapshot = watch.next().await.expect("initial snapshot");
    assert!(matches!(
        snapshot,
        WatchEvent::Snapshot { entries, .. }
            if entries.len() == 1 && entries[0].key == "module.a"
    ));
    assert!(watch.has_snapshot());

    let second_revision = register
        .put("module.a", b"updated".to_vec())
        .await
        .expect("update value");
    let update = tokio::time::timeout(Duration::from_secs(2), watch.next())
        .await
        .expect("watch update timeout")
        .expect("watch update");
    assert!(matches!(
        update,
        WatchEvent::Update(RegisterUpdate::Put(entry))
            if entry.value == b"updated" && entry.revision == second_revision
    ));
    let tombstone = register.delete("module.a").await.expect("delete value");
    assert!(tombstone.revision > second_revision);
    assert!(matches!(
        register.get("module.a").await,
        Err(BusError::Absent { .. })
    ));
}

#[tokio::test]
async fn register_watches_select_keys_by_the_shared_prefix_rules() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let register = create_watched_bucket(&admin).await;
    tokio::time::timeout(
        Duration::from_secs(10),
        check_register_watch_prefixes(&register),
    )
    .await
    .expect("every expected update arrives")
    .unwrap();
}

/// Another writer puts a new value as soon as the delete marker is stored. With
/// one retained revision, the marker is gone by the time of any later read.
#[tokio::test]
async fn register_delete_returns_the_revision_of_its_own_marker() {
    use futures_util::StreamExt;

    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let register = create_watched_bucket(&admin).await;
    let first = register.put("module.a", b"old".to_vec()).await.unwrap();

    let other = connect(&server.url, "UOTHER").await;
    let mut markers = other
        .client()
        .subscribe("$KV.CK_WATCHED.module.a")
        .await
        .unwrap();
    let mut requests = other.client().subscribe("$JS.API.>").await.unwrap();
    // Seeing its own request here proves that both subscriptions are active.
    let other_register = other.register("CK_WATCHED").await.unwrap();
    requests.next().await.unwrap();

    let (tombstone, second) = tokio::join!(register.delete("module.a"), async {
        markers.next().await.unwrap();
        other_register
            .put("module.a", b"new".to_vec())
            .await
            .unwrap()
    });
    assert_eq!(tombstone.unwrap().revision.0, first.0 + 1);
    assert_eq!(second.0, first.0 + 2);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), requests.next())
            .await
            .is_err(),
        "the acknowledgement names the revision, so a delete needs no further request"
    );
}

/// A server whose `CK_WATCHED` bucket holds `module.a` and then `module.b`.
async fn server_with_two_watched_keys() -> Option<(TestServer, crate::NatsRegister)> {
    let server = TestServer::open().await?;
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let register = create_watched_bucket(&admin).await;
    for key in ["module.a", "module.b"] {
        register.put(key, b"first".to_vec()).await.unwrap();
    }
    Some((server, register))
}

/// The keys and revisions of the snapshot that a new watch starts with.
async fn snapshot_of(watch: &mut crate::NatsRegisterWatch) -> Vec<(String, u64)> {
    match watch.next().await.expect("initial snapshot") {
        WatchEvent::Snapshot { entries, .. } => entries
            .into_iter()
            .map(|entry| (entry.key, entry.revision.0))
            .collect(),
        event => panic!("expected a snapshot, got {event:?}"),
    }
}

/// Opens a watch of `module.` while `during` runs, which has to end before the
/// snapshot can be complete.
async fn watch_opened_during(
    register: &crate::NatsRegister,
    during: impl std::future::Future<Output = ()>,
) -> Result<crate::NatsRegisterWatch, BusError> {
    tokio::time::timeout(Duration::from_secs(60), async {
        let opening = register.watch("module.");
        tokio::pin!(opening);
        tokio::select! {
            biased;
            opened = &mut opening => panic!(
                "the watch opened too early, with the error {:?}",
                opened.err()
            ),
            () = during => {}
        }
        opening.await
    })
    .await
    .expect("the watch opens or fails")
}

/// Waits until a watch on `connection` has accepted the entry at `revision`.
async fn wait_until_accepted(connection: &NatsConnection, revision: u64) {
    connection
        .accepted_revision
        .subscribe()
        .wait_for(|accepted| *accepted == revision)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_register_snapshot_waits_for_entries_that_are_still_pending() {
    for already_passed in [0, 1] {
        let Some((server, _register)) = server_with_two_watched_keys().await else {
            return;
        };
        let deliveries = Arc::new(HeldDeliveries::passing(already_passed));
        let proxy = OutageProxy::holding_deliveries(&server.url, deliveries.clone()).await;
        let connection = connect(&proxy.url, "UPAUSED").await;
        let register = connection.register("CK_WATCHED").await.unwrap();
        let watch = watch_opened_during(&register, async {
            wait_until_accepted(&connection, already_passed as u64).await;
            deliveries.wait_until_waiting(2 - already_passed).await;
            sleep(Duration::from_millis(300)).await;
            deliveries.passes.add_permits(2);
        });
        let mut watch = watch.await.expect("the snapshot completes after the pause");
        assert_eq!(
            snapshot_of(&mut watch).await,
            [("module.a".to_owned(), 1), ("module.b".to_owned(), 2)],
            "{already_passed} entries arrived before the pause"
        );
    }
}

/// Opens a watch that loses its connection after `module.a` and before
/// `module.b`, and returns its snapshot. `during_outage` runs before the client
/// can connect again.
async fn snapshot_across_outage(
    server: &TestServer,
    during_outage: impl std::future::Future<Output = ()>,
) -> Vec<(String, u64)> {
    let deliveries = Arc::new(HeldDeliveries::passing(1));
    let proxy = OutageProxy::holding_deliveries(&server.url, deliveries.clone()).await;
    let connection = connect(&proxy.url, "UOUTAGE").await;
    let register = connection.register("CK_WATCHED").await.unwrap();
    let watch = watch_opened_during(&register, async {
        wait_until_accepted(&connection, 1).await;
        proxy.cut();
        during_outage.await;
        deliveries.passes.add_permits(10);
        proxy.restore();
    });
    let mut watch = watch
        .await
        .expect("the snapshot completes after the outage");
    snapshot_of(&mut watch).await
}

/// Removes the keys that `filter` selects from `CK_WATCHED`, and leaves no
/// marker that could tell a watch.
async fn purge_watched_keys(server: &TestServer, filter: &str) {
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let stream = admin.jetstream().get_stream("KV_CK_WATCHED").await.unwrap();
    stream
        .purge()
        .filter(format!("$KV.CK_WATCHED.{filter}"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_register_snapshot_ends_when_its_pending_entry_is_removed() {
    let Some((server, _register)) = server_with_two_watched_keys().await else {
        return;
    };
    let snapshot = snapshot_across_outage(&server, purge_watched_keys(&server, "module.b")).await;
    assert_eq!(snapshot, [("module.a".to_owned(), 1)]);
}

/// The consumer that replaces the lost one has nothing to deliver, so no entry
/// marks the end of the snapshot.
#[tokio::test]
async fn a_register_snapshot_ends_when_every_key_is_removed() {
    let Some((server, _register)) = server_with_two_watched_keys().await else {
        return;
    };
    let snapshot = snapshot_across_outage(&server, purge_watched_keys(&server, "module.>")).await;
    assert!(snapshot.is_empty(), "{snapshot:?}");
}

/// `module.a` was read before the outage. It never existed at the same time as
/// the new value of `module.b`.
#[tokio::test]
async fn a_register_snapshot_drops_a_key_that_is_removed_after_it_was_read() {
    let Some((server, register)) = server_with_two_watched_keys().await else {
        return;
    };
    let snapshot = snapshot_across_outage(&server, async {
        purge_watched_keys(&server, "module.a").await;
        register.put("module.b", b"second".to_vec()).await.unwrap();
    })
    .await;
    assert_eq!(snapshot, [("module.b".to_owned(), 3)]);
}

/// The write arrives on the same consumer, because the two entries before it say
/// that another one is pending.
#[tokio::test]
async fn a_register_snapshot_has_only_the_last_revision_of_a_key() {
    let Some((server, direct)) = server_with_two_watched_keys().await else {
        return;
    };
    let deliveries = Arc::new(HeldDeliveries::passing(2).claiming_more(2));
    let proxy = OutageProxy::holding_deliveries(&server.url, deliveries.clone()).await;
    let connection = connect(&proxy.url, "UREWRITTEN").await;
    let register = connection.register("CK_WATCHED").await.unwrap();
    let watch = watch_opened_during(&register, async {
        wait_until_accepted(&connection, 2).await;
        direct.put("module.a", b"second".to_vec()).await.unwrap();
        deliveries.passes.add_permits(1);
    });
    assert_eq!(
        snapshot_of(&mut watch.await.unwrap()).await,
        [("module.b".to_owned(), 2), ("module.a".to_owned(), 3)]
    );
}

/// Every entry says that another one is pending, as when writers are always
/// ahead of the watch, and none of them comes late.
#[tokio::test]
async fn a_register_watch_that_never_catches_up_is_unavailable() {
    let Some((server, direct)) = server_with_two_watched_keys().await else {
        return;
    };
    let deliveries = HeldDeliveries::passing(Semaphore::MAX_PERMITS).claiming_more(usize::MAX);
    let proxy = OutageProxy::holding_deliveries(&server.url, Arc::new(deliveries)).await;
    let connection = connect(&proxy.url, "UBEHIND").await;
    let register = connection.register("CK_WATCHED").await.unwrap();
    let writer = async {
        loop {
            direct.put("module.a", b"again".to_vec()).await.unwrap();
            sleep(Duration::from_millis(50)).await;
        }
    };
    let opened = tokio::select! {
        opened = tokio::time::timeout(Duration::from_secs(60), register.watch("module.")) => {
            opened.expect("the watch gives up while the writing goes on")
        }
        () = writer => unreachable!("the writer never stops"),
    };
    let error = opened.err().expect("the snapshot is never complete");
    assert!(
        matches!(
            &error,
            BusError::Unavailable { reason, .. } if reason.contains("timed out before its snapshot")
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_register_watch_whose_snapshot_stalls_is_unavailable() {
    let Some((server, _register)) = server_with_two_watched_keys().await else {
        return;
    };
    let deliveries = Arc::new(HeldDeliveries::passing(1));
    let proxy = OutageProxy::holding_deliveries(&server.url, deliveries).await;
    let connection = connect(&proxy.url, "USTALLED").await;
    let register = connection.register("CK_WATCHED").await.unwrap();
    let error = register
        .watch("module.")
        .await
        .err()
        .expect("the second entry never arrives");
    assert!(
        matches!(
            &error,
            BusError::Unavailable { reason, .. } if reason.contains("timed out before its snapshot")
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_register_watch_whose_connection_ends_before_its_snapshot_is_unavailable() {
    let Some((server, _register)) = server_with_two_watched_keys().await else {
        return;
    };
    let deliveries = Arc::new(HeldDeliveries::passing(1));
    let proxy = OutageProxy::holding_deliveries(&server.url, deliveries).await;
    let connection = NatsConnection::connect(
        &proxy.url,
        ConnectOptions::new().max_reconnects(1),
        ConnectConfig::new("UENDED").unwrap(),
    )
    .await
    .unwrap();
    let register = connection.register("CK_WATCHED").await.unwrap();
    let watch = watch_opened_during(&register, async {
        wait_until_accepted(&connection, 1).await;
        proxy.cut();
    });
    let error = watch
        .await
        .err()
        .expect("the connection ends before the second entry");
    assert!(
        matches!(&error, BusError::Unavailable { reason, .. } if reason == "register watch ended"),
        "{error:?}"
    );
}

/// The watcher (`admin`, unrestricted) and a second user, `foreign`, who may
/// only read its own `FOREIGN` bucket's stream, create consumers on it, and
/// receive replies on its own inbox. It holds no grant on the watcher's
/// bucket or inbox.
fn foreign_consumer_config(port: u16, directory: &TempDir) -> String {
    let store_path = directory.path().join("store");
    let store = store_path.display();
    format!(
        r#"
port: {port}
jetstream {{ store_dir: "{store}" }}
authorization {{
  users: [
    {{ user: "admin", password: "admin" }},
    {{
      user: "foreign",
      password: "foreign",
      permissions: {{
        publish: {{ allow: [
          "$JS.API.STREAM.INFO.KV_FOREIGN",
          "$JS.API.CONSUMER.CREATE.KV_FOREIGN",
          "$JS.API.CONSUMER.CREATE.KV_FOREIGN.>"
        ] }},
        subscribe: {{ allow: ["_INBOX.UFOREIGN.>"] }}
      }}
    }}
  ]
}}
"#
    )
}

/// Points a push consumer on the `FOREIGN` bucket, created by the `foreign`
/// user, at the delivery subject of the one consumer the watch created on
/// `KV_CK_WATCHED`, then drives the watch until it has dropped that delivery.
/// The delivery keeps its own subject, `$KV.FOREIGN.<key>`, and the foreign
/// stream's acknowledgement reply.
async fn deliver_foreign_message_into(
    server: &TestServer,
    admin: &NatsConnection,
    watch: &mut crate::NatsRegisterWatch,
) {
    use futures_util::StreamExt;

    let foreign_bucket = admin
        .jetstream()
        .create_key_value(kv::Config {
            bucket: "FOREIGN".into(),
            history: 1,
            ..Default::default()
        })
        .await
        .expect("create foreign bucket");
    foreign_bucket
        .put("module.forged", Bytes::from_static(b"forged"))
        .await
        .expect("put foreign value");

    // Read the delivery subject from the consumer info the watch created.
    let watched = admin
        .jetstream()
        .get_stream("KV_CK_WATCHED")
        .await
        .expect("watched stream");
    let consumers = watched
        .consumers()
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("list watch consumers");
    assert_eq!(consumers.len(), 1, "the watch created one consumer");
    let target = consumers[0]
        .config
        .deliver_subject
        .clone()
        .expect("the watch consumer pushes to an inbox");

    let foreign = connect_user(&server.url, "foreign", "UFOREIGN").await;
    foreign
        .jetstream()
        .create_consumer_on_stream(
            async_nats::jetstream::consumer::push::Config {
                deliver_subject: target,
                filter_subject: "$KV.FOREIGN.>".into(),
                ack_policy: AckPolicy::None,
                ..Default::default()
            },
            "KV_FOREIGN",
        )
        .await
        .expect("the server lets the foreign user deliver to any subject");

    let deadline = Instant::now() + Duration::from_secs(3);
    while admin.forged_deliveries_dropped() == 0 {
        assert!(
            Instant::now() < deadline,
            "the watch never dropped the foreign delivery"
        );
        let yielded = tokio::time::timeout(Duration::from_millis(100), watch.next()).await;
        assert!(
            yielded.is_err(),
            "the foreign delivery must yield nothing, got {yielded:?}"
        );
    }
    assert_eq!(admin.forged_deliveries_dropped(), 1);
}

async fn create_watched_bucket(admin: &NatsConnection) -> crate::NatsRegister {
    admin
        .jetstream()
        .create_key_value(kv::Config {
            bucket: "CK_WATCHED".into(),
            history: 1,
            ..Default::default()
        })
        .await
        .expect("create watched bucket");
    admin
        .register("CK_WATCHED")
        .await
        .expect("bind watched bucket")
}

async fn next_update(watch: &mut crate::NatsRegisterWatch) -> RegisterUpdate {
    match tokio::time::timeout(Duration::from_secs(3), watch.next())
        .await
        .expect("watch update timeout")
        .expect("watch update")
    {
        WatchEvent::Update(update) => update,
        event => panic!("expected an update, got {event:?}"),
    }
}

async fn open_watch_before_bucket_reset(admin: &NatsConnection) -> crate::NatsRegisterWatch {
    let register = create_watched_bucket(admin).await;
    for key in ["module.old_a", "module.old_b", "module.old_c"] {
        register.put(key, b"old".to_vec()).await.unwrap();
    }
    let mut watch = register.watch("module.").await.unwrap();
    assert!(matches!(
        watch.next().await.unwrap(),
        WatchEvent::Snapshot { entries, .. } if entries.len() == 3
    ));
    watch
}

async fn expect_bucket_heartbeat_loss(watch: &mut crate::NatsRegisterWatch) {
    let error = tokio::time::timeout(Duration::from_secs(20), watch.next_change())
        .await
        .expect("deleted consumer should stop sending heartbeats")
        .unwrap_err();
    assert!(
        matches!(error, BusError::Unavailable { reason, .. } if reason.contains("idle heartbeats"))
    );
}

async fn expect_replacement_bucket_entries(
    admin: &NatsConnection,
    watch: &mut crate::NatsRegisterWatch,
) {
    use crate::NatsRegisterWatchChange;

    let change = tokio::time::timeout(Duration::from_secs(6), watch.next_change())
        .await
        .expect("watch should signal bucket reset before delivering its entries")
        .unwrap();
    assert_eq!(
        change,
        NatsRegisterWatchChange::BucketReset {
            bucket: "CK_WATCHED".into(),
        }
    );
    assert!(matches!(
        next_update(watch).await,
        RegisterUpdate::Put(entry)
            if entry.key == "module.new" && entry.value == b"replacement" && entry.revision.0 == 1
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), watch.next_change())
            .await
            .is_err(),
        "no other entries in the new bucket"
    );
    let register = admin.register("CK_WATCHED").await.unwrap();
    let revision = register.put("module.live", b"live".to_vec()).await.unwrap();
    assert!(matches!(
        next_update(watch).await,
        RegisterUpdate::Put(entry) if entry.key == "module.live" && entry.revision == revision
    ));
}

#[tokio::test]
async fn register_bucket_reset_delivers_replacement_entries() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let mut watch = open_watch_before_bucket_reset(&admin).await;
    admin
        .jetstream()
        .delete_key_value("CK_WATCHED")
        .await
        .unwrap();
    let replacement = create_watched_bucket(&admin).await;
    replacement
        .put("module.new", b"replacement".to_vec())
        .await
        .unwrap();
    expect_bucket_heartbeat_loss(&mut watch).await;
    expect_replacement_bucket_entries(&admin, &mut watch).await;
}

#[tokio::test]
async fn register_bucket_reset_warns_once_and_backs_off_while_missing() {
    use futures_util::StreamExt;
    use std::sync::Mutex;

    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let mut watch = open_watch_before_bucket_reset(&admin).await;
    let observer = async_nats::connect(&server.url).await.unwrap();
    let mut requests = observer
        .subscribe("$JS.API.STREAM.INFO.KV_CK_WATCHED")
        .await
        .unwrap();
    observer.flush().await.unwrap();
    admin
        .jetstream()
        .delete_key_value("CK_WATCHED")
        .await
        .unwrap();
    expect_bucket_heartbeat_loss(&mut watch).await;

    let output = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer_output = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || Capture(writer_output.clone()))
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    for _ in 0..3 {
        tokio::select! {
            biased;
            change = watch.next_change() => panic!("missing bucket must wait, got {change:?}"),
            () = async {
                tokio::time::timeout(Duration::from_secs(3), requests.next())
                    .await.expect("watch did not retry stream info").unwrap();
                assert!(tokio::time::timeout(Duration::from_millis(250), requests.next()).await.is_err(),
                    "watch sent another request without backing off");
            } => {}
        }
    }
    let logs = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    assert_eq!(
        logs.lines().count(),
        1,
        "expected one outage warning: {logs}"
    );
    assert!(
        logs.contains("WARN") && logs.contains("bucket=CK_WATCHED"),
        "{logs}"
    );

    let replacement = create_watched_bucket(&admin).await;
    replacement
        .put("module.new", b"replacement".to_vec())
        .await
        .unwrap();
    expect_replacement_bucket_entries(&admin, &mut watch).await;
}

/// A push consumer on another bucket delivering into a register watch's
/// inbox is dropped and counted, never parsed, and the watch carries on.
#[tokio::test]
async fn a_foreign_delivery_into_a_register_watch_is_dropped_and_counted() {
    let Some(server) = TestServer::with_config(&foreign_consumer_config).await else {
        return;
    };
    let admin = connect_admin(&server.url).await;
    let register = create_watched_bucket(&admin).await;
    let first = register
        .put("module.a", b"one".to_vec())
        .await
        .expect("put watched value");
    let mut watch = register.watch("module.").await.expect("watch prefix");
    assert!(matches!(
        watch.next().await.expect("initial snapshot"),
        WatchEvent::Snapshot { entries, revision }
            if entries.len() == 1 && entries[0].key == "module.a" && revision == first
    ));

    deliver_foreign_message_into(&server, &admin, &mut watch).await;

    let second = register
        .put("module.b", b"two".to_vec())
        .await
        .expect("put after the foreign delivery");
    assert!(matches!(
        next_update(&mut watch).await,
        RegisterUpdate::Put(entry)
            if entry.key == "module.b" && entry.value == b"two" && entry.revision == second
    ));
    let tombstone = register.delete("module.a").await.expect("delete value");
    assert!(matches!(
        next_update(&mut watch).await,
        RegisterUpdate::Delete(deleted) if deleted == tombstone
    ));
}

/// With nothing delivered yet, a foreign delivery must not become the
/// watch's resume point: the genuine changes that follow arrive in order
/// with none skipped.
#[tokio::test]
async fn a_foreign_delivery_into_an_empty_register_watch_keeps_its_resume_point() {
    let Some(server) = TestServer::with_config(&foreign_consumer_config).await else {
        return;
    };
    let admin = connect_admin(&server.url).await;
    let register = create_watched_bucket(&admin).await;
    let mut watch = register.watch("module.").await.expect("watch prefix");
    assert!(matches!(
        watch.next().await.expect("initial snapshot"),
        WatchEvent::Snapshot { entries, .. } if entries.is_empty()
    ));

    deliver_foreign_message_into(&server, &admin, &mut watch).await;

    for (key, value) in [("module.a", b"one"), ("module.b", b"two")] {
        let revision = register
            .put(key, value.to_vec())
            .await
            .expect("put after the foreign delivery");
        assert!(matches!(
            next_update(&mut watch).await,
            RegisterUpdate::Put(entry)
                if entry.key == key && entry.value == value && entry.revision == revision
        ));
    }
    assert_eq!(admin.forged_deliveries_dropped(), 1);
}

#[tokio::test]
async fn subscribe_ignores_another_operations_publish_denial() {
    use cortexkit_bus_trait::PermissionViolationSource;
    use futures_util::StreamExt;

    let Some(server) = TestServer::with_participant_permissions().await else {
        return;
    };
    let participant = connect_user(&server.url, "participant", PARTICIPANT_PUBLIC).await;
    let admin = connect_admin(&server.url).await;
    let denied_subject = "denied.publish";
    let allowed_subject = format!("_INBOX.{PARTICIPANT_PUBLIC}.allowed");
    let mut violations = participant.permission_violations();

    // Queue the publish without flushing. On this single-threaded runtime the
    // following subscribe installs its event receiver before either command's
    // server reply can be handled, so the publish denial falls in its window.
    participant
        .client()
        .publish(denied_subject, Bytes::new())
        .await
        .expect("queue publish that the server will deny asynchronously");
    let mut subscription = participant
        .subscribe(&allowed_subject)
        .await
        .expect("another operation's denial must not fail an allowed subscription");

    let violation = tokio::time::timeout(Duration::from_secs(2), violations.next_violation())
        .await
        .expect("publish denial arrives")
        .expect("read publish denial")
        .expect("permission event stream remains open");
    assert_eq!(violation.subject, denied_subject);
    assert_eq!(
        violation.reason,
        "Permissions Violation for Publish to \"denied.publish\""
    );

    let payload = Bytes::from_static(b"subscription remains live");
    admin
        .client()
        .publish(allowed_subject.clone(), payload.clone())
        .await
        .expect("admin publishes to the allowed subscription");
    admin
        .client()
        .flush()
        .await
        .expect("flush admin publication");
    let message = tokio::time::timeout(Duration::from_secs(2), subscription.next())
        .await
        .expect("allowed subscription receives a message")
        .expect("allowed subscription stays open");
    assert_eq!(message.subject.as_str(), allowed_subject);
    assert_eq!(message.payload, payload);
}

#[tokio::test]
async fn subscribe_denied_subject_returns_its_permission_violation() {
    let Some(server) = TestServer::with_participant_permissions().await else {
        return;
    };
    let participant = connect_user(&server.url, "participant", PARTICIPANT_PUBLIC).await;
    let error = participant
        .subscribe("denied.subscription")
        .await
        .expect_err("the server must deny this subscription");
    assert!(matches!(
        error,
        BusError::Denied { subject, reason }
            if subject == "denied.subscription"
                && reason == "Permissions Violation for Subscription to \"denied.subscription\""
    ));
}

#[tokio::test]
async fn workload_binding_never_creates_and_server_denials_name_subjects() {
    let Some(server) = TestServer::with_participant_permissions().await else {
        return;
    };
    let admin = connect_admin(&server.url).await;
    let workloads = [
        ("CK_BOX_ROOM", "ck.box.room.*.post", "ck.box.room.room.post"),
        (
            "CK_BOX_WAKE",
            "ck.box.wake.*.fire",
            "ck.box.wake.agent.fire",
        ),
        (
            "CK_BOX_PEER",
            "ck.box.peer.*.*.deliver",
            "ck.box.peer.agent.*.deliver",
        ),
        (
            "CK_BOX_EFFECT",
            "ck.box.effect.*.*.intent",
            "ck.box.effect.agent.*.intent",
        ),
    ];
    for (stream, subject, filter_subject) in workloads {
        create_stream_and_consumer(
            &admin,
            stream,
            subject,
            filter_subject,
            "c_agent",
            -1,
            Duration::from_secs(30),
        )
        .await;
    }

    let options =
        ConnectOptions::with_user_and_password("participant".into(), "participant".into())
            .request_timeout(Some(Duration::from_millis(300)));
    let participant = NatsConnection::connect(
        &server.url,
        options,
        ConnectConfig::new(PARTICIPANT_PUBLIC).expect("participant config"),
    )
    .await
    .expect("participant connects");
    for (stream, _, _) in workloads {
        participant
            .stream(stream)
            .consumer(DurableOwner::Agent("agent"))
            .await
            .expect("INFO-only bind succeeds");

        let create_subject = format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.c_agent_other");
        let denied = participant
            .request(&create_subject, Bytes::from_static(b"{}"))
            .await
            .expect_err("participant consumer create must be denied by the server");
        assert!(matches!(
            denied,
            BusError::Denied { subject, .. } if subject == create_subject
        ));
    }

    let default_options =
        ConnectOptions::with_user_and_password("participant".into(), "participant".into())
            .request_timeout(Some(Duration::from_millis(300)));
    let default_client = NatsConnection::connect_with_library_default(
        &server.url,
        default_options,
        ConnectConfig::new(PARTICIPANT_PUBLIC).expect("participant config"),
    )
    .await
    .expect("default-prefix client connects before subscribe is checked");
    let default_inbox = default_client.client().new_inbox().to_string();
    assert!(!default_inbox.starts_with("_INBOX.UPARTICIPANT."));
    let denied = default_client
        .subscribe(&default_inbox)
        .await
        .expect_err("server must refuse the default inbox subscription");
    assert!(matches!(
        denied,
        BusError::Denied { subject, .. } if subject == default_inbox
    ));
}

#[tokio::test]
async fn dead_letter_precedes_term_and_crash_window_keeps_original_redeliverable() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    create_stream_and_consumer(
        &admin,
        "CK_BOX_EFFECT",
        "ck.box.effect.agent.*.intent",
        "ck.box.effect.agent.*.intent",
        "c_agent",
        5,
        Duration::from_millis(150),
    )
    .await;
    create_stream_and_consumer(
        &admin,
        "CK_BOX_EFFECT_DEAD",
        "ck.box.effect.dead",
        "ck.box.effect.dead",
        "c_ckbus_dead",
        -1,
        Duration::from_secs(30),
    )
    .await;
    let effect_stream = admin.stream("CK_BOX_EFFECT");
    assert!(!effect_stream
        .publish(
            "ck.box.effect.agent.s.intent",
            "effect-1",
            digest("effect-1"),
            Headers::new(),
        )
        .await
        .expect("publish work item")
        .duplicate());

    let worker = connect(&server.url, "UWORKERONE").await;
    let queue = worker
        .work_queue("CK_BOX_EFFECT", "c_agent")
        .await
        .expect("bind work queue");
    // The consumer allows 5 deliveries; the claimant's cap is derived one below,
    // leaving the 5th as the spare that finishes a crashed dead-letter.
    assert_eq!(queue.max_deliveries(), 4);
    for expected in 1..4 {
        let ClaimOutcome::Item(item) = next_claim(&queue).await else {
            panic!("delivery {expected} should be a work item");
        };
        assert_eq!(item.delivery_count, expected);
        queue
            .nak(item.token, Duration::ZERO)
            .await
            .expect("request redelivery");
    }
    let ClaimOutcome::MaxDeliveriesExceeded(exhausted) = next_claim(&queue).await else {
        panic!("fourth delivery should report application cap exhaustion");
    };
    let record = DeadLetterRecord::from_exhaustion(&exhausted);
    let dead_stream = admin.stream("CK_BOX_EFFECT_DEAD");
    assert!(!dead_stream
        .publish(
            "ck.box.effect.dead",
            &record.message_id,
            digest("dead-letter-record"),
            record.headers(),
        )
        .await
        .expect("dead-letter publish is confirmed before term")
        .duplicate());

    // Dropping both handles simulates a worker crash after the dead-letter publish but before term().
    drop(queue);
    drop(worker);
    sleep(Duration::from_millis(250)).await;

    let restarted = connect(&server.url, "UWORKERTWO").await;
    let queue = restarted
        .work_queue("CK_BOX_EFFECT", "c_agent")
        .await
        .expect("rebind queue after crash");
    let ClaimOutcome::MaxDeliveriesExceeded(redelivered) = next_claim(&queue).await else {
        panic!("unterminated item must be redelivered after the crash point");
    };
    assert_eq!(redelivered.item.message.id, "effect-1");

    let mut dead = admin
        .stream("CK_BOX_EFFECT_DEAD")
        .consumer(DurableOwner::Agent("ckbus_dead"))
        .await
        .expect("bind dead-letter durable");
    let dead_record = dead
        .next()
        .await
        .expect("read dead letter")
        .expect("dead letter is present");
    assert_eq!(dead_record.message.id, "effect-1");
    assert_eq!(
        dead_record
            .message
            .headers
            .get("reason")
            .map(String::as_str),
        Some("max_deliveries_exceeded")
    );

    let receipt = terminally_dispose(
        &dead_stream,
        &queue,
        "box",
        &redelivered,
        digest("dead-letter-record"),
    )
    .await
    .expect("confirmed dead-letter publish precedes term");
    assert!(
        receipt.duplicate(),
        "crash retry must report the original dead letter"
    );
    assert_eq!(receipt.stream_sequence(), dead_record.stream_seq);
    dead.ack().await.expect("ack dead-letter record");
}

#[tokio::test]
async fn a_work_queue_without_a_spare_redelivery_is_refused() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    for (stream, durable, max_deliver) in [
        ("CK_BOX_UNBOUNDED", "c_unbounded", -1),
        ("CK_BOX_ONESHOT", "c_oneshot", 1),
    ] {
        let subject = format!("ck.box.{}.intent", durable);
        create_stream_and_consumer(
            &admin,
            stream,
            &subject,
            &subject,
            durable,
            max_deliver,
            Duration::from_secs(30),
        )
        .await;
        let refused = admin
            .work_queue(stream, durable)
            .await
            .err()
            .expect("a consumer with no spare redelivery must be refused");
        assert!(
            matches!(&refused, BusError::Denied { reason, .. } if reason.contains("at least 2")),
            "{refused:?}"
        );
    }
}

/// A claimant that terminates an item and exits at once must not lose the
/// term: `Ok` from `term()` means the server has it.
#[tokio::test]
async fn a_term_survives_the_claimant_exiting_straight_after_it() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    create_stream_and_consumer(
        &admin,
        "CK_BOX_EFFECT",
        "ck.box.effect.agent.*.intent",
        "ck.box.effect.agent.*.intent",
        "c_agent",
        5,
        Duration::from_millis(150),
    )
    .await;
    let effect_stream = admin.stream("CK_BOX_EFFECT");
    for index in 0..20 {
        let id = format!("effect-{index}");
        assert!(!effect_stream
            .publish(
                "ck.box.effect.agent.s.intent",
                &id,
                digest(&id),
                Headers::new(),
            )
            .await
            .expect("publish work item")
            .duplicate());
    }

    // Each claimant takes one item, terminates it and exits without any flush.
    for index in 0..20 {
        let worker = connect(&server.url, &format!("UTERMWORKER{index}")).await;
        let queue = worker
            .work_queue("CK_BOX_EFFECT", "c_agent")
            .await
            .expect("bind work queue");
        let ClaimOutcome::Item(item) = next_claim(&queue).await else {
            panic!("item {index} should be claimable");
        };
        queue.term(item.token).await.expect("term");
        drop(queue);
        drop(worker);
    }

    // Past the ack wait, nothing may come back.
    sleep(Duration::from_millis(400)).await;
    let observer = connect(&server.url, "UTERMOBSERVER").await;
    let queue = observer
        .work_queue("CK_BOX_EFFECT", "c_agent")
        .await
        .expect("bind observer");
    match queue.claim().await.expect("claim") {
        ClaimOutcome::Empty => {}
        other => panic!("a terminated item came back: {other:?}"),
    }
}

/// Pulls from `cursor` until a delivery arrives or three seconds pass.
async fn next_delivery(
    cursor: &mut crate::NatsStreamCursor,
) -> cortexkit_bus_trait::StreamDelivery {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(delivery) = cursor.next().await.expect("pull stream delivery") {
            return delivery;
        }
        assert!(Instant::now() < deadline, "no stream delivery arrived");
    }
}

async fn peer_stream_with_ack_wait(admin: &NatsConnection, ack_wait: Duration) {
    create_stream_and_consumer(
        admin,
        "CK_BOX_PEER",
        "ck.box.peer.agent.*.deliver",
        "ck.box.peer.agent.*.deliver",
        "c_agent",
        -1,
        ack_wait,
    )
    .await;
}

async fn publish_peer(admin: &NatsConnection, ids: &[&str]) {
    let stream = admin.stream("CK_BOX_PEER");
    for id in ids {
        assert!(!stream
            .publish(
                "ck.box.peer.agent.s.deliver",
                id,
                digest(id),
                Headers::new(),
            )
            .await
            .expect("publish peer delivery")
            .duplicate());
    }
}

/// The live counterpart of the `stream_delivery_count_rises_on_each_nak`
/// conformance property: the count is JetStream's `num_delivered`.
#[tokio::test]
async fn stream_delivery_count_rises_on_each_nak() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    peer_stream_with_ack_wait(&admin, Duration::from_secs(30)).await;
    publish_peer(&admin, &["m1"]).await;

    let mut cursor = admin
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind cursor");
    for expected in 1..=3 {
        let delivery = next_delivery(&mut cursor).await;
        assert_eq!(delivery.message.id, "m1");
        assert_eq!(delivery.delivery_count, expected);
        if expected < 3 {
            cursor.nak(Duration::ZERO).await.expect("nak");
        }
    }
    cursor.ack().await.expect("ack");
}

/// The live counterpart of `stream_term_is_never_redelivered`: neither the
/// `+TERM <reason>` form nor the bare `+TERM` is redelivered past the ack
/// wait, and the server's termination advisory carries the reason.
#[tokio::test]
async fn stream_term_is_never_redelivered() {
    use futures_util::StreamExt;
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let ack_wait = Duration::from_millis(500);
    peer_stream_with_ack_wait(&admin, ack_wait).await;
    publish_peer(&admin, &["m1", "m2", "m3"]).await;
    let mut advisories = admin
        .client()
        .subscribe("$JS.EVENT.ADVISORY.CONSUMER.MSG_TERMINATED.CK_BOX_PEER.c_agent")
        .await
        .expect("subscribe to termination advisories");

    let mut cursor = admin
        .stream("CK_BOX_PEER")
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind cursor");
    let first = next_delivery(&mut cursor).await;
    assert_eq!(first.message.id, "m1");
    cursor.term(Some("body_absent")).await.expect("term m1");
    let second = next_delivery(&mut cursor).await;
    assert_eq!(second.message.id, "m2");
    assert_eq!(second.delivery_count, 1);
    cursor.term(None).await.expect("term m2");

    let advisory = tokio::time::timeout(Duration::from_secs(2), advisories.next())
        .await
        .expect("termination advisory in time")
        .expect("advisory subscription open");
    let advisory = String::from_utf8_lossy(&advisory.payload).into_owned();
    assert!(
        advisory.contains("body_absent"),
        "the termination advisory lacks the reason: {advisory}"
    );

    // Past the ack wait the only message left is the one never terminated.
    sleep(ack_wait + Duration::from_millis(300)).await;
    let third = next_delivery(&mut cursor).await;
    assert_eq!(third.message.id, "m3");
    assert_eq!(third.delivery_count, 1);
    cursor.ack().await.expect("ack m3");
    sleep(ack_wait + Duration::from_millis(300)).await;
    assert!(
        cursor.next().await.expect("pull after terms").is_none(),
        "a terminated message was redelivered"
    );
}

/// The live counterpart of `stream_in_progress_extends_ack_wait`.
#[tokio::test]
async fn stream_in_progress_extends_ack_wait() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let ack_wait = Duration::from_secs(2);
    peer_stream_with_ack_wait(&admin, ack_wait).await;
    publish_peer(&admin, &["m1", "m2"]).await;
    let stream = admin.stream("CK_BOX_PEER");
    let mut other = stream
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind second cursor");

    // Control: without a progress report the message comes back to another
    // puller once the ack wait runs out.
    let mut slow = stream
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("bind");
    assert_eq!(next_delivery(&mut slow).await.message.id, "m1");
    sleep(ack_wait + Duration::from_millis(300)).await;
    let redelivered = next_delivery(&mut other).await;
    assert_eq!(redelivered.message.id, "m1");
    assert_eq!(redelivered.delivery_count, 2);
    other.ack().await.expect("ack m1");
    drop(slow);

    // A progress report inside the window restarts the ack wait from the
    // moment it is sent, so the message is not redelivered at the original
    // deadline. The server may hold a pull open past its requested expiry, so
    // instead of expecting an empty pull this checks when a redelivery, if any,
    // arrives: never before the report plus one ack wait. Without the report it
    // would arrive as soon as the pull starts, past the original deadline.
    let mut slow = stream
        .consumer(DurableOwner::Agent("agent"))
        .await
        .expect("rebind");
    assert_eq!(next_delivery(&mut slow).await.message.id, "m2");
    sleep(ack_wait * 3 / 5).await;
    let reported_at = Instant::now();
    slow.in_progress().await.expect("report progress");
    sleep(ack_wait * 3 / 5).await;
    match other.next().await.expect("pull during progress") {
        None => slow.ack().await.expect("ack m2"),
        Some(redelivered) => {
            assert_eq!(redelivered.message.id, "m2");
            assert!(
                Instant::now() >= reported_at + ack_wait,
                "a message reported in progress was redelivered {:?} after the report, \
                 before the restarted ack wait of {ack_wait:?}",
                reported_at.elapsed()
            );
            other.ack().await.expect("ack m2");
        }
    }
}

/// A fixture user's name, which is also its password, and its grant.
type GrantUser<'a> = (&'a str, &'a [AllowEntry]);

/// A server configuration with an unrestricted `admin` user (standing in for
/// ck-bus provisioning) and one password user per `(name, grant)`, each
/// allowed exactly its grant's publish and subscribe subjects. The server
/// enforces a password user's permission lists the same way it enforces the
/// ones a ck-bus-issued user JWT carries, so this exercises the grant itself
/// without an operator and account setup.
fn grant_users_config(port: u16, directory: &TempDir, users: &[GrantUser<'_>]) -> String {
    let quoted = |grant: &[AllowEntry], operation: Operation| {
        grant
            .iter()
            .filter(|entry| entry.operation == operation)
            .map(|entry| format!("\"{}\"", entry.subject))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let users = users
        .iter()
        .map(|(name, grant)| {
            format!(
                r#"{{
      user: "{name}",
      password: "{name}",
      permissions: {{
        publish: {{ allow: [{}] }},
        subscribe: {{ allow: [{}] }}
      }}
    }}"#,
                quoted(grant, Operation::Publish),
                quoted(grant, Operation::Subscribe)
            )
        })
        .collect::<Vec<_>>()
        .join(",\n    ");
    let store_path = directory.path().join("store");
    let store = store_path.display();
    format!(
        r#"
port: {port}
jetstream {{ store_dir: "{store}" }}
authorization {{
  users: [
    {{ user: "admin", password: "admin" }},
    {users}
  ]
}}
"#
    )
}

async fn connect_user(url: &str, user: &str, credential_public: &str) -> NatsConnection {
    NatsConnection::connect(
        url,
        ConnectOptions::with_user_and_password(user.into(), user.into())
            .request_timeout(Some(Duration::from_millis(300))),
        ConnectConfig::new(credential_public).expect("valid fixture public key"),
    )
    .await
    .expect("connect fixture user")
}

/// prefrontal, holding the delivery-authority grant, publishes a room
/// post and reads it through its ROOM durable `m_prefrontal`; the server
/// refuses that durable to another module's participant grant and refuses
/// another module's ROOM durable to the delivery authority. Each refusal is
/// asserted on the server's permission error naming the subject, which a
/// request timeout would not produce.
#[tokio::test]
async fn the_delivery_authority_reads_its_room_durable_and_no_one_else_can() {
    let account = AccountNames::derive("box_live").expect("account");
    let durable = AccountNames::module_consumer_name(DELIVERY_AUTHORITY_MODULE).unwrap();
    let authority =
        delivery_authority_permissions(&account, "UCORE", DELIVERY_AUTHORITY_MODULE, &[])
            .expect("delivery-authority grant");
    let other_module =
        participant_permissions(&account, "UOTHER", "other", &[]).expect("participant grant");
    let render = |port: u16, directory: &TempDir| {
        grant_users_config(
            port,
            directory,
            &[("authority", &authority), ("other", &other_module)],
        )
    };
    let Some(server) = TestServer::with_config(&render).await else {
        return;
    };

    // Provision as ck-bus does: the ROOM stream bound on the ROOM binding,
    // prefrontal's durable filtered on it, and a second module durable
    // so the delivery authority has a real foreign target to be refused.
    let room = account.streams().room.clone();
    let admin = connect_admin(&server.url).await;
    let stream = admin
        .jetstream()
        .create_stream(stream::Config {
            name: room.clone(),
            subjects: vec![account.room_binding()],
            storage: stream::StorageType::File,
            ..Default::default()
        })
        .await
        .expect("create ROOM stream");
    for module in [DELIVERY_AUTHORITY_MODULE, "other"] {
        stream
            .create_consumer(pull::Config {
                durable_name: Some(AccountNames::module_consumer_name(module).expect("name")),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(30),
                max_deliver: -1,
                filter_subject: account.room_binding(),
                ..Default::default()
            })
            .await
            .expect("create ROOM module durable");
    }

    let core = connect_user(&server.url, "authority", "UCORE").await;
    let post = account.room_post("room_live").expect("room subject");
    assert!(!core
        .stream(room.clone())
        .publish(&post, "room:room_live:1", digest("post"), Headers::new())
        .await
        .expect("the delivery authority publishes a room post")
        .duplicate());
    let mut cursor = core
        .stream(room.clone())
        .consumer(DurableOwner::Module(DELIVERY_AUTHORITY_MODULE))
        .await
        .expect("the delivery authority binds its ROOM durable");
    let delivery = next_delivery(&mut cursor).await;
    assert_eq!(delivery.message.subject, post);
    assert_eq!(delivery.message.id, "room:room_live:1");
    assert_eq!(delivery.delivery_count, 1);
    cursor.ack().await.expect("ack the room post");

    let pull = Bytes::from_static(br#"{"batch":1,"no_wait":true}"#);
    let refused = |error: BusError, expected: &str| {
        assert!(
            matches!(&error, BusError::Denied { subject, .. } if subject == expected),
            "expected the server to refuse {expected}, got {error:?}"
        );
    };

    // Another module, holding a participant grant, can neither bind nor pull
    // prefrontal's ROOM durable.
    let other = connect_user(&server.url, "other", "UOTHER").await;
    let error = other
        .stream(room.clone())
        .consumer(DurableOwner::Module(DELIVERY_AUTHORITY_MODULE))
        .await
        .err()
        .expect("another module must not bind the delivery authority's durable");
    refused(error, &format!("$JS.API.CONSUMER.INFO.{room}.{durable}"));
    let core_pull = format!("$JS.API.CONSUMER.MSG.NEXT.{room}.{durable}");
    let error = other
        .request(&core_pull, pull.clone())
        .await
        .expect_err("another module must not pull the delivery authority's durable");
    refused(error, &core_pull);

    // The delivery authority cannot pull another module's ROOM durable.
    let foreign_pull = format!("$JS.API.CONSUMER.MSG.NEXT.{room}.m_other");
    let error = core
        .request(&foreign_pull, pull)
        .await
        .expect_err("the delivery authority must not pull m_other");
    refused(error, &foreign_pull);
}

#[tokio::test]
async fn connection_state_watches_disconnect_and_reconnect() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let proxy = OutageProxy::to(&server.url).await;
    let connection = connect(&proxy.url, "USTATE").await;
    let mut states = connection.connection_state();
    assert_eq!(*states.borrow(), NatsConnectionState::Connected);

    proxy.cut();
    tokio::time::timeout(
        Duration::from_secs(5),
        states.wait_for(|state| *state == NatsConnectionState::Disconnected),
    )
    .await
    .expect("watch reports Disconnected without polling the client")
    .expect("state watch remains open");

    proxy.restore();
    let resumed = tokio::time::timeout(
        Duration::from_secs(5),
        states.wait_for(|state| *state != NatsConnectionState::Disconnected),
    )
    .await
    .expect("watch reports the end of the outage")
    .expect("state watch remains open");
    assert_eq!(*resumed, NatsConnectionState::Connected);
    assert_eq!(
        *connection.clone().connection_state().borrow(),
        NatsConnectionState::Connected
    );
}

#[tokio::test]
async fn register_watch_ends_after_reconnect_exhaustion() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let proxy = OutageProxy::to(&server.url).await;
    let timeout = Duration::from_secs(5);
    let reconnect = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let options = ConnectOptions::new()
        .max_reconnects(1)
        .reconnect_to_server_callback({
            let reconnect = reconnect.clone();
            move |_, _| {
                let reconnect = reconnect.clone();
                async move {
                    // Only the initial dial can proceed until the watch sees
                    // Disconnected and enters its recovery wait.
                    if let Ok(permit) = reconnect.acquire().await {
                        permit.forget();
                    }
                    None
                }
            }
        });
    let connection = NatsConnection::connect(
        &proxy.url,
        options,
        ConnectConfig::new("UWATCHEXHAUSTED").unwrap(),
    )
    .await
    .unwrap();
    connection
        .jetstream()
        .create_key_value(kv::Config {
            bucket: "WATCH_EXHAUSTION".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let register = connection.register("WATCH_EXHAUSTION").await.unwrap();
    let mut watch = register.watch("module.").await.unwrap();
    assert!(matches!(
        watch.next().await,
        Ok(WatchEvent::Snapshot { .. })
    ));

    let mut states = connection.connection_state();
    let next = watch.next();
    tokio::pin!(next);
    assert!(futures_util::poll!(&mut next).is_pending());
    proxy.cut();
    tokio::time::timeout(
        timeout,
        states.wait_for(|state| *state == NatsConnectionState::Disconnected),
    )
    .await
    .expect("the outage reaches the state watch")
    .expect("the state watch remains open");
    assert!(futures_util::poll!(&mut next).is_pending());
    reconnect.close();

    assert!(tokio::time::timeout(timeout, connection.client().flush())
        .await
        .expect("the capped handler stops processing commands")
        .is_err());
    let error = tokio::time::timeout(timeout, next)
        .await
        .expect("the pending register watch ends after reconnect exhaustion")
        .expect_err("the ended watch reports an error");
    assert!(
        matches!(error, BusError::Unavailable { reason, .. } if reason == "register watch ended")
    );
    assert_eq!(
        *connection.connection_state().borrow(),
        NatsConnectionState::Closed
    );
}

#[tokio::test]
async fn connection_state_watches_closed_and_retains_latest_state() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let connection = connect(&server.url, "USTATECLOSED").await;
    let mut states = connection.connection_state();
    assert_eq!(*states.borrow(), NatsConnectionState::Connected);

    assert_eq!(
        connection
            .close(Duration::from_secs(5))
            .await
            .expect("close"),
        CloseOutcome::Closed
    );
    tokio::time::timeout(
        Duration::from_secs(5),
        states.wait_for(|state| *state == NatsConnectionState::Closed),
    )
    .await
    .expect("watch reports Closed after draining")
    .expect("state watch remains open");
    assert_eq!(
        *connection.connection_state().borrow(),
        NatsConnectionState::Closed,
        "a late receiver retains the final state"
    );
}

/// Closing an idle connection returns `Closed`, ends its empty subscription,
/// and makes a new subscription through a clone fail. Calling `close` again
/// also returns `Closed`.
#[tokio::test]
async fn close_drains_and_every_clone_and_subscription_ends() {
    use futures_util::StreamExt;

    let Some(server) = TestServer::open().await else {
        return;
    };
    let connection = connect(&server.url, "UCLOSING").await;
    let clone = connection.clone();
    let mut subscription = connection
        .subscribe("ck.test.close")
        .await
        .expect("subscribe before close");

    assert_eq!(
        connection
            .close(Duration::from_secs(5))
            .await
            .expect("close"),
        CloseOutcome::Closed
    );
    assert!(
        subscription.next().await.is_none(),
        "a drained subscription ends"
    );
    assert!(
        clone.subscribe("ck.test.after").await.is_err(),
        "a clone refuses a new subscription after close"
    );
    assert_eq!(
        connection
            .close(Duration::from_millis(100))
            .await
            .expect("close again"),
        CloseOutcome::Closed
    );
}

/// Provisions only the reliable command and diagnostic streams under test.
async fn reliable_delivery_topology(admin: &NatsConnection) {
    use cortexkit_bus_naming::{delivery_consumer_specs, shipped_streams, StreamKind};
    use futures_util::StreamExt;
    let names = AccountNames::derive("box").unwrap();
    let mut requests = admin.subscribe("$JS.API.STREAM.CREATE.*").await.unwrap();
    for spec in shipped_streams(&names).into_iter().filter(|spec| {
        matches!(
            spec.kind,
            StreamKind::Effect
                | StreamKind::Inbox
                | StreamKind::CoreWork
                | StreamKind::EffectDead
                | StreamKind::DeliveryDead
        )
    }) {
        let mut config = stream::Config {
            name: spec.name,
            subjects: spec.subjects,
            retention: if spec.work_queue {
                stream::RetentionPolicy::WorkQueue
            } else {
                stream::RetentionPolicy::Limits
            },
            discard: if spec.discard == cortexkit_bus_naming::DiscardPolicy::New {
                stream::DiscardPolicy::New
            } else {
                stream::DiscardPolicy::Old
            },
            max_age: spec.max_age,
            max_bytes: spec.max_bytes as i64,
            max_message_size: spec.max_message_size.unwrap_or(-1),
            storage: stream::StorageType::File,
            ..Default::default()
        };
        if let Some(window) = spec.duplicate_window {
            config.duplicate_window = window;
        }
        let mut created = admin
            .jetstream()
            .create_stream(config)
            .await
            .expect("provision reliable stream");
        let request = tokio::time::timeout(Duration::from_secs(2), requests.next())
            .await
            .unwrap()
            .expect("observed stream configuration request");
        let json = std::str::from_utf8(&request.payload).unwrap();
        assert_eq!(
            json.contains("\"duplicate_window\""),
            spec.duplicate_window.is_some(),
            "an unset duplicate window must be omitted on the wire, not sent as zero"
        );
        if let Some(window) = spec.duplicate_window {
            assert_eq!(window, Duration::from_secs(120));
            assert_eq!(
                created.info().await.unwrap().config.duplicate_window,
                window
            );
        }
    }
    for spec in delivery_consumer_specs(&names).unwrap() {
        admin
            .jetstream()
            .get_stream(&spec.consumer.stream)
            .await
            .unwrap()
            .create_consumer(pull::Config {
                durable_name: Some(spec.consumer.durable),
                filter_subjects: spec.consumer.filter_subjects,
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_millis(150),
                max_deliver: spec.max_deliver,
                max_ack_pending: spec.max_ack_pending,
                ..Default::default()
            })
            .await
            .expect("provision delivery durable");
    }
    admin
        .jetstream()
        .get_stream("CK_BOX_EFFECT")
        .await
        .unwrap()
        .create_consumer(pull::Config {
            durable_name: Some("c_agent".into()),
            filter_subject: "ck.box.effect.agent.*.intent".into(),
            ack_policy: AckPolicy::Explicit,
            ack_wait: Duration::from_millis(150),
            max_deliver: -1,
            max_ack_pending: 1,
            ..Default::default()
        })
        .await
        .expect("provision unlimited effect durable");
}

async fn reliable_delivery_message_count(admin: &NatsConnection, name: &str) -> u64 {
    admin
        .jetstream()
        .get_stream(name)
        .await
        .unwrap()
        .info()
        .await
        .unwrap()
        .state
        .messages
}

#[tokio::test]
async fn reliable_delivery_work_queue_cursor_acks_delayed_naks_terms_and_counts() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    reliable_delivery_topology(&admin).await;
    let stream = admin.stream("CK_BOX_INBOX");
    for id in ["ack", "retry"] {
        let receipt = stream
            .publish(
                "ck.box.inbox.head.target.ready",
                id,
                digest(id),
                Headers::new(),
            )
            .await
            .unwrap();
        assert!(!receipt.duplicate());
    }
    let mut cursor = stream
        .consumer(DurableOwner::Module(DELIVERY_AUTHORITY_MODULE))
        .await
        .unwrap();
    let first = next_delivery(&mut cursor).await;
    assert_eq!(first.message.id, "ack");
    assert_eq!(first.delivery_count, 1);
    assert!(
        cursor.next().await.is_err(),
        "one cursor cannot hold two in-flight messages"
    );
    cursor.ack().await.unwrap();
    let second = next_delivery(&mut cursor).await;
    assert_eq!(second.message.id, "retry");
    assert_eq!(second.delivery_count, 1);
    cursor.in_progress().await.unwrap();
    let nacked_at = Instant::now();
    let delay = Duration::from_millis(250);
    cursor.nak(delay).await.unwrap();
    let retry = next_delivery(&mut cursor).await;
    assert!(
        nacked_at.elapsed() >= delay,
        "delayed nak redelivered early"
    );
    assert_eq!(retry.stream_seq, second.stream_seq);
    assert_eq!(retry.delivery_count, 2);
    cursor
        .term(Some("terminal_business_disposition"))
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().is_none());
    assert_eq!(
        reliable_delivery_message_count(&admin, "CK_BOX_INBOX").await,
        0
    );
    let info = admin
        .jetstream()
        .get_consumer_from_stream::<pull::Config, _, _>(
            AccountNames::module_consumer_name(DELIVERY_AUTHORITY_MODULE).unwrap(),
            "CK_BOX_INBOX",
        )
        .await
        .unwrap();
    assert_eq!(info.cached_info().config.max_deliver, -1);
    assert_eq!(info.cached_info().num_ack_pending, 0);
}

struct CrashBeforeCursorTerm(crate::NatsStreamCursor);

#[async_trait::async_trait]
impl StreamCursor for CrashBeforeCursorTerm {
    async fn next(&mut self) -> cortexkit_bus_trait::BusResult<Option<StreamDelivery>> {
        self.0.next().await
    }
    async fn ack(&mut self) -> cortexkit_bus_trait::BusResult<()> {
        self.0.ack().await
    }
    async fn nak(&mut self, delay: Duration) -> cortexkit_bus_trait::BusResult<()> {
        self.0.nak(delay).await
    }
    async fn in_progress(&mut self) -> cortexkit_bus_trait::BusResult<()> {
        self.0.in_progress().await
    }
    async fn term(&mut self, _: Option<&str>) -> cortexkit_bus_trait::BusResult<()> {
        Err(BusError::unavailable(
            "simulated crash after persistent publish, before term",
        ))
    }
}

#[tokio::test]
async fn reliable_delivery_repeated_disposal_crashes_never_strand_a_command() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    reliable_delivery_topology(&admin).await;
    let inbox = admin.stream("CK_BOX_INBOX");
    let dead = admin.stream("CK_BOX_DELIVERY_DEAD");
    let published = inbox
        .publish(
            "ck.box.inbox.worker.target.ready",
            "terminal-1",
            digest("body"),
            Headers::new(),
        )
        .await
        .unwrap();
    assert!(!published.duplicate());
    // Model the caller's persisted terminal receipt, checked before work on
    // replay. The helper has no business callback and can only publish/term.
    let mut terminal_receipt = false;
    let mut work_invocations = 0;
    for expected in 1..=6 {
        let mut cursor = inbox
            .consumer(DurableOwner::Module(DELIVERY_AUTHORITY_MODULE))
            .await
            .unwrap();
        let delivery = next_delivery(&mut cursor).await;
        assert_eq!(delivery.delivery_count, expected);
        if !terminal_receipt {
            work_invocations += 1;
            terminal_receipt = true;
        }
        let mut crashing = CrashBeforeCursorTerm(cursor);
        let error = terminally_dispose_cursor(
            &dead,
            &mut crashing,
            "box",
            DeliveryFamily::Inbox,
            &delivery,
            "transport_exhausted",
            digest("terminal-record"),
        )
        .await
        .expect_err("crash point must be reached");
        assert!(error.to_string().contains("simulated crash"));
        assert_eq!(
            reliable_delivery_message_count(&admin, "CK_BOX_DELIVERY_DEAD").await,
            1,
            "the diagnostic must be persistent before term, with duplicate retries suppressed"
        );
        drop(crashing);
    }
    let mut cursor = inbox
        .consumer(DurableOwner::Module(DELIVERY_AUTHORITY_MODULE))
        .await
        .unwrap();
    let delivery = next_delivery(&mut cursor).await;
    assert_eq!(delivery.delivery_count, 7);
    let receipt = terminally_dispose_cursor(
        &dead,
        &mut cursor,
        "box",
        DeliveryFamily::Inbox,
        &delivery,
        "transport_exhausted",
        digest("terminal-record"),
    )
    .await
    .unwrap();
    assert!(receipt.duplicate());
    assert_eq!(receipt.stream_sequence(), 1);
    assert_eq!(work_invocations, 1);
    assert!(cursor.next().await.unwrap().is_none());
    assert_eq!(
        reliable_delivery_message_count(&admin, "CK_BOX_INBOX").await,
        0
    );
    assert_eq!(
        reliable_delivery_message_count(&admin, "CK_BOX_DELIVERY_DEAD").await,
        1
    );
}

#[tokio::test]
async fn reliable_delivery_routes_effect_and_inbox_dead_letters_separately() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    reliable_delivery_topology(&admin).await;
    for (source, subject, owner, family, destination, expected_subject) in [
        (
            "CK_BOX_EFFECT",
            "ck.box.effect.agent.session.intent",
            DurableOwner::Agent("agent"),
            DeliveryFamily::Effect,
            "CK_BOX_EFFECT_DEAD",
            "ck.box.effect.dead",
        ),
        (
            "CK_BOX_INBOX",
            "ck.box.inbox.head.target.ready",
            DurableOwner::Module(DELIVERY_AUTHORITY_MODULE),
            DeliveryFamily::Inbox,
            "CK_BOX_DELIVERY_DEAD",
            "ck.box.delivery.dead",
        ),
    ] {
        let source = admin.stream(source);
        let published = source
            .publish(subject, "same-source-id", digest("body"), Headers::new())
            .await
            .unwrap();
        assert!(!published.duplicate());
        let mut cursor = source.consumer(owner).await.unwrap();
        let delivery = next_delivery(&mut cursor).await;
        let receipt = terminally_dispose_cursor(
            &admin.stream(destination),
            &mut cursor,
            "box",
            family,
            &delivery,
            "terminal",
            digest("record"),
        )
        .await
        .unwrap();
        assert!(!receipt.duplicate());
        let mut diagnostic = admin
            .stream(destination)
            .consumer(DurableOwner::Agent("ckbus_dead"))
            .await
            .unwrap();
        let record = next_delivery(&mut diagnostic).await;
        assert_eq!(record.message.subject, expected_subject);
        assert_eq!(record.message.headers["original-subject"], subject);
        assert_eq!(record.message.headers["message-id"], "same-source-id");
        diagnostic.ack().await.unwrap();
    }
    assert_eq!(
        reliable_delivery_message_count(&admin, "CK_BOX_EFFECT_DEAD").await,
        1
    );
    assert_eq!(
        reliable_delivery_message_count(&admin, "CK_BOX_DELIVERY_DEAD").await,
        1
    );
}

#[tokio::test]
async fn reliable_delivery_effect_max_age_is_updated_without_recreation() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let admin = connect(&server.url, ADMIN_PUBLIC).await;
    let old = stream::Config {
        name: "CK_BOX_EFFECT".into(),
        subjects: vec!["ck.box.effect.*.*.intent".into()],
        retention: stream::RetentionPolicy::WorkQueue,
        discard: stream::DiscardPolicy::New,
        max_age: Duration::from_secs(86_400),
        max_bytes: 256 * 1024 * 1024,
        storage: stream::StorageType::File,
        ..Default::default()
    };
    admin.jetstream().create_stream(old.clone()).await.unwrap();
    let source = admin.stream("CK_BOX_EFFECT");
    let receipt = source
        .publish(
            "ck.box.effect.agent.session.intent",
            "pending",
            digest("body"),
            Headers::new(),
        )
        .await
        .unwrap();
    let spec = cortexkit_bus_naming::shipped_streams(&AccountNames::derive("box").unwrap())
        .into_iter()
        .find(|spec| spec.kind == cortexkit_bus_naming::StreamKind::Effect)
        .unwrap();
    let updated = admin
        .jetstream()
        .update_stream(stream::Config {
            max_age: spec.max_age,
            max_message_size: spec.max_message_size.unwrap(),
            ..old
        })
        .await
        .unwrap();
    assert_eq!(updated.config.retention, stream::RetentionPolicy::WorkQueue);
    assert_eq!(updated.config.max_age, Duration::ZERO);
    assert_eq!(updated.config.max_message_size, 16_384);
    assert_eq!(updated.state.messages, 1);
    assert_eq!(updated.state.first_sequence, receipt.stream_sequence());
    let oversized = Headers::from([("body".into(), "x".repeat(16_384))]);
    assert!(
        source
            .publish(
                "ck.box.effect.agent.session.intent",
                "oversized",
                digest("large"),
                oversized
            )
            .await
            .is_err(),
        "the broker enforces the command envelope cap"
    );
}

/// A loopback TCP proxy in front of a test server whose forwarding can be cut
/// and restored. Clients see their server go away and come back while the
/// proxy keeps its port bound, so no other test can take that port meanwhile,
/// which restarting a server on a released port would allow.
struct OutageProxy {
    url: String,
    up: std::sync::Arc<std::sync::atomic::AtomicBool>,
    links: std::sync::Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for OutageProxy {
    fn drop(&mut self) {
        self.accept.abort();
        self.cut();
    }
}

/// The server's messages from KV buckets that an [`OutageProxy`] holds back.
struct HeldDeliveries {
    /// Each permit lets one message through.
    passes: Semaphore,
    /// How many messages wait for a permit now.
    waiting: tokio::sync::watch::Sender<usize>,
    /// How many of the next messages say that another one is pending after
    /// them, whatever the server says.
    claiming_more: std::sync::Mutex<usize>,
}

impl HeldDeliveries {
    fn passing(count: usize) -> Self {
        Self {
            passes: Semaphore::new(count),
            waiting: tokio::sync::watch::channel(0).0,
            claiming_more: 0.into(),
        }
    }

    fn claiming_more(mut self, count: usize) -> Self {
        self.claiming_more = count.into();
        self
    }

    /// Changes the message whose first line is `line` if it has to say that
    /// another one is pending. That count ends its acknowledgement subject.
    fn claim_more(&self, line: &str, frame: Vec<u8>) -> Vec<u8> {
        {
            let mut left = self.claiming_more.lock().unwrap();
            if *left == 0 {
                return frame;
            }
            *left -= 1;
        }
        let ack = line
            .split_whitespace()
            .find(|field| field.starts_with("$JS.ACK."))
            .expect("a consumer's delivery");
        let claimed = format!("{}.1", ack.rsplit_once('.').unwrap().0);
        let mut changed = line.replace(ack, &claimed).into_bytes();
        changed.extend_from_slice(&frame[line.len()..]);
        changed
    }

    async fn wait_until_waiting(&self, count: usize) {
        self.waiting
            .subscribe()
            .wait_for(|waiting| *waiting == count)
            .await
            .unwrap();
    }
}

impl OutageProxy {
    async fn to(target: &str) -> Self {
        Self::start(target, None).await
    }

    /// A proxy that lets the server's messages from KV buckets through only as
    /// `deliveries` says. Everything else passes, so the client sees a stalled
    /// delivery and not a stalled connection.
    async fn holding_deliveries(target: &str, deliveries: Arc<HeldDeliveries>) -> Self {
        Self::start(target, Some(deliveries)).await
    }

    async fn start(target: &str, deliveries: Option<Arc<HeldDeliveries>>) -> Self {
        use std::sync::atomic::Ordering;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind proxy");
        let url = format!(
            "127.0.0.1:{}",
            listener.local_addr().expect("proxy address").port()
        );
        let up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let links = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let target = target.to_owned();
        let accept = tokio::spawn({
            let up = up.clone();
            let links = links.clone();
            async move {
                while let Ok((mut inbound, _)) = listener.accept().await {
                    // While cut, a connection is accepted and dropped at once,
                    // so the client's reconnect attempt fails fast.
                    if !up.load(Ordering::SeqCst) {
                        continue;
                    }
                    let target = target.clone();
                    let deliveries = deliveries.clone();
                    links
                        .lock()
                        .expect("links lock")
                        .push(tokio::spawn(async move {
                            let Ok(mut outbound) = TcpStream::connect(target).await else {
                                return;
                            };
                            if let Some(deliveries) = deliveries {
                                copy_holding_deliveries(inbound, outbound, &deliveries).await;
                            } else {
                                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound)
                                    .await;
                            }
                        }));
                }
            }
        });
        Self {
            url,
            up,
            links,
            accept,
        }
    }

    /// Drops every forwarded connection and refuses new ones.
    fn cut(&self) {
        self.up.store(false, std::sync::atomic::Ordering::SeqCst);
        for link in self.links.lock().expect("links lock").drain(..) {
            link.abort();
        }
    }

    fn restore(&self) {
        self.up.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Copies between a client and its server until either side ends, and holds each
/// message from a KV bucket until `held.passes` has a permit for it.
async fn copy_holding_deliveries(client: TcpStream, server: TcpStream, held: &HeldDeliveries) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let (mut client_read, client_write) = client.into_split();
    let (server_read, mut server_write) = server.into_split();
    let client_write = tokio::sync::Mutex::new(client_write);
    let mut server_read = BufReader::new(server_read);
    let (hold, mut frames) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    // An earlier connection may have ended while messages waited on it.
    held.waiting.send_replace(0);

    let from_client = async {
        let _ = tokio::io::copy(&mut client_read, &mut server_write).await;
    };
    let from_server = async {
        loop {
            let mut frame = Vec::new();
            if !matches!(server_read.read_until(b'\n', &mut frame).await, Ok(1..)) {
                return;
            }
            let line = String::from_utf8_lossy(&frame).into_owned();
            let mut fields = line.split_whitespace();
            let is_message = matches!(fields.next(), Some("MSG" | "HMSG"));
            let is_delivery = is_message && line.contains(" $KV.");
            if is_message {
                // The last field is the size of what follows, without its line end.
                let size: usize = fields.next_back().unwrap().parse().unwrap();
                let start = frame.len();
                frame.resize(start + size + 2, 0);
                if server_read.read_exact(&mut frame[start..]).await.is_err() {
                    return;
                }
            }
            if is_delivery {
                held.waiting.send_modify(|waiting| *waiting += 1);
                let _ = hold.send(held.claim_more(&line, frame));
            } else if client_write.lock().await.write_all(&frame).await.is_err() {
                return;
            }
        }
    };
    let deliveries = async {
        while let Some(frame) = frames.recv().await {
            held.passes.acquire().await.unwrap().forget();
            held.waiting.send_modify(|waiting| *waiting -= 1);
            if client_write.lock().await.write_all(&frame).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = from_client => {}
        () = from_server => {}
        () = deliveries => {}
    }
}

/// With its server cut off, a short `close` returns `Pending`. Once the server
/// is reachable again, the drain that call queued closes the connection by
/// itself: a new subscription is refused without another drain being sent.
/// A later `close` then returns `Closed`.
#[tokio::test]
async fn close_while_disconnected_is_pending_then_closes_after_reconnect() {
    let Some(server) = TestServer::open().await else {
        return;
    };
    let proxy = OutageProxy::to(&server.url).await;
    let connection = connect(&proxy.url, "UPENDING").await;

    proxy.cut();
    let deadline = Instant::now() + Duration::from_secs(5);
    while connection.client().connection_state() != async_nats::connection::State::Disconnected {
        assert!(Instant::now() < deadline, "the client never saw the outage");
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        connection
            .close(Duration::from_millis(300))
            .await
            .expect("close while disconnected"),
        CloseOutcome::Pending
    );

    proxy.restore();
    // A raw subscribe only queues a command, so it succeeds while the
    // connection lives and fails once its handler has exited.
    let deadline = Instant::now() + Duration::from_secs(15);
    while connection.client().subscribe("ck.test.probe").await.is_ok() {
        assert!(
            Instant::now() < deadline,
            "the first drain never closed the connection after it reconnected"
        );
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        connection
            .close(Duration::from_millis(100))
            .await
            .expect("close after the drain ran"),
        CloseOutcome::Closed
    );
}
