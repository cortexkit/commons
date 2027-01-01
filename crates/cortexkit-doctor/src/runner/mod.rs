//! Run a module's doctor commands in isolated process trees.
//!
//! The runner owns waiting for its direct child. On Unix, callers must not
//! reap it from a separate SIGCHLD handler or enable automatic reaping.
//! Serialize fixes that share a terminal or console.

#[cfg_attr(windows, path = "process/windows.rs")]
mod process;
mod progress;

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cortexkit_store_types::{resolve_config_home, resolve_data_home};

pub use crate::progress::FixProgress;
use crate::{
    CheckOutput, DecodeError, FindingId, FixOutput, Manifest, Mode, CAUSES, CONFIRMATION_LIMIT,
    FINDING_EXTRAS, FIX_PROGRESS, FIX_SENTENCE, FULL_CHECK_LIMIT, QUICK_CHECK_LIMIT,
    READS_VARIABLE,
};
pub use crate::{Crash, RunError};
use progress::{Delivery, Update};

#[derive(Default)]
struct ReadOptions<'a> {
    cancel: Option<&'a Cancel>,
    update: Option<&'a mut Update<'a>>,
    progress_total: Option<Duration>,
}

// Time to enter the helper and, after the fix, write its result and exit.
const FIX_IO_ALLOWANCE: Duration = Duration::from_secs(10);

/// Process deadlines and cleanup intervals. Keep the contract defaults outside tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    pub check: Duration,
    pub full_check: Duration,
    pub manifest: Duration,
    /// Extra time on top of the supplied plan's runtime for a quick-mode fix.
    pub fix_allowance: Duration,
    /// Total runtime of a fix that reports progress, before termination begins.
    pub fix_progress_total: Duration,
    pub exit_grace: Duration,
    pub term_to_kill: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            check: QUICK_CHECK_LIMIT,
            full_check: FULL_CHECK_LIMIT,
            manifest: Duration::from_secs(2),
            fix_allowance: FIX_IO_ALLOWANCE + CONFIRMATION_LIMIT + QUICK_CHECK_LIMIT * 2,
            fix_progress_total: Duration::from_secs(2 * 60 * 60),
            exit_grace: Duration::from_secs(2),
            term_to_kill: Duration::from_secs(2),
        }
    }
}

impl Limits {
    /// The full process deadline for a plan with the given `timeout_ms`.
    pub fn fix_timeout(&self, timeout_ms: u64, mode: Mode) -> Duration {
        let allowance = match mode {
            Mode::Quick => self.fix_allowance,
            Mode::Full => self
                .full_check
                .saturating_mul(2)
                .saturating_add(CONFIRMATION_LIMIT + FIX_IO_ALLOWANCE),
        };
        allowance.saturating_add(Duration::from_millis(timeout_ms))
    }
}

/// Caller-supplied homes, terminal policy and deadlines for a doctor run.
#[cfg_attr(
    not(feature = "conformance"),
    doc = "\nThe conformance fix switch is unavailable without the `conformance` feature.\n\n```compile_fail,E0599\nuse cortexkit_doctor::runner::Options;\nlet _ = Options::new().with_conformance_fix_marker();\n```"
)]
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Options {
    data_home: Option<PathBuf>,
    config_home: Option<PathBuf>,
    state_home: Option<PathBuf>,
    force_setsid: bool,
    #[cfg(feature = "conformance")]
    conformance_fix: bool,
    limits: Limits,
}

impl Options {
    /// Resolve homes from the current environment and use the contract deadlines.
    pub fn new() -> Self {
        Self::default()
    }

    /// Supply the absolute `XDG_DATA_HOME` instead of resolving it.
    pub fn with_data_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.data_home = Some(home.into());
        self
    }

    /// Supply the absolute `XDG_CONFIG_HOME` instead of resolving it.
    pub fn with_config_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.config_home = Some(home.into());
        self
    }

    /// Supply the absolute `XDG_STATE_HOME` instead of resolving it.
    pub fn with_state_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.state_home = Some(home.into());
        self
    }

    /// Disable terminal or console access for fixes.
    pub fn with_force_setsid(mut self, force_setsid: bool) -> Self {
        self.force_setsid = force_setsid;
        self
    }

    /// For fixes only: force a new session and pass the conformance test switches
    /// instead of the Verify it's you prompt's environment variables. Only use
    /// with a test build that
    /// injects `NoPresence` when both switches match.
    #[cfg(feature = "conformance")]
    pub fn with_conformance_fix_marker(mut self) -> Self {
        self.conformance_fix = true;
        self
    }

    /// Override the deadlines. Callers other than tests should keep the defaults.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    fn configure_fix(&self, command: &mut Command) -> bool {
        #[cfg(feature = "conformance")]
        if self.conformance_fix {
            command
                .env("CORTEXKIT_DOCTOR_CONFORMANCE", "1")
                .env("CORTEXKIT_DOCTOR_TEST_PRESENCE", "no_presence");
            return false;
        }
        command.envs(current_vars(PROMPT_VARS));
        !self.force_setsid
    }
}

/// Invoke `<program> doctor check [--full] --json` and validate its output.
/// An older helper that rejects `--full` returns [`RunError::NoDoctor`]; this
/// function does not retry in quick mode.
///
/// The program is told that this version reads a finding's detail, commands,
/// setup step, and causes. Show [`Finding::commands`](crate::Finding::commands) to the
/// person; never run them.
pub fn check(
    program: impl AsRef<Path>,
    mode: Mode,
    options: &Options,
) -> Result<CheckOutput, RunError> {
    let (args, timeout): (&[&str], _) = match mode {
        Mode::Quick => (&["check", "--json"], options.limits.check),
        Mode::Full => (&["check", "--full", "--json"], options.limits.full_check),
    };
    invoke(
        program.as_ref(),
        args,
        options,
        timeout,
        CheckOutput::decode,
    )
}

/// Shared, one-shot cancellation state for [`check_cancellable`].
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// Create a handle that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation from another thread or task. Clones share this state.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Invoke [`check`] with a caller-controlled cancellation handle.
/// If the handle is cancelled before launch, the helper is not started. If
/// cancellation is observed while the helper is running, its process tree
/// is terminated and the direct child has exited before returning
/// [`RunError::Cancelled`]. An exited helper keeps its result.
pub fn check_cancellable(
    program: impl AsRef<Path>,
    mode: Mode,
    options: &Options,
    cancel: &Cancel,
) -> Result<CheckOutput, RunError> {
    let (args, timeout): (&[&str], _) = match mode {
        Mode::Quick => (&["check", "--json"], options.limits.check),
        Mode::Full => (&["check", "--full", "--json"], options.limits.full_check),
    };
    invoke_with_cancel(
        program.as_ref(),
        args,
        options,
        timeout,
        CheckOutput::decode,
        Some(cancel),
    )
}

/// Invoke `<program> doctor manifest` and validate its output.
pub fn manifest(program: impl AsRef<Path>, options: &Options) -> Result<Manifest, RunError> {
    invoke(
        program.as_ref(),
        &["manifest"],
        options,
        options.limits.manifest,
        Manifest::decode,
    )
}

/// Conformance only: run a check as a caller that reads none of the optional
/// finding members, so that the kit can see whether the program sends them anyway.
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub fn check_without_reads_probe(
    program: impl AsRef<Path>,
    mode: Mode,
    options: &Options,
) -> Result<CheckOutput, RunError> {
    run_without_reads(program.as_ref(), mode, options, CheckOutput::decode)
}

/// Conformance only: detect optional members on the wire, even if a lenient
/// decoder would discard them.
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub fn check_unasked_members_probe(
    program: impl AsRef<Path>,
    mode: Mode,
    options: &Options,
) -> Result<bool, RunError> {
    run_without_reads(
        program.as_ref(),
        mode,
        options,
        crate::output::has_optional_finding_members,
    )
}

#[cfg(feature = "conformance")]
fn run_without_reads<T>(
    program: &Path,
    mode: Mode,
    options: &Options,
    decode: impl FnOnce(&[u8]) -> Result<T, DecodeError>,
) -> Result<T, RunError> {
    let (args, timeout): (&[&str], _) = match mode {
        Mode::Quick => (&["check", "--json"], options.limits.check),
        Mode::Full => (&["check", "--full", "--json"], options.limits.full_check),
    };
    let mut command = isolated_command(program, args, options)?;
    let stdout = process::run(
        &mut command,
        false,
        "check",
        timeout,
        options.limits,
        ReadOptions::default(),
    )?;
    decode(&stdout).map_err(RunError::InvalidOutput)
}

/// Conformance only: check for nonempty stdout from a successful help request.
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub fn run_help_probe(
    program: impl AsRef<Path>,
    subcommand: Option<&str>,
    options: &Options,
) -> Result<bool, RunError> {
    run_help_with_args_probe(program, subcommand.as_slice(), options)
}

/// Conformance only: append `--help` to the given doctor arguments and check
/// for nonempty stdout from a successful request.
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub fn run_help_with_args_probe(
    program: impl AsRef<Path>,
    args: &[&str],
    options: &Options,
) -> Result<bool, RunError> {
    let mut args = args.to_vec();
    args.push("--help");
    let mut command = isolated_command(program.as_ref(), &args, options)?;
    // Help never needs terminal access, including help for the fix command.
    process::run(
        &mut command,
        false,
        "--help",
        options.limits.manifest,
        options.limits,
        ReadOptions::default(),
    )
    .map(|stdout| !stdout.is_empty())
}

/// Invoke `<program> doctor fix <id> --digest <digest> [--full]` and validate its output.
/// Pass the selected plan's digest and `timeout_ms`, and use the mode from the
/// check that reported it.
pub fn fix(
    program: impl AsRef<Path>,
    id: &FindingId,
    digest: &str,
    timeout_ms: u64,
    mode: Mode,
    options: &Options,
) -> Result<FixOutput, RunError> {
    FixCall {
        program: program.as_ref(),
        id,
        digest,
        timeout_ms,
        mode,
        options,
    }
    .run(true, ReadOptions::default())
    .and_then(|stdout| FixOutput::decode(&stdout).map_err(RunError::InvalidOutput))
}

/// Like [`fix`], with best-effort progress updates on a separate thread.
///
/// A small queue drops older updates in favor of newer ones. The child never
/// waits for the callback. No new call begins after this function returns,
/// but one already in progress may still finish. A panic ends delivery, not
/// the fix. Progress is advisory and does not predict the final result.
/// Each advancing step renews the plan's process timeout, up to a total of two
/// hours with the default [`Limits`]. Delivery does not affect the deadline.
pub fn fix_with_progress(
    program: impl AsRef<Path>,
    id: &FindingId,
    digest: &str,
    timeout_ms: u64,
    mode: Mode,
    options: &Options,
    on_progress: impl FnMut(FixProgress) + Send + 'static,
) -> Result<FixOutput, RunError> {
    let delivery = Delivery::new(on_progress);
    let mut update = |step| delivery.push(step);
    let stdout = FixCall {
        program: program.as_ref(),
        id,
        digest,
        timeout_ms,
        mode,
        options,
    }
    .run(
        true,
        ReadOptions {
            update: Some(&mut update),
            progress_total: Some(options.limits.fix_progress_total),
            ..ReadOptions::default()
        },
    )?;
    FixOutput::decode(&stdout).map_err(RunError::InvalidOutput)
}

struct FixCall<'a> {
    program: &'a Path,
    id: &'a FindingId,
    digest: &'a str,
    timeout_ms: u64,
    mode: Mode,
    options: &'a Options,
}

impl FixCall<'_> {
    fn run(self, announce: bool, read: ReadOptions<'_>) -> Result<Vec<u8>, RunError> {
        let Self {
            program,
            id,
            digest,
            timeout_ms,
            mode,
            options,
        } = self;
        let args = ["fix", id.as_str(), "--digest", digest, "--full"];
        let args = match mode {
            Mode::Quick => &args[..4],
            Mode::Full => &args[..],
        };
        let mut command = isolated_command(program, args, options)?;
        if announce {
            command.env(READS_VARIABLE, [FIX_SENTENCE, FIX_PROGRESS].join(","));
        }
        command.stderr(Stdio::piped());
        let terminal_handoff = options.configure_fix(&mut command);
        process::run(
            &mut command,
            terminal_handoff,
            "fix",
            options.limits.fix_timeout(timeout_ms, mode),
            options.limits,
            read,
        )
    }
}

/// Conformance only: observations from an unannounced, non-prompting fix.
#[cfg(feature = "conformance")]
#[doc(hidden)]
#[non_exhaustive]
pub struct FixProbe {
    pub output: Result<FixOutput, DecodeError>,
    pub sentence_on_stdout: bool,
    pub progress_on_stdout: bool,
    pub progress_on_stderr: bool,
}

/// Conformance only: omit both announcements and inspect both pipes.
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub fn fix_without_reads_probe(
    program: impl AsRef<Path>,
    id: &FindingId,
    digest: &str,
    timeout_ms: u64,
    mode: Mode,
    options: &Options,
) -> Result<FixProbe, RunError> {
    let options = options.clone().with_conformance_fix_marker();
    let mut progress_on_stderr = false;
    let mut observe = |_| progress_on_stderr = true;
    let stdout = FixCall {
        program: program.as_ref(),
        id,
        digest,
        timeout_ms,
        mode,
        options: &options,
    }
    .run(
        false,
        ReadOptions {
            update: Some(&mut observe),
            ..ReadOptions::default()
        },
    )?;
    let sentence_on_stdout = serde_json::Deserializer::from_slice(&stdout)
        .into_iter::<serde_json::Value>()
        .any(|document| {
            document.is_ok_and(|value| {
                value.get("schema").and_then(serde_json::Value::as_str) == Some("ck.doctor-fix/v1")
                    && value.get("sentence").is_some()
            })
        });
    let mut progress_on_stdout = false;
    let mut lines = crate::progress::Lines::default();
    lines.take(&stdout, |_| progress_on_stdout = true);
    lines.take(b"\n", |_| progress_on_stdout = true);
    Ok(FixProbe {
        output: FixOutput::decode(&stdout),
        sentence_on_stdout,
        progress_on_stdout,
        progress_on_stderr,
    })
}

#[cfg(target_os = "linux")]
const PROMPT_VARS: &[&str] = &[
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
];
#[cfg(windows)]
const PROMPT_VARS: &[&str] = &[
    "SystemRoot",
    "windir",
    "USERPROFILE",
    "LOCALAPPDATA",
    "TEMP",
];
#[cfg(not(any(target_os = "linux", windows)))]
const PROMPT_VARS: &[&str] = &[];

/// Windows writes places in the registry with these names, `%USERPROFILE%` for
/// example in the search path. Without them a check looks in a wrong folder.
#[cfg(windows)]
const CHECK_VARS: &[&str] = &["SystemRoot", "USERPROFILE"];
#[cfg(not(windows))]
const CHECK_VARS: &[&str] = &[];

fn current_vars(names: &'static [&'static str]) -> impl Iterator<Item = (&'static str, OsString)> {
    names
        .iter()
        .filter_map(|&name| std::env::var_os(name).map(|value| (name, value)))
}

fn invoke<T>(
    program: &Path,
    args: &[&str],
    options: &Options,
    timeout: Duration,
    decode: impl FnOnce(&[u8]) -> Result<T, DecodeError>,
) -> Result<T, RunError> {
    invoke_with_cancel(program, args, options, timeout, decode, None)
}

fn invoke_with_cancel<T>(
    program: &Path,
    args: &[&str],
    options: &Options,
    timeout: Duration,
    decode: impl FnOnce(&[u8]) -> Result<T, DecodeError>,
    cancel: Option<&Cancel>,
) -> Result<T, RunError> {
    if cancel.is_some_and(Cancel::is_cancelled) {
        return Err(RunError::Cancelled);
    }
    let mut command = isolated_command(program, args, options)?;
    if args[0] == "check" {
        // Only a check answers with findings. A program that doesn't know the
        // variable ignores it.
        command.env(READS_VARIABLE, [FINDING_EXTRAS, CAUSES].join(","));
    }
    let stdout = process::run(
        &mut command,
        false,
        args[0],
        timeout,
        options.limits,
        ReadOptions {
            cancel,
            ..ReadOptions::default()
        },
    )?;
    decode(&stdout).map_err(RunError::InvalidOutput)
}

fn isolated_command(program: &Path, args: &[&str], options: &Options) -> Result<Command, RunError> {
    let data = absolute_home(&options.data_home, || resolve_data_home().into())?;
    let config = absolute_home(&options.config_home, || resolve_config_home().into())?;
    let state = absolute_home(&options.state_home, resolve_state_home)?;
    let mut command = Command::new(program);
    command
        .arg("doctor")
        .args(args)
        .env_clear()
        .env("XDG_DATA_HOME", data.as_os_str())
        .env("XDG_CONFIG_HOME", config.as_os_str())
        .env("XDG_STATE_HOME", state.as_os_str())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    if args[0] == "check" {
        command.envs(current_vars(CHECK_VARS));
    }
    Ok(command)
}

fn absolute_home(
    path: &Option<PathBuf>,
    resolve: impl FnOnce() -> PathBuf,
) -> Result<Cow<'_, Path>, RunError> {
    let path = path
        .as_deref()
        .map_or_else(|| Cow::Owned(resolve()), Cow::Borrowed);
    if !path.is_absolute() {
        return Err(RunError::HomeRelative);
    }
    Ok(path)
}

fn resolve_state_home() -> PathBuf {
    fn non_empty(key: &str) -> Option<OsString> {
        std::env::var_os(key).filter(|value| !value.is_empty())
    }

    if let Some(state) = non_empty("XDG_STATE_HOME") {
        return state.into();
    }
    #[cfg(windows)]
    {
        if let Some(local) = non_empty("LOCALAPPDATA") {
            return local.into();
        }
        if let Some(profile) = non_empty("USERPROFILE") {
            return PathBuf::from(profile).join("AppData").join("Local");
        }
    }
    non_empty("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".local")
        .join("state")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_helper_default_limits() {
        let limits = Limits::default();
        assert_eq!(limits.check, Duration::from_secs(10));
        assert_eq!(limits.full_check, Duration::from_secs(1800));
        assert_eq!(limits.manifest, Duration::from_secs(2));
        assert_eq!(
            limits.fix_timeout(1_234, Mode::Quick),
            Duration::from_millis(151_234)
        );
        assert_eq!(limits.exit_grace, Duration::from_secs(2));
        assert_eq!(limits.term_to_kill, Duration::from_secs(2));
        assert_eq!(limits.fix_progress_total, Duration::from_secs(7200));
    }

    #[test]
    fn runner_helper_full_fix_timeout_budgets_both_checks() {
        let mut limits = Limits::default();
        assert_eq!(
            limits.fix_timeout(1_234, Mode::Full),
            Duration::from_millis(3_731_234)
        );
        limits.full_check = Duration::from_secs(1);
        assert_eq!(
            limits.fix_timeout(1_234, Mode::Full),
            Duration::from_millis(133_234)
        );
        limits.full_check = Duration::MAX;
        assert_eq!(limits.fix_timeout(1_234, Mode::Full), Duration::MAX);
    }
}
