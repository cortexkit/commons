//! Whose fault a failed connection was.

use std::error::Error;
use std::io;

use rustls::CertificateError;

use crate::proxy::{ProxyError, ProxyErrorCode};

#[cfg(test)]
mod tests;

/// Whose fault a failed connection was, as far as an error tells.
/// [`as_str`](Self::as_str) gives a text that stays the same between versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Fault {
    /// `untrusted`: the server's certificate comes from an unknown authority, or it's
    /// refused for another reason than the two below.
    Untrusted,
    /// `expired`: the server's certificate has expired or isn't valid yet. The second
    /// often means that this computer's clock is wrong.
    Expired,
    /// `wrong_host`: the server's certificate is for another name.
    WrongHost,
    /// `proxy_unreachable`: the proxy can't be reached, doesn't answer, or has no
    /// encrypted connection that can be trusted.
    ProxyUnreachable,
    /// `proxy_refused`: the proxy doesn't connect to this server.
    ProxyRefused,
    /// `proxy_wants_sign_in`: the proxy wants a sign-in that it didn't get, such as with
    /// the status 407.
    ProxyWantsSignIn,
    /// `other`: something else, or the error doesn't say.
    Other,
}

impl Fault {
    /// The fault as a text, for example `proxy_refused`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Untrusted => "untrusted",
            Self::Expired => "expired",
            Self::WrongHost => "wrong_host",
            Self::ProxyUnreachable => "proxy_unreachable",
            Self::ProxyRefused => "proxy_refused",
            Self::ProxyWantsSignIn => "proxy_wants_sign_in",
            Self::Other => "other",
        }
    }
}

/// Whose fault a failed connection was: the certificate's, the proxy's or something
/// else's. Takes an error of this crate, of `reqwest`, or any other one, and looks
/// through all of its sources.
///
/// [`ProxyError`] and the errors of rustls are known by their types. `reqwest` gets the
/// answers of a proxy from the crate `hyper-util`, whose errors for that aren't public.
/// They are known only by their exact texts, in the versions 0.1.20 to 0.1.22. A test
/// makes each of them with a real `reqwest` client. If another version has other texts,
/// the answer is [`Fault::Other`], never a wrong one.
///
/// `reqwest` doesn't tell apart a proxy that refuses and one whose answer makes no
/// sense. Both are [`Fault::ProxyRefused`] there. And it asks a proxy for an `http://`
/// address without a tunnel, so a refusal of the proxy is then an ordinary response with
/// a status such as 407, not an error.
pub fn fault(error: &(dyn Error + 'static)) -> Fault {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(fault) = fault_of(error) {
            return fault;
        }
        next = match error.downcast_ref::<io::Error>() {
            // Its `source` leaves out the error that it wraps and goes on behind it.
            Some(io) => io.get_ref().map(|inner| inner as _),
            None => error.source(),
        };
    }
    Fault::Other
}

/// What this error says itself, without its sources.
fn fault_of(error: &(dyn Error + 'static)) -> Option<Fault> {
    if let Some(error) = error.downcast_ref::<ProxyError>() {
        return Some(match error.code() {
            ProxyErrorCode::NoAnswer | ProxyErrorCode::TlsFailed => Fault::ProxyUnreachable,
            ProxyErrorCode::Refused => Fault::ProxyRefused,
            ProxyErrorCode::SignInRequired | ProxyErrorCode::SignInUnsupported => {
                Fault::ProxyWantsSignIn
            }
            ProxyErrorCode::ConnectionFailed
            | ProxyErrorCode::MalformedAnswer
            | ProxyErrorCode::Unsupported
            | ProxyErrorCode::InvalidTarget
            | ProxyErrorCode::SettingNotProvided
            | ProxyErrorCode::InvalidSetting => Fault::Other,
        });
    }
    if let Some(rustls::Error::InvalidCertificate(error)) = error.downcast_ref() {
        return Some(match error {
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. } => Fault::Expired,
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                Fault::WrongHost
            }
            _ => Fault::Untrusted,
        });
    }
    let text = error.to_string();
    HYPER_UTIL
        .iter()
        .find(|(known, _)| *known == text)
        .map(|(_, fault)| *fault)
}

/// The texts of `hyper-util` 0.1.20 to 0.1.22 for the answers of a proxy
/// (`client::legacy::connect::proxy`, the types `TunnelError` and `SocksError`). It's
/// what `reqwest` 0.12 and 0.13 use. The test makes every one of them.
///
/// An error of the connection to an `https://` proxy lies behind the first text, so its
/// certificate never counts as the server's.
const HYPER_UTIL: &[(&str, Fault)] = &[
    (
        "tunnel error: failed to create underlying connection",
        Fault::ProxyUnreachable,
    ),
    (
        "tunnel error: io error establishing tunnel",
        Fault::ProxyUnreachable,
    ),
    (
        "tunnel error: unexpected end of file",
        Fault::ProxyUnreachable,
    ),
    ("tunnel error: unsuccessful", Fault::ProxyRefused),
    (
        "tunnel error: proxy authorization required",
        Fault::ProxyWantsSignIn,
    ),
    (
        "SOCKS error: failed to create underlying connection",
        Fault::ProxyUnreachable,
    ),
    (
        "SOCKS error: io error during SOCKS handshake",
        Fault::ProxyUnreachable,
    ),
    ("SOCKS error: general server failure", Fault::ProxyRefused),
    ("SOCKS error: connection not allowed", Fault::ProxyRefused),
    ("SOCKS error: network unreachable", Fault::ProxyRefused),
    ("SOCKS error: host unreachable", Fault::ProxyRefused),
    ("SOCKS error: connection refused", Fault::ProxyRefused),
    ("SOCKS error: ttl expired", Fault::ProxyRefused),
    ("SOCKS error: command not supported", Fault::ProxyRefused),
    (
        "SOCKS error: address type not supported",
        Fault::ProxyRefused,
    ),
    (
        "SOCKS error: server does not support user/pass authentication",
        Fault::ProxyWantsSignIn,
    ),
    (
        "SOCKS error: credentials not accepted",
        Fault::ProxyWantsSignIn,
    ),
];
