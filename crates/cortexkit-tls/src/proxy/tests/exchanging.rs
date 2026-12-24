//! The talk with a proxy on a blocking stream. The stream is in memory: it holds what
//! the proxy will say and keeps what it was told.

use std::error::Error;
use std::io::{self, Read, Write};
use std::thread;
use std::time::Duration;

use crate::proxy::exchange::talk;
use crate::proxy::{connect_over, Proxy, ProxyError, ProxyErrorCode, ProxyKind, ProxySource};
use crate::{fault, Fault};
use ProxyErrorCode::*;

/// Sign-in in the proxy's address, answer of the proxy, and what comes of it.
pub(super) type HttpRefusal = (
    &'static str,
    &'static str,
    ProxyErrorCode,
    Option<u16>,
    &'static str,
);

pub(super) const HTTP_REFUSALS: &[HttpRefusal] = &[
    (
        "",
        "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"a, b\"\r\n\r\n",
        SignInRequired,
        Some(407),
        "wants a name and password.",
    ),
    (
        "name:secret@",
        "HTTP/1.1 407 No\r\nproxy-authenticate: NTLM\r\nProxy-Authenticate: basic\r\n\r\n",
        SignInRequired,
        Some(407),
        "didn't accept the name and password.",
    ),
    (
        "",
        "HTTP/1.1 407 No\r\nProxy-Authenticate: Digest realm=\"x\", qop=auth, Basic realm=\"x\"\r\n\r\n",
        SignInRequired,
        Some(407),
        "wants a name and password.",
    ),
    (
        "",
        "HTTP/1.1 407 No\r\nContent-Length: 0\r\n\r\n",
        SignInRequired,
        Some(407),
        "wants a name and password.",
    ),
    (
        "",
        "HTTP/1.1 407 No\r\nProxy-Authenticate: Negotiate\r\nProxy-Authenticate: NTLM\r\n\r\n",
        SignInUnsupported,
        Some(407),
        "wants a sign-in that isn't supported, such as that of Windows (NTLM or Kerberos).",
    ),
    (
        "name:secret@",
        "HTTP/1.1 407 No\r\nProxy-Authenticate: Digest realm=\"say, basic\"\r\n\r\n",
        SignInUnsupported,
        Some(407),
        "wants a sign-in that isn't supported, such as that of Windows (NTLM or Kerberos).",
    ),
    (
        "",
        "HTTP/1.1 403 Forbidden\r\nContent-Length: 4\r\n\r\npage",
        Refused,
        Some(403),
        "refused the connection to this server (403).",
    ),
    ("", "HTTP/1.0 502 Bad\n\n", Refused, Some(502), "refused the connection to this server (502)."),
    ("", "HTTP/1.1 OK\r\n\r\n", MalformedAnswer, None, "gave an answer that can't be understood."),
    ("", "SSH-2.0-x\r\n", MalformedAnswer, None, "gave an answer that can't be understood."),
    ("", "\x05\x00", MalformedAnswer, None, "gave an answer that can't be understood."),
];

/// The answers that the proxy gives, and how much it reads before each.
pub(super) type Steps = &'static [(usize, &'static [u8])];

pub(super) const SOCKS_REFUSALS: &[(&str, Steps, ProxyErrorCode, Option<u16>)] = &[
    ("", &[(3, &[5, 0xff])], SignInRequired, None),
    ("name:secret@", &[(4, &[5, 0xff])], SignInUnsupported, None),
    (
        "name:secret@",
        &[(4, &[5, 2]), (13, &[1, 1])],
        SignInRequired,
        None,
    ),
    ("", &[(3, &[5, 1])], MalformedAnswer, None),
    ("", &[(3, b"HT")], MalformedAnswer, None),
    ("", &[(3, &[5, 0]), (21, &[5, 2, 0, 1])], Refused, Some(2)),
    (
        "",
        &[(3, &[5, 0]), (21, &[5, 0, 0, 9])],
        MalformedAnswer,
        None,
    ),
];

pub(super) fn proxy_at(value: &str) -> Proxy {
    Proxy::parse(value, ProxyKind::Http, ProxySource::Variables).unwrap()
}

struct Stream<'a> {
    says: Box<dyn Read + 'a>,
    heard: Vec<u8>,
}

impl<'a> Stream<'a> {
    fn new(says: impl Read + 'a) -> Self {
        Self {
            says: Box::new(says),
            heard: Vec::new(),
        }
    }

    fn rest(mut self) -> String {
        let mut rest = String::new();
        self.says.read_to_string(&mut rest).unwrap();
        rest
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.says.read(buffer)
    }
}

impl Write for Stream<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.heard.extend(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn refusal(stream: &mut Stream<'_>, proxy: &str) -> ProxyError {
    connect_over(stream, &proxy_at(proxy), "server.example", 443).unwrap_err()
}

#[test]
fn blocking_stream_leads_to_the_server_from_its_first_byte_on() {
    let answer = "HTTP/1.1 200 Connection established\r\nVia: x\r\n\r\n\r\n\r\nfirst";
    let mut stream = Stream::new(answer.as_bytes());
    let proxy = proxy_at("http://name:secret@p.example:3128");
    connect_over(&mut stream, &proxy, "server.example", 443).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&stream.heard),
        "CONNECT server.example:443 HTTP/1.1\r\nHost: server.example:443\r\n\
         Proxy-Authorization: Basic bmFtZTpzZWNyZXQ=\r\n\r\n"
    );
    assert_eq!(stream.rest(), "\r\n\r\nfirst");

    let answer = b"\x05\x02\x01\x00\x05\x00\x00\x03\x02me\x00\x00first";
    let mut stream = Stream::new(&answer[..]);
    let proxy = proxy_at("socks5://name:secret@p.example");
    connect_over(&mut stream, &proxy, "server.example", 443).unwrap();
    assert_eq!(
        stream.heard,
        b"\x05\x02\x00\x02\x01\x04name\x06secret\x05\x01\x00\x03\x0eserver.example\x01\xbb"
    );
    assert_eq!(stream.rest(), "first");
}

#[test]
fn blocking_form_has_the_same_refusals() {
    for (sign_in, answer, code, status, sentence) in HTTP_REFUSALS {
        let mut stream = Stream::new(answer.as_bytes());
        let error = refusal(&mut stream, &format!("http://{sign_in}p.example"));
        assert_eq!((error.code(), error.status()), (*code, *status), "{answer}");
        assert_eq!(
            error.to_string(),
            format!("The proxy http://p.example:80 from the environment variables {sentence}")
        );
        assert!(!format!("{error:?}").contains("secret"), "{error:?}");
        // Nobody asked for anything after the refusal.
        let heard = String::from_utf8(stream.heard).unwrap();
        assert!(
            heard.starts_with("CONNECT ") && heard.ends_with("\r\n\r\n"),
            "{heard}"
        );
        assert_eq!(heard.matches("\r\n\r\n").count(), 1);
    }
    for (sign_in, steps, code, status) in SOCKS_REFUSALS {
        let answer: Vec<u8> = steps
            .iter()
            .flat_map(|(_, answer)| *answer)
            .copied()
            .collect();
        let mut stream = Stream::new(&answer[..]);
        let error = refusal(&mut stream, &format!("socks5://{sign_in}p.example"));
        assert_eq!(
            (error.code(), error.status()),
            (*code, *status),
            "{steps:?}"
        );
        assert!(
            !format!("{error} {error:?}").contains("secret"),
            "{error:?}"
        );
        let asked: usize = steps.iter().map(|(size, _)| size).sum();
        assert_eq!(stream.heard.len(), asked, "{steps:?}");
    }
    // Longer than SOCKS5 can say.
    let mut stream = Stream::new(&[5, 2][..]);
    let error = refusal(
        &mut stream,
        &format!("socks5://{}:x@p.example", "n".repeat(256)),
    );
    assert_eq!(error.code(), SignInRequired);
}

#[test]
fn blocking_form_never_talks_to_a_proxy_that_it_cant_use() {
    for proxy in [
        "https://p.example",
        "socks4://p.example",
        "http://p.example:port",
    ] {
        let mut stream = Stream::new(io::empty());
        assert_eq!(refusal(&mut stream, proxy).code(), Unsupported, "{proxy}");
        assert!(stream.heard.is_empty());
    }
    let mut stream = Stream::new(io::empty());
    let error = connect_over(&mut stream, &proxy_at("p.example"), "a\r\nX: y", 443).unwrap_err();
    assert_eq!(error.code(), InvalidTarget);
    assert!(stream.heard.is_empty());
}

#[test]
fn blocking_form_ends_with_the_stream_the_head_or_the_time() {
    // The proxy hangs up.
    for says in ["", "HTTP/1.1 200 OK\r\n"] {
        let error = refusal(&mut Stream::new(says.as_bytes()), "p.example");
        assert_eq!(error.code(), NoAnswer);
    }

    // The caller's own error comes back, for example from a socket's timeout.
    struct Fails;
    impl Read for Fails {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    let error = refusal(&mut Stream::new(Fails), "p.example");
    assert_eq!(error.code(), NoAnswer);
    let cause = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(cause.kind(), io::ErrorKind::WouldBlock);

    // A head that never ends.
    let head = "HTTP/1.1 200 OK\r\nX: ".as_bytes().chain(io::repeat(b'x'));
    assert_eq!(
        refusal(&mut Stream::new(head), "p.example").code(),
        MalformedAnswer
    );
    // The longest head that is taken, and one byte more.
    for (length, is_taken) in [(16 * 1024, true), (16 * 1024 + 1, false)] {
        let start = "HTTP/1.1 200 OK\r\nX: ";
        let filling = "x".repeat(length - start.len() - 4);
        let head = format!("{start}{filling}\r\n\r\n");
        let mut stream = Stream::new(head.as_bytes());
        let answer = connect_over(&mut stream, &proxy_at("p.example"), "server.example", 443);
        assert_eq!(answer.is_ok(), is_taken, "{length}");
    }

    // One byte now and then, so that no single read ever takes long.
    struct Drips;
    impl Read for Drips {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_millis(20));
            buffer[0] = b'x';
            Ok(1)
        }
    }
    let mut stream = Stream::new("HTTP/1.1 200 OK\r\nX: ".as_bytes().chain(Drips));
    let limit = Duration::from_millis(300);
    let error = talk(
        &mut stream,
        &proxy_at("p.example"),
        "server.example",
        443,
        limit,
    );
    assert_eq!(error.unwrap_err().code(), NoAnswer);
}

#[test]
fn caller_that_opens_the_socket_itself_has_an_error_for_that_too() {
    let cause = io::Error::from(io::ErrorKind::ConnectionRefused);
    let error = ProxyError::not_reached(&proxy_at("http://name:secret@p.example"), cause);
    assert_eq!(error.code(), NoAnswer);
    assert_eq!(error.code().as_str(), "proxy_no_answer");
    assert_eq!(error.proxy().unwrap().host(), "p.example");
    assert_eq!(
        error.to_string(),
        "The proxy http://p.example:80 from the environment variables didn't answer."
    );
    assert!(!format!("{error:?}").contains("secret"), "{error:?}");

    // Nobody could have reached this one, so the sentence is about the setting.
    let cause = io::Error::from(io::ErrorKind::NotFound);
    let error = ProxyError::not_reached(&proxy_at("http://p.example:port"), cause);
    assert_eq!(error.code(), Unsupported);
}

#[test]
fn caller_whose_library_talks_to_the_proxy_gets_the_same_sentences() {
    let place = "The proxy http://p.example:80 from the environment variables";
    for (proxy, found, code, end) in [
        (
            "p.example",
            Fault::ProxyUnreachable,
            NoAnswer,
            "didn't answer.",
        ),
        (
            "p.example",
            Fault::ProxyRefused,
            Refused,
            "refused the connection to this server.",
        ),
        (
            "p.example",
            Fault::ProxyWantsSignIn,
            SignInRequired,
            "wants a name and password.",
        ),
        (
            "http://name:secret@p.example",
            Fault::ProxyWantsSignIn,
            SignInRequired,
            "didn't accept the name and password.",
        ),
    ] {
        let error = ProxyError::from_fault(&proxy_at(proxy), found).unwrap();
        assert_eq!((error.code(), error.status()), (code, None));
        assert_eq!(error.to_string(), format!("{place} {end}"));
        // Whoever looks through this error later finds the same fault.
        assert_eq!(fault(&error), found);
    }
    for other in [
        Fault::Untrusted,
        Fault::Expired,
        Fault::WrongHost,
        Fault::Other,
    ] {
        assert!(ProxyError::from_fault(&proxy_at("p.example"), other).is_none());
    }
    // A library may call a setting that it can't read a refusal.
    let unreadable = proxy_at("http://p.example:port");
    let error = ProxyError::from_fault(&unreadable, Fault::ProxyRefused).unwrap();
    assert_eq!(error.code(), Unsupported);
}

#[test]
fn whose_fault_it_was_comes_from_the_code() {
    for (proxy, answer, expected) in [
        ("p.example", "", Fault::ProxyUnreachable),
        ("p.example", "HTTP/1.1 403 No\r\n\r\n", Fault::ProxyRefused),
        (
            "p.example",
            "HTTP/1.1 407 No\r\n\r\n",
            Fault::ProxyWantsSignIn,
        ),
        (
            "p.example",
            "HTTP/1.1 407 No\r\nProxy-Authenticate: NTLM\r\n\r\n",
            Fault::ProxyWantsSignIn,
        ),
        ("p.example", "nonsense", Fault::Other),
        ("socks4://p.example", "", Fault::Other),
    ] {
        let error = refusal(&mut Stream::new(answer.as_bytes()), proxy);
        assert_eq!(fault(&error), expected, "{proxy} {answer}");
        // Also inside another error, as a WebSocket or HTTP client may give it.
        assert_eq!(fault(&io::Error::other(error)), expected);
    }
}
