//! What is said to a proxy before a connection leads to the server, without any
//! input or output of its own. So the Tokio form and the blocking form share every
//! text, every limit and every rule.

use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::time::{Duration, Instant};

use base64::prelude::{Engine as _, BASE64_STANDARD};

use super::address::{bracketed, is_host, Credentials};
use super::error::Failure;
use super::{without_brackets, Proxy, ProxyError, ProxyErrorCode, ProxyKind};

/// How long one answer of the proxy may take. The proxy connects to the server before
/// it answers, so this is long.
pub(super) const ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// The longest head of an answer to `CONNECT`.
const LONGEST_HEAD: usize = 16 * 1024;

/// Asks the proxy for a connection to `host:port` on a blocking stream that the caller
/// has opened to [`Proxy::address`]. Afterwards the stream leads to the server: the
/// next byte it gives is the server's first one, so TLS can start on it.
///
/// It's for programs without Tokio, and needs no feature. It works for HTTP and SOCKS5
/// proxies. It refuses an `https://` proxy before it says anything, because it can't
/// see whether TLS to the proxy runs on the stream, and without it the password would be
/// readable on the way.
///
/// The head of an answer may have 16 KiB, and an answer may take 30 seconds. But only
/// the stream itself can end a read that hangs, so **set a read and a write timeout on
/// the socket**. An error of the stream ends the exchange and is the
/// [`source`](std::error::Error::source) of the result.
///
/// # Errors
///
/// [`ProxyError::code`] says what went wrong. Nothing was sent to the server then.
/// Close the stream, it's of no further use.
pub fn connect_over<S: Read + Write + ?Sized>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
) -> Result<(), ProxyError> {
    talk(stream, proxy, host, port, ANSWER_LIMIT)
}

pub(super) fn talk<S: Read + Write + ?Sized>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
    limit: Duration,
) -> Result<(), ProxyError> {
    let mut exchange = Exchange::new(proxy, host, port, false)?;
    let mut answer = Vec::new();
    let mut asked = Instant::now();
    loop {
        let length = match exchange
            .next(&answer)
            .map_err(|failure| failure.of(proxy))?
        {
            Step::Done => return Ok(()),
            Step::Ask { question, length } => {
                asked = Instant::now();
                stream
                    .write_all(&question)
                    .and_then(|()| stream.flush())
                    .map_err(|error| Failure::no_answer(error).of(proxy))?;
                length
            }
            Step::Read { length } => length,
        };
        answer.resize(length, 0);
        let read = stream.read_exact(&mut answer);
        // A proxy that gives a byte now and then never lets the socket's timeout end.
        let in_time = if asked.elapsed() < limit {
            Ok(())
        } else {
            Err(io::ErrorKind::TimedOut.into())
        };
        read.and(in_time)
            .map_err(|error| Failure::no_answer(error).of(proxy))?;
    }
}

/// What the caller of [`Exchange::next`] has to do.
pub(super) enum Step {
    /// Send this, and read exactly so many bytes of the answer. The time for the
    /// answer starts here.
    Ask { question: Vec<u8>, length: usize },
    /// Read exactly so many bytes more of the same answer.
    Read { length: usize },
    /// The stream leads to the server.
    Done,
}

/// The talk with one proxy about one server.
pub(super) struct Exchange<'a> {
    host: &'a str,
    port: u16,
    credentials: Option<&'a Credentials>,
    state: State,
}

enum State {
    HttpStart,
    HttpHead(Vec<u8>),
    SocksStart,
    SocksMethod,
    SocksSignIn,
    SocksReply,
    SocksNameLength,
    SocksRest,
}

mod socks {
    pub(super) const VERSION: u8 = 5;
    pub(super) const NO_SIGN_IN: u8 = 0;
    pub(super) const NAME_AND_PASSWORD: u8 = 2;
    pub(super) const NONE_ACCEPTED: u8 = 0xff;
    pub(super) const CONNECT: u8 = 1;
    pub(super) const IPV4: u8 = 1;
    pub(super) const NAME: u8 = 3;
    pub(super) const IPV6: u8 = 4;
}

impl<'a> Exchange<'a> {
    /// `has_tls` says that the caller can put TLS on the stream to the proxy.
    pub(super) fn new(
        proxy: &'a Proxy,
        host: &'a str,
        port: u16,
        has_tls: bool,
    ) -> Result<Self, ProxyError> {
        let state = match proxy.address().kind() {
            ProxyKind::Http => State::HttpStart,
            ProxyKind::Https if has_tls => State::HttpStart,
            ProxyKind::Socks5 => State::SocksStart,
            ProxyKind::Https | ProxyKind::Unsupported => {
                return Err(Failure::new(ProxyErrorCode::Unsupported).of(proxy));
            }
        };
        let host = without_brackets(host);
        // Checked before the proxy hears anything, because a line break in the name
        // would add lines to the request.
        if !is_host(host) {
            return Err(Failure::new(ProxyErrorCode::InvalidTarget).of(proxy));
        }
        Ok(Self {
            host,
            port,
            credentials: proxy.credentials(),
            state,
        })
    }

    /// Takes the bytes that the last step asked for, none at the start.
    pub(super) fn next(&mut self, answer: &[u8]) -> Result<Step, Failure> {
        let (state, step) = match (&mut self.state, answer) {
            (State::HttpStart, _) => {
                // One byte at a time from here on, because the next one after the head
                // is the server's and can't be put back.
                (State::HttpHead(Vec::new()), ask(self.http_request(), 1))
            }
            (State::HttpHead(head), _) => {
                head.extend_from_slice(answer);
                let start = &head[..head.len().min(5)];
                if !b"HTTP/".starts_with(start) || head.len() > LONGEST_HEAD {
                    return Err(Failure::MALFORMED);
                }
                // Some old proxies end lines without `\r`.
                if head.ends_with(b"\n\r\n") || head.ends_with(b"\n\n") {
                    judge(head)?;
                    return Ok(Step::Done);
                }
                return Ok(Step::Read { length: 1 });
            }

            // SOCKS5 (RFC 1928) with name and password (RFC 1929). Every answer says how
            // long it is.
            (State::SocksStart, _) => {
                let greeting = match self.credentials {
                    Some(_) => vec![
                        socks::VERSION,
                        2,
                        socks::NO_SIGN_IN,
                        socks::NAME_AND_PASSWORD,
                    ],
                    None => vec![socks::VERSION, 1, socks::NO_SIGN_IN],
                };
                (State::SocksMethod, ask(greeting, 2))
            }
            (State::SocksMethod, [socks::VERSION, method]) => match (*method, self.credentials) {
                (socks::NO_SIGN_IN, _) => (State::SocksReply, ask(self.socks_request()?, 4)),
                (socks::NAME_AND_PASSWORD, Some(credentials)) => {
                    (State::SocksSignIn, ask(socks_sign_in(credentials)?, 2))
                }
                (socks::NONE_ACCEPTED, None) => {
                    return Err(Failure::new(ProxyErrorCode::SignInRequired));
                }
                (socks::NONE_ACCEPTED, Some(_)) => {
                    return Err(Failure::new(ProxyErrorCode::SignInUnsupported));
                }
                _ => return Err(Failure::MALFORMED),
            },
            (State::SocksSignIn, [_, 0]) => (State::SocksReply, ask(self.socks_request()?, 4)),
            (State::SocksSignIn, _) => return Err(Failure::new(ProxyErrorCode::SignInRequired)),
            // The address from which the proxy connects follows. Nobody needs it, but it
            // has to be out of the way. Two bytes of a port end it.
            (State::SocksReply, [socks::VERSION, 0, _, socks::IPV4]) => {
                (State::SocksRest, Step::Read { length: 4 + 2 })
            }
            (State::SocksReply, [socks::VERSION, 0, _, socks::IPV6]) => {
                (State::SocksRest, Step::Read { length: 16 + 2 })
            }
            (State::SocksReply, [socks::VERSION, 0, _, socks::NAME]) => {
                (State::SocksNameLength, Step::Read { length: 1 })
            }
            (State::SocksReply, [socks::VERSION, reply, ..]) if *reply != 0 => {
                let status = (*reply).into();
                return Err(Failure::with_status(ProxyErrorCode::Refused, status));
            }
            (State::SocksNameLength, [length]) => {
                let length = usize::from(*length) + 2;
                (State::SocksRest, Step::Read { length })
            }
            (State::SocksRest, _) => return Ok(Step::Done),
            (State::SocksMethod | State::SocksReply | State::SocksNameLength, _) => {
                return Err(Failure::MALFORMED);
            }
        };
        self.state = state;
        Ok(step)
    }

    fn http_request(&self) -> Vec<u8> {
        let target = format!("{}:{}", bracketed(self.host), self.port);
        let mut text = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
        if let Some(Credentials { name, password }) = self.credentials {
            let pair = [name.as_slice(), b":", password].concat();
            text.push_str("Proxy-Authorization: Basic ");
            text.push_str(&BASE64_STANDARD.encode(pair));
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        text.into_bytes()
    }

    fn socks_request(&self) -> Result<Vec<u8>, Failure> {
        let mut message = vec![socks::VERSION, socks::CONNECT, 0];
        match self.host.parse() {
            Ok(IpAddr::V4(ip)) => {
                message.push(socks::IPV4);
                message.extend(ip.octets());
            }
            Ok(IpAddr::V6(ip)) => {
                message.push(socks::IPV6);
                message.extend(ip.octets());
            }
            Err(_) => {
                let length = u8::try_from(self.host.len())
                    .map_err(|_| Failure::new(ProxyErrorCode::InvalidTarget))?;
                message.extend([socks::NAME, length]);
                message.extend(self.host.as_bytes());
            }
        }
        message.extend(self.port.to_be_bytes());
        Ok(message)
    }
}

fn ask(question: Vec<u8>, length: usize) -> Step {
    Step::Ask { question, length }
}

fn socks_sign_in(Credentials { name, password }: &Credentials) -> Result<Vec<u8>, Failure> {
    let (Ok(name_length), Ok(password_length)) =
        (u8::try_from(name.len()), u8::try_from(password.len()))
    else {
        // Too long for this protocol, so the proxy can't know them either.
        return Err(Failure::new(ProxyErrorCode::SignInRequired));
    };
    let mut message = vec![1, name_length];
    message.extend(name);
    message.push(password_length);
    message.extend(password);
    Ok(message)
}

/// Whether the complete head of an HTTP proxy's answer opens the way.
fn judge(head: &[u8]) -> Result<(), Failure> {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.lines();
    let status = lines.next().and_then(status_of).ok_or(Failure::MALFORMED)?;
    match status {
        200..=299 => Ok(()),
        407 => {
            let mut offers = lines
                .filter_map(|line| line.split_once(':'))
                .filter(|(name, _)| name.trim().eq_ignore_ascii_case("proxy-authenticate"))
                .map(|(_, offer)| offer)
                .peekable();
            // Without any offer the name and password are the best guess.
            let basic = offers.peek().is_none() || offers.any(offers_basic);
            let code = if basic {
                ProxyErrorCode::SignInRequired
            } else {
                ProxyErrorCode::SignInUnsupported
            };
            Err(Failure::with_status(code, status))
        }
        _ => Err(Failure::with_status(ProxyErrorCode::Refused, status)),
    }
}

/// The number in `HTTP/1.1 200 Connection established`.
fn status_of(line: &str) -> Option<u16> {
    let (version, rest) = line.split_once(' ')?;
    let digits = rest.split(' ').next()?;
    (version.starts_with("HTTP/1.") && digits.len() == 3)
        .then(|| digits.parse().ok())
        .flatten()
}

/// Whether one of the sign-ins in the header is `Basic`. The header can hold
/// several, with commas between them and also inside of each.
fn offers_basic(header: &str) -> bool {
    let mut is_quoted = false;
    header
        .split(|c| {
            is_quoted ^= c == '"';
            c == ',' && !is_quoted
        })
        .filter_map(|part| part.split_whitespace().next())
        .any(|word| word.eq_ignore_ascii_case("basic"))
}
