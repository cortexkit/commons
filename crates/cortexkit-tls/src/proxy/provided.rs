//! A proxy setting delivered by the app instead of read from the system.

use super::exceptions::Exceptions;
use super::system::SystemProxies;
use super::{Proxies, Proxy, ProxyError, ProxyErrorCode};

/// What the app read from the current network. Pass it to [`provide`](super::provide).
#[non_exhaustive]
pub enum Provided {
    /// The app checked and there is no proxy.
    None,
    /// One HTTP proxy for both HTTP and HTTPS. Construct with [`Provided::http`].
    #[non_exhaustive]
    Http {
        /// A host name, IPv4 address or IPv6 address (with or without brackets).
        host: String,
        /// The proxy's port.
        port: u16,
        /// A comma-separated list of exceptions in Android's format.
        exceptions: String,
    },
}

impl Provided {
    /// One HTTP proxy, without sign-in. `host` is a host name or IP address, not a
    /// URL; `port` must be nonzero. [`provide`](super::provide) checks both.
    ///
    /// Join Android's list of exceptions with commas, or pass an empty string if
    /// there are none. Each entry ignores case and surrounding whitespace. A plain
    /// name matches only itself; `*.example.com` matches names ending in `.example.com`
    /// and `10.*` matches hosts starting with `10.`.
    pub fn http(host: impl Into<String>, port: u16, exceptions: impl Into<String>) -> Self {
        Self::Http {
            host: host.into(),
            port,
            exceptions: exceptions.into(),
        }
    }

    pub(super) fn into_system(self) -> Result<SystemProxies, ProxyError> {
        let Self::Http {
            host,
            port,
            exceptions,
        } = self
        else {
            return Ok(SystemProxies::default());
        };
        let proxy = Proxy::from_provided(&host, port)
            .ok_or_else(|| ProxyError::without_proxy(ProxyErrorCode::InvalidSetting))?;
        Ok(SystemProxies {
            proxies: Proxies {
                http: Some(proxy.clone()),
                https: Some(proxy),
            },
            exceptions: Exceptions::from_provided(&exceptions),
            script: None,
        })
    }
}
