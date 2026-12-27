//! Structured causes for failures of a secure connection.

use cortexkit_causes::{
    Cause, StaticCauseDefinition, StaticCauseList, StaticValueSpec, Value, ValueType,
};

use crate::{proxy, Fault};

const HOST: &[StaticValueSpec] = &[StaticValueSpec::new("host", ValueType::Name).optional()];

const fn definition(code: &'static str, about: &'static str) -> StaticCauseDefinition {
    StaticCauseDefinition::new(code, "connection", about).with_values(HOST)
}

const CERTIFICATE_EXPIRED: StaticCauseDefinition = definition(
    "certificate_expired",
    "The server's certificate has expired or is not yet valid. Check the computer's clock; if it is correct, the server's administrator can check the certificate.",
);
const CERTIFICATE_NOT_TRUSTED: StaticCauseDefinition = definition(
    "certificate_not_trusted",
    "This computer cannot verify the server's certificate. If this is a managed network, ask its administrator to check the certificate and the computer's trust settings.",
);
const CERTIFICATE_WRONG_ADDRESS: StaticCauseDefinition = definition(
    "certificate_wrong_address",
    "The server's certificate does not cover the requested host. Check the address; if it is correct, ask the server's administrator to check the certificate.",
);
const NO_SECURE_CONNECTION: StaticCauseDefinition = definition(
    "no_secure_connection",
    "A secure connection could not be made, and the error does not identify a specific certificate or proxy fault.",
);
const PROXY_NEEDS_SIGN_IN: StaticCauseDefinition = definition(
    "proxy_needs_sign_in",
    "The proxy requires a sign-in that did not succeed. Check the proxy sign-in or ask the network administrator.",
);
const PROXY_NOT_USABLE: StaticCauseDefinition = definition(
    "proxy_not_usable",
    "The proxy setting cannot be used. Check the proxy settings or ask the network administrator.",
);
const PROXY_REFUSED: StaticCauseDefinition = definition(
    "proxy_refused",
    "The proxy refused the connection to the server or did not give a usable reply. Ask the network administrator to check the proxy.",
);
const PROXY_UNREACHABLE: StaticCauseDefinition = definition(
    "proxy_unreachable",
    "The proxy could not be reached, did not answer, or could not be contacted securely. Check the network and proxy settings.",
);

/// The TLS library's published codes, also available as [`crate::CAUSES_JSON`].
pub static LIST: StaticCauseList = StaticCauseList::new(
    "cortexkit-tls",
    &[
        CERTIFICATE_EXPIRED,
        CERTIFICATE_NOT_TRUSTED,
        CERTIFICATE_WRONG_ADDRESS,
        NO_SECURE_CONNECTION,
        PROXY_NEEDS_SIGN_IN,
        PROXY_NOT_USABLE,
        PROXY_REFUSED,
        PROXY_UNREACHABLE,
    ],
);

/// A cause for a proxy setting that was refused as unusable, before connecting.
///
/// Supply the known host and, if valid and known, its port. Do not pass an
/// entire proxy setting: it can contain sign-in details or other private text.
pub fn proxy_not_usable(host: Option<&str>) -> Cause {
    let cause = Cause::new(PROXY_NOT_USABLE.code, PROXY_NOT_USABLE.group).with_module(LIST.owner);
    match host.filter(|host| proxy::is_cause_host(host, true) || proxy::is_cause_host(host, false))
    {
        Some(host) => cause.with_value("host", Value::name(host)),
        None => cause,
    }
}

impl Fault {
    /// A finished cause owned by `cortexkit-tls`, without changing the fault code.
    ///
    /// Supply only the known server host, or the known proxy host and port for
    /// a proxy fault. Leave it out if unknown. A URL, user info or a path is
    /// never included.
    pub fn cause(self, host: Option<&str>) -> Cause {
        let (row, proxy_fault) = match self {
            Self::Untrusted => (CERTIFICATE_NOT_TRUSTED, false),
            Self::Expired => (CERTIFICATE_EXPIRED, false),
            Self::WrongHost => (CERTIFICATE_WRONG_ADDRESS, false),
            Self::ProxyUnreachable => (PROXY_UNREACHABLE, true),
            Self::ProxyRefused => (PROXY_REFUSED, true),
            Self::ProxyWantsSignIn => (PROXY_NEEDS_SIGN_IN, true),
            Self::Other => (NO_SECURE_CONNECTION, false),
        };
        let cause = Cause::new(row.code, row.group).with_module(LIST.owner);
        match host.filter(|host| proxy::is_cause_host(host, proxy_fault)) {
            Some(host) => cause.with_value("host", Value::name(host)),
            None => cause,
        }
    }
}
