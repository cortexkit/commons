//! The public functions with the environment and the settings of a whole process.
//! Each test starts this program again for one of its tests, because the variables
//! may only change for that child.

use std::process::Command;
use std::time::{Duration, Instant};

use cortexkit_tls::proxy::{for_target, status, ProxySetting, ProxySource};

#[cfg(feature = "tokio")]
#[allow(dead_code)] // Made for the other test programs, which need more of it.
mod support;

const CHILD: &str = "CORTEXKIT_TLS_TEST_CHILD";

fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs one test of this program in a process that has these variables for proxies
/// and no others.
fn run_child(test: &str, variables: &[(&str, &str)]) {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args([test, "--exact", "--nocapture"]);
    for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY"] {
        child.env_remove(name).env_remove(name.to_lowercase());
    }
    child.env_remove("SSL_CERT_DIR");
    child.env(CHILD, "1").envs(variables.iter().copied());
    let output = child.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{errors}");
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn variables_of_the_process_count() {
    if !is_child() {
        return run_child(
            "variables_of_the_process_count",
            &[
                ("https_proxy", "http://name:secret@p.example:3128"),
                ("NO_PROXY", "left-out.example"),
            ],
        );
    }
    let proxy = for_target("https", "server.example", 443).unwrap();
    assert_eq!(proxy.url(), "http://name:secret@p.example:3128");
    assert!(for_target("https", "left-out.example", 443).is_none());
    let status = status();
    let ProxySetting::Proxy { source, .. } = &status.https else {
        panic!("{status:?}");
    };
    assert_eq!(*source, ProxySource::Variables);
    // macOS and Windows can have a proxy for HTTP in the settings of this computer.
    if !cfg!(any(target_os = "macos", windows)) {
        assert!(for_target("http", "server.example", 80).is_none());
        assert_eq!(status.http, ProxySetting::NotSet);
    }
    assert!(!format!("{status:?}").contains("secret"), "{status:?}");
}

/// Reads the real settings of the computer that runs the tests. Nobody knows what
/// stands there, so only the time counts.
#[test]
fn settings_of_this_computer_are_read_within_the_limit() {
    if !is_child() {
        return run_child("settings_of_this_computer_are_read_within_the_limit", &[]);
    }
    let start = Instant::now();
    let status = status();
    let _ = for_target("https", "server.example", 443);
    let waited = start.elapsed();
    assert!(waited < Duration::from_secs(4), "{waited:?}");
    // On every other system there is nothing to read.
    if !cfg!(any(target_os = "macos", windows)) {
        assert_eq!(status.http, ProxySetting::NotSet);
        assert_eq!(status.https, ProxySetting::NotSet);
    }
}

/// What a program in such a company does: the only way out is a proxy with a sign-in,
/// and it opens the encrypted connection and closes it with a certificate of its own.
#[cfg(feature = "tokio")]
mod through_a_real_proxy {
    use std::sync::Arc;

    use cortexkit_tls::proxy::{connect, ConnectOptions, ProxyErrorCode, ProxyStream};
    use cortexkit_tls::{client_config, fault, used_computer_list, Fault};
    use rustls::pki_types::ServerName;
    use rustls::ServerConfig;
    use tokio::io::{
        copy_bidirectional, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    };
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    use super::support::{provider, Authority, Server, SERVER};
    use super::{is_child, run_child};

    fn acceptor(server: Server) -> TlsAcceptor {
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![server.certificate], server.key)
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }

    /// A certificate for a proxy at `localhost`.
    fn for_localhost(authority: &Authority) -> Server {
        authority.server_with(|params| {
            let names = rcgen::CertificateParams::new(["localhost".to_owned()]);
            params.subject_alt_names = names.unwrap().subject_alt_names;
        })
    }

    /// Serves one client, and returns the lines of its request.
    async fn act_as_proxy(
        client: impl AsyncRead + AsyncWrite + Unpin,
        target: &str,
    ) -> Vec<String> {
        let mut client = BufReader::new(client);
        let mut head = Vec::new();
        loop {
            let mut line = String::new();
            client.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            head.push(line.trim_end().to_owned());
        }
        let mut target = TcpStream::connect(target).await.unwrap();
        let answer = b"HTTP/1.1 200 Connection established\r\n\r\n";
        client.write_all(answer).await.unwrap();
        client.flush().await.unwrap();
        let _ = copy_bidirectional(&mut client, &mut target).await;
        head
    }

    /// Runs the child `test` with a proxy and a server, and with the company on the
    /// computer's certificate list. Checks what the proxy was asked.
    async fn run_through_proxy(test: &'static str, has_tls: bool) {
        let company = Authority::new("Company");
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = server.local_addr().unwrap().to_string();
        let accept = acceptor(company.server());
        let serving = tokio::spawn(async move {
            let (stream, _) = server.accept().await.unwrap();
            let mut stream = accept.accept(stream).await.unwrap();
            let mut question = [0; 4];
            stream.read_exact(&mut question).await.unwrap();
            assert_eq!(&question, b"ping");
            stream.write_all(b"pong").await.unwrap();
            stream.flush().await.unwrap();
            // Until the client has read it and hangs up.
            let _ = stream.read(&mut question).await;
        });

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = proxy.local_addr().unwrap().port();
        let accept = has_tls.then(|| acceptor(for_localhost(&company)));
        let proxying = tokio::spawn(async move {
            let (client, _) = proxy.accept().await.unwrap();
            match accept {
                Some(accept) => act_as_proxy(accept.accept(client).await.unwrap(), &target).await,
                None => act_as_proxy(client, &target).await,
            }
        });

        let scheme = if has_tls { "https" } else { "http" };
        run_company_child(
            test,
            &company,
            format!("{scheme}://name:secret@localhost:{port}"),
        )
        .await;
        serving.await.unwrap();
        assert_eq!(
            proxying.await.unwrap(),
            [
                "CONNECT server.example:443 HTTP/1.1",
                "Host: server.example:443",
                "Proxy-Authorization: Basic bmFtZTpzZWNyZXQ=",
            ]
        );
    }

    async fn run_company_child(test: &'static str, company: &Authority, proxy: String) {
        let name = test.replace("::", "-");
        let list = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}.pem", std::process::id()));
        std::fs::write(&list, company.pem()).unwrap();
        let file = list.to_str().unwrap().to_owned();
        tokio::task::spawn_blocking(move || {
            run_child(test, &[("HTTPS_PROXY", &proxy), ("SSL_CERT_FILE", &file)]);
        })
        .await
        .unwrap();
        std::fs::remove_file(&list).unwrap();
    }

    /// TLS to the server is the caller's.
    async fn talk_to_the_server(stream: ProxyStream) {
        let config = client_config(provider()).unwrap();
        let name = ServerName::try_from(SERVER).unwrap();
        let connector = TlsConnector::from(Arc::new(config));
        let mut stream = connector.connect(name, stream).await.unwrap();
        stream.write_all(b"ping").await.unwrap();
        stream.flush().await.unwrap();
        let mut answer = [0; 4];
        stream.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"pong");
        assert!(used_computer_list());
    }

    #[tokio::test]
    async fn tls_with_the_companys_certificate() {
        if !is_child() {
            let test = "through_a_real_proxy::tls_with_the_companys_certificate";
            return run_through_proxy(test, false).await;
        }
        // `server.example` leads nowhere, so only the proxy can find it.
        talk_to_the_server(connect("https", SERVER, 443).await.unwrap()).await;
    }

    #[tokio::test]
    async fn tls_inside_the_tls_of_an_https_proxy() {
        if !is_child() {
            let test = "through_a_real_proxy::tls_inside_the_tls_of_an_https_proxy";
            return run_through_proxy(test, true).await;
        }
        // Without a provider it's refused before the proxy hears anything.
        let error = connect("https", SERVER, 443).await.unwrap_err();
        assert_eq!(error.code(), ProxyErrorCode::Unsupported);

        let options = ConnectOptions::new().proxy_tls(provider());
        let stream = options.connect("https", SERVER, 443).await.unwrap();
        assert!(!format!("{stream:?}").contains("secret"), "{stream:?}");
        talk_to_the_server(stream).await;
    }

    #[tokio::test]
    async fn https_proxy_with_a_strangers_certificate_gets_no_password() {
        if is_child() {
            let options = ConnectOptions::new().proxy_tls(provider());
            let error = options.connect("https", SERVER, 443).await.unwrap_err();
            assert_eq!(error.code(), ProxyErrorCode::TlsFailed);
            assert_eq!(error.code().as_str(), "proxy_tls_failed");
            // The proxy's certificate, not the server's.
            assert_eq!(fault(&error), Fault::ProxyUnreachable);
            assert!(
                !format!("{error} {error:?}").contains("secret"),
                "{error:?}"
            );
            return;
        }
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = proxy.local_addr().unwrap().port();
        let accept = acceptor(for_localhost(&Authority::new("Stranger")));
        let proxying = tokio::spawn(async move {
            let (client, _) = proxy.accept().await.unwrap();
            accept.accept(client).await.is_ok()
        });
        run_company_child(
            "through_a_real_proxy::https_proxy_with_a_strangers_certificate_gets_no_password",
            &Authority::new("Company"),
            format!("https://name:secret@localhost:{port}"),
        )
        .await;
        assert!(!proxying.await.unwrap());
    }
}
