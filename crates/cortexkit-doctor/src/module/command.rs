use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;

use cortexkit_cli_output::Report;

use crate::{is_digest, secrets::secret_free, FindingId, Mode};

fn diagnostic_program() -> String {
    std::env::args_os()
        .next()
        .as_deref()
        .and_then(|arg| Path::new(arg).file_name())
        .map_or_else(
            || "<program>".into(),
            |name| name.to_string_lossy().into_owned(),
        )
}

pub(super) enum Help {
    Doctor,
    Manifest,
    Check,
    Fix,
}

impl Help {
    pub(super) fn parse(args: &[impl AsRef<OsStr>]) -> Option<Self> {
        // Scan before parsing any values: even a help flag where a digest was
        // expected is a request for usage, not a malformed digest.
        args.iter()
            .map(AsRef::as_ref)
            .any(|arg| arg == "--help" || arg == "-h")
            .then(|| Self::level(args))
    }

    pub(super) fn level(args: &[impl AsRef<OsStr>]) -> Self {
        // Only the first argument can name a subcommand. A later word cannot
        // change the level, including when help comes first.
        match args.first().and_then(|cmd| cmd.as_ref().to_str()) {
            Some("manifest") => Self::Manifest,
            Some("check") => Self::Check,
            Some("fix") => Self::Fix,
            _ => Self::Doctor,
        }
    }

    pub(super) fn hint(self) -> String {
        let level = match self {
            Self::Doctor => "",
            Self::Manifest => " manifest",
            Self::Check => " check",
            Self::Fix => " fix",
        };
        format!("{} doctor{level} --help", diagnostic_program())
    }

    /// Help is a report: a reader that stopped early has all it wanted.
    pub(super) fn write(self, stdout: &mut impl Write) -> io::Result<()> {
        let usage = match self {
            Self::Doctor => concat!(
                "<manifest|check|fix>\n",
                "  manifest  Print the module manifest.\n",
                "  check     Check the module for findings.\n",
                "  fix       Apply a fix for a finding.",
            ),
            Self::Manifest => "manifest",
            Self::Check => concat!(
                "check [--full] --json\n",
                "  --json  Write findings as JSON.\n",
                "  --full  Run a full check instead of the default quick check.",
            ),
            Self::Fix => concat!(
                "fix <id> --digest <sha256:…> [--full]\n",
                "  --digest <sha256:…>  Use the digest of the selected fix plan.\n",
                "  --full               Recheck in full mode before fixing.",
            ),
        };
        writeln!(
            Report::new(stdout),
            "Usage: {} doctor {usage}\n  -h, --help  Print this help.\nThese are the commands that ck doctor runs.",
            diagnostic_program()
        )
    }
}

pub(super) enum Command<'a> {
    Manifest,
    Check(Mode),
    Fix(FindingId, &'a str, Mode),
}

impl<'a> Command<'a> {
    pub(super) fn parse(args: &'a [impl AsRef<OsStr>]) -> Result<Self, UsageError<'a>> {
        let [cmd, rest @ ..] = args else {
            return Err(UsageError::MissingCommand);
        };
        match Help::level(args) {
            Help::Manifest => match rest {
                [] => Ok(Self::Manifest),
                [extra, ..] => Err(UsageError::Unknown(extra.as_ref())),
            },
            Help::Check => Self::check(rest),
            Help::Fix => Self::fix(rest),
            Help::Doctor => Err(UsageError::Unknown(cmd.as_ref())),
        }
    }

    fn check(args: &'a [impl AsRef<OsStr>]) -> Result<Self, UsageError<'a>> {
        let (mode, rest) = optional_full(args);
        match rest {
            [] => Err(UsageError::MissingJson),
            [json] if json.as_ref() == "--json" => Ok(Self::Check(mode)),
            [json, extra, ..] if json.as_ref() == "--json" => {
                Err(UsageError::Unknown(extra.as_ref()))
            }
            [extra, ..] => Err(UsageError::Unknown(extra.as_ref())),
        }
    }

    fn fix(args: &'a [impl AsRef<OsStr>]) -> Result<Self, UsageError<'a>> {
        let [id, rest @ ..] = args else {
            return Err(UsageError::MissingId);
        };
        let id = id.as_ref();
        if id.as_encoded_bytes().starts_with(b"-") {
            return Err(UsageError::Unknown(id));
        }
        let id = id.to_str();
        let id = id
            .and_then(|id| id.parse().ok())
            .ok_or(UsageError::InvalidId(id))?;
        let (digest, rest) = match rest {
            [] => return Err(UsageError::MissingDigest),
            [flag] if flag.as_ref() == "--digest" => return Err(UsageError::InvalidDigest),
            [flag, digest, rest @ ..] if flag.as_ref() == "--digest" => (digest, rest),
            [extra, ..] => return Err(UsageError::Unknown(extra.as_ref())),
        };
        let digest = digest
            .as_ref()
            .to_str()
            .filter(|digest| is_digest(digest))
            .ok_or(UsageError::InvalidDigest)?;
        let (mode, rest) = optional_full(rest);
        match rest {
            [] => Ok(Self::Fix(id, digest, mode)),
            [extra, ..] => Err(UsageError::Unknown(extra.as_ref())),
        }
    }
}

fn optional_full<T: AsRef<OsStr>>(args: &[T]) -> (Mode, &[T]) {
    match args {
        [full, rest @ ..] if full.as_ref() == "--full" => (Mode::Full, rest),
        _ => (Mode::Quick, args),
    }
}

pub(super) enum UsageError<'a> {
    MissingCommand,
    MissingJson,
    MissingId,
    MissingDigest,
    InvalidDigest,
    InvalidId(Option<&'a str>),
    Unknown(&'a OsStr),
}

impl fmt::Display for UsageError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCommand => f.write_str("doctor needs a subcommand"),
            Self::MissingJson => f.write_str("check needs --json"),
            Self::MissingId => f.write_str("fix needs a finding id"),
            Self::MissingDigest => f.write_str("fix needs --digest"),
            Self::InvalidDigest => {
                f.write_str("--digest must be sha256: followed by 64 lowercase hex digits")
            }
            Self::InvalidId(id) => match id.filter(|id| secret_free(id)) {
                Some(id) => write!(f, "{id:?} is not a valid finding id"),
                None => f.write_str("the finding id is not valid"),
            },
            Self::Unknown(arg) => match arg.to_str().filter(|arg| secret_free(arg)) {
                Some(arg) => write!(f, "unknown argument {arg:?}"),
                None => f.write_str("unknown argument (value omitted)"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NobodyReads;

    impl Write for NobodyReads {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn help_is_fine_without_its_reader() {
        for help in [Help::Doctor, Help::Manifest, Help::Check, Help::Fix] {
            help.write(&mut NobodyReads).unwrap();
        }
    }
}
