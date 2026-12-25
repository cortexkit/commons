//! A proxy's address, as it stands in a variable or in the computer's settings.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use percent_encoding::{percent_decode_str, percent_encode, AsciiSet, CONTROLS};

use super::without_brackets;

/// The characters of a name or password that would end it, or that aren't allowed
/// in an address.
const RESERVED: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b':')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// What [`Proxy::url`] gives for a proxy that can't be used. The ending `.invalid`
/// is reserved, so no name server ever knows it.
const UNUSABLE: &str = "http://unusable-proxy-setting.invalid:80";

/// A proxy that connections have to take.
///
/// `Debug` hides name and password; only [`url`](Self::url) gives them.
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    address: ProxyAddress,
    credentials: Option<Credentials>,
    source: ProxySource,
}

/// Kind, host and port of a proxy. It never holds a name or a password, so it may
/// stand in logs and reports: `http://proxy.example:8080`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProxyAddress {
    kind: ProxyKind,
    /// Empty if the setting can't be understood.
    host: String,
    /// 0 if the kind has no usual port and the setting names none.
    port: u16,
}

/// How a program talks to a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProxyKind {
    /// HTTP, with the method `CONNECT`.
    Http,
    /// The same inside an encrypted connection to the proxy. Only `ConnectOptions` with
    /// `proxy_tls` can use it.
    Https,
    /// SOCKS5. The proxy resolves the names.
    Socks5,
    /// A proxy is set, but its address can't be understood or it's of another kind,
    /// such as SOCKS4. Connections have to fail then, not go direct.
    Unsupported,
}

/// Where a proxy was set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProxySource {
    /// An environment variable, such as `HTTPS_PROXY`.
    Variables,
    /// The computer's network settings.
    System,
    /// The app gave the setting with [`provide`](super::provide).
    Provided,
}

/// The sign-in from a proxy's address, decoded.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Credentials {
    pub(super) name: Vec<u8>,
    pub(super) password: Vec<u8>,
}

impl Proxy {
    /// Reads `[scheme://][name[:password]@]host[:port]`. `kind` counts if there is no
    /// scheme. A sign-in counts only if it comes from a variable. `None` if the value
    /// is empty.
    pub(super) fn parse(value: &str, kind: ProxyKind, source: ProxySource) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let (kind, rest) = match value.split_once("://") {
            None => (kind, value),
            Some((scheme, rest)) => {
                let kind = match scheme.to_ascii_lowercase().as_str() {
                    "http" => ProxyKind::Http,
                    "https" => ProxyKind::Https,
                    "socks" | "socks5" | "socks5h" => ProxyKind::Socks5,
                    _ => ProxyKind::Unsupported,
                };
                (kind, rest)
            }
        };
        // The last sign, because people forget to encode one in a password.
        let (sign_in, rest) = match rest.rsplit_once('@') {
            Some((sign_in, rest)) => (Some(sign_in), rest),
            None => (None, rest),
        };
        let place = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let address = match split_port(place) {
            Some((host, port)) => ProxyAddress::new(kind, host, port),
            None => ProxyAddress::unreadable(),
        };
        let credentials = sign_in
            .filter(|_| source == ProxySource::Variables)
            .and_then(Credentials::parse);
        Some(Self {
            address,
            credentials,
            source,
        })
    }

    /// A proxy whose host and port are settings of their own.
    pub(super) fn from_system(kind: ProxyKind, host: &str, port: Option<u16>) -> Option<Self> {
        let host = host.trim();
        (!host.is_empty()).then(|| Self {
            address: ProxyAddress::new(kind, without_brackets(host), port),
            credentials: None,
            source: ProxySource::System,
        })
    }

    pub(super) fn from_provided(host: &str, port: u16) -> Option<Self> {
        let bare = without_brackets(host);
        if port == 0 || !is_host(bare) {
            return None;
        }
        if bare != host && bare.parse::<Ipv6Addr>().is_err() {
            return None;
        }
        if bare.parse::<IpAddr>().is_err() && !is_dns_name(bare) {
            return None;
        }
        Some(Self {
            address: ProxyAddress::new(ProxyKind::Http, bare, Some(port)),
            credentials: None,
            source: ProxySource::Provided,
        })
    }

    /// Kind, host and port, without name and password.
    pub fn address(&self) -> &ProxyAddress {
        &self.address
    }

    /// Where it was set.
    pub fn source(&self) -> ProxySource {
        self.source
    }

    /// The whole address for a library that takes a proxy, **with name and password**.
    /// Never log it.
    ///
    /// For SOCKS5 it starts with `socks5h://`, which tells the library to let the
    /// proxy resolve the names.
    ///
    /// Libraries tend to ignore an address that they don't understand and to connect
    /// directly. So for a proxy of the kind [`ProxyKind::Unsupported`] this is an
    /// address that leads nowhere, and the connection fails.
    pub fn url(&self) -> String {
        let scheme = match self.address.kind {
            ProxyKind::Http => "http",
            ProxyKind::Https => "https",
            ProxyKind::Socks5 => "socks5h",
            ProxyKind::Unsupported => return UNUSABLE.into(),
        };
        let mut sign_in = String::new();
        if let Some(Credentials { name, password }) = &self.credentials {
            sign_in.extend(percent_encode(name, RESERVED));
            if !password.is_empty() {
                sign_in.push(':');
                sign_in.extend(percent_encode(password, RESERVED));
            }
            sign_in.push('@');
        }
        let host = bracketed(&self.address.host);
        let port = self.address.port;
        format!("{scheme}://{sign_in}{host}:{port}")
    }

    pub(super) fn credentials(&self) -> Option<&Credentials> {
        self.credentials.as_ref()
    }
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxy")
            .field("address", &self.address)
            .field("has_sign_in", &self.credentials.is_some())
            .field("source", &self.source)
            .finish()
    }
}

impl ProxyAddress {
    /// `host` comes without brackets.
    fn new(kind: ProxyKind, host: &str, port: Option<u16>) -> Self {
        if !is_host(host) {
            return Self::unreadable();
        }
        let usual_port = match kind {
            ProxyKind::Http => 80,
            ProxyKind::Https => 443,
            ProxyKind::Socks5 => 1080,
            ProxyKind::Unsupported => 0,
        };
        Self {
            kind,
            host: host.to_owned(),
            port: port.unwrap_or(usual_port),
        }
    }

    fn unreadable() -> Self {
        Self {
            kind: ProxyKind::Unsupported,
            host: String::new(),
            port: 0,
        }
    }

    /// How to talk to it.
    pub fn kind(&self) -> ProxyKind {
        self.kind
    }

    /// A name or an address, IPv6 without brackets. Empty if the setting can't be
    /// understood.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port that is set, or the usual one of its kind.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl fmt::Display for ProxyAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.is_empty() {
            return f.write_str("(an address that can't be understood)");
        }
        let host = bracketed(&self.host);
        let port = self.port;
        match self.kind {
            ProxyKind::Http => write!(f, "http://{host}:{port}"),
            ProxyKind::Https => write!(f, "https://{host}:{port}"),
            ProxyKind::Socks5 => write!(f, "socks5://{host}:{port}"),
            ProxyKind::Unsupported if port == 0 => write!(f, "{host} (of an unsupported kind)"),
            ProxyKind::Unsupported => write!(f, "{host}:{port} (of an unsupported kind)"),
        }
    }
}

impl ProxyKind {
    /// Whether [`connect_over`](super::connect_over) can use it.
    pub(super) fn is_supported(self) -> bool {
        matches!(self, Self::Http | Self::Socks5)
    }
}

impl Credentials {
    fn parse(sign_in: &str) -> Option<Self> {
        let (name, password) = sign_in.split_once(':').unwrap_or((sign_in, ""));
        (!sign_in.is_empty()).then(|| Self {
            name: percent_decode_str(name).collect(),
            password: percent_decode_str(password).collect(),
        })
    }
}

/// Splits `host[:port]`, where an IPv6 host has brackets if a port follows it. The
/// host comes back without them. `None` if the port isn't one.
pub(super) fn split_port(place: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = if let Some(rest) = place.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        match rest {
            "" => (host, ""),
            _ => (host, rest.strip_prefix(':')?),
        }
    } else {
        match place.split_once(':') {
            // More than one colon and no brackets: an IPv6 address without a port.
            Some((_, rest)) if rest.contains(':') => (place, ""),
            Some((host, port)) => (host, port),
            None => (place, ""),
        }
    };
    match port {
        "" => Some((host, None)),
        _ => {
            let port: u16 = port.parse().ok().filter(|port| *port != 0)?;
            Some((host, Some(port)))
        }
    }
}

/// Whether it's a name or an address that can stand in a request to a proxy. `host`
/// comes without brackets.
pub(super) fn is_host(host: &str) -> bool {
    let is_name = !host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if is_name && ends_in_a_number(host) {
        return host.parse::<Ipv4Addr>().is_ok();
    }
    is_name || host.parse::<Ipv6Addr>().is_ok()
}

/// Checks the DNS labels after `is_host` has ruled out URL syntax and addresses
/// that look like IPv4 but aren't.
fn is_dns_name(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            let bytes = label.as_bytes();
            bytes.len() <= 63
                && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        })
}

/// Such a host is an IPv4 address and never a name, says the URL standard. Libraries
/// refuse `203.0.113.999` for that reason, and some then connect without the proxy.
fn ends_in_a_number(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let last = host.rsplit('.').next().unwrap_or(host);
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    match hex {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// An IPv6 address needs brackets before a port.
pub(super) fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}
