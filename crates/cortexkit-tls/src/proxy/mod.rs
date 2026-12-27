//! The proxy from the computer's network settings.
//!
//! Some company networks let programs reach the internet only through a proxy.
//! [`for_target`] says which one a connection has to take, [`status`] what is set
//! on this computer. [`connect_over`] asks the proxy for the connection on a blocking
//! stream that the caller has opened. With the feature `tokio`, `connect` does it all.
//!
//! Each kind of connection, HTTP and HTTPS, has its own proxy: the one from the
//! variable for this kind (`HTTP_PROXY` or `HTTPS_PROXY`), then the one from
//! `ALL_PROXY`, then the one from the settings of macOS or Windows for this account
//! or from the Android app through [`provide`]. On other systems there are only the
//! variables. `NO_PROXY` always counts; the exceptions of a setting count only for
//! proxies from that setting.
//!
//! Ask for each new connection and never fall back to a direct one when the proxy
//! fails: that would send traffic past what the network's owner has set.
//!
//! Don't use it for local services, pinned servers or links between devices.

use std::cell::OnceCell;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

mod address;
#[cfg(feature = "tokio")]
mod connect;
#[cfg(feature = "tokio")]
mod dial;
mod error;
mod exceptions;
mod exchange;
mod provided;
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
pub use provided::Provided;

use system::{SystemProxies, SystemSettings};
use variables::Variables;

#[cfg(feature = "causes")]
pub(crate) fn is_cause_host(value: &str, with_port: bool) -> bool {
    let Some((host, port)) = address::split_port(value) else {
        return false;
    };
    // A name in a cause is never a URL, user info or a path. Unbracketed IPv6
    // is a host, but only the bracketed form can carry a separate proxy port.
    address::is_host(host)
        && (!value.starts_with('[') || host.contains(':'))
        && if with_port {
            port.is_some()
        } else {
            port.is_none()
                && (value == host
                    || value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) == Some(host))
        }
}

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
/// the last known settings count, and without any the connection goes direct on
/// macOS and Windows.
///
/// On Android, check [`setting_known`] first. Until the app calls [`provide`]
/// successfully, `None` can mean the setting is unknown, not that a direct connection
/// is allowed. With the `tokio` feature, `connect` handles this check for you.
///
/// A proxy that is set but can't be used is still returned, never replaced by a
/// direct connection. See [`ProxyKind::Unsupported`].
pub fn for_target(scheme: &str, host: &str, port: u16) -> Option<Proxy> {
    Settings::of_process().for_target(scheme, host, port)
}

/// Gives the process the proxy setting read by the app for the current network.
///
/// Only Android uses it. On macOS, Windows, Linux and other systems it doesn't
/// change proxy selection. Environment variables still come first. On Android the
/// new setting counts for the next connection, and doesn't affect open connections.
/// Any thread can call this when the network changes.
///
/// # Errors
///
/// On every system an empty or invalid host or a zero port is refused with
/// [`ProxyErrorCode::InvalidSetting`]. The previous setting stays in effect.
pub fn provide(setting: Provided) -> Result<(), ProxyError> {
    Settings::of_process().provide(setting)
}

/// Whether the app's proxy setting is known: always true except on Android before
/// the first successful call to [`provide`], even if a variable already names a proxy.
pub fn setting_known() -> bool {
    Settings::of_process().setting_known()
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
/// connections go direct, unless the setting is [`NotProvided`](Self::NotProvided).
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
    /// No variable names a proxy, and the Android app hasn't given its setting yet.
    NotProvided,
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
    system: System,
}

enum System {
    /// `None` on systems that have no settings to read, such as Linux.
    Native(Option<Arc<SystemSettings>>),
    /// `None` until the app has said what is set, even if it says there is no proxy.
    Provided(Mutex<Option<Arc<SystemProxies>>>),
}

enum SystemUnavailable {
    Unreadable,
    NotProvided,
}

impl Settings {
    fn of_process() -> &'static Arc<Self> {
        static SETTINGS: OnceLock<Arc<Settings>> = OnceLock::new();
        SETTINGS.get_or_init(|| {
            let variable = Box::new(|name: &str| {
                let value = std::env::var_os(name)?;
                Some(value.to_string_lossy().into_owned())
            });
            let system = if cfg!(target_os = "android") {
                System::Provided(Mutex::default())
            } else {
                System::Native(system::of_this_computer())
            };
            Arc::new(Self { variable, system })
        })
    }

    fn for_target(&self, scheme: &str, host: &str, port: u16) -> Option<Proxy> {
        self.select(scheme, host, port).ok().flatten()
    }

    fn select(&self, scheme: &str, host: &str, port: u16) -> Result<Option<Proxy>, ProxyError> {
        let target = Target::new(scheme, host, port);
        if target.is_always_direct() {
            return Ok(None);
        }
        let variables = Variables::read(&self.variable);
        if variables.exceptions.contain(&target) {
            return Ok(None);
        }
        if let Some(proxy) = variables.proxies.get(target.scheme) {
            return Ok(Some(proxy.clone()));
        }
        // A variable for the other kind of connection changes nothing here: going direct
        // because of it would lead past the proxy that the computer has for this kind.
        let system = match self.system() {
            Ok(Some(system)) => system,
            Ok(None) | Err(SystemUnavailable::Unreadable) => return Ok(None),
            Err(SystemUnavailable::NotProvided) => {
                return Err(ProxyError::without_proxy(
                    ProxyErrorCode::SettingNotProvided,
                ));
            }
        };
        if system.exceptions.contain(&target) {
            return Ok(None);
        }
        Ok(system.proxies.get(target.scheme).cloned())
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
            let system = match system.get_or_init(|| self.system()) {
                Ok(Some(system)) => system,
                Ok(None) => return ProxySetting::NotSet,
                Err(SystemUnavailable::Unreadable) => return ProxySetting::Unreadable,
                Err(SystemUnavailable::NotProvided) => return ProxySetting::NotProvided,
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

    fn system(&self) -> Result<Option<Arc<SystemProxies>>, SystemUnavailable> {
        match &self.system {
            System::Native(None) => Ok(None),
            System::Native(Some(settings)) => settings
                .current()
                .map(Some)
                .ok_or(SystemUnavailable::Unreadable),
            System::Provided(setting) => setting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .map(Some)
                .ok_or(SystemUnavailable::NotProvided),
        }
    }

    fn provide(&self, setting: Provided) -> Result<(), ProxyError> {
        let setting = Arc::new(setting.into_system()?);
        if let System::Provided(current) = &self.system {
            // Build the setting before taking the lock, and drop the old one after
            // releasing it. Readers hold the lock only long enough to clone an Arc.
            let previous = current
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace(setting);
            drop(previous);
        }
        Ok(())
    }

    fn setting_known(&self) -> bool {
        match &self.system {
            System::Native(_) => true,
            System::Provided(setting) => setting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
        }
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
