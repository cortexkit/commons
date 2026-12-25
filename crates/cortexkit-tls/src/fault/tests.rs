//! Every fault from the errors that real clients give. The proxies and servers are on
//! this computer and written here.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::io;
use std::sync::Arc;

use rcgen::date_time_ymd;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::{fault, Fault, HYPER_UTIL};
use crate::tests::support::{provider, Authority, Server, SERVER};

/// What a proxy says, and how much it reads before each part. Afterwards it hangs up.
type Steps = &'static [(usize, &'static [u8])];

async fn proxy(steps: Steps) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        // Every connection, because a client may try again.
        while let Ok((mut stream, _)) = listener.accept().await {
            for (size, answer) in steps {
                let _ = stream.read_exact(&mut vec![0; *size]).await;
                let _ = stream.write_all(answer).await;
            }
        }
    });
    place
}

/// A place that refuses every connection, and what has to live as long as it's used: when
/// the port is free again, a proxy of the same test can get it.
///
/// The port is held by the client's end of a connection. A socket that is only bound to
/// it would hold it too, but macOS leaves a caller of such a port without an answer until
/// the caller gives up after 75 seconds. A shorter limit in the client is no way out:
/// `reqwest` then reports its own timeout in place of the text that these tests are about.
async fn nobody() -> (String, [TcpStream; 2]) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let holder = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    (holder.local_addr().unwrap().to_string(), [holder, peer])
}

fn config(authority: &Authority) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots.add(authority.certificate()).unwrap();
    ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// The error of a real `reqwest` client with this proxy.
async fn reqwest_error(proxy: &str) -> reqwest::Error {
    reqwest::Client::builder()
        .use_preconfigured_tls(config(&Authority::new("Company")))
        .proxy(reqwest::Proxy::all(proxy).unwrap())
        .build()
        .unwrap()
        .get(format!("https://{SERVER}/"))
        .send()
        .await
        .unwrap_err()
}

/// All texts of an error and its sources.
fn texts(error: &(dyn Error + 'static)) -> Vec<String> {
    let sources = std::iter::successors(Some(error), |error| (*error).source());
    sources.map(ToString::to_string).collect()
}

/// `reqwest` has the texts from the version of `hyper-util` in the lock file. If an
/// update changes one, this fails, and the table and its versions need a look.
#[tokio::test]
async fn every_known_text_comes_from_a_real_reqwest_client() {
    // The length of the CONNECT request for this server.
    const REQUEST: usize =
        "CONNECT server.example:443 HTTP/1.1\r\nHost: server.example:443\r\n\r\n".len();
    // Of the SOCKS5 greeting, the sign-in `a:b` and the request.
    const GREETING: usize = 3;
    const SIGN_IN: usize = 5;
    const SOCKS_REQUEST: usize = 7 + SERVER.len();
    macro_rules! refused {
        ($($number:literal)*) => {
            [$(&[
                (GREETING, &[5, 0]),
                (SOCKS_REQUEST, &[5, $number, 0, 1, 0, 0, 0, 0, 0, 0]),
            ]),*]
        };
    }
    let refused_by_socks: [Steps; 8] = refused!(1 2 3 4 5 6 7 8);

    let (http_nobody, _http_port) = nobody().await;
    let (socks_nobody, _socks_port) = nobody().await;
    let mut cases = vec![
        (
            proxy(&[(
                REQUEST,
                b"HTTP/1.1 407 No\r\nProxy-Authenticate: Basic\r\n\r\n",
            )])
            .await,
            Fault::ProxyWantsSignIn,
        ),
        (
            proxy(&[(REQUEST, b"HTTP/1.1 403 Forbidden\r\n\r\n")]).await,
            Fault::ProxyRefused,
        ),
        (http_nobody, Fault::ProxyUnreachable),
        (proxy(&[(REQUEST, b"")]).await, Fault::ProxyUnreachable),
        // Hanging up with a part of the question unread resets the connection.
        (proxy(&[(1, b"")]).await, Fault::ProxyUnreachable),
        (format!("socks5h://{socks_nobody}"), Fault::ProxyUnreachable),
        (
            format!("socks5h://{}", proxy(&[(1, b"")]).await),
            Fault::ProxyUnreachable,
        ),
        (
            format!("socks5h://{}", proxy(&[(GREETING, &[5, 0xff])]).await),
            Fault::ProxyWantsSignIn,
        ),
        (
            format!(
                "socks5h://a:b@{}",
                proxy(&[(GREETING, &[5, 2]), (SIGN_IN, &[1, 1])]).await
            ),
            Fault::ProxyWantsSignIn,
        ),
    ];
    for steps in refused_by_socks {
        cases.push((
            format!("socks5h://{}", proxy(steps).await),
            Fault::ProxyRefused,
        ));
    }

    let mut seen = HashSet::new();
    for (at, (address, expected)) in cases.into_iter().enumerate() {
        let address = if address.contains("://") {
            address
        } else {
            format!("http://{address}")
        };
        let error = reqwest_error(&address).await;
        let texts = texts(&error);
        assert_eq!(fault(&error), expected, "case {at}: {texts:?}");
        seen.extend(texts);
    }
    for (text, _) in HYPER_UTIL {
        assert!(seen.contains(*text), "no case makes {text:?}: {seen:#?}");
    }
}

/// An error that only looks like one of the table, or that a later version may have.
#[test]
fn unknown_text_is_never_a_proxys_fault() {
    #[derive(Debug)]
    struct Text(&'static str);
    impl fmt::Display for Text {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }
    impl Error for Text {}

    for text in [
        "tunnel error: the proxy wants a sign-in",
        "tunnel error: unsuccessful (407)",
        "Tunnel error: unsuccessful",
        "unsuccessful",
        "proxy authorization required",
        "",
    ] {
        assert_eq!(fault(&Text(text)), Fault::Other, "{text}");
    }
    assert_eq!(
        fault(&Text("tunnel error: unsuccessful")),
        Fault::ProxyRefused
    );
}

/// A TLS server for any number of connections.
async fn serve(server: Server) -> std::net::SocketAddr {
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![server.certificate], server.key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = acceptor.accept(stream).await;
        }
    });
    address
}

#[tokio::test]
async fn certificates_fault_is_known_from_reqwest_and_from_a_bare_handshake() {
    let company = Authority::new("Company");
    for (server, expected) in [
        (Authority::new("Stranger").server(), Fault::Untrusted),
        (
            company.server_with(|params| params.not_after = date_time_ymd(2021, 1, 1)),
            Fault::Expired,
        ),
        (
            company.server_with(|params| params.not_before = date_time_ymd(2090, 1, 1)),
            Fault::Expired,
        ),
        (
            company.server_with(|params| {
                let other = rcgen::CertificateParams::new(["other.example".to_owned()]);
                params.subject_alt_names = other.unwrap().subject_alt_names;
            }),
            Fault::WrongHost,
        ),
    ] {
        let address = serve(server).await;
        let error = reqwest::Client::builder()
            .use_preconfigured_tls(config(&company))
            .no_proxy()
            .resolve(SERVER, address)
            .build()
            .unwrap()
            .get(format!("https://{SERVER}:{}/", address.port()))
            .send()
            .await
            .unwrap_err();
        assert_eq!(fault(&error), expected, "{:?}", texts(&error));

        // What a WebSocket client gets that puts TLS on a stream of its own.
        let stream = TcpStream::connect(address).await.unwrap();
        let name = SERVER.try_into().unwrap();
        let error = TlsConnector::from(Arc::new(config(&company)))
            .connect(name, stream)
            .await
            .unwrap_err();
        assert_eq!(fault(&error), expected, "{error:?}");
        // The same as a source of another error, and by itself.
        assert_eq!(fault(&io::Error::other(error)), expected);
    }
}

#[tokio::test]
async fn connection_that_fails_without_a_proxy_is_something_else() {
    let (place, _port) = nobody().await;
    let error = reqwest::Client::builder()
        .use_preconfigured_tls(config(&Authority::new("Company")))
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("https://{place}/"))
        .send()
        .await
        .unwrap_err();
    assert_eq!(fault(&error), Fault::Other, "{:?}", texts(&error));
}
