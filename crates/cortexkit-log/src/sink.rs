use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::segment::{open_append, prepare_dir};
use crate::Retention;

/// A rotating file sink for bytes the caller has already framed as complete
/// lines — captured child output, forwarded worker rings, anything that is
/// already a log line and must not be re-formatted.
///
/// The tracing layer is process-global by construction: one `init` per process,
/// one destination. A supervisor needs one rotating file PER CHILD, and those
/// bytes must reach the child's own file unchanged rather than becoming events
/// in the supervisor's log. Without this type the only options are duplicating
/// the rotation code (which then drifts from the crate that owns the policy) or
/// shipping unrotated files (which is how a log reaches 936 MB unnoticed).
///
/// The caller owns framing: `write_line` appends a single trailing newline if
/// the bytes do not already end with one, and writes exactly once so two pipes
/// feeding one sink cannot interleave a partial line. Rotation and pruning are
/// this type's own: the layer names its files by day and never renames them.
///
/// Open only one sink per path. Rotation renames the file, and a second sink
/// that still holds it open would go on writing into the old generation. To
/// feed one file from several pipes, share one sink behind a lock.
///
/// A relative path is resolved against the working directory once, on open. The
/// sink stays with that file if the process changes its working directory.
///
/// Next to the file, the sink removes only its own old generations: the file's
/// name followed by a number from 1 to 255, such as `capture.log.3`.
pub struct LineSink {
    destination: FileDestination,
}

impl LineSink {
    /// Opens (or creates) `path` with `retention`, pruning aged generations the
    /// way the layer's own sink does on open.
    pub fn open(path: &Path, retention: Retention) -> io::Result<Self> {
        Self::open_at(path, retention, SystemTime::now())
    }

    /// `open` with an explicit clock, so a caller can test rotation and age
    /// pruning without sleeping.
    pub fn open_at(path: &Path, retention: Retention, now: SystemTime) -> io::Result<Self> {
        Ok(Self {
            destination: FileDestination::open(path, retention, now)?,
        })
    }

    /// Writes one complete line, rotating first if it would exceed the cap.
    pub fn write_line(&mut self, line: &[u8]) -> io::Result<()> {
        self.write_line_at(line, SystemTime::now())
    }

    /// `write_line` with an explicit clock.
    pub fn write_line_at(&mut self, line: &[u8], now: SystemTime) -> io::Result<()> {
        if line.ends_with(b"\n") {
            return self.destination.write(line, now);
        }
        // One write, not two: a second write for the newline would let a
        // concurrent writer on another pipe land between them.
        let mut framed = Vec::with_capacity(line.len() + 1);
        framed.extend_from_slice(line);
        framed.push(b'\n');
        self.destination.write(&framed, now)
    }
}

struct FileDestination {
    path: PathBuf,
    file: Option<File>,
    retention: Retention,
}

impl FileDestination {
    fn open(path: &Path, retention: Retention, now: SystemTime) -> io::Result<Self> {
        // Rotation finds the file and its generations by name long after this
        // open, when the process may have changed its working directory.
        let path = std::path::absolute(path)?;
        prepare_dir(parent_dir(&path)?, false)?;
        prune_generations(&path, retention, now)?;
        let file = open_append(&path)?;
        Ok(Self {
            path,
            file: Some(file),
            retention,
        })
    }

    fn write(&mut self, bytes: &[u8], now: SystemTime) -> io::Result<()> {
        let current_len = self
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("log file is not open"))?
            .metadata()?
            .len();
        let cap = self.retention.max_bytes();
        if current_len > 0 && current_len.saturating_add(bytes.len() as u64) > cap {
            self.rotate(now)?;
        }
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file is not open"))?
            .write_all(bytes)
    }

    fn rotate(&mut self, now: SystemTime) -> io::Result<()> {
        drop(self.file.take());
        let rotation_result = rotate_paths(&self.path, self.retention, now);
        let reopen_result = open_append(&self.path);
        self.file = reopen_result.ok();

        rotation_result?;
        if self.file.is_none() {
            return Err(io::Error::other("rotated log file could not be reopened"));
        }
        Ok(())
    }
}

/// The folder the absolute `path` lies in.
fn parent_dir(path: &Path) -> io::Result<&Path> {
    path.parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "log path has no parent"))
}

fn rotate_paths(path: &Path, retention: Retention, now: SystemTime) -> io::Result<()> {
    prune_generations(path, retention, now)?;

    if retention.keep == 0 {
        remove_if_present(path)?;
        return Ok(());
    }

    remove_if_present(&generation_path(path, u32::from(retention.keep)))?;
    for generation in (1..u32::from(retention.keep)).rev() {
        let source = generation_path(path, generation);
        if source.exists() {
            fs::rename(source, generation_path(path, generation + 1))?;
        }
    }
    if path.exists() {
        fs::rename(path, generation_path(path, 1))?;
    }

    prune_generations(path, retention, now)
}

fn prune_generations(path: &Path, retention: Retention, now: SystemTime) -> io::Result<()> {
    let parent = parent_dir(path)?;
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    if !parent.exists() {
        return Ok(());
    }

    let prefix = format!("{file_name}.");
    let max_age = Duration::from_secs(u64::from(retention.max_age_days) * 24 * 60 * 60);
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(generation) = parse_generation(suffix) else {
            continue;
        };

        let metadata = entry.metadata()?;
        let too_many = generation > retention.keep;
        let too_old = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if too_many || too_old {
            remove_if_present(&entry.path())?;
        }
    }
    Ok(())
}

/// The generation in a file name's last part, if rotation can have written it.
/// `keep` is a `u8`, so a larger number belongs to somebody else's file, and so
/// does one written in another way, such as `0003`.
fn parse_generation(suffix: &str) -> Option<u8> {
    let generation = suffix.parse::<u8>().ok()?;
    (generation > 0 && generation.to_string() == suffix).then_some(generation)
}

fn generation_path(path: &Path, generation: u32) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(format!(".{generation}"));
    PathBuf::from(name)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
pub(crate) fn rotated_path(path: &Path, generation: u32) -> PathBuf {
    generation_path(path, generation)
}
