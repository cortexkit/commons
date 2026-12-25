//! The targets that a proxy setting leaves out: `NO_PROXY` and the lists of macOS,
//! Windows and Android.

use std::net::{IpAddr, Ipv4Addr};

use super::address::split_port;
use super::{Scheme, Target};

/// The parts of a list are separated by commas (variables), semicolons or spaces
/// (Windows). None of them can stand inside a part.
fn parts(list: &str) -> impl Iterator<Item = &str> {
    list.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|part| !part.is_empty())
}

#[derive(Debug, Default)]
pub(super) struct Exceptions(Vec<Exception>);

#[derive(Debug)]
struct Exception {
    hosts: Hosts,
    /// Every scheme and port if there is none.
    scheme: Option<Scheme>,
    port: Option<u16>,
}

#[derive(Debug)]
enum Hosts {
    /// Names without a dot, such as `intranet`.
    Simple,
    /// This name only.
    Name(String),
    /// This name and every name below it.
    Domain(String),
    /// `*` stands for any number of characters, dots included.
    Pattern(String),
    /// The addresses that share the first bits with this one.
    Network(IpAddr, u8),
}

impl Exceptions {
    /// `NO_PROXY`: a name includes the names below it, as in curl.
    pub(super) fn from_variable(list: &str) -> Self {
        Self::parse(list, |name| match name.strip_prefix('.') {
            Some(domain) => Hosts::Domain(domain.into()),
            None => Hosts::Domain(name.into()),
        })
    }

    /// The list of macOS or Windows: a name means this name only, and one that starts
    /// with a dot the names below it. That's how macOS and the browsers read it.
    ///
    /// Where they differ, the wider reading counts: macOS itself understands `*` only
    /// at one end of a name and no ports, the browsers understand both everywhere.
    pub(super) fn from_system(list: &str) -> Self {
        Self::parse(list, |name| {
            if name.starts_with('.') {
                Hosts::Pattern(format!("*{name}"))
            } else {
                Hosts::Name(name.into())
            }
        })
    }

    /// Android's `http.nonProxyHosts` entries are host patterns, not the browser
    /// rules for desktop settings. A dot at the start has no special meaning.
    pub(super) fn from_provided(list: &str) -> Self {
        Self(
            list.split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| {
                    let part = part.to_ascii_lowercase();
                    let middle = part.strip_prefix('*').unwrap_or(&part);
                    let middle = middle.strip_suffix('*').unwrap_or(middle);
                    let hosts = if middle.len() < part.len() && !middle.contains('*') {
                        Hosts::Pattern(part)
                    } else {
                        Hosts::Name(part)
                    };
                    Exception {
                        hosts,
                        scheme: None,
                        port: None,
                    }
                })
                .collect(),
        )
    }

    pub(super) fn add_simple_names(&mut self) {
        self.0.push(Exception {
            hosts: Hosts::Simple,
            scheme: None,
            port: None,
        });
    }

    fn parse(list: &str, plain_name: impl Fn(&str) -> Hosts) -> Self {
        let exceptions = parts(list).filter_map(|part| {
            let part = part.to_ascii_lowercase();
            let (scheme, place) = match part.split_once("://") {
                Some(("http", place)) => (Some(Scheme::Http), place),
                Some(("https", place)) => (Some(Scheme::Https), place),
                Some(_) => return None,
                None => (None, part.as_str()),
            };
            let place = place.strip_suffix('/').unwrap_or(place);
            let (hosts, port) = if let Some((address, bits)) = network(place) {
                (Hosts::Network(address, bits), None)
            } else {
                let (host, port) = split_port(place)?;
                let host = host.strip_suffix('.').unwrap_or(host);
                let hosts = if let Ok(address) = host.parse::<IpAddr>() {
                    let address = address.to_canonical();
                    Hosts::Network(address, bits_of(address))
                } else if host == "<local>" {
                    Hosts::Simple
                } else if host.contains('*') {
                    Hosts::Pattern(host.into())
                } else if host.is_empty() {
                    return None;
                } else {
                    plain_name(host)
                };
                (hosts, port)
            };
            Some(Exception {
                hosts,
                scheme,
                port,
            })
        });
        Self(exceptions.collect())
    }

    pub(super) fn contain(&self, target: &Target) -> bool {
        self.0.iter().any(|exception| exception.contains(target))
    }
}

impl Exception {
    fn contains(&self, target: &Target) -> bool {
        if self.scheme.is_some_and(|scheme| scheme != target.scheme)
            || self.port.is_some_and(|port| port != target.port)
        {
            return false;
        }
        match &self.hosts {
            Hosts::Simple => target.address.is_none() && !target.host.contains('.'),
            Hosts::Name(name) => target.host == *name,
            Hosts::Domain(domain) => {
                let front = target.host.strip_suffix(domain.as_str());
                target.address.is_none()
                    && front.is_some_and(|front| front.is_empty() || front.ends_with('.'))
            }
            Hosts::Pattern(pattern) => matches(pattern, &target.host),
            Hosts::Network(network, bits) => target
                .address
                .is_some_and(|address| same_network(address, *network, *bits)),
        }
    }
}

/// Reads `address/bits`. macOS shortens IPv4 addresses here: `169.254/16`.
fn network(text: &str) -> Option<(IpAddr, u8)> {
    let (address, bits) = text.split_once('/')?;
    let address = super::without_brackets(address);
    let address: IpAddr = if address.contains(':') {
        address.parse().ok()?
    } else {
        let mut octets = [0; 4];
        for (at, part) in address.split('.').enumerate() {
            *octets.get_mut(at)? = part.parse().ok()?;
        }
        Ipv4Addr::from(octets).into()
    };
    let bits: u8 = bits.parse().ok()?;
    (bits <= bits_of(address)).then_some((address, bits))
}

fn bits_of(address: IpAddr) -> u8 {
    match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

fn same_network(a: IpAddr, b: IpAddr, bits: u8) -> bool {
    let bits = u32::from(bits);
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let differing = u32::from(a) ^ u32::from(b);
            differing.leading_zeros() >= bits
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let differing = u128::from(a) ^ u128::from(b);
            differing.leading_zeros() >= bits
        }
        _ => false,
    }
}

/// Whether `text` fits a pattern whose `*` stands for any number of characters.
fn matches(pattern: &str, text: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut text) = text.strip_prefix(start) else {
        return false;
    };
    let mut middle: Vec<&str> = rest.split('*').collect();
    let end = middle.pop().unwrap_or_default();
    for part in middle {
        match text.find(part) {
            Some(at) => text = &text[at + part.len()..],
            None => return false,
        }
    }
    text.ends_with(end)
}
