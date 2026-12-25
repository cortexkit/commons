//! The computer's certificate list: when it's read, for how long a check waits
//! for it, and what a failed reading changes.

use std::collections::HashSet;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustls::pki_types::CertificateDer;
use rustls::RootCertStore;

/// How long a reading may hold up the checks that wait for it.
const LIMIT: Duration = Duration::from_secs(3);
/// The shortest time from the end of one reading to the start of the next.
const PAUSE: Duration = Duration::from_secs(60);
/// How many errors of one reading the log line names.
const LOGGED_ERRORS: usize = 3;

type Loader = Arc<dyn Fn() -> Loaded + Send + Sync>;
type Clock = Box<dyn Fn() -> Instant + Send + Sync>;

/// What one reading gave. Both parts can be filled: macOS keeps three lists, and
/// one of them can fail while the others answer.
#[derive(Default)]
pub(crate) struct Loaded {
    pub(crate) certificates: Vec<CertificateDer<'static>>,
    /// Texts for the log, without paths and without parts of a certificate.
    pub(crate) errors: Vec<String>,
}

/// The usable certificates of the computer's list, in the two forms that callers need.
pub(crate) struct Roots {
    pub(crate) store: Arc<RootCertStore>,
    certificates: Vec<CertificateDer<'static>>,
}

impl Roots {
    /// `None` if no certificate is usable: rustls can't check against an empty list.
    fn new(certificates: impl IntoIterator<Item = CertificateDer<'static>>) -> Option<Arc<Self>> {
        let mut store = RootCertStore::empty();
        let mut seen = HashSet::new();
        let certificates: Vec<_> = certificates
            .into_iter()
            .filter(|certificate| seen.insert(certificate.clone()))
            .filter(|certificate| store.add(certificate.clone()).is_ok())
            .collect();
        (!certificates.is_empty()).then(|| {
            Arc::new(Self {
                store: Arc::new(store),
                certificates,
            })
        })
    }
}

/// The list as it was at one moment.
pub(crate) struct Snapshot {
    /// How many readings had ended by then, failed ones included.
    pub(crate) readings: u64,
    pub(crate) roots: Option<Arc<Roots>>,
}

#[derive(Default)]
struct State {
    roots: Option<Arc<Roots>>,
    /// How many readings have ended, failed ones included.
    readings: u64,
    /// When the reading that runs now started, in real time.
    running_since: Option<Instant>,
    /// When the last reading ended, by the injected clock.
    last_ended: Option<Instant>,
}

/// The list, the time of its last reading and whether it was used. The process
/// has one; every test makes its own.
pub(crate) struct ComputerList {
    loader: Option<Loader>,
    clock: Clock,
    limit: Duration,
    state: Mutex<State>,
    reading_ended: Condvar,
    used: AtomicBool,
    failure_logged: AtomicBool,
}

impl fmt::Debug for ComputerList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputerList").finish_non_exhaustive()
    }
}

impl ComputerList {
    pub(crate) fn of_process() -> Arc<Self> {
        static LIST: OnceLock<Arc<ComputerList>> = OnceLock::new();
        LIST.get_or_init(|| {
            // Android apps use only the built-in roots, even if a future native
            // loader learns to find Android's certificates.
            #[cfg(target_os = "android")]
            let loader = None;
            #[cfg(not(target_os = "android"))]
            let loader: Option<Loader> = Some(Arc::new(load_native));
            Self::new(loader, Box::new(Instant::now), LIMIT)
        })
        .clone()
    }

    pub(crate) fn new(loader: Option<Loader>, clock: Clock, limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            loader,
            clock,
            limit,
            state: Mutex::default(),
            reading_ended: Condvar::new(),
            used: AtomicBool::new(false),
            failure_logged: AtomicBool::new(false),
        })
    }

    /// Every change of the state is complete before its lock is released, so a
    /// panic elsewhere can't leave it half done.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The list that is there, without reading or waiting.
    pub(crate) fn current(&self) -> Snapshot {
        let state = self.lock();
        Snapshot {
            readings: state.readings,
            roots: state.roots.clone(),
        }
    }

    /// The list after a reading that the caller hasn't seen yet, where `seen` is
    /// [`Snapshot::readings`] of the list that didn't help. Joins a reading that
    /// runs, or starts one if the last ended long enough ago. `None` if there is
    /// nothing newer, or not within the limit.
    pub(crate) fn newer_than(self: &Arc<Self>, seen: u64) -> Option<Snapshot> {
        let loader = self.loader.as_ref()?;
        let mut state = self.lock();
        if state.readings == seen && state.running_since.is_none() {
            let now = (self.clock)();
            let too_soon = state
                .last_ended
                .is_some_and(|ended| now.saturating_duration_since(ended) < PAUSE);
            if too_soon {
                return None;
            }
            state.running_since = Some(Instant::now());
            drop(state);
            self.start_reading(loader.clone());
            state = self.lock();
        }

        while state.readings == seen {
            // The limit counts from the start of the reading, not of this wait. So
            // a service that hangs holds up the first connections once, and not
            // every later one again.
            let waited = state.running_since?.elapsed();
            let left = self
                .limit
                .checked_sub(waited)
                .filter(|left| !left.is_zero());
            let Some(left) = left else {
                drop(state);
                self.log_failure("it didn't answer in time");
                return None;
            };
            state = self
                .reading_ended
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        Some(Snapshot {
            readings: state.readings,
            roots: state.roots.clone(),
        })
    }

    /// Reads on a thread of its own, because the operating system's certificate
    /// service can hang. Nothing waits for the thread beyond the limit.
    fn start_reading(self: &Arc<Self>, loader: Loader) {
        let list = self.clone();
        let started = thread::Builder::new()
            .name("computer-certs".into())
            .spawn(move || {
                // The loader can panic: on Windows it unwraps answers of the system.
                // Without this the reading would count as running forever.
                let loaded =
                    catch_unwind(AssertUnwindSafe(|| loader())).unwrap_or_else(|_| Loaded {
                        errors: vec!["the reading panicked".into()],
                        ..Loaded::default()
                    });
                list.finish_reading(loaded);
            });
        if let Err(error) = started {
            self.finish_reading(Loaded {
                errors: vec![format!("no thread to read it: {}", io_text(&error))],
                ..Loaded::default()
            });
        }
    }

    fn finish_reading(&self, loaded: Loaded) {
        let Loaded {
            certificates,
            mut errors,
        } = loaded;
        let is_empty = certificates.is_empty();
        let mut roots = Roots::new(certificates);
        if roots.is_none() && errors.is_empty() {
            // This counts as an error, because on macOS a certificate service that
            // can't be reached answers with an empty list and no error.
            errors.push(if is_empty {
                "it came back empty".into()
            } else {
                "none of its certificates is usable".into()
            });
        }

        if !errors.is_empty() {
            // What's missing may be missing because of the error, so an incomplete
            // answer only adds to the earlier list. Only one reading runs at a time,
            // so nobody replaces that list before the end of this function.
            if let Some(earlier) = self.current().roots {
                let new = roots.iter().flat_map(|roots| &roots.certificates);
                roots = Roots::new(earlier.certificates.iter().chain(new).cloned());
            }

            let more = errors.len().saturating_sub(LOGGED_ERRORS);
            errors.truncate(LOGGED_ERRORS);
            let mut text = errors.join("; ");
            if more > 0 {
                text.push_str(&format!("; and {more} more"));
            }
            self.log_failure(&text);
        }

        let ended = (self.clock)();
        let mut state = self.lock();
        state.roots = roots;
        state.readings += 1;
        state.running_since = None;
        state.last_ended = Some(ended);
        drop(state);
        self.reading_ended.notify_all();
    }

    /// The first failure is logged, the later ones aren't.
    fn log_failure(&self, error: &str) {
        if !self.failure_logged.swap(true, Ordering::Relaxed) {
            tracing::warn!("This computer's certificate list couldn't be read completely: {error}");
        }
    }

    /// A connection was accepted that the built-in list alone had refused.
    pub(crate) fn record_use(&self) {
        if !self.used.swap(true, Ordering::Relaxed) {
            tracing::info!(
                "A certificate from this computer's own list was used: a program here or in the \
                 network inspects encrypted connections."
            );
        }
    }

    pub(crate) fn was_used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    /// `built_in` and the computer's list as one, without duplicates.
    pub(crate) fn with_built_in(
        self: &Arc<Self>,
        built_in: &[CertificateDer<'static>],
    ) -> Vec<CertificateDer<'static>> {
        let current = self.current();
        let roots = current
            .roots
            .or_else(|| self.newer_than(current.readings)?.roots);

        let mut all = built_in.to_vec();
        if let Some(roots) = roots {
            let known: HashSet<_> = built_in.iter().collect();
            let new = roots.certificates.iter().filter(|c| !known.contains(c));
            all.extend(new.cloned());
        }
        all
    }
}

/// The list of the operating system, or the one that `SSL_CERT_FILE` and
/// `SSL_CERT_DIR` name.
#[cfg(not(target_os = "android"))]
pub(crate) fn load_native() -> Loaded {
    let result = rustls_native_certs::load_native_certs();
    Loaded {
        certificates: result.certs,
        errors: result.errors.iter().map(error_text).collect(),
    }
}

/// The error's own text can hold the path of a file or a line out of it, neither
/// of which belongs in a log.
#[cfg(not(target_os = "android"))]
fn error_text(error: &rustls_native_certs::Error) -> String {
    use rustls_native_certs::ErrorKind;

    let cause = match &error.kind {
        ErrorKind::Io { inner, .. } => io_text(inner),
        ErrorKind::Os(cause) => cause.to_string(),
        ErrorKind::Pem(_) => "not a valid PEM file".into(),
        _ => "unknown error".into(),
    };
    format!("{}: {cause}", error.context)
}

fn io_text(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => std::io::Error::from_raw_os_error(code).to_string(),
        None => error.kind().to_string(),
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use std::io;

    use rustls_native_certs::{Error, ErrorKind};

    use super::error_text;

    #[test]
    fn a_logged_error_names_no_path() {
        for inner in [
            io::Error::from_raw_os_error(2),
            io::Error::other("cannot open /home/someone/ca.pem"),
        ] {
            let text = error_text(&Error {
                context: "failed to open file",
                kind: ErrorKind::Io {
                    inner,
                    path: "/home/someone/ca.pem".into(),
                },
            });
            assert!(text.starts_with("failed to open file: "), "{text}");
            assert!(!text.contains("someone"), "{text}");
        }
    }
}
