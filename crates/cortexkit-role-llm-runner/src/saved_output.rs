//! The files that hold the whole text of a cut tool result (CONTRACT §11.3.1,
//! "The saved output").
//!
//! A tool result over the limits is cut before the model gets it. The runner
//! saves the whole text in a file and names the file in the note, and a tool
//! with the `output.read/v1` tag opens it for the same session. Both sides are
//! separate programs, so the names live here:
//!
//! ```text
//! <CortexKit data folder>/tool-outputs/<runner's module id>/<session folder>/<file>
//! ```
//!
//! - A runner builds its folder with [`folder`]. Its writer is `SavedOutputs`,
//!   behind the feature `saved-output-files`, because only runners need it and
//!   it brings in the crate for private files.
//! - A tool provider asks [`opens`] whether a path may be opened on a route.
//!
//! The text itself and the note come from
//! [`tool_result_limit::HookedResult`](crate::tool_result_limit::HookedResult).

use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs, io,
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(feature = "saved-output-files")]
mod files;

#[cfg(feature = "saved-output-files")]
pub use files::SavedOutputs;

/// The folder below the CortexKit data folder that holds every runner's saved
/// outputs. Backups leave it out.
pub const FOLDER: &str = "tool-outputs";

/// A runner removes a file this long after it wrote it.
pub const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The most a runner's folder holds, in bytes. Over it, the runner removes the
/// oldest files before their time.
pub const MAX_FOLDER_BYTES: u64 = 200_000_000;

/// A line of more characters than this makes the note recommend a search
/// instead of a line range.
pub const LONG_LINE_CHARS: usize = 2_000;

/// How many hexadecimal digits of the SHA-256 a name keeps. Two whole digests
/// in one path would leave a Windows path, which ends at 260 characters, too
/// little room for the data folder.
const DIGEST_DIGITS: usize = 32;

const FILE_ENDING: &str = ".txt";

/// The longest module id [`folder`] takes, which also bounds the path.
const MAX_MODULE_ID: usize = 64;

/// The first [`DIGEST_DIGITS`] lowercase hexadecimal digits of the SHA-256
/// over every part written as its length in bytes in decimal digits, a `:` and
/// its UTF-8 bytes. The length keeps `("ab", "c")` and `("a", "bc")` apart.
fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_string());
        hash.update(":");
        hash.update(part);
    }
    let mut digits: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    digits.truncate(DIGEST_DIGITS);
    digits
}

fn is_digest(name: &str) -> bool {
    name.len() == DIGEST_DIGITS
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_file_name(name: &str) -> bool {
    name.strip_suffix(FILE_ENDING).is_some_and(is_digest)
}

/// The name of a session's folder: 32 lowercase hexadecimal digits made from
/// the `(harness, session)` of the runner's routes.
pub fn session_folder(harness: &str, session: &str) -> String {
    digest(&[harness, session])
}

/// The name of the file for one call: 32 lowercase hexadecimal digits made
/// from its `call_key`, and `.txt`.
pub fn file_name(call_key: &str) -> String {
    digest(&[call_key]) + FILE_ENDING
}

/// Whether a module id can stand as one folder in a path: 1 to 64 ASCII
/// letters, digits, `-`, `_` or `.`, with a letter or digit at both ends.
fn is_module_folder(module: &str) -> bool {
    let edge = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
    let bytes = module.as_bytes();
    module.len() <= MAX_MODULE_ID
        && edge(bytes.first())
        && edge(bytes.last())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(byte))
}

/// The folder in which the runner with the module id `runner_module` saves the
/// outputs of one session. `None` when the id can't be a folder name: it is
/// empty, longer than 64 bytes, or has anything but ASCII letters, digits,
/// `-`, `_` and `.`, or one of those three at an end.
pub fn folder(
    data_folder: &Path,
    runner_module: &str,
    harness: &str,
    session: &str,
) -> Option<PathBuf> {
    is_module_folder(runner_module).then(|| {
        data_folder
            .join(FOLDER)
            .join(runner_module)
            .join(session_folder(harness, session))
    })
}

/// What a path is for a session that wants to open it ([`opens`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Opens {
    /// A saved output of exactly this session. The file may be gone already.
    Yes,
    /// Something else in the folder of saved outputs: refuse it. Usually the
    /// output was saved for another part of the chat, and the answer says so.
    /// The folders themselves count here too, and so does a path that only
    /// passes through them.
    OtherSession,
    /// Not in the folder of saved outputs. The provider's usual rules apply.
    NotSaved,
}

/// Whether a tool provider may open `path` for a call on a route bound to
/// `(harness, session)`, whichever runner saved the file. Take `harness` and
/// `session` from the route, never from an argument of the call, and pass
/// `path` absolute.
///
/// Links are resolved on both sides, so neither a link nor another spelling
/// of the folder gets around the answer. It reads the file system, but opens
/// no file. A tool that searches or lists folders has to leave
/// `<data folder>/tool-outputs` out by itself.
pub fn opens(data_folder: &Path, harness: &str, session: &str, path: &Path) -> Opens {
    let root = resolve(&data_folder.join(FOLDER));
    let target = resolve(path);
    if let Ok(below) = target.strip_prefix(&root) {
        let names: Vec<_> = below
            .components()
            .map(|component| component.as_os_str().to_str())
            .collect();
        return match names[..] {
            [Some(_), Some(folder), Some(file)]
                if folder == session_folder(harness, session) && is_file_name(file) =>
            {
                Opens::Yes
            }
            _ => Opens::OtherSession,
        };
    }
    // The path ends elsewhere, but it may start in a session's folder: a link
    // in there must not lead out.
    let passes_through = path.ancestors().skip(1).any(|part| {
        let part = resolve(part);
        part != root && part.starts_with(&root)
    });
    if passes_through {
        Opens::OtherSession
    } else {
        Opens::NotSaved
    }
}

/// `path` with every link resolved. What doesn't exist of it is kept as it is
/// written, with `.` and `..` taken out, so a file that was removed already
/// still gets the right answer.
fn resolve(path: &Path) -> PathBuf {
    let mut missing: Vec<Component<'_>> = Vec::new();
    let mut rest = path.components();
    loop {
        if let Ok(mut resolved) = fs::canonicalize(rest.as_path()) {
            for component in missing.iter().rev() {
                match component {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    other => resolved.push(other),
                }
            }
            return resolved;
        }
        match rest.next_back() {
            Some(component) => missing.push(component),
            None => return path.to_path_buf(),
        }
    }
}

/// A file with the whole text of a cut result, as the note names it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedOutput {
    /// The absolute path of the file.
    pub path: String,
    /// When the runner removes the file at the latest.
    pub until: SystemTime,
}

impl SavedOutput {
    /// A file written at `saved_at`, which stays for [`KEEP`]. `None` when the
    /// path isn't absolute or isn't Unicode, because the note couldn't name it.
    pub fn new(path: PathBuf, saved_at: SystemTime) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        Some(Self {
            path: OsString::from(path).into_string().ok()?,
            until: saved_at.checked_add(KEEP)?,
        })
    }

    /// Remove the file again, for a result whose note doesn't name it.
    pub fn remove(&self) -> io::Result<()> {
        fs::remove_file(&self.path)
    }
}

/// Whether a line of `text` is longer than [`LONG_LINE_CHARS`] characters
/// (Unicode scalar values), its line break not counted.
pub fn has_long_line(text: &str) -> bool {
    text.lines()
        .any(|line| line.len() > LONG_LINE_CHARS && line.chars().count() > LONG_LINE_CHARS)
}

/// The day of `time` in UTC as `YYYY-MM-DD`; a time before 1970 gives
/// `1970-01-01`.
pub(crate) fn utc_day(time: SystemTime) -> String {
    let days = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400);
    // Count in years that begin on 1 March, so that the leap day is the last
    // day of a year, and in eras of 400 years, which all have the same length.
    // 719,468 days lie between 0000-03-01 and 1970-01-01.
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let (month, next_year) = if shifted_month < 10 {
        (shifted_month + 3, 0)
    } else {
        (shifted_month - 9, 1)
    };
    let year = era * 400 + year_of_era + next_year;
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests;
