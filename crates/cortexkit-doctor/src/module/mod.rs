//! Process entry point for a module's `doctor` subcommand.

mod command;
mod confirmation;
#[cfg(feature = "presence")]
mod names;
mod progress;
mod stdout;

use std::ffi::OsStr;
use std::io::{self, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::ExitCode;

use serde::Serialize;

use crate::output::valid_sentence;
use crate::{
    CheckOutput, DecodeError, Evidence, Finding, FindingId, FixOutput, Manifest, Mode, ModuleId,
    CAUSES, FINDING_EXTRAS, FIX_PROGRESS, FIX_SENTENCE, MAX_OUTPUT_BYTES, READS_VARIABLE,
};
use command::{Command, Help};

pub use confirmation::{Hooks, Timing};
#[cfg(feature = "presence")]
pub use confirmation::{Presence, PublishWithdraw};
pub use progress::progress;
#[cfg(feature = "presence")]
pub use subc_presence::{LocalAuthenticationFailure, Outcome, Withdraw};

/// A check could not complete. No error detail is written to stdout.
#[derive(Debug, Clone, Copy)]
pub struct CheckError;

/// A preflight refusal or failure, before asking for confirmation or applying a fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreflightError {
    ModuleRunning,
    FilesInUse,
    Failed,
}

/// The refusal codes a fix callback may return without writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixRefusal {
    ModuleRunning,
    FilesInUse,
    PlanChanged,
}

/// A validated result from the fix callback.
#[derive(Debug, Clone, PartialEq)]
pub struct FixOutcome(FixOutput);

impl FixOutcome {
    pub fn fixed(evidence: Vec<Evidence>) -> Result<Self, DecodeError> {
        Self::with_evidence(FixOutput::fixed(), evidence)
    }

    pub fn refused(refusal: FixRefusal) -> Self {
        Self(
            Stop::Refused(match refusal {
                FixRefusal::ModuleRunning => "module_running",
                FixRefusal::FilesInUse => "files_in_use",
                FixRefusal::PlanChanged => "plan_changed",
            })
            .output(),
        )
    }

    pub fn failed(code: impl Into<String>, evidence: Vec<Evidence>) -> Result<Self, DecodeError> {
        Self::with_evidence(FixOutput::failed(code)?, evidence)
    }

    /// Tell the person what the repair did (or why it did not run).
    /// The helper sends it only to callers that announce `fix-sentence/v1`.
    /// Invalid text returns [`DecodeError::Shape`]; see [`FixOutput::with_sentence`].
    pub fn with_sentence(self, sentence: impl Into<String>) -> Result<Self, DecodeError> {
        self.0.with_sentence(sentence).map(Self)
    }

    fn with_evidence(output: FixOutput, evidence: Vec<Evidence>) -> Result<Self, DecodeError> {
        if evidence.is_empty() {
            Ok(Self(output))
        } else {
            output.with_evidence(evidence).map(Self)
        }
    }
}

/// Serve the arguments following `doctor`. Return the exit code from `main`.
///
/// Dispatch before configuring logging or opening stores. This permanently
/// redirects process stdout to the null device and writes documents or help on a
/// saved handle. It is a process entry point, not an in-process query API.
/// The check callback receives [`Mode::Quick`] or [`Mode::Full`] on every
/// call, including both rechecks for a fix.
///
/// Findings may always carry detail, commands, a setup step, and causes.
/// `run` writes each optional member only if the caller asks for it in
/// `CORTEXKIT_DOCTOR_READS`.
pub fn run(
    args: &[impl AsRef<OsStr>],
    check: impl FnMut(Mode) -> Result<Vec<Finding>, CheckError>,
    preflight: impl FnMut(&Finding) -> Result<(), PreflightError>,
    fix: impl FnOnce(Finding) -> FixOutcome,
    manifest: &str,
) -> ExitCode {
    run_with(args, check, preflight, fix, manifest, Hooks::default())
}

/// Process entry point with explicit test hooks. Like [`run`], owns stdout.
///
/// Production code must call [`run`]. To test a module with
/// `cortexkit-doctor-conformance`, add a test-only switch to the module binary
/// that calls this entry point only when the kit's marker is set. Compile the
/// switch out of release builds.
pub fn run_with(
    args: &[impl AsRef<OsStr>],
    mut check: impl FnMut(Mode) -> Result<Vec<Finding>, CheckError>,
    mut preflight: impl FnMut(&Finding) -> Result<(), PreflightError>,
    fix: impl FnOnce(Finding) -> FixOutcome,
    manifest: &str,
    hooks: Hooks<'_>,
) -> ExitCode {
    if let Some(help) = Help::parse(args) {
        return match stdout::take().and_then(|mut stdout| help.write(&mut stdout)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let entry = (hooks.now)();
    let Ok(mut stdout) = stdout::take() else {
        return ExitCode::FAILURE;
    };
    let command = match Command::parse(args) {
        Ok(command) => command,
        Err(error) => {
            let help = Help::level(args).hint();
            // A closed stderr does not change the runner's usage-error signal.
            let _ = writeln!(io::stderr().lock(), "{error}; run {help:?} for usage");
            return ExitCode::from(2);
        }
    };
    let Ok(decoded) = Manifest::decode(manifest.as_bytes()) else {
        return ExitCode::FAILURE;
    };
    if !decoded
        .to_canonical_bytes()
        .is_ok_and(|bytes| bytes == manifest.as_bytes())
    {
        return ExitCode::FAILURE;
    }

    let done = match command {
        Command::Manifest => written(stdout.write_all(manifest.as_bytes())),
        Command::Check(mode) => {
            let reads = std::env::var_os(READS_VARIABLE);
            checked(|| check(mode), reads.as_deref())
                .is_ok_and(|(_, bytes)| written(stdout.write_all(&bytes)))
        }
        Command::Fix(id, digest, mode) => {
            let reads = std::env::var_os(READS_VARIABLE);
            let reads = reads.as_deref();
            let request = FixRequest {
                id: &id,
                digest,
                module_id: decoded.module_id(),
                entry,
                mode,
            };
            let output = request
                .apply(
                    &mut check,
                    &mut preflight,
                    |finding| {
                        let _progress = progress::Scope::enter(reads_member(reads, FIX_PROGRESS));
                        fix(finding)
                    },
                    &hooks,
                )
                .unwrap_or_else(Stop::output);
            fix_document(output, reads).is_some_and(|bytes| written(stdout.write_all(&bytes)))
        }
    };
    if done {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(crate) fn fix_document(mut output: FixOutput, reads: Option<&OsStr>) -> Option<Vec<u8>> {
    if let Some(text) = output.sentence() {
        if reads_member(reads, FIX_SENTENCE) && valid_sentence(text, 600) {
            if let Some(line) = json_line(&output) {
                return Some(line);
            }
        }
        // Optional wording must not prevent the result itself from reaching
        // the reader, even if adding it would put stdout over the byte limit.
        output.clear_sentence();
    }
    json_line(&output)
}

/// Whether a document left this program. A failure is explained on stderr, for the person who
/// redirected it to a full disk. A reader that is gone has nobody to tell.
fn written(result: io::Result<()>) -> bool {
    if let Err(error) = &result {
        if error.kind() != io::ErrorKind::BrokenPipe {
            cortexkit_cli_output::errln!("the result couldn't be written: {error}");
        }
    }
    result.is_ok()
}

fn json_line(value: &impl Serialize) -> Option<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value).ok()?;
    if bytes.len() >= MAX_OUTPUT_BYTES {
        return None;
    }
    bytes.push(b'\n');
    Some(bytes)
}

/// The check document for a caller whose `CORTEXKIT_DOCTOR_READS` is `reads`.
///
/// A program built before the optional finding members refuses a document that
/// has one, and with it every finding of the module. It never sets the variable,
/// so without the exact entry it gets the document it has always got.
fn check_document(output: &CheckOutput, reads: Option<&OsStr>) -> Option<Vec<u8>> {
    let reads_extras = reads_member(reads, FINDING_EXTRAS);
    let reads_causes = reads_member(reads, CAUSES);
    if reads_extras && reads_causes {
        json_line(output)
    } else {
        json_line(&output.with_readable_members(reads_extras, reads_causes))
    }
}

fn reads_member(reads: Option<&OsStr>, member: &str) -> bool {
    reads
        .and_then(OsStr::to_str)
        .is_some_and(|list| list.split(',').any(|entry| entry == member))
}

#[derive(Debug)]
enum Stop {
    Refused(&'static str),
    Failed(&'static str),
}

impl Stop {
    fn output(self) -> FixOutput {
        match self {
            Self::Refused(code) => FixOutput::refused(code),
            Self::Failed(code) => FixOutput::failed(code),
        }
        .expect("helper codes are fixed, valid strings")
    }
}

fn callback<T>(call: impl FnOnce() -> T) -> Result<T, Stop> {
    catch_unwind(AssertUnwindSafe(call)).map_err(|payload| {
        // A custom panic payload can itself panic on drop.
        std::mem::forget(payload);
        Stop::Failed("callback_panicked")
    })
}

fn checked(
    check: impl FnOnce() -> Result<Vec<Finding>, CheckError>,
    reads: Option<&OsStr>,
) -> Result<(CheckOutput, Vec<u8>), Stop> {
    let findings = callback(check)?.map_err(|_| Stop::Failed("check_failed"))?;
    let output = CheckOutput::new(findings).map_err(|_| Stop::Failed("check_failed"))?;
    let bytes = check_document(&output, reads).ok_or(Stop::Failed("check_failed"))?;
    Ok((output, bytes))
}

fn preflight_verified(
    preflight: &mut impl FnMut(&Finding) -> Result<(), PreflightError>,
    finding: &Finding,
) -> Result<(), Stop> {
    callback(|| preflight(finding))?.map_err(|err| match err {
        PreflightError::ModuleRunning => Stop::Refused("module_running"),
        PreflightError::FilesInUse => Stop::Refused("files_in_use"),
        PreflightError::Failed => Stop::Failed("preflight_failed"),
    })
}

struct FixRequest<'a> {
    id: &'a FindingId,
    digest: &'a str,
    module_id: &'a ModuleId,
    entry: std::time::Instant,
    mode: Mode,
}

impl FixRequest<'_> {
    fn apply(
        self,
        check: &mut impl FnMut(Mode) -> Result<Vec<Finding>, CheckError>,
        preflight: &mut impl FnMut(&Finding) -> Result<(), PreflightError>,
        fix: impl FnOnce(Finding) -> FixOutcome,
        hooks: &Hooks<'_>,
    ) -> Result<FixOutput, Stop> {
        let first = self.check_finding(check)?;
        preflight_verified(preflight, &first)?;
        confirmation::confirm(hooks, self.entry, self.module_id, &first, self.mode)?;

        let current = self.check_finding(check)?;
        if current.summary() != first.summary() {
            return Err(Stop::Refused("plan_changed"));
        }
        preflight_verified(preflight, &first)?;
        let fix_gate = match self.mode {
            Mode::Quick => hooks.timing.fix_gate,
            Mode::Full => hooks.timing.full_fix_gate,
        };
        if (hooks.now)().duration_since(self.entry) > fix_gate {
            return Err(Stop::Refused("out_of_time"));
        }
        callback(|| fix(first)).map(|result| result.0)
    }

    fn check_finding(
        &self,
        check: &mut impl FnMut(Mode) -> Result<Vec<Finding>, CheckError>,
    ) -> Result<Finding, Stop> {
        // A fix answers without findings, so there are no members to ask for.
        let (output, _) = checked(|| check(self.mode), None)?;
        let finding = output
            .findings()
            .iter()
            .find(|finding| finding.id() == self.id)
            .ok_or(Stop::Refused("unknown_finding"))?;
        if !finding
            .fix()
            .plan()
            .is_some_and(|plan| plan.digest() == self.digest)
        {
            return Err(Stop::Refused("plan_changed"));
        }
        Ok(finding.clone())
    }
}

#[cfg(all(test, feature = "presence"))]
mod tests;
