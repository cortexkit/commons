//! The proxy from the computer's network settings.
//!
//! Some company networks let programs reach the internet only through a proxy.
//! [`for_target`] says which one a connection has to take, [`status`] what is set
//! on this computer. [`connect_over`] asks the proxy for the connection on a blocking
//! stream that the caller has opened. With the feature `tokio`, `connect` does it all.
//!
//! Each kind of connection, HTTP and HTTPS, has its own proxy: the one from the
//! variable for this kind (`HTTP_PROXY` or `HTTPS_PROXY`), then the one from
//! `ALL_PROXY`, then the one from the settings of macOS or Windows for this account. On
//! other systems there are only the variables. `NO_PROXY` always counts, the exceptions
//! of the computer's settings only for the proxies from there.
//!
//! Ask for each new connection and never fall back to a direct one when the proxy
//! fails: that would send traffic past what the network's owner has set.
//!
//! Don't use it for local services, pinned servers or links between devices.

use std::cell::OnceCell;
use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

mod address;
#[cfg(feature = "tokio")]
mod connect;
#[cfg(feature = "tokio")]
mod dial;
mod error;
mod exceptions;
mod exchange;
// Only macOS and Windows have settings to read. The rest of the module, which is
// tested on every system, would count as unused elsewhere.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
mod system;
#[cfg(test)]
mod tests;
mod variables;

pub use address::{Proxy, ProxyAddress, ProxyKind, ProxySource};
#[cfg(feature = "tokio")]
pub use connect::{connect, ConnectOptions, ProxyStream};
pub use error::{ProxyError, ProxyErrorCode};
pub use exchange::connect_over;

use system::{SystemProxies, SystemSettings};
use variables::Variables;

/// The proxy for a connection to `host:port`, or none for a direct one.
///
/// The schemes `http` and `ws` take the proxy that is set for HTTP, every other one
/// the proxy for HTTPS. `host` is a name or an address, IPv6 with or without
/// brackets. Names are never resolved here.
///
/// This computer, link-local and private addresses and `.local` names always go
/// direct.
///
/// The computer's settings are read again when the last reading is older than 30
/// seconds. That can hold the calling thread for up to 3 seconds. Without an answer
/// the last known settings count, and without any the connection goes direct.
///
/// A proxy that is set but can't be used is still returned, never replaced by a
/// direct connection. See [`ProxyKind::Unsupported`].
pub fn for_target(scheme: &str, host: &str, port: u16) -> Option<Proxy> {
    Settings::of_process().for_target(scheme, host, port)
}

/// What stands in the settings for each kind of connection, for health and problem
/// reports, without names and passwords.
///
/// Can hold the calling thread for up to 3 seconds, like [`for_target`].
pub fn status() -> ProxyStatus {
    Settings::of_process().status()
}

/// What [`status`] found, for each kind of connection. The two can differ, because a
/// variable for one kind leaves the other one to the computer's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProxyStatus {
    /// For the schemes `http` and `ws`.
    pub http: ProxySetting,
    /// For all other connections.
    pub https: ProxySetting,
}

/// What is set for one kind of connection. Without a [`Proxy`](Self::Proxy) these
/// connections go direct, and the variant says why.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProxySetting {
    /// Connections take this proxy, except to the servers that are left out.
    #[non_exhaustive]
    Proxy {
        /// Kind, host and port.
        address: ProxyAddress,
        /// Where it is set.
        source: ProxySource,
    },
    /// No proxy is set.
    NotSet,
    /// Nothing names a proxy for these connections, but the computer's settings have a
    /// script that would choose one. This crate doesn't run scripts.
    ///
    /// It also stands here if only the other kind of connection has a proxy.
    OnlyScript(ProxyScript),
    /// No variable names a proxy, and the computer's settings couldn't be read, now or
    /// earlier.
    Unreadable,
}

/// How the computer would find the script that chooses a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProxyScript {
    /// The settings hold the script's address, often called a PAC file.
    Address,
    /// The computer searches the network for a script, often called automatic
    /// detection. This is Windows' setting out of the box, so alone it doesn't mean
    /// that the network has a proxy.
    Detection,
}

/// Which of the two settings a connection takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Http,
    Https,
}

impl Scheme {
    fn of(text: &str) -> Self {
        if text.eq_ignore_ascii_case("http") || text.eq_ignore_ascii_case("ws") {
            Self::Http
        } else {
            Self::Https
        }
    }
}

/// Where a connection wants to go, in the one form that the rules compare.
struct Target {
    scheme: Scheme,
    /// In lower case, without brackets and without a dot at the end.
    host: String,
    address: Option<IpAddr>,
    port: u16,
}

impl Target {
    fn new(scheme: &str, host: &str, port: u16) -> Self {
        let host = without_brackets(host);
        let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        // An IPv6 address can name a network interface after a percent sign.
        let without_interface = host.split('%').next().unwrap_or(&host);
        let address = without_interface
            .parse()
            .ok()
            .map(|a: IpAddr| a.to_canonical());
        Self {
            scheme: Scheme::of(scheme),
            host,
            address,
            port,
        }
    }

    /// Whether no proxy is ever asked for this target, whatever the settings say.
    fn is_always_direct(&self) -> bool {
        match self.address {
            Some(IpAddr::V4(ip)) => {
                ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_private()
            }
            Some(IpAddr::V6(ip)) => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_unicast_link_local()
                    || ip.is_unique_local()
            }
            None => {
                self.host == "localhost"
                    || self.host.ends_with(".localhost")
                    || self.host.ends_with(".local")
            }
        }
    }
}

fn without_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
}

type ReadVariable = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The variables and the computer's settings. The process has one; every test makes
/// its own.
struct Settings {
    variable: ReadVariable,
    /// `None` on systems that have no such settings.
    system: Option<Arc<SystemSettings>>,
}

impl Settings {
    fn of_process() -> &'static Self {
        static SETTINGS: OnceLock<Settings> = OnceLock::new();
        SETTINGS.get_or_init(|| Self {
            variable: Box::new(|name| {
                let value = std::env::var_os(name)?;
                Some(value.to_string_lossy().into_owned())
            }),
            system: system::of_this_computer(),
        })
    }

    fn for_target(&self, scheme: &str, host: &str, port: u16) -> Option<Proxy> {
        let target = Target::new(scheme, host, port);
        if target.is_always_direct() {
            return None;
        }
        let variables = Variables::read(&self.variable);
        if variables.exceptions.contain(&target) {
            return None;
        }
        if let Some(proxy) = variables.proxies.get(target.scheme) {
            return Some(proxy.clone());
        }
        // A variable for the other kind of connection changes nothing here: going direct
        // because of it would lead past the proxy that the computer has for this kind.
        let system = self.system()?;
        if system.exceptions.contain(&target) {
            return None;
        }
        system.proxies.get(target.scheme).cloned()
    }

    fn status(&self) -> ProxyStatus {
        let variables = Variables::read(&self.variable);
        // Read only if a kind of connection needs it, and then once for both.
        let system = OnceCell::new();
        let setting = |scheme| {
            let of = |proxy: &Proxy| ProxySetting::Proxy {
                address: proxy.address().clone(),
                source: proxy.source(),
            };
            if let Some(proxy) = variables.proxies.get(scheme) {
                return of(proxy);
            }
            if self.system.is_none() {
                return ProxySetting::NotSet;
            }
            let Some(system) = system.get_or_init(|| self.system()) else {
                return ProxySetting::Unreadable;
            };
            match (system.proxies.get(scheme), system.script) {
                (Some(proxy), _) => of(proxy),
                (None, Some(script)) => ProxySetting::OnlyScript(script),
                (None, None) => ProxySetting::NotSet,
            }
        };
        ProxyStatus {
            http: setting(Scheme::Http),
            https: setting(Scheme::Https),
        }
    }

    fn system(&self) -> Option<Arc<SystemProxies>> {
        self.system.as_ref()?.current()
    }
}

/// The proxies of one source, by the kind of connection.
#[derive(Debug, Default)]
struct Proxies {
    http: Option<Proxy>,
    https: Option<Proxy>,
}

impl Proxies {
    fn get(&self, scheme: Scheme) -> Option<&Proxy> {
        match scheme {
            Scheme::Http => self.http.as_ref(),
            Scheme::Https => self.https.as_ref(),
        }
    }
}
