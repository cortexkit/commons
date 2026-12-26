//! A synchronous `tracing` layer for CortexKit's module-owned fleet logs.
//!
//! One crate, one format, one file per module per day. Every line follows the
//! stable fleet logging format pinned by the crate's golden fixtures.
//!
//! A [`Crates`] policy labels dependency events `<module_id>.dep.<crate>`, with
//! underscores in Rust crate names written as hyphens. Dependencies default to
//! WARN or the module's own level, whichever is lower; a matching `CK_LOG`
//! directive can raise that level. Per-crate ceilings always win, including an
//! OFF ceiling for dependencies whose verbose output may expose credentials or
//! connection details. An outer `filter_fn` cannot bypass the layer's
//! per-event level and ceiling checks, although its own predicate can suppress
//! events; it is unnecessary for enforcing `CK_LOG`.
//!
//! The bus client reports connectivity, so `async_nats::connector` events are
//! hidden unless `CK_LOG` names the crate (for example,
//! `my-module.dep.async-nats=error`), even without a [`Crates`] policy.

mod filter;
mod format;
mod redaction;
mod segment;
mod sink;

pub use segment::{prune_candidates, segment_day, segment_name, SegmentRetention};
pub use sink::LineSink;

use std::backtrace::Backtrace;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt;
use std::io::{self, Write};
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use filter::LevelFilter as CkLogFilter;
pub use format::{ParseError, ParsedLevel, ParsedLine};
use redaction::fleet_redact;
use segment::{SegmentDestination, SegmentNotice};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};
pub use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{Layer, Registry};

static WRITE_FAILURE_REPORTED: AtomicBool = AtomicBool::new(false);
static FILTER_FAILURE_REPORTED: AtomicBool = AtomicBool::new(false);

/// Size and age bounds for the rename-rotated [`LineSink`], which has exactly
/// one writer (the daemon's per-child stderr capture). The logger's own
/// segments use [`SegmentRetention`]; the two are different files with
/// different writer counts, and only the single-writer one may rename.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Retention {
    /// Maximum active-file size in mebibytes.
    pub max_file_mb: u32,
    /// Number of rotated generations to retain.
    pub keep: u8,
    /// Maximum age of rotated generations in days.
    pub max_age_days: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            max_file_mb: 32,
            keep: 2,
            max_age_days: 14,
        }
    }
}

impl Retention {
    const TEST_BYTES_MARKER: u32 = 1 << 31;

    /// Constructs a byte-sized cap so retention tests do not write whole MiB files.
    #[doc(hidden)]
    pub fn from_bytes_for_testing(max_file_bytes: u32, keep: u8, max_age_days: u32) -> Self {
        assert!(max_file_bytes < Self::TEST_BYTES_MARKER);
        Self {
            max_file_mb: Self::TEST_BYTES_MARKER | max_file_bytes,
            keep,
            max_age_days,
        }
    }

    pub(crate) fn max_bytes(self) -> u64 {
        if self.max_file_mb & Self::TEST_BYTES_MARKER != 0 {
            return u64::from(self.max_file_mb & !Self::TEST_BYTES_MARKER);
        }

        u64::from(self.max_file_mb) * 1024 * 1024
    }
}

/// A complete-line redactor composed after the fleet credential redactor.
pub type Redactor = dyn for<'line> Fn(&'line str) -> Cow<'line, str> + Send + Sync;

/// Logger names for dependency crates and maximum levels for crates and modules.
///
/// `Crates::own` takes crate names in Rust spelling, for example
/// `my_module_core`; events from those crates retain the logger-name behavior used
/// without a crate policy. Other crates are labelled `<module_id>.dep.<crate>`, with
/// underscores changed to hyphens. Unless a `CK_LOG` directive names a
/// dependency, its level is capped at WARN or the module's own resolved level,
/// whichever is lower. Ceilings are enforced after all `CK_LOG` directives and
/// rechecked while writing, so an outer `filter_fn` cannot bypass them, although
/// its own predicate can still suppress events.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct Crates {
    own: HashSet<String>,
    ceilings: HashMap<String, Option<tracing::Level>>,
}

impl Crates {
    /// Creates an empty crate policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds crate names that belong to this module rather than its dependencies.
    ///
    /// Events from these crates keep the logger-name behavior used without a
    /// crate policy.
    pub fn own<I, S>(mut self, crate_names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.own.extend(crate_names.into_iter().map(Into::into));
        self
    }

    /// Sets the maximum level for a dependency crate or a Rust module path.
    ///
    /// Use Rust spelling, such as `transport_layer` or `transport_layer::retry`.
    /// The event's module path (or target if absent) matches on `::` boundaries.
    /// The most specific ceiling wins, regardless of insertion order. Module
    /// path ceilings also apply to [`Self::own`] crates, which ignore bare crate
    /// ceilings. Neither type of ceiling changes the logger name.
    ///
    /// The ceiling applies after `CK_LOG`; no directive can raise the event's
    /// level above it. An OFF ceiling drops matching events. Ceilings can keep
    /// verbose transport output containing credentials out of the logs.
    pub fn ceiling(mut self, crate_or_module: impl Into<String>, level: LevelFilter) -> Self {
        let level = match level.to_string().to_ascii_lowercase().as_str() {
            "off" => None,
            "error" => Some(tracing::Level::ERROR),
            "warn" => Some(tracing::Level::WARN),
            "info" => Some(tracing::Level::INFO),
            "debug" => Some(tracing::Level::DEBUG),
            "trace" => Some(tracing::Level::TRACE),
            _ => unreachable!("tracing level filters have a fixed set of levels"),
        };
        self.ceilings.insert(crate_or_module.into(), level);
        self
    }

    fn ceiling_for(
        &self,
        mut module_path: &str,
        dependency: bool,
    ) -> Option<Option<tracing::Level>> {
        if self.ceilings.is_empty() {
            return None;
        }
        while let Some((parent, _)) = module_path.rsplit_once("::") {
            if let Some(level) = self.ceilings.get(module_path) {
                return Some(*level);
            }
            module_path = parent;
        }
        if dependency {
            self.ceilings.get(module_path).copied()
        } else {
            None
        }
    }
}

/// Logger configuration for one process.
pub struct Config {
    /// Stable fleet module identifier: the root of every logger name and the
    /// first part of every segment's file name.
    pub module_id: String,
    /// The directory the segments live in. Fleet callers never assemble this:
    /// [`Config::for_module`] derives it from the module id through the same
    /// resolver every store uses, so a log cannot land beside the wrong data.
    /// Public for tests and for the daemon's own `run/logs/` lane, which is not
    /// a module data directory.
    pub logs_dir: PathBuf,
    /// Fields bound for the whole process and rendered in the bracket on every
    /// line, in this order. A harness-hosted plugin binds `harness=<name>`
    /// here: after r2 every lane shares one segment and this is what tells
    /// them apart.
    pub bound: Vec<(String, String)>,
    /// `CK_LOG` override; `None` reads the process environment.
    pub spec: Option<String>,
    /// Age window and oversize alarm for the segments.
    pub retention: SegmentRetention,
    /// Optional module redactor, applied after fleet credential redaction.
    pub redactor: Option<Arc<Redactor>>,
    /// Optional clock override for deterministic callers and tests.
    pub clock: Option<Arc<dyn Fn() -> SystemTime + Send + Sync>>,
}

impl Config {
    /// A configuration whose segment directory the caller already resolved:
    /// `CK_LOG` from the environment, fleet default retention, nothing bound.
    /// This is the path for a consumer that owns its module data directory
    /// through its own pinned store crate and must not pull a second copy of
    /// it through this one (see the `store-paths` feature).
    pub fn in_dir(module_id: &str, logs_dir: impl Into<PathBuf>) -> Self {
        Self {
            module_id: module_id.to_owned(),
            logs_dir: logs_dir.into(),
            bound: Vec::new(),
            spec: None,
            retention: SegmentRetention::default(),
            redactor: None,
            clock: None,
        }
    }

    /// The fleet configuration for a supervised module's own process: segments
    /// under `<module data dir>/logs/`, `CK_LOG` from the environment (the
    /// daemon injects it at spawn), fleet default retention, nothing bound.
    #[cfg(feature = "store-paths")]
    pub fn for_module(module_id: &str) -> Self {
        let data_dir = PathBuf::from(cortexkit_store_types::module_data_dir(module_id));
        Self::in_dir(module_id, data_dir.join("logs"))
    }

    /// [`Config::for_module`] with `harness=<harness>` bound on every line, for
    /// a plugin running inside a harness process.
    #[cfg(feature = "store-paths")]
    pub fn for_plugin(module_id: &str, harness: &str) -> Self {
        let mut config = Self::for_module(module_id);
        config
            .bound
            .push(("harness".to_owned(), harness.to_owned()));
        config
    }

    /// The configuration a supervised module can build with no arguments,
    /// because the daemon already injects everything it needs at spawn:
    /// `SUBC_MODULE_ID` (for launch attestation), `CK_LOG`, and the retention
    /// knobs as `CK_LOG_MAX_AGE_DAYS` / `CK_LOG_ALARM_SEGMENT_MB`. This is the
    /// zero-argument path the r2 spec requires so that reaching for the crate
    /// costs no more than reaching for `eprintln!`.
    #[cfg(feature = "store-paths")]
    pub fn from_env() -> Result<Self, InitError> {
        let module_id = env::var("SUBC_MODULE_ID")
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or(InitError::ModuleIdNotInEnvironment)?;
        let mut config = Self::for_module(&module_id);
        if let Some(days) = env_u32("CK_LOG_MAX_AGE_DAYS") {
            config.retention.max_age_days = days;
        }
        if let Some(mb) = env_u32("CK_LOG_ALARM_SEGMENT_MB") {
            config.retention.alarm_segment_mb = mb;
        }
        Ok(config)
    }
}

#[cfg(feature = "store-paths")]
fn env_u32(name: &str) -> Option<u32> {
    env::var(name).ok()?.trim().parse().ok()
}

/// A live logger handle suitable for inclusion in module health reports.
#[derive(Clone)]
pub struct Handle {
    inner: Arc<LoggerInner>,
}

impl Handle {
    /// Returns the number of lines dropped after a write failure.
    pub fn swallowed_writes(&self) -> u64 {
        self.inner.swallowed_writes.load(Ordering::Relaxed)
    }

    /// Returns the segment path for the current instant.
    pub fn path(&self) -> PathBuf {
        self.inner.path_now()
    }

    /// The directory the segments live in.
    pub fn logs_dir(&self) -> &Path {
        &self.inner.logs_dir
    }

    /// Reports whether opening the directory failed and events are going to stderr.
    pub fn fallback_active(&self) -> bool {
        self.inner.fallback_active
    }

    /// Writes one line stamped with `at` into the segment `at` names, instead
    /// of the one the logger's clock names now.
    ///
    /// For a record that must sit beside lines written under a different clock
    /// reading. The case it exists for is a wall-clock step: the lines before
    /// the step went to the segment the old clock named, so a marker describing
    /// them belongs there too, stamped the way its neighbours are, or a reader
    /// opening that file finds the lines and not the warning. Not level-filtered
    /// (CK_LOG does not apply) and not for routine logging, which goes through
    /// `tracing` so filtering and span context hold.
    pub fn emit_at(
        &self,
        at: SystemTime,
        level: tracing::Level,
        logger: &str,
        message: &str,
        fields: &[(String, String)],
    ) {
        self.inner.emit_at(at, &level, logger, &[], message, fields);
    }

    /// [`Handle::emit_at`] with bound fields too, for a writer that renders on a
    /// thread other than the one that produced the event (for example a queue
    /// drained by a dedicated log thread). Such a writer cannot rely on the
    /// caller's `tracing` span, so it carries the context itself: `bound` is
    /// rendered in the bracket after the process-level fields, replacing a
    /// process-level field of the same key. Not level-filtered (`CK_LOG` does
    /// not apply); the producer decides what to enqueue.
    pub fn emit_at_with_bound(
        &self,
        at: SystemTime,
        level: tracing::Level,
        logger: &str,
        bound: &[(String, String)],
        message: &str,
        fields: &[(String, String)],
    ) {
        self.inner
            .emit_at(at, &level, logger, bound, message, fields);
    }

    /// Installs the panic hook [`init`] installs: the panic text and a forced
    /// backtrace go into the segment, one line each on logger
    /// `<module>.panic`, and the previous hook still runs (the default one
    /// prints to stderr). For a caller that composed the layer itself with
    /// [`layer`] or [`layer_with_stderr_copy`]. Call it once; each call chains
    /// another hook.
    pub fn install_panic_hook(&self) {
        install_panic_hook(Arc::clone(&self.inner));
    }
}

// The handle of the logger `init` installed, so code that did not install it
// (a library running inside a module's process) can still reach
// `Handle::emit_at`. `init` can succeed only once per process, since the
// tracing global can only be set once, so there is at most one to hold.
static INSTALLED: OnceLock<Handle> = OnceLock::new();

/// The logger this process installed with [`init`], if it installed one.
pub fn installed() -> Option<Handle> {
    INSTALLED.get().cloned()
}

/// An error that prevents installation of the global logger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InitError {
    /// [`Config::from_env`] found no `SUBC_MODULE_ID`; the process is not a
    /// daemon-spawned module and must name itself.
    ModuleIdNotInEnvironment,
    /// A process-global tracing subscriber was already installed.
    GlobalSubscriberAlreadySet,
}

impl fmt::Display for InitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModuleIdNotInEnvironment => formatter.write_str(
                "SUBC_MODULE_ID is not set; use Config::for_module(<id>) outside supervision",
            ),
            Self::GlobalSubscriberAlreadySet => {
                formatter.write_str("a global tracing subscriber is already installed")
            }
        }
    }
}

impl std::error::Error for InitError {}

/// Installs the fleet logger as the process-global `tracing` subscriber.
pub fn init(config: Config) -> Result<Handle, InitError> {
    init_inner(config, None)
}

/// Installs the fleet logger with dependency crate labels and level controls.
pub fn init_with_crates(config: Config, crates: Crates) -> Result<Handle, InitError> {
    init_inner(config, Some(crates))
}

fn init_inner(config: Config, crates: Option<Crates>) -> Result<Handle, InitError> {
    let (layer, handle) = build_layer(config, Box::new(io::stderr()), false, crates)?;
    let panic_inner = Arc::clone(&handle.inner);
    let subscriber = Registry::default().with(layer);
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|_| InitError::GlobalSubscriberAlreadySet)?;
    install_panic_hook(panic_inner);
    let _ = INSTALLED.set(handle.clone());
    Ok(handle)
}

/// The fleet layer without installing anything global, for a caller that
/// composes its own `tracing` subscriber stack. Unlike [`init`], it installs no
/// global subscriber and no panic hook ([`Handle::install_panic_hook`] does
/// that), and [`installed`] does not return its handle.
pub fn layer(config: Config) -> Result<(LogLayer, Handle), InitError> {
    build_layer(config, Box::new(io::stderr()), false, None)
}

/// [`layer`] that also writes every rendered line to stderr after it reaches
/// the segment. For a process whose stderr is watched by a person or a parent
/// (a standalone bridge, a CLI), where the segment alone would hide its output.
/// A supervised module should not use it: the daemon captures a module's stderr
/// separately, so every line would be stored twice. When the segment directory
/// cannot be opened, lines already go to stderr and are not doubled.
pub fn layer_with_stderr_copy(config: Config) -> Result<(LogLayer, Handle), InitError> {
    build_layer(config, Box::new(io::stderr()), true, None)
}

/// [`init`] with [`Config::from_env`]: the whole setup for a supervised module.
#[cfg(feature = "store-paths")]
pub fn init_from_env() -> Result<Handle, InitError> {
    init(Config::from_env()?)
}

/// [`init_from_env`] with dependency crate labels and level controls.
#[cfg(feature = "store-paths")]
pub fn init_from_env_with_crates(crates: Crates) -> Result<Handle, InitError> {
    init_with_crates(Config::from_env()?, crates)
}

/// Creates a span carrying canonical session lineage for nested events. Every
/// event inside it renders `session=<issuer>:<id>` in the bound bracket.
pub fn session_span(issuer: &str, id: &str) -> tracing::Span {
    // An empty half means "no session": the line carries no field rather
    // than a placeholder. Callers that used to log a synthetic id must pass
    // nothing here instead; the crate does not know their sentinels.
    if issuer.is_empty() || id.is_empty() {
        tracing::Span::none()
    } else {
        let session = format!("{issuer}:{id}");
        tracing::info_span!("cortexkit.session", session = %session)
    }
}

/// Parses the fixed columns used by merged and filtered fleet log views.
pub fn parse_line(line: &str) -> Result<ParsedLine<'_>, ParseError> {
    format::parse(line)
}

struct LoggerInner {
    module_id: String,
    logs_dir: PathBuf,
    process_bound: Vec<(String, String)>,
    destination: Mutex<Option<SegmentDestination>>,
    stderr: Mutex<Box<dyn Write + Send>>,
    swallowed_writes: AtomicU64,
    fallback_active: bool,
    stderr_copy: bool,
    redactor: Option<Arc<Redactor>>,
    clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
}

impl LoggerInner {
    fn path_now(&self) -> PathBuf {
        self.logs_dir
            .join(segment::segment_name(&self.module_id, (self.clock)()))
    }

    fn emit(
        &self,
        level: &tracing::Level,
        logger: &str,
        scoped_bound: &[(String, String)],
        message: &str,
        fields: &[(String, String)],
    ) {
        self.emit_at((self.clock)(), level, logger, scoped_bound, message, fields);
    }

    fn emit_at(
        &self,
        at: SystemTime,
        level: &tracing::Level,
        logger: &str,
        scoped_bound: &[(String, String)],
        message: &str,
        fields: &[(String, String)],
    ) {
        // Process-level context first, then scoped: the process-level part is
        // identical on every line the process writes, so putting it first keeps
        // the bracket's leading columns stable within a file.
        let mut bound: Vec<(String, String)> = self.process_bound.clone();
        for (key, value) in scoped_bound {
            match bound.iter_mut().find(|(existing, _)| existing == key) {
                Some(slot) => slot.1 = value.clone(),
                None => bound.push((key.clone(), value.clone())),
            }
        }
        let raw = format::render_line(at, level, logger, &bound, message, fields);
        let fleet_redacted = fleet_redact(&raw);
        let module_redacted = self.redactor.as_ref().map_or_else(
            || Cow::Borrowed(fleet_redacted.as_ref()),
            |redactor| redactor(&fleet_redacted),
        );
        // Redactors are extensibility points, so the final guard preserves the
        // one-line, no-raw-control contract even if a module redactor introduces
        // such bytes. It escapes rather than strips, because a strip can consume
        // text the redactor never meant to touch.
        let guarded = format::escape_raw_controls(&module_redacted);
        self.write_line(&guarded, at);
    }

    fn write_line(&self, line: &str, at: SystemTime) {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');

        // The mutex keeps this process's lines whole against its own threads;
        // O_APPEND keeps them whole against other processes. No queue, no
        // background flusher: a caller waits only for the write in front of it.
        let result = {
            let mut destination = self
                .destination
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match destination.as_mut() {
                None => {
                    let mut stderr = self
                        .stderr
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    stderr.write_all(&bytes).map(|()| None)
                }
                Some(segment) => {
                    let written = segment.write(&bytes, at);
                    if self.stderr_copy && written.is_ok() {
                        let mut stderr = self
                            .stderr
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let _ = stderr.write_all(&bytes);
                    }
                    written
                }
            }
        };

        match result {
            Ok(None) => {}
            Ok(Some(notice)) => self.report_notice(notice),
            Err(error) => {
                self.swallowed_writes.fetch_add(1, Ordering::Relaxed);
                if !WRITE_FAILURE_REPORTED.swap(true, Ordering::Relaxed) {
                    self.report(&format!(
                        "cortexkit-log: log write failed; future failures will be swallowed: {error}\n"
                    ));
                }
            }
        }
    }

    // A feature that fires later must say that it fired: without these lines,
    // "retention never ran" and "ran and found nothing to prune" are the same
    // observation from outside. Oversize is reported once per process because
    // a runaway writer must not get a second flood from its own alarm.
    fn report_notice(&self, notice: SegmentNotice) {
        match notice {
            SegmentNotice::Pruned { removed, kept } => self.report(&format!(
                "cortexkit-log: {}.retention pruned={removed} kept={kept}\n",
                self.module_id
            )),
            SegmentNotice::Oversized { path, bytes } => self.report(&format!(
                "cortexkit-log: segment oversized, NOT truncated: path={} bytes={bytes}\n",
                path.display()
            )),
        }
    }

    fn report(&self, report: &str) {
        let mut stderr = self
            .stderr
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = stderr.write_all(report.as_bytes());
    }

    fn write_panic(&self, information: &panic::PanicHookInfo<'_>) {
        let at = (self.clock)();
        let logger = format!("{}.panic", self.module_id);
        let panic_text = information.to_string();
        for line in panic_text.lines() {
            self.emit_at(at, &tracing::Level::ERROR, &logger, &[], line, &[]);
        }
        let backtrace = Backtrace::force_capture().to_string();
        for line in backtrace.lines() {
            self.emit_at(at, &tracing::Level::ERROR, &logger, &[], line, &[]);
        }
    }
}

/// The fleet `tracing` layer, built by [`layer`] or [`layer_with_stderr_copy`]
/// for a caller that installs its own subscriber.
pub struct LogLayer {
    inner: Arc<LoggerInner>,
    filter: CkLogFilter,
    crates: Option<Crates>,
}

impl LogLayer {
    /// Adds dependency crate labels and level controls to an existing layer.
    ///
    /// This is available for layers created by either [`layer`] or
    /// [`layer_with_stderr_copy`].
    pub fn with_crates(mut self, crates: Crates) -> Self {
        self.crates = Some(crates);
        self
    }

    fn event_path<'a>(&self, metadata: &'a Metadata<'_>) -> format::LoggerPath<'a> {
        let Some(crates) = &self.crates else {
            return format::LoggerPath::from_target(&self.inner.module_id, metadata.target());
        };

        let module_path = metadata.module_path().unwrap_or(metadata.target());
        let crate_name = module_path.split("::").next().unwrap_or(module_path);
        if crates.own.contains(crate_name) {
            return format::LoggerPath::from_target(&self.inner.module_id, metadata.target());
        }

        format::LoggerPath::dependency(crate_name)
    }

    fn metadata_enabled(&self, metadata: &Metadata<'_>) -> bool {
        if metadata.is_span() {
            return true;
        }
        let path = self.event_path(metadata);
        self.event_enabled(metadata, path)
    }

    /// The bus client reports bus connectivity without logging every retry.
    /// Show async-nats's connector diagnostics only when explicitly requested,
    /// even if the layer writes dependency events under the module's own name.
    fn event_enabled(&self, metadata: &Metadata<'_>, path: format::LoggerPath<'_>) -> bool {
        let module_path = metadata.module_path().unwrap_or(metadata.target());
        let ceiling = self
            .crates
            .as_ref()
            .and_then(|crates| crates.ceiling_for(module_path, path.dependency_name().is_some()));
        if module_path
            .strip_prefix("async_nats::connector")
            .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with("::"))
        {
            return self.filter.enabled_for_named_dependency(
                &self.inner.module_id,
                "async_nats",
                metadata.level(),
                ceiling,
            );
        }
        self.filter
            .enabled_path(&self.inner.module_id, path, metadata.level(), ceiling)
    }
}

impl<S> Layer<S> for LogLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn register_callsite(
        &self,
        metadata: &'static Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        if !metadata.is_event() || self.metadata_enabled(metadata) {
            tracing::subscriber::Interest::always()
        } else {
            tracing::subscriber::Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        let own_crates_possible = self
            .crates
            .as_ref()
            .is_none_or(|crates| !crates.own.is_empty());
        let level = self.filter.max_level_hint(
            &self.inner.module_id,
            own_crates_possible,
            self.crates.as_ref().map(|crates| &crates.ceilings),
        );
        Some(level.map_or(LevelFilter::OFF, LevelFilter::from_level))
    }

    fn enabled(&self, metadata: &Metadata<'_>, _context: Context<'_, S>) -> bool {
        self.metadata_enabled(metadata)
    }

    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let mut visitor = BoundVisitor::default();
        attributes.record(&mut visitor);
        if let (false, Some(span)) = (visitor.bound.is_empty(), context.span(id)) {
            span.extensions_mut().insert(SpanBound(visitor.bound));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, context: Context<'_, S>) {
        let mut visitor = BoundVisitor::default();
        values.record(&mut visitor);
        if let (false, Some(span)) = (visitor.bound.is_empty(), context.span(id)) {
            let mut extensions = span.extensions_mut();
            match extensions.get_mut::<SpanBound>() {
                Some(existing) => {
                    for (key, value) in visitor.bound {
                        bind(&mut existing.0, &key, value);
                    }
                }
                None => extensions.insert(SpanBound(visitor.bound)),
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let metadata = event.metadata();
        let path = self.event_path(metadata);
        if !self.event_enabled(metadata, path) {
            return;
        }
        let logger = path.logger_name(&self.inner.module_id);

        let mut visitor = EventVisitor::default();
        event.record(&mut visitor);
        // Every field on every span enclosing the event is bound context,
        // root-first so an inner span overrides an outer one with the same key.
        // This is MDC: the module decides what is in scope by what it puts on
        // its spans, and the crate renders whatever is there.
        let mut scoped: Vec<(String, String)> = Vec::new();
        if let Some(scope) = context.event_scope(event) {
            for span in scope.from_root() {
                if let Some(bound) = span.extensions().get::<SpanBound>() {
                    for (key, value) in &bound.0 {
                        match scoped.iter_mut().find(|(existing, _)| existing == key) {
                            Some(slot) => slot.1 = value.clone(),
                            None => scoped.push((key.clone(), value.clone())),
                        }
                    }
                }
            }
        }
        self.inner.emit(
            metadata.level(),
            &logger,
            &scoped,
            visitor.message.as_deref().unwrap_or(""),
            &visitor.fields,
        );
    }
}

/// Sets `key` to `value`, in the place the key already has or else at the end, so
/// a span that updates a field over and over keeps only its latest value.
fn bind(bound: &mut Vec<(String, String)>, key: &str, value: String) {
    match bound.iter_mut().find(|(existing, _)| existing == key) {
        Some(slot) => slot.1 = value,
        None => bound.push((key.to_owned(), value)),
    }
}

/// The fields bound to one span, each key once, in the order first recorded.
#[derive(Clone)]
struct SpanBound(Vec<(String, String)>);

#[derive(Default)]
struct BoundVisitor {
    bound: Vec<(String, String)>,
}

impl BoundVisitor {
    fn record(&mut self, field: &Field, value: String) {
        // An empty value binds nothing: `session_span("", "")` and a plugin
        // with no harness must produce a line with no bracket, never `key=`.
        if !value.is_empty() {
            bind(&mut self.bound, field.name(), value);
        }
    }
}

impl Visit for BoundVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field, value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let rendered = format!("{value:?}");
        let value = rendered
            .strip_prefix('"')
            .and_then(|unquoted| unquoted.strip_suffix('"'))
            .unwrap_or(&rendered);
        self.record(field, value.to_owned());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record(field, value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record(field, value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record(field, value.to_string());
    }
}

#[derive(Default)]
struct EventVisitor {
    message: Option<String>,
    fields: Vec<(String, String)>,
}

impl EventVisitor {
    fn record(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = Some(value);
        } else {
            self.fields.push((field.name().to_owned(), value));
        }
    }
}

impl Visit for EventVisitor {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.record(field, value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record(field, value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record(field, value.to_string());
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.record(field, value.to_string());
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.record(field, value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record(field, value.to_string());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field, value.to_owned());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.record(field, value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record(field, format!("{value:?}"));
    }
}

fn build_layer(
    config: Config,
    stderr: Box<dyn Write + Send>,
    stderr_copy: bool,
    crates: Option<Crates>,
) -> Result<(LogLayer, Handle), InitError> {
    let clock = config.clock.unwrap_or_else(|| Arc::new(SystemTime::now));
    let now = clock();
    let (destination, open_notice, open_error) = match SegmentDestination::open(
        &config.logs_dir,
        &config.module_id,
        config.retention,
        now,
        true,
    ) {
        Ok((destination, notice)) => (Some(destination), notice, None),
        Err(error) => (None, None, Some(error)),
    };
    let fallback_active = open_error.is_some();
    let inner = Arc::new(LoggerInner {
        module_id: config.module_id,
        logs_dir: config.logs_dir,
        process_bound: config.bound,
        destination: Mutex::new(destination),
        stderr: Mutex::new(stderr),
        swallowed_writes: AtomicU64::new(0),
        fallback_active,
        stderr_copy,
        redactor: config.redactor,
        clock,
    });

    if let Some(notice) = open_notice {
        inner.report_notice(notice);
    }
    if let Some(error) = open_error {
        let logger = inner.module_id.clone();
        inner.emit(
            &tracing::Level::ERROR,
            &logger,
            &[],
            "log directory unavailable; falling back to stderr",
            &[
                ("dir".to_owned(), inner.logs_dir.display().to_string()),
                ("error".to_owned(), error.to_string()),
            ],
        );
    }

    let filter = make_filter(config.spec, &inner);
    let layer = LogLayer {
        inner: Arc::clone(&inner),
        filter,
        crates,
    };
    Ok((layer, Handle { inner }))
}

fn make_filter(spec_override: Option<String>, inner: &LoggerInner) -> CkLogFilter {
    let spec = spec_override.or_else(|| env::var("CK_LOG").ok());
    let spec = spec
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match spec {
        Some(spec) => CkLogFilter::parse(spec).unwrap_or_else(|error| {
            if !FILTER_FAILURE_REPORTED.swap(true, Ordering::Relaxed) {
                inner.report(&format!(
                    "cortexkit-log: invalid CK_LOG value {spec:?}; using info: {error}\n"
                ));
            }
            CkLogFilter::info()
        }),
        None => CkLogFilter::info(),
    }
}

fn install_panic_hook(inner: Arc<LoggerInner>) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |information| {
        inner.write_panic(information);
        previous(information);
    }));
}

/// One line as this crate writes it, without the line end: `<ts> <LEVEL> <logger>:
/// [<bound>] <message> <fields>`, with secrets that it recognises taken out.
///
/// For a program with a writer of its own, for example one that queues its lines.
/// `logger` is a full dotted name that begins with the module's id. A reader such as
/// a problem report uses that first part to tell whose line it is. The names of
/// `bound` and `fields` are written as they are, so they must be plain identifiers.
/// A `session` in `bound` has the form `<issuer>:<id>`; [`parse_line`] refuses others.
pub fn render_line(
    at: SystemTime,
    level: &tracing::Level,
    logger: &str,
    bound: &[(String, String)],
    message: &str,
    fields: &[(String, String)],
) -> String {
    let line = format::render_line(at, level, logger, bound, message, fields);
    format::escape_raw_controls(&fleet_redact(&line)).into_owned()
}

#[cfg(test)]
mod tests;
