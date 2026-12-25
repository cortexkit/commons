//! Why a connection through a proxy failed.

use std::fmt;
use std::io;

use super::{Proxy, ProxyAddress, ProxySource};
use crate::Fault;

/// What went wrong in the talk with a proxy, without the proxy.
pub(super) struct Failure {
    code: ProxyErrorCode,
    status: Option<u16>,
    cause: Option<io::Error>,
}

impl Failure {
    pub(super) const MALFORMED: Self = Self::new(ProxyErrorCode::MalformedAnswer);

    pub(super) const fn new(code: ProxyErrorCode) -> Self {
        Self {
            code,
            status: None,
            cause: None,
        }
    }

    /// `status` is the number that the proxy gave.
    pub(super) fn with_status(code: ProxyErrorCode, status: u16) -> Self {
        Self {
            status: Some(status),
            ..Self::new(code)
        }
    }

    pub(super) fn no_answer(cause: io::Error) -> Self {
        Self {
            cause: Some(cause),
            ..Self::new(ProxyErrorCode::NoAnswer)
        }
    }

    /// No encrypted connection to the proxy.
    #[cfg(feature = "tokio")]
    pub(super) fn of_tls(cause: io::Error) -> Self {
        let is_tls = cause
            .get_ref()
            .is_some_and(|inner| inner.is::<rustls::Error>());
        let mut failure = Self::no_answer(cause);
        if is_tls {
            failure.code = ProxyErrorCode::TlsFailed;
        }
        failure
    }

    pub(super) fn of(self, proxy: &Proxy) -> ProxyError {
        ProxyError {
            code: self.code,
            status: self.status,
            cause: self.cause,
            proxy: Some((proxy.address().clone(), proxy.source())),
            had_sign_in: proxy.credentials().is_some(),
        }
    }
}

/// Why there is no connection. Its text is a sentence for people. Neither the text nor
/// `Debug` has the name, the password or the server's address.
///
/// Whatever the [`code`](Self::code) is, nothing of the caller's was sent to the
/// server: the connection is only given out once it leads there. So a caller may
/// repeat its request on a new connection without sending it twice. At most the proxy
/// itself has already opened a connection to the server.
#[derive(Debug)]
pub struct ProxyError {
    code: ProxyErrorCode,
    status: Option<u16>,
    cause: Option<io::Error>,
    proxy: Option<(ProxyAddress, ProxySource)>,
    had_sign_in: bool,
}

/// What a program can tell apart. [`as_str`](Self::as_str) gives a text that stays
/// the same between versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProxyErrorCode {
    /// `connection_failed`: no proxy is set for this server, and the direct connection
    /// failed.
    ConnectionFailed,
    /// `proxy_no_answer`: the proxy can't be reached, didn't answer in time or closed
    /// the connection without a complete answer. Nothing was sent to the server.
    NoAnswer,
    /// `proxy_sign_in_required`: the proxy wants a name and password, and there are
    /// none or it didn't accept them. An HTTP proxy says this with the status 407.
    /// Nothing was sent to the server.
    SignInRequired,
    /// `proxy_sign_in_unsupported`: the proxy only takes a sign-in that this crate
    /// can't do, such as that of Windows (NTLM or Kerberos). The status is 407 here
    /// too. Nothing was sent to the server.
    SignInUnsupported,
    /// `proxy_refused`: the proxy answered, but doesn't connect to this server.
    /// [`ProxyError::status`] has its number. Nothing was sent to the server.
    Refused,
    /// `proxy_malformed_answer`: the answer isn't what such a proxy says, or its head
    /// is longer than 16 KiB.
    MalformedAnswer,
    /// `proxy_unsupported`: a proxy is set that can't be used, or its address can't be
    /// understood. An `https://` proxy needs `ConnectOptions` with `proxy_tls`.
    Unsupported,
    /// `proxy_tls_failed`: the encrypted connection to an `https://` proxy failed, for
    /// example because its certificate isn't trusted. Nothing was sent to the server.
    TlsFailed,
    /// `invalid_target`: the server's name can't stand in a request to a proxy.
    InvalidTarget,
    /// `setting_not_provided`: the Android app hasn't given its proxy setting yet.
    SettingNotProvided,
    /// `invalid_setting`: the host or port given to [`provide`](super::provide) is invalid.
    InvalidSetting,
}

impl ProxyErrorCode {
    /// The code as a text, for example `proxy_no_answer`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConnectionFailed => "connection_failed",
            Self::NoAnswer => "proxy_no_answer",
            Self::SignInRequired => "proxy_sign_in_required",
            Self::SignInUnsupported => "proxy_sign_in_unsupported",
            Self::Refused => "proxy_refused",
            Self::MalformedAnswer => "proxy_malformed_answer",
            Self::Unsupported => "proxy_unsupported",
            Self::TlsFailed => "proxy_tls_failed",
            Self::InvalidTarget => "invalid_target",
            Self::SettingNotProvided => "setting_not_provided",
            Self::InvalidSetting => "invalid_setting",
        }
    }
}

impl ProxyError {
    #[cfg(feature = "tokio")]
    pub(super) fn direct(cause: io::Error) -> Self {
        Self {
            cause: Some(cause),
            ..Self::without_proxy(ProxyErrorCode::ConnectionFailed)
        }
    }

    pub(super) fn without_proxy(code: ProxyErrorCode) -> Self {
        Self {
            code,
            status: None,
            cause: None,
            proxy: None,
            had_sign_in: false,
        }
    }

    /// For a program that opens the connection to the proxy itself: the error when that
    /// fails, with the same code and sentence as from the functions here. The code is
    /// [`Unsupported`](ProxyErrorCode::Unsupported) if the proxy couldn't have been used
    /// anyway, for example because its address can't be understood.
    pub fn not_reached(proxy: &Proxy, cause: io::Error) -> Self {
        let mut failure = Failure::no_answer(cause);
        if !proxy.address().kind().is_supported() {
            failure.code = ProxyErrorCode::Unsupported;
        }
        failure.of(proxy)
    }

    /// For a program whose library talks to the proxy itself, such as `reqwest`: the
    /// error for the [`fault`](crate::fault()) that its error shows, with the same code
    /// and sentence as from the functions here. It knows no
    /// [`status`](Self::status), because a [`Fault`] has none. `None` if the fault isn't
    /// the proxy's.
    pub fn from_fault(proxy: &Proxy, fault: Fault) -> Option<Self> {
        let code = match fault {
            Fault::ProxyUnreachable => ProxyErrorCode::NoAnswer,
            Fault::ProxyRefused => ProxyErrorCode::Refused,
            Fault::ProxyWantsSignIn => ProxyErrorCode::SignInRequired,
            Fault::Untrusted | Fault::Expired | Fault::WrongHost | Fault::Other => return None,
        };
        Some(if proxy.address().kind().is_supported() {
            Failure::new(code).of(proxy)
        } else {
            Failure::new(ProxyErrorCode::Unsupported).of(proxy)
        })
    }

    /// What went wrong.
    pub fn code(&self) -> ProxyErrorCode {
        self.code
    }

    /// The number that the proxy gave: the status of an HTTP proxy, such as 403, or
    /// the reply of a SOCKS5 proxy, which is below 256.
    pub fn status(&self) -> Option<u16> {
        self.status
    }

    /// The proxy, if one is set for the server.
    pub fn proxy(&self) -> Option<&ProxyAddress> {
        self.proxy.as_ref().map(|(address, _)| address)
    }
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((address, source)) = &self.proxy else {
            return f.write_str(match self.code {
                ProxyErrorCode::SettingNotProvided => {
                    "The app hasn't provided the proxy setting yet."
                }
                ProxyErrorCode::InvalidSetting => {
                    "The app's proxy setting needs a valid host and a nonzero port."
                }
                _ => "The server couldn't be reached.",
            });
        };
        let place = match source {
            ProxySource::Variables => "the environment variables",
            ProxySource::System => "the computer's network settings",
            ProxySource::Provided => "the app",
        };
        write!(f, "The proxy {address} from {place} ")?;
        match self.code {
            ProxyErrorCode::ConnectionFailed | ProxyErrorCode::NoAnswer => {
                f.write_str("didn't answer.")
            }
            ProxyErrorCode::SignInRequired if self.had_sign_in => {
                f.write_str("didn't accept the name and password.")
            }
            ProxyErrorCode::SignInRequired => f.write_str("wants a name and password."),
            ProxyErrorCode::SignInUnsupported => f.write_str(
                "wants a sign-in that isn't supported, such as that of Windows (NTLM or Kerberos).",
            ),
            ProxyErrorCode::Refused => {
                f.write_str("refused the connection to this server")?;
                if let Some(status) = self.status {
                    write!(f, " ({status})")?;
                }
                f.write_str(".")
            }
            ProxyErrorCode::MalformedAnswer => {
                f.write_str("gave an answer that can't be understood.")
            }
            ProxyErrorCode::Unsupported => {
                f.write_str("can't be used: only HTTP and SOCKS5 proxies are supported.")
            }
            ProxyErrorCode::TlsFailed => {
                f.write_str("has no encrypted connection that can be trusted.")
            }
            ProxyErrorCode::InvalidTarget => {
                f.write_str("wasn't asked, because the server's name isn't valid.")
            }
            ProxyErrorCode::SettingNotProvided | ProxyErrorCode::InvalidSetting => {
                unreachable!("a missing or invalid setting has no proxy address")
            }
        }
    }
}

impl std::error::Error for ProxyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_ref().map(|cause| cause as _)
    }
}
