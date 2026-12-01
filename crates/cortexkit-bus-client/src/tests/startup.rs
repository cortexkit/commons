use std::{sync::atomic::Ordering, sync::Arc, time::Duration};

use cortexkit_bus_testkit::{trust::TrustChain, BusOptions, BusServer, PreloadedAccount};
use cortexkit_bus_trait::BusError;
use nkeys::KeyPair;
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpSocket, TcpStream},
    time::{timeout, Instant},
};

use super::{buckets_live::Issuer, FakeSubc};
use crate::{credentials::CredentialManager, BusClient, BusClientOptions, Error};

fn live_fixture() -> Option<(BusOptions, TrustChain, String)> {
    let binary = std::env::var_os("CK_NATS_SERVER_BIN");
    if binary.is_none() {
        assert_ne!(std::env::var("CK_REQUIRE_NATS_SERVER").as_deref(), Ok("1"));
    }
    let binary = binary?;
    let trust = TrustChain::generate();
    let account = KeyPair::new_account().public_key();
    let options = BusOptions {
        binary: Some(binary.into()),
        preload: vec![PreloadedAccount {
            public_key: account.clone(),
            signing_keys: vec![trust.box_root_public()],
        }],
        trust: Some(trust.clone()),
        ..Default::default()
    };
    Some((options, trust, account))
}

#[tokio::test]
async fn initial_connect_survives_a_late_nats_start() {
    let Some((server_options, trust, account)) = live_fixture() else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("nats://{}", listener.local_addr().unwrap());
    let issuer = Arc::new(Issuer::new(
        trust,
        account,
        "box_goldenfixture",
        "reader",
        &url,
    ));
    let manager = CredentialManager::start(issuer).await.unwrap();
    let mut options = BusClientOptions::new("reader").unwrap();
    options.request_timeout = Duration::from_secs(1);

    let relay = async {
        // The broker picks its own port. Hold the advertised address silent
        // for three dial timeouts, then start the broker and forward traffic.
        for _ in 0..3 {
            let (mut client, _) = listener.accept().await.unwrap();
            assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
        }
        let server = BusServer::start(server_options).await.unwrap();
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut upstream = TcpStream::connect(("127.0.0.1", server.port))
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        }
    };
    let connect = async {
        let client = BusClient::connect_manager(manager, options)
            .await
            .expect("initial connect should survive until the broker starts");
        client.connection().client().flush().await.unwrap();
    };
    timeout(Duration::from_secs(15), async {
        tokio::select! {
            () = connect => {}
            () = relay => unreachable!(),
        }
    })
    .await
    .expect("initial connect did not recover");
}

#[tokio::test(start_paused = true)]
async fn initial_connect_returns_last_error_at_grace_deadline() {
    // Holding a bound socket without listening guarantees refusal without
    // releasing the port for a different test to listen on.
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let manager = CredentialManager::start(FakeSubc::new(format!(
        "nats://{}",
        socket.local_addr().unwrap()
    )))
    .await
    .unwrap();
    let mut options = BusClientOptions::new("reader").unwrap();
    options.startup_grace = Duration::from_millis(600);
    let start = Instant::now();
    let Err(Error::Bus(BusError::Unavailable { reason, .. })) =
        BusClient::connect_manager(manager, options).await
    else {
        panic!("a dial to a non-listening socket must fail");
    };
    // On Linux the loopback refusal arrives at once, so the last error is the
    // refusal. On macOS it arrives as a later socket event, and the paused
    // clock can reach the grace deadline first; with no finished dial, connect
    // reports a timeout. Either way the call must end exactly at the deadline.
    assert!(
        reason.starts_with("IO error") || reason == "timed out",
        "last dial error: {reason}"
    );
    assert_eq!(start.elapsed(), Duration::from_millis(600));
}

#[tokio::test(start_paused = true)]
async fn initial_connect_grace_caps_an_unanswered_first_dial() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let manager = CredentialManager::start(FakeSubc::new(format!(
        "nats://{}",
        listener.local_addr().unwrap()
    )))
    .await
    .unwrap();
    let mut options = BusClientOptions::new("reader").unwrap();
    options.startup_grace = Duration::from_millis(100);
    let start = Instant::now();
    // The listener is never accepted from: the kernel completes the TCP
    // handshake into its backlog, so the dial connects and then waits for a
    // NATS greeting that never comes. Accepting here would race the paused
    // clock, which on macOS can pass the grace before the accept is reported.
    let result = BusClient::connect_manager(manager, options).await;
    drop(listener);
    let Err(Error::Bus(BusError::Unavailable { reason, .. })) = result else {
        panic!("an unanswered dial must time out");
    };
    assert_eq!(reason, "timed out");
    assert_eq!(start.elapsed(), Duration::from_millis(100));
}

#[tokio::test]
async fn initial_connect_returns_auth_refusal_without_retrying() {
    let Some((server_options, trust, account)) = live_fixture() else {
        return;
    };
    let server = BusServer::start(server_options).await.unwrap();
    let issuer = Arc::new(Issuer::new(
        trust,
        account,
        "box_goldenfixture",
        "reader",
        &server.url,
    ));
    let manager = CredentialManager::start(issuer.clone()).await.unwrap();
    // If the refusal is retried, the next nonce signature succeeds.
    issuer.refuse_next_sign.store(true, Ordering::SeqCst);
    let options = BusClientOptions::new("reader").unwrap();
    let result = timeout(
        Duration::from_secs(5),
        BusClient::connect_manager(manager, options),
    )
    .await
    .expect("the authentication refusal must not wait for the startup grace");
    let Err(Error::Bus(BusError::Unavailable { reason, .. })) = result else {
        panic!("the first authentication refusal must be returned");
    };
    assert!(reason.contains("test_sign_refused"), "{reason}");
}
