//! The computer's own proxy settings: when they're read, for how long a connection
//! waits for them, and what they mean.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::exceptions::Exceptions;
use super::{Proxies, Proxy, ProxyKind, ProxyScript, ProxySource};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// How long a reading may hold up the connections that wait for it.
pub(super) const LIMIT: Duration = Duration::from_secs(3);
/// How long the result of a reading counts, from its end.
const FRESH: Duration = Duration::from_secs(30);

/// What the settings of this account say.
#[derive(Debug, Default)]
pub(super) struct SystemProxies {
    pub(super) proxies: Proxies,
    pub(super) exceptions: Exceptions,
    pub(super) script: Option<ProxyScript>,
}

/// The error is a text for the log.
pub(super) type Reading = Result<SystemProxies, String>;
type Reader = Box<dyn Fn() -> Reading + Send + Sync>;
type Clock = Box<dyn Fn() -> Instant + Send + Sync>;

/// `None` on systems that have no such settings.
pub(super) fn of_this_computer() -> Option<Arc<SystemSettings>> {
    #[cfg(target_os = "macos")]
    let read: Option<fn() -> Reading> = Some(macos::read);
    #[cfg(windows)]
    let read: Option<fn() -> Reading> = Some(windows::read);
    #[cfg(not(any(target_os = "macos", windows)))]
    let read: Option<fn() -> Reading> = None;

    read.map(|read| SystemSettings::new(Box::new(read), Box::new(Instant::now), LIMIT))
}

#[derive(Default)]
struct State {
    /// What the last successful reading gave.
    known: Option<Arc<SystemProxies>>,
    /// How many readings have ended, failed ones included.
    readings: u64,
    /// When the reading that runs now started, in real time.
    running_since: Option<Instant>,
    /// When the last reading ended, by the injected clock.
    last_ended: Option<Instant>,
}

/// The settings and the time of their last reading. The process has one; every test
/// makes its own.
pub(super) struct SystemSettings {
    reader: Reader,
    clock: Clock,
    limit: Duration,
    state: Mutex<State>,
    reading_ended: Condvar,
    failure_logged: AtomicBool,
}

impl SystemSettings {
    pub(super) fn new(reader: Reader, clock: Clock, limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            reader,
            clock,
            limit,
            state: Mutex::default(),
            reading_ended: Condvar::new(),
            failure_logged: AtomicBool::new(false),
        })
    }

    /// Every change of the state is complete before its lock is released, so a
    /// panic elsewhere can't leave it half done.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The settings, read again if the last reading is too old. Without an answer
    /// within the limit the last known ones, and `None` if there are none.
    pub(super) fn current(self: &Arc<Self>) -> Option<Arc<SystemProxies>> {
        let mut state = self.lock();
        let seen = state.readings;
        if state.running_since.is_none() {
            let now = (self.clock)();
            let is_fresh = state
                .last_ended
                .is_some_and(|ended| now.saturating_duration_since(ended) <= FRESH);
            if is_fresh {
                return state.known.clone();
            }
            state.running_since = Some(Instant::now());
            drop(state);
            self.start_reading();
            state = self.lock();
        }

        while state.readings == seen {
            // The limit counts from the start of the reading, not of this wait. So
            // settings that nobody answers hold up the first connections once, and
            // not every later one again.
            let waited = state.running_since?.elapsed();
            let left = self.limit.saturating_sub(waited);
            if left.is_zero() {
                let known = state.known.clone();
                drop(state);
                self.log_failure("they didn't answer in time");
                return known;
            }
            state = self
                .reading_ended
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.known.clone()
    }

    /// Reads on a thread of its own, because the operating system's service can
    /// hang. Nothing waits for the thread beyond the limit.
    fn start_reading(self: &Arc<Self>) {
        let settings = self.clone();
        let started = thread::Builder::new()
            .name("proxy-settings".into())
            .spawn(move || {
                // Without this a panic would make the reading count as running forever.
                let reading = catch_unwind(AssertUnwindSafe(|| (settings.reader)()))
                    .unwrap_or_else(|_| Err("the reading panicked".into()));
                settings.finish_reading(reading);
            });
        if let Err(error) = started {
            self.finish_reading(Err(format!("no thread to read them: {error}")));
        }
    }

    /// After an error the last known settings stay.
    fn finish_reading(&self, reading: Reading) {
        if let Err(error) = &reading {
            self.log_failure(error);
        }
        let ended = (self.clock)();
        let mut state = self.lock();
        if let Ok(settings) = reading {
            state.known = Some(Arc::new(settings));
        }
        state.readings += 1;
        state.running_since = None;
        state.last_ended = Some(ended);
        drop(state);
        self.reading_ended.notify_all();
    }

    /// The first failure is logged, the later ones aren't.
    fn log_failure(&self, error: &str) {
        if !self.failure_logged.swap(true, Ordering::Relaxed) {
            tracing::warn!("This computer's proxy settings couldn't be read: {error}");
        }
    }

    #[cfg(test)]
    pub(super) fn readings(&self) -> u64 {
        self.lock().readings
    }
}

/// The proxy settings of macOS as they stand in the system's dictionary.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct MacSettings {
    /// Host and port, if the proxy is switched on.
    pub(super) http: Option<(String, Option<u16>)>,
    pub(super) https: Option<(String, Option<u16>)>,
    pub(super) socks: Option<(String, Option<u16>)>,
    pub(super) exceptions: Vec<String>,
    pub(super) exclude_simple_names: bool,
    pub(super) script_address: bool,
    pub(super) script_detection: bool,
}

impl From<MacSettings> for SystemProxies {
    /// As on macOS itself, the SOCKS proxy is only for connections that have none of
    /// their own kind.
    fn from(settings: MacSettings) -> Self {
        let proxy = |kind, set: &Option<(String, Option<u16>)>| {
            let (host, port) = set.as_ref()?;
            Proxy::from_system(kind, host, *port)
        };
        let socks = proxy(ProxyKind::Socks5, &settings.socks);
        let mut exceptions = Exceptions::from_system(&settings.exceptions.join(","));
        if settings.exclude_simple_names {
            exceptions.add_simple_names();
        }
        Self {
            proxies: Proxies {
                http: proxy(ProxyKind::Http, &settings.http).or_else(|| socks.clone()),
                https: proxy(ProxyKind::Http, &settings.https).or(socks),
            },
            exceptions,
            script: script(settings.script_address, settings.script_detection),
        }
    }
}

/// The proxy settings of Windows as the system gives them.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default)]
pub(super) struct WindowsSettings {
    /// One proxy for everything, or one for each kind: `http=a:80;https=b:80;socks=c:1080`.
    pub(super) proxy: String,
    pub(super) exceptions: String,
    pub(super) script_address: bool,
    pub(super) script_detection: bool,
}

impl From<WindowsSettings> for SystemProxies {
    fn from(settings: WindowsSettings) -> Self {
        let mut proxies = Proxies::default();
        let mut socks = None;
        let mut all = None;
        for entry in settings
            .proxy
            .split(|c: char| c == ';' || c.is_whitespace())
        {
            let parse = |value, kind| Proxy::parse(value, kind, ProxySource::System);
            match entry.split_once('=') {
                None => all = all.or_else(|| parse(entry, ProxyKind::Http)),
                Some((kind, value)) => match kind.to_ascii_lowercase().as_str() {
                    "http" => proxies.http = parse(value, ProxyKind::Http),
                    "https" => proxies.https = parse(value, ProxyKind::Http),
                    "socks" => socks = parse(value, ProxyKind::Socks5),
                    // Windows has one for FTP too.
                    _ => {}
                },
            }
        }
        let other = all.or(socks);
        Self {
            proxies: Proxies {
                http: proxies.http.or_else(|| other.clone()),
                https: proxies.https.or(other),
            },
            exceptions: Exceptions::from_system(&settings.exceptions),
            script: script(settings.script_address, settings.script_detection),
        }
    }
}

fn script(address: bool, detection: bool) -> Option<ProxyScript> {
    if address {
        Some(ProxyScript::Address)
    } else {
        detection.then_some(ProxyScript::Detection)
    }
}
