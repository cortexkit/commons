//! Run named conformance rules against a module's doctor program.

#![cfg(any(unix, windows))]

mod fix_rules;
mod scratch;
#[cfg_attr(windows, path = "stand_in/windows.rs")]
mod stand_in;
#[cfg(windows)]
mod windows_fs;

use std::io;
use std::path::{Path, PathBuf};

use cortexkit_doctor::{runner, DecodeError, FindingId, Mode};
use scratch::Scratch;

/// Supplies a program and independent test state for each conformance run.
pub trait Adapter {
    fn program(&self) -> &Path;

    /// Populate the two empty scratch homes. Leave the homes themselves as directories.
    fn seed(&mut self, data: &Path, config: &Path) -> io::Result<()>;

    fn fixable_id(&self) -> Option<&FindingId> {
        None
    }

    /// A fixable finding reported by the full check but not by the quick check.
    fn full_fixable_id(&self) -> Option<&FindingId> {
        None
    }

    fn needs_stop_id(&self) -> Option<&FindingId> {
        None
    }

    fn liveness(&self) -> Option<&Liveness> {
        None
    }

    /// Declare that the module test build injects `NoPresence` under the kit's switches.
    /// Do not opt in for a program that can show a Verify it's you prompt during
    /// a kit fix.
    fn non_prompting(&self) -> bool {
        false
    }
}

/// How the module detects that an instance is already running. Paths are
/// relative to the scratch data home and must not contain `..`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Liveness {
    PidFile(PathBuf),
    /// An exclusive `flock` on Unix or an exclusive `LockFileEx` lock on the
    /// single byte at offset `0x7fff_ffff_ffff_fffe` on Windows.
    FlockFile(PathBuf),
}

/// A rule's result. Reasons are fixed codes and never include program output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    Passed,
    Failed { reason: &'static str },
    Skipped { reason: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuleResult {
    pub name: &'static str,
    pub outcome: Outcome,
}

/// Run the kit and report each rule by name, including skipped rules.
pub fn run(adapter: &mut impl Adapter) -> Vec<RuleResult> {
    let check = Scratch::new(adapter).and_then(|scratch| {
        runner::check(adapter.program(), Mode::Quick, &scratch.runner_options())
            .map_err(run_failure)
    });
    let read_only = check_read_only(adapter, Mode::Quick);
    let full = check_read_only(adapter, Mode::Full);
    // These two rules inspect different stages of the same manifest invocation.
    let manifest = Scratch::new(adapter).and_then(|scratch| {
        match runner::manifest(adapter.program(), &scratch.runner_options()) {
            Ok(_) => Ok(Outcome::Passed),
            Err(runner::RunError::InvalidOutput(DecodeError::TemplatesDigest)) => {
                Ok(Outcome::Failed {
                    reason: DecodeError::TemplatesDigest.as_str(),
                })
            }
            Err(error) => Err(run_failure(error)),
        }
    });
    let (valid, digest) = match manifest {
        Ok(digest) => (Outcome::Passed, digest),
        Err(reason) => (
            Outcome::Failed { reason },
            Outcome::Skipped {
                reason: "prerequisite_failed",
            },
        ),
    };
    let unasked_members = check_unasked_members(adapter, check.is_ok(), full.is_ok());
    let fixes = fix_rules::run(adapter, check.is_ok(), full.is_ok());
    let mut results = vec![
        RuleResult {
            name: "output.valid",
            outcome: verdict(check),
        },
        RuleResult {
            name: "check.read_only",
            outcome: verdict(read_only),
        },
        RuleResult {
            name: "check.full",
            outcome: verdict(full),
        },
        RuleResult {
            name: "check.unasked_members",
            outcome: unasked_members,
        },
    ];
    results.extend(fixes);
    results.extend([
        RuleResult {
            name: "manifest.valid",
            outcome: valid,
        },
        RuleResult {
            name: "manifest.digest",
            outcome: digest,
        },
        RuleResult {
            name: "cli.help",
            outcome: verdict(check_help(adapter)),
        },
    ]);
    results
}

fn check_help(adapter: &mut impl Adapter) -> Result<(), &'static str> {
    let scratch = Scratch::new(adapter)?;
    let options = scratch.runner_options();
    let probes: &[&[&str]] = &[
        &[],
        &["manifest"],
        &["check"],
        &["fix"],
        &["check", "--json"],
    ];
    for args in probes {
        if !runner::run_help_with_args_probe(adapter.program(), args, &options)
            .map_err(run_failure)?
        {
            return Err("empty_output");
        }
    }
    Ok(())
}

/// Every other check in the kit says that it reads the optional finding members.
/// Programs built before those members don't, and they refuse a document that
/// has one, so a module must leave them out then.
fn check_unasked_members(
    adapter: &mut impl Adapter,
    quick_valid: bool,
    full_valid: bool,
) -> Outcome {
    // A mode whose document is already invalid has failed under its own rule.
    let modes: Vec<_> = [(Mode::Quick, quick_valid), (Mode::Full, full_valid)]
        .into_iter()
        .filter_map(|(mode, valid)| valid.then_some(mode))
        .collect();
    if modes.is_empty() {
        return Outcome::Skipped {
            reason: "prerequisite_failed",
        };
    }
    verdict(Scratch::new(adapter).and_then(|scratch| {
        for mode in modes {
            let check = runner::check_without_reads_probe(
                adapter.program(),
                mode,
                &scratch.runner_options(),
            )
            .map_err(run_failure)?;
            if check.findings().iter().any(|finding| {
                finding.detail().is_some()
                    || !finding.commands().is_empty()
                    || finding.setup_step().is_some()
            }) {
                return Err("unasked_members");
            }
        }
        Ok(())
    }))
}

fn check_read_only(adapter: &mut impl Adapter, mode: Mode) -> Result<(), &'static str> {
    let scratch = Scratch::new(adapter)?;
    let before = scratch.snapshot()?;
    let check = runner::check(adapter.program(), mode, &scratch.runner_options());
    let after = scratch.snapshot()?;
    if before != after {
        return Err("home_changed");
    }
    if mode == Mode::Full {
        return check.map(|_| ()).map_err(run_failure);
    }
    // Malformed stdout does not erase a measurement, but a check that never
    // launched cannot demonstrate that the program leaves the homes alone.
    match check {
        Err(error @ (runner::RunError::LaunchFailed(_) | runner::RunError::HomeRelative)) => {
            Err(run_failure(error))
        }
        _ => Ok(()),
    }
}

fn verdict<T>(result: Result<T, &'static str>) -> Outcome {
    match result {
        Ok(_) => Outcome::Passed,
        Err(reason) => Outcome::Failed { reason },
    }
}

fn run_failure(error: runner::RunError) -> &'static str {
    match error {
        runner::RunError::InvalidOutput(stage) => stage.as_str(),
        error => error.as_str(),
    }
}
