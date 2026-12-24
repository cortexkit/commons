//! Real connections to proxies on this computer that each test writes itself.

use std::future::Future;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

use super::exchanging::{proxy_at, HTTP_REFUSALS, SOCKS_REFUSALS};
use crate::proxy::connect::{self, Limits};
use crate::proxy::{ConnectOptions, Proxy, ProxyError, ProxyErrorCode, ProxyStream};

/// Long enough that no test reaches it on a busy machine.
const PATIENT: Limits = Limits {
    dial: Duration::from_secs(60),
    answer: Duration::from_secs(60),
};
const SHORT: Limits = Limits {
    dial: Duration::from_millis(300),
    answer: Duration::from_millis(300),
};

async fn connect_through(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    limits: &Limits,
) -> Result<ProxyStream, ProxyError> {
    connect::connect_through(proxy, host, port, limits, &ConnectOptions::new()).await
}

/// A proxy that does `serve` with its first connection. Returns its `host:port`.
async fn serve<F>(serve: impl FnOnce(TcpStream) -> F + Send + 'static) -> String
where
    F: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        serve(stream).await;
    });
    place
}

/// Reads the head of a request. The client waits for the answer, so nothing follows.
async fn request(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap()
}

/// An HTTP proxy that answers with these bytes, whatever it's asked, and stays open.
async fn answering(answer: &'static str) -> String {
    serve(move |mut stream| async move {
        request(&mut stream).await;
        stream.write_all(answer.as_bytes()).await.unwrap();
        sleep(PATIENT.answer).await;
    })
    .await
}

async fn ask(proxy: &str, limits: &Limits) -> Result<ProxyStream, ProxyError> {
    connect_through(Some(&proxy_at(proxy)), "server.example", 443, limits).await
}

async fn refusal(proxy: &str) -> ProxyError {
    ask(proxy, &PATIENT).await.unwrap_err()
}

async fn expect_echo(mut stream: ProxyStream) {
    stream.write_all(b"ping").await.unwrap();
    let mut answer = [0; 4];
    stream.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"ping");
}

async fn echo(mut stream: TcpStream) {
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
}

#[tokio::test]
async fn http_proxy_gets_the_name_and_the_sign_in() {
    for (sign_in, host, expected) in [
        // The name leads nowhere, so this only works if nothing here resolves it.
        (
            "",
            "server.example",
            "CONNECT server.example:443 HTTP/1.1\r\nHost: server.example:443\r\n\r\n",
        ),
        (
            "",
            "2001:db8::1",
            "CONNECT [2001:db8::1]:443 HTTP/1.1\r\nHost: [2001:db8::1]:443\r\n\r\n",
        ),
        (
            "",
            "[2001:db8::1]",
            "CONNECT [2001:db8::1]:443 HTTP/1.1\r\nHost: [2001:db8::1]:443\r\n\r\n",
        ),
        // The example of RFC 7617, with one character encoded.
        (
            "Aladdin:open%20sesame@",
            "203.0.113.5",
            "CONNECT 203.0.113.5:443 HTTP/1.1\r\nHost: 203.0.113.5:443\r\n\
             Proxy-Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==\r\n\r\n",
        ),
    ] {
        let place = serve(move |mut stream| async move {
            assert_eq!(request(&mut stream).await, expected);
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\nVia: x\r\n\r\n")
                .await
                .unwrap();
            echo(stream).await;
        })
        .await;
        let proxy = proxy_at(&format!("http://{sign_in}{place}"));
        let stream = connect_through(Some(&proxy), host, 443, &PATIENT)
            .await
            .unwrap();
        assert!(!format!("{stream:?}").contains("sesame"), "{stream:?}");
        expect_echo(stream).await;
    }
}

/// The server's first bytes can come in one packet with the end of the head, and the
/// head can come in any pieces.
#[tokio::test]
async fn first_bytes_of_the_server_are_neither_lost_nor_read_too_early() {
    for answer in [
        "HTTP/1.1 200 OK\r\nVia: x\r\n\r\n\r\n\r\nfirst",
        "HTTP/1.0 200\n\n\r\n\r\nfirst",
    ] {
        for cut in 0..answer.len() {
            let place = serve(move |mut stream| async move {
                stream.set_nodelay(true).unwrap();
                request(&mut stream).await;
                let (start, end) = answer.as_bytes().split_at(cut);
                stream.write_all(start).await.unwrap();
                sleep(Duration::from_millis(5)).await;
                stream.write_all(end).await.unwrap();
            })
            .await;
            let mut stream = ask(&place, &PATIENT).await.unwrap();
            let mut bytes = String::new();
            stream.read_to_string(&mut bytes).await.unwrap();
            assert_eq!(bytes, "\r\n\r\nfirst", "cut at {cut}");
        }
    }
}

#[tokio::test]
async fn socks5_proxy_gets_the_name_and_the_sign_in() {
    let mut name = b"\x05\x01\x00\x03\x0eserver.example".to_vec();
    name.extend(443u16.to_be_bytes());
    let ipv4 = b"\x05\x01\x00\x01\xcb\x00\x71\x05\x01\xbb".to_vec();
    let mut ipv6 = b"\x05\x01\x00\x04\x20\x01\x0d\xb8".to_vec();
    ipv6.extend([0; 11]);
    ipv6.extend(b"\x01\x01\xbb");

    // Each with another form of the address that the proxy answers with.
    for (host, expected, answer) in [
        (
            "server.example",
            name,
            b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00".to_vec(),
        ),
        (
            "203.0.113.5",
            ipv4,
            b"\x05\x00\x00\x03\x02me\x00\x00".to_vec(),
        ),
        (
            "[2001:db8::1]",
            ipv6,
            [&b"\x05\x00\x00\x04"[..], &[0; 18]].concat(),
        ),
    ] {
        for with_sign_in in [false, true] {
            let (expected, answer) = (expected.clone(), answer.clone());
            let place = serve(move |mut stream| async move {
                let mut greeting = vec![0; if with_sign_in { 4 } else { 3 }];
                stream.read_exact(&mut greeting).await.unwrap();
                if with_sign_in {
                    assert_eq!(greeting, [5, 2, 0, 2]);
                    stream.write_all(&[5, 2]).await.unwrap();
                    let mut sign_in = [0; 11];
                    stream.read_exact(&mut sign_in).await.unwrap();
                    assert_eq!(&sign_in, b"\x01\x04name\x04p@ss");
                    stream.write_all(&[1, 0]).await.unwrap();
                } else {
                    assert_eq!(greeting, [5, 1, 0]);
                    stream.write_all(&[5, 0]).await.unwrap();
                }
                let mut request = vec![0; expected.len()];
                stream.read_exact(&mut request).await.unwrap();
                assert_eq!(request, expected);
                // The server's first byte comes in one packet with the answer.
                stream
                    .write_all(&[answer, b"!".to_vec()].concat())
                    .await
                    .unwrap();
                echo(stream).await;
            })
            .await;
            let sign_in = if with_sign_in { "name:p%40ss@" } else { "" };
            let proxy = proxy_at(&format!("socks5://{sign_in}{place}"));
            let mut stream = connect_through(Some(&proxy), host, 443, &PATIENT)
                .await
                .unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), b'!');
            expect_echo(stream).await;
        }
    }
}

/// `steps` are the answers that the proxy still gives before it goes silent. The
/// sizes say how much it reads before each.
#[tokio::test]
async fn proxy_that_hangs_at_any_step_ends_at_the_limit() {
    type Steps = &'static [(usize, &'static [u8])];
    let cases: [(&str, Steps); 7] = [
        ("http://", &[]),
        ("http://", &[(1, b"HTT")]),
        ("http://", &[(1, b"HTTP/1.1 200 OK\r\nVia: x\r\n")]),
        ("socks5://", &[]),
        ("socks5://name:secret@", &[(4, &[5, 2])]),
        ("socks5://", &[(3, &[5, 0])]),
        ("socks5://", &[(3, &[5, 0]), (1, &[5, 0, 0, 1, 0])]),
    ];
    for (start, steps) in cases {
        let place = serve(move |mut stream| async move {
            for (size, answer) in steps.iter() {
                stream.read_exact(&mut vec![0; *size]).await.unwrap();
                stream.write_all(answer).await.unwrap();
            }
            sleep(PATIENT.answer).await;
        })
        .await;
        let started = Instant::now();
        let error = ask(&format!("{start}{place}"), &SHORT).await.unwrap_err();
        assert_eq!(error.code(), ProxyErrorCode::NoAnswer, "{start} {steps:?}");
        let waited = started.elapsed();
        assert!(waited >= SHORT.answer, "{waited:?}");
        assert!(waited < SHORT.answer * 20, "{waited:?}");
    }
}

/// The limit is for the whole answer, not for each piece of it.
#[tokio::test]
async fn proxy_that_answers_drop_by_drop_ends_at_the_limit() {
    let place = serve(|mut stream| async move {
        request(&mut stream).await;
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nX: ").await;
        while stream.write_all(b"x").await.is_ok() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let answer = timeout(PATIENT.answer, ask(&place, &SHORT)).await.unwrap();
    assert_eq!(answer.unwrap_err().code(), ProxyErrorCode::NoAnswer);
}

#[tokio::test]
async fn head_without_an_end_is_refused_early() {
    let place = serve(|mut stream| async move {
        request(&mut stream).await;
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n").await;
        while stream.write_all(b"X-Long: value\r\n").await.is_ok() {}
    })
    .await;
    assert_eq!(
        refusal(&place).await.code(),
        ProxyErrorCode::MalformedAnswer
    );
}

#[tokio::test]
async fn refusals_have_a_code_a_number_and_a_sentence() {
    for (sign_in, answer, code, status, sentence) in HTTP_REFUSALS {
        let place = answering(answer).await;
        let error = refusal(&format!("http://{sign_in}{place}")).await;
        assert_eq!((error.code(), error.status()), (*code, *status), "{answer}");
        let expected =
            format!("The proxy http://{place} from the environment variables {sentence}");
        assert_eq!(error.to_string(), expected);
        assert!(!format!("{error:?}").contains("secret"), "{error:?}");
    }
}

#[tokio::test]
async fn socks5_refusals_have_their_codes_too() {
    for (sign_in, steps, code, status) in SOCKS_REFUSALS {
        let place = serve(move |mut stream| async move {
            for (size, answer) in steps.iter() {
                stream.read_exact(&mut vec![0; *size]).await.unwrap();
                stream.write_all(answer).await.unwrap();
            }
            sleep(PATIENT.answer).await;
        })
        .await;
        let error = refusal(&format!("socks5://{sign_in}{place}")).await;
        assert_eq!(
            (error.code(), error.status()),
            (*code, *status),
            "{steps:?}"
        );
    }
}

/// The server is reachable directly here, so only the rule keeps the client away.
#[tokio::test]
async fn no_direct_attempt_when_the_proxy_fails() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();

    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().to_string()
    };
    let hangs_up = serve(|stream| async move { drop(stream) }).await;
    let refuses = answering("HTTP/1.1 503 No\r\n\r\n").await;
    for (proxy, code) in [
        (closed.clone(), ProxyErrorCode::NoAnswer),
        (format!("socks5://{closed}"), ProxyErrorCode::NoAnswer),
        (
            "http://no-such-proxy.invalid:8080".into(),
            ProxyErrorCode::NoAnswer,
        ),
        (hangs_up, ProxyErrorCode::NoAnswer),
        (refuses, ProxyErrorCode::Refused),
        (format!("https://{closed}"), ProxyErrorCode::Unsupported),
        (format!("socks4://{closed}"), ProxyErrorCode::Unsupported),
        ("http://p.example:port".into(), ProxyErrorCode::Unsupported),
    ] {
        let error = connect_through(Some(&proxy_at(&proxy)), "127.0.0.1", port, &PATIENT)
            .await
            .unwrap_err();
        assert_eq!(error.code(), code, "{proxy}");
        assert!(error.proxy().is_some());
    }
    let attempt = timeout(Duration::from_millis(200), server.accept()).await;
    assert!(attempt.is_err(), "{attempt:?}");

    // The same server without a proxy, to show that it was reachable all the time.
    let (stream, _) = tokio::join!(connect_through(None, "127.0.0.1", port, &PATIENT), async {
        server.accept().await.unwrap()
    });
    assert_eq!(
        stream.unwrap().tcp_stream().peer_addr().unwrap().port(),
        port
    );
}

#[tokio::test]
async fn direct_connection_that_fails_has_its_own_code() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let error = connect_through(None, "127.0.0.1", port, &PATIENT)
        .await
        .unwrap_err();
    assert_eq!(error.code(), ProxyErrorCode::ConnectionFailed);
    assert_eq!(error.code().as_str(), "connection_failed");
    assert_eq!(error.to_string(), "The server couldn't be reached.");
    assert!(std::error::Error::source(&error).is_some());
}

/// A line break in a name would add lines to the request.
#[tokio::test]
async fn name_that_isnt_one_never_reaches_the_proxy() {
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = proxy.local_addr().unwrap().to_string();
    let long = "a".repeat(256);
    for host in [
        "",
        "a b",
        "server.example\r\nX: y",
        "server.example/x",
        "münchen.example",
        &long,
    ] {
        for start in ["http://", "socks5://"] {
            let proxy = proxy_at(&format!("{start}{place}"));
            let error = connect_through(Some(&proxy), host, 443, &PATIENT)
                .await
                .unwrap_err();
            assert_eq!(error.code(), ProxyErrorCode::InvalidTarget, "{host:?}");
        }
    }
    let attempt = timeout(Duration::from_millis(200), proxy.accept()).await;
    assert!(attempt.is_err(), "{attempt:?}");
}

/// The proxy hangs, and the steps' own limits are far away.
#[tokio::test]
async fn callers_deadline_ends_everything() {
    fn assert_late(error: &ProxyError) {
        let cause = std::error::Error::source(error).unwrap();
        let cause = cause.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(cause.kind(), std::io::ErrorKind::TimedOut);
    }

    let place = answering("HTTP/1.1 200 OK\r\nX: ").await;
    let start = Instant::now();
    let options = ConnectOptions::new().deadline(start + Duration::from_millis(300));
    let proxy = proxy_at(&place);
    let error = connect::connect_through(Some(&proxy), "server.example", 443, &PATIENT, &options)
        .await
        .unwrap_err();
    assert_eq!(error.code(), ProxyErrorCode::NoAnswer);
    assert_late(&error);
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(300), "{waited:?}");
    assert!(waited < Duration::from_secs(10), "{waited:?}");

    // One that's over already. The server would answer.
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let options = ConnectOptions::new().deadline(Instant::now());
    let error = options
        .connect("https", "127.0.0.1", port)
        .await
        .unwrap_err();
    assert_eq!(error.code(), ProxyErrorCode::ConnectionFailed);
    assert_late(&error);

    let options = ConnectOptions::new().deadline(Instant::now() + PATIENT.dial);
    options.connect("https", "127.0.0.1", port).await.unwrap();
}
