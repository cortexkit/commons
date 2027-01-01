//! The arguments after `restore` in a module program's command line (section 3).

use std::ffi::OsString;
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// One usage line printed on standard error after the reason for a wrong call.
pub const USAGE: &str =
    "usage: restore (--here | <folder> [--check | --replace] | --undo <folder>) [--run <id>] [--json]";

pub const EXIT_WRONG_CALL: i32 = 2;

/// What a correct call asks the module to do. `run` and `json` live on [`Call`]
/// because they can accompany every form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallKind {
    /// `--here`: read what a restore would delete here and change nothing.
    Here,
    /// `<folder> --check`: check without changing data.
    Check { folder: PathBuf },
    /// `<folder>` optionally with `--replace`: take the data over.
    TakeOver { folder: PathBuf, replace: bool },
    /// `--undo <folder>`: put back what was replaced.
    Undo { folder: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub kind: CallKind,
    /// The restore run id from `--run`; `None` means a restore by hand.
    pub run: Option<String>,
    /// Whether `--json` was given. Stored on the call; the parser does not
    /// require it, and this crate's writers only produce JSON lines.
    pub json: bool,
}

/// What can come with `--here` beside the run and the form of the answer.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct HereExtras {
    /// `--since`: when the chosen backup of this computer was made.
    pub since: Option<u64>,
    /// `--facts`: the module's own facts from the chosen backup, as it wrote them.
    pub facts: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Call {
    /// Parses the arguments after the subcommand name `restore` (for example
    /// `std::env::args_os().skip(2)` for a binary whose first argument is `restore`).
    /// Options may appear in any order. This function never exits the process
    /// and never writes to standard output.
    pub fn parse<I, S>(args: I) -> Result<Self, CallError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut check = false;
        let mut replace = false;
        let mut json = false;
        let mut here = false;
        let mut folder: Option<PathBuf> = None;
        let mut undo: Option<PathBuf> = None;
        let mut run: Option<String> = None;

        let mut args = args.into_iter().map(Into::into);
        while let Some(arg) = args.next() {
            let lossy = arg.to_string_lossy();
            let flag = if lossy.starts_with('-') {
                lossy.as_ref()
            } else {
                ""
            };
            match flag {
                "--check" => once_flag(&mut check, "--check")?,
                "--replace" => once_flag(&mut replace, "--replace")?,
                "--json" => once_flag(&mut json, "--json")?,
                "--here" => once_flag(&mut here, "--here")?,
                "--undo" => {
                    let value = take_option_value(&mut args, "--undo", "a folder")?;
                    if undo.replace(PathBuf::from(value)).is_some() {
                        return Err(CallError::new("--undo given twice"));
                    }
                }
                "--run" => {
                    let value = take_option_value(&mut args, "--run", "an id")?;
                    let text = value
                        .into_string()
                        .map_err(|_| CallError::new("--run id must be UTF-8 text"))?;
                    if run.replace(text).is_some() {
                        return Err(CallError::new("--run given twice"));
                    }
                }
                _ if flag.starts_with('-') => {
                    return Err(CallError::new(format!(
                        "unknown argument: {}",
                        arg.to_string_lossy()
                    )));
                }
                _ => {
                    if folder.replace(PathBuf::from(&arg)).is_some() {
                        return Err(CallError::new("only one folder may be given"));
                    }
                }
            }
        }

        let kind = if here {
            if folder.is_some() {
                return Err(CallError::new("--here takes no folder argument"));
            }
            if check {
                return Err(CallError::new("--here cannot be combined with --check"));
            }
            if replace {
                return Err(CallError::new("--here cannot be combined with --replace"));
            }
            if undo.is_some() {
                return Err(CallError::new("--here cannot be combined with --undo"));
            }
            CallKind::Here
        } else if let Some(undo_folder) = undo {
            if folder.is_some() {
                return Err(CallError::new("--undo takes the undo folder and no other"));
            }
            if check {
                return Err(CallError::new("--undo cannot be combined with --check"));
            }
            if replace {
                return Err(CallError::new("--undo cannot be combined with --replace"));
            }
            CallKind::Undo {
                folder: undo_folder,
            }
        } else {
            let folder = folder.ok_or_else(|| CallError::new("a folder is required"))?;
            if replace && check {
                return Err(CallError::new("--replace cannot be combined with --check"));
            }
            if replace && run.is_some() {
                return Err(CallError::new("--replace cannot be combined with --run"));
            }
            if check {
                CallKind::Check { folder }
            } else {
                CallKind::TakeOver { folder, replace }
            }
        };

        Ok(Self { kind, run, json })
    }

    /// Parses like [`Self::parse`] and also takes `--since <ms>`, which only goes
    /// with `--here`. For a module that lists the query `restore.here_since`.
    /// Takes `--facts` as a wrong call; [`Self::parse_with_extras`] reads both.
    pub fn parse_with_since<I, S>(args: I) -> Result<(Self, Option<u64>), CallError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let (call, extras) = Self::parse_with_extras(args)?;
        if extras.facts.is_some() {
            return Err(CallError::new("unknown argument: --facts"));
        }
        Ok((call, extras.since))
    }

    /// Parses like [`Self::parse`] and also takes what goes only with `--here`:
    /// `--since <ms>` for the query `restore.here_since`, and `--facts <JSON>`
    /// for a module whose backup has facts for the plan (section 5).
    pub fn parse_with_extras<I, S>(args: I) -> Result<(Self, HereExtras), CallError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut extras = HereExtras::default();
        let mut rest = Vec::new();
        let mut args = args.into_iter().map(Into::into);
        while let Some(arg) = args.next() {
            if arg == "--since" {
                let value = take_option_value(&mut args, "--since", "a time in milliseconds")?;
                let ms = value
                    .to_str()
                    .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
                    .and_then(|text| text.parse().ok())
                    .ok_or_else(|| CallError::new("--since needs a time in milliseconds"))?;
                if extras.since.replace(ms).is_some() {
                    return Err(CallError::new("--since given twice"));
                }
                continue;
            }
            if arg == "--facts" {
                let value = take_option_value(&mut args, "--facts", "a JSON object")?;
                let facts = value
                    .to_str()
                    .and_then(|text| serde_json::from_str(text).ok())
                    .ok_or_else(|| CallError::new("--facts needs a JSON object"))?;
                if extras.facts.replace(facts).is_some() {
                    return Err(CallError::new("--facts given twice"));
                }
                continue;
            }
            // The value of another option is never an option itself.
            let takes_value = arg == "--undo" || arg == "--run";
            rest.push(arg);
            if takes_value {
                rest.extend(args.next());
            }
        }
        let call = Self::parse(rest)?;
        for (name, given) in [
            ("--since", extras.since.is_some()),
            ("--facts", extras.facts.is_some()),
        ] {
            if given && !call.is_here() {
                return Err(CallError::new(format!("{name} goes only with --here")));
            }
        }
        Ok((call, extras))
    }

    /// Parses like [`Self::parse`], or writes the reason and one usage line to
    /// standard error (and nothing to standard output) and exits with code 2.
    pub fn parse_or_exit<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        match Self::parse(args) {
            Ok(call) => call,
            Err(error) => error.exit_process(),
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match &self.kind {
            CallKind::Check { folder } | CallKind::TakeOver { folder, .. } => Some(folder),
            CallKind::Here | CallKind::Undo { .. } => None,
        }
    }

    pub fn undo_folder(&self) -> Option<&Path> {
        match &self.kind {
            CallKind::Undo { folder } => Some(folder),
            _ => None,
        }
    }

    pub fn is_here(&self) -> bool {
        matches!(self.kind, CallKind::Here)
    }

    pub fn is_check(&self) -> bool {
        matches!(self.kind, CallKind::Check { .. })
    }

    pub fn is_undo(&self) -> bool {
        matches!(self.kind, CallKind::Undo { .. })
    }

    pub fn replace(&self) -> bool {
        match &self.kind {
            CallKind::TakeOver { replace, .. } => *replace,
            _ => false,
        }
    }
}

fn once_flag(seen: &mut bool, name: &str) -> Result<(), CallError> {
    if std::mem::replace(seen, true) {
        Err(CallError::new(format!("{name} given twice")))
    } else {
        Ok(())
    }
}

fn take_option_value<I>(args: &mut I, flag: &str, what: &str) -> Result<OsString, CallError>
where
    I: Iterator<Item = OsString>,
{
    let value = args
        .next()
        .ok_or_else(|| CallError::new(format!("{flag} needs {what}")))?;
    // A following option flag is a missing value, not a folder or id named "--json".
    if value.is_empty() || value.to_string_lossy().starts_with('-') {
        return Err(CallError::new(format!("{flag} needs {what}")));
    }
    Ok(value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    reason: String,
}

impl CallError {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn usage(&self) -> &'static str {
        USAGE
    }

    pub fn exit_code(&self) -> i32 {
        EXIT_WRONG_CALL
    }

    /// Writes `<reason>` and the usage line to `writer`; writes nothing to stdout.
    pub fn write_report(&self, mut writer: impl Write) -> io::Result<()> {
        writeln!(writer, "restore: {}", self.reason)?;
        writeln!(writer, "{USAGE}")?;
        writer.flush()
    }

    /// Reports the wrong call on standard error and exits with code 2.
    pub fn exit_process(&self) -> ! {
        let _ = self.write_report(io::stderr().lock());
        std::process::exit(EXIT_WRONG_CALL);
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for CallError {}
