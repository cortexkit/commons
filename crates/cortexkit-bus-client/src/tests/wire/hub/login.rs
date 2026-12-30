use std::{
    sync::atomic::AtomicUsize,
    time::{Duration, UNIX_EPOCH},
};

use async_nats::{Client, ConnectError, ConnectErrorKind};
use subc_client_rs::SubcConsumer;
use subc_protocol::{Flags, Frame, FrameType, Priority};
use subc_transport::{
    authenticate_server, generate_daemon_id, generate_key, read_frame, write_atomic, write_frame,
    ConnectionInfo, Endpoint, SCHEMA_VERSION,
};
use tokio::{net::TcpListener, runtime, task::JoinHandle, time::timeout};

use super::*;
use crate::{credentials::SubcTransport, HubDial, HubLogin};

#[derive(Default)]
struct DaemonScript {
    reopen_on_sign: AtomicBool,
    hold_renewal: Option<(Notify, Notify)>,
    routes: AtomicUsize,
}

struct LoginRig {
    server: Server,
    issuer: Arc<HubIssuer>,
    script: Arc<DaemonScript>,
    subc: Arc<SubcConsumer>,
    opts: BusClientOptions,
    task: JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl LoginRig {
    async fn start(module: &str, mut issuer: HubIssuer, script: DaemonScript) -> Self {
        let server = Server::start().await;
        issuer.url.clone_from(&server.url);
        issuer
            .fields
            .push(("inbox_prefix", json!(format!("ckdel.{BOX}.{module}"))));
        let issuer = Arc::new(issuer);
        let script = Arc::new(script);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connection.json");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let info = ConnectionInfo {
            schema: SCHEMA_VERSION,
            wire_version: None,
            endpoints: vec![Endpoint {
                host: "127.0.0.1".into(),
                port: listener.local_addr().unwrap().port(),
            }],
            key: generate_key().unwrap(),
            daemon_id: generate_daemon_id().unwrap(),
            pid: std::process::id(),
            daemon_ver: "0.40.3".into(),
        };
        write_atomic(&path, &info).unwrap();
        let task = tokio::spawn(serve_daemon(listener, info, issuer.clone(), script.clone()));
        let subc = Arc::new(
            SubcConsumer::connect(&path, Default::default())
                .await
                .unwrap(),
        );
        let mut opts = BusClientOptions::new(module).unwrap();
        opts.request_timeout = TIMEOUT;
        opts.startup_grace = Duration::ZERO;
        Self {
            server,
            issuer,
            script,
            subc,
            opts,
            task,
            _dir: dir,
        }
    }

    async fn open(&self) -> HubLogin {
        HubLogin::open(self.subc.clone(), self.opts.clone())
            .await
            .unwrap()
    }

    fn calls(&self, method: &str) -> usize {
        self.issuer
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == method)
            .count()
    }
}

impl Drop for LoginRig {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_daemon(
    listener: TcpListener,
    info: ConnectionInfo,
    issuer: Arc<HubIssuer>,
    script: Arc<DaemonScript>,
) {
    let (mut stream, _) = listener.accept().await.unwrap();
    authenticate_server(
        &mut stream,
        &info.key,
        &info.daemon_id,
        &info.daemon_ver,
        TIMEOUT,
    )
    .await
    .unwrap();
    let mut channel = 0;
    while let Some(request) = read_frame(&mut stream).await.unwrap() {
        if request.header.ty != FrameType::Request {
            continue;
        }
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let response = match body["op"].as_str() {
            Some("server.describe") => Ok(json!({
                "op": "server.describe", "protocol_ver": subc_protocol::PROTOCOL_VERSION,
                "subc_ops": ["route.open"], "capabilities": [], "connected_clients": 1,
            })),
            Some("route.open") => {
                channel += 1;
                script.routes.fetch_add(1, Ordering::Relaxed);
                Ok(json!({"op": "route.open", "route_channel": channel, "route_epoch": 1}))
            }
            _ => {
                assert_eq!(request.header.channel, channel);
                let method = body["method"].as_str().unwrap();
                if method == "ckbus.hub_credential_renew" {
                    if let Some((started, release)) = &script.hold_renewal {
                        started.notify_one();
                        release.notified().await;
                    }
                }
                match method {
                    "test.probe" => Ok(json!({"result": {"alive": true}})),
                    "ckbus.nonce_sign" if script.reopen_on_sign.swap(false, Ordering::Relaxed) => {
                        Err(ErrorBody {
                            code: "unknown_channel".into(),
                            message: "reopen the route".into(),
                            detail: None,
                        })
                    }
                    _ => issuer
                        .call(method, body["params"].clone())
                        .await
                        .map(|value| json!({"result": value}))
                        .map_err(|error| match error {
                            Error::Refused(code) => ErrorBody {
                                code,
                                message: "refused".into(),
                                detail: None,
                            },
                            Error::HubUnavailable(reason) => {
                                hub_unavailable(Some(json!({"reason": reason.as_str()})))
                            }
                            _ => panic!("unexpected issuer error: {error}"),
                        }),
                }
            }
        };
        let (kind, body) = match response {
            Ok(value) => (FrameType::Response, serde_json::to_vec(&value).unwrap()),
            Err(error) => (FrameType::Error, serde_json::to_vec(&error).unwrap()),
        };
        let response = Frame::build(
            kind,
            Flags::new(false, Priority::Interactive, false),
            request.header.channel,
            request.header.epoch,
            request.header.corr,
            body,
        )
        .unwrap();
        write_frame(&mut stream, &response).await.unwrap();
    }
}

async fn connect(dial: HubDial) -> std::result::Result<Client, ConnectError> {
    dial.options
        .custom_inbox_prefix(dial.inbox_prefix)
        .connect(dial.address)
        .await
}

#[tokio::test]
async fn hub_login_signing_survives_the_connection_runtime() {
    let rig = LoginRig::start(
        "login_runtime",
        HubIssuer {
            sign_refusal: Mutex::new(Some("ckbus_credential_revoked")),
            ..Default::default()
        },
        DaemonScript {
            reopen_on_sign: AtomicBool::new(true),
            ..Default::default()
        },
    )
    .await;
    let login = rig.open().await;
    let mut changes = login.changes();
    let gate = &rig.issuer.signing_gate;
    gate.hold_next_sign.store(true, Ordering::Relaxed);
    let caller = runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let connecting = caller.spawn(connect(login.dial().await.unwrap()));
    timeout(TIMEOUT, gate.started.notified()).await.unwrap();
    assert_eq!(rig.script.routes.load(Ordering::Relaxed), 2);
    tokio::task::spawn_blocking(move || drop(caller))
        .await
        .unwrap();
    assert!(matches!(connecting.await, Err(error) if error.is_cancelled()));

    // The signing reply arrives only after the NATS runtime is gone. It must
    // still trigger reissue on the shared daemon route reopened during signing.
    gate.release.notify_one();
    timeout(TIMEOUT, changes.changed())
        .await
        .expect("signing must process the refusal after the connection runtime ends")
        .unwrap();
    let transport = SubcTransport::new(rig.subc.clone(), "login_runtime", TIMEOUT);
    assert_eq!(
        transport.call("test.probe", json!({})).await.unwrap(),
        json!({"alive": true})
    );

    let dial = login.dial().await.unwrap();
    tokio::task::spawn_blocking(move || {
        runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                connect(dial).await.unwrap().flush().await.unwrap();
            });
    })
    .await
    .unwrap();
    assert_eq!(
        rig.script.routes.load(Ordering::Relaxed),
        2,
        "the shared route was not lost"
    );
    assert_eq!(
        rig.server.observed.lock().unwrap().auth[0]["jwt"],
        "hub-jwt-1"
    );
}

#[tokio::test]
async fn hub_login_and_hub_client_share_one_credential() {
    let rig = LoginRig::start("login_cache", HubIssuer::default(), DaemonScript::default()).await;
    let managed = HubClient::connect(rig.subc.clone(), rig.opts.clone())
        .await
        .unwrap();
    let login = rig.open().await;
    assert_eq!(
        rig.calls("ckbus.hub_credential"),
        1,
        "a second issue revokes the first key"
    );

    drop(managed);
    connect(login.dial().await.unwrap()).await.unwrap();
    let managed = HubClient::connect(rig.subc.clone(), rig.opts.clone())
        .await
        .unwrap();
    drop(login);
    managed.client().unwrap().flush().await.unwrap();
    assert_eq!(rig.calls("ckbus.hub_credential"), 1);
    assert!(rig
        .server
        .observed
        .lock()
        .unwrap()
        .auth
        .iter()
        .all(|auth| auth["jwt"] == "hub-jwt-0"));
}

#[tokio::test]
async fn hub_login_renews_without_a_hub_client_and_authenticates_with_the_new_jwt() {
    let exp = super::super::super::expiry() - 780;
    let rig = LoginRig::start(
        "login_renewal",
        HubIssuer {
            fields: vec![
                ("exp", json!(exp)),
                ("hub", json!({"id": HUB_ID, "generation": "3"})),
            ],
            ..Default::default()
        },
        DaemonScript {
            hold_renewal: Some((Notify::new(), Notify::new())),
            ..Default::default()
        },
    )
    .await;
    let login = rig.open().await;
    assert_eq!(login.box_id().unwrap().as_str(), BOX);
    let dial = login.dial().await.unwrap();
    assert_eq!(dial.inbox_prefix, format!("ckdel.{BOX}.login_renewal"));
    assert_eq!(dial.expires_at, UNIX_EPOCH + Duration::from_secs(exp));
    assert_eq!(dial.hub.as_ref().unwrap().id(), HUB_ID);
    assert_eq!(dial.hub.as_ref().unwrap().generation(), 3);
    assert!(
        rig.server.observed.lock().unwrap().auth.is_empty(),
        "open and dial must not connect"
    );

    let (started, release) = rig.script.hold_renewal.as_ref().unwrap();
    timeout(TIMEOUT, started.notified())
        .await
        .expect("a login renews its own lease");
    release.notify_one();
    timeout(TIMEOUT, async {
        while login.dial().await.unwrap().expires_at <= dial.expires_at {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("renewal must install the new expiry");

    let client = connect(dial).await.unwrap();
    assert!(client
        .new_inbox()
        .starts_with(&format!("ckdel.{BOX}.login_renewal.")));
    let auth = &rig.server.observed.lock().unwrap().auth[0];
    assert_eq!(auth["jwt"], "hub-renewed-jwt");
    assert!(auth["sig"].as_str().is_some_and(|sig| !sig.is_empty()));
    assert_eq!(rig.calls("ckbus.hub_credential_renew"), 1);
}

#[tokio::test]
async fn hub_login_sharers_do_not_renew_the_same_lease_twice() {
    let issuer = Arc::new(HubIssuer {
        url: "nats://127.0.0.1:4222".into(),
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
        .await
        .unwrap();
    let (_, lease) = manager.renewal_schedule().await;
    let (first, second) = tokio::join!(manager.renew_lease(lease), manager.renew_lease(lease));
    first.unwrap();
    second.unwrap();
    assert_eq!(
        issuer
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "ckbus.hub_credential_renew")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_key_replaced_while_it_signs_never_authenticates_with_the_new_jwt() {
    let issuer = Arc::new(HubIssuer {
        url: "nats://127.0.0.1:4222".into(),
        ..Default::default()
    });
    let manager = CredentialManager::start_hub(issuer.clone(), MODULE)
        .await
        .unwrap();
    let public = manager.credential().await.credential_public;
    issuer
        .signing_gate
        .hold_next_sign
        .store(true, Ordering::Relaxed);
    let (signing, key) = (manager.clone(), public.clone());
    let signing =
        tokio::spawn(async move { signing.authenticate(&key, b"server-nonce".to_vec()).await });
    timeout(TIMEOUT, issuer.signing_gate.started.notified())
        .await
        .unwrap();
    manager.reissue(&public).await.unwrap();
    assert_ne!(manager.credential().await.credential_public, public);
    issuer.signing_gate.release.notify_one();
    assert!(matches!(
        signing.await.unwrap(),
        Err(Error::Reply(crate::credentials::REPLACED_CREDENTIAL))
    ));
}

#[tokio::test]
async fn hub_login_reports_refusals_and_notifies_recovery() {
    let rig = LoginRig::start(
        "login_recovery",
        HubIssuer {
            sign_refusal: Mutex::new(Some("hub_unavailable")),
            reissue_refusal: Mutex::new(Some(hub_unavailable(None))),
            reissue_fields: vec![("hub", json!({"id": HUB_ID, "generation": "4"}))],
            ..Default::default()
        },
        DaemonScript::default(),
    )
    .await;
    let login = rig.open().await;
    let mut changes = login.changes();
    assert_eq!(
        connect(login.dial().await.unwrap())
            .await
            .unwrap_err()
            .kind(),
        ConnectErrorKind::Authentication
    );
    timeout(TIMEOUT, changes.changed()).await.unwrap().unwrap();
    assert!(matches!(
        login.check(),
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    assert!(matches!(
        login.dial().await,
        Err(Error::HubUnavailable(HubUnavailableReason::Unreachable))
    ));
    wait_for_refused_reissues(&rig.issuer, &changes, 1).await;

    *rig.issuer.reissue_refusal.lock().unwrap() = None;
    timeout(TIMEOUT, changes.changed())
        .await
        .expect("login must notify when the hub is back")
        .unwrap();
    login.check().unwrap();
    let dial = login.dial().await.unwrap();
    assert_eq!(dial.hub.as_ref().unwrap().generation(), 4);
    connect(dial).await.unwrap();

    *rig.issuer.sign_refusal.lock().unwrap() = Some("hub_not_granted");
    assert_eq!(
        connect(login.dial().await.unwrap())
            .await
            .unwrap_err()
            .kind(),
        ConnectErrorKind::Authentication
    );
    assert!(matches!(login.check(), Err(Error::HubNotGranted)));
    assert!(matches!(login.dial().await, Err(Error::HubNotGranted)));
    timeout(TIMEOUT, async { while changes.changed().await.is_ok() {} })
        .await
        .expect("a denied grant stops upkeep");
    assert_eq!(*rig.issuer.issued.lock().unwrap(), 2);
}

#[tokio::test]
async fn hub_login_stale_options_do_not_sign_with_the_replacement_key() {
    let rig = LoginRig::start(
        "login_old_key",
        HubIssuer::default(),
        DaemonScript::default(),
    )
    .await;
    let login = rig.open().await;
    let mut changes = login.changes();
    let stale = login.dial().await.unwrap();
    *rig.issuer.sign_refusal.lock().unwrap() = Some("ckbus_credential_superseded");
    assert_eq!(
        connect(login.dial().await.unwrap())
            .await
            .unwrap_err()
            .kind(),
        ConnectErrorKind::Authentication
    );
    timeout(TIMEOUT, changes.changed()).await.unwrap().unwrap();

    let signs = rig.calls("ckbus.nonce_sign");
    assert_eq!(
        connect(stale).await.unwrap_err().kind(),
        ConnectErrorKind::Authentication
    );
    assert_eq!(
        rig.calls("ckbus.nonce_sign"),
        signs,
        "stale options must not send a signing request"
    );
    connect(login.dial().await.unwrap()).await.unwrap();
    assert_eq!(
        rig.server.observed.lock().unwrap().auth[0]["jwt"],
        "hub-jwt-1"
    );
}

#[tokio::test]
async fn hub_login_after_its_runtime_stops_returns_an_authentication_error() {
    let rig = LoginRig::start(
        "login_stopped",
        HubIssuer::default(),
        DaemonScript::default(),
    )
    .await;
    let subc = rig.subc.clone();
    let opts = rig.opts.clone();
    let login = tokio::task::spawn_blocking(move || {
        runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(HubLogin::open(subc, opts))
            .unwrap()
    })
    .await
    .unwrap();
    let error = connect(login.dial().await.unwrap()).await.unwrap_err();
    assert_eq!(error.kind(), ConnectErrorKind::Authentication);
    assert_eq!(rig.calls("ckbus.nonce_sign"), 0);
}
