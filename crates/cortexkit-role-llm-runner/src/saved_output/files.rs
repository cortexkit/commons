//! The runner's side: writing the files and removing them again.

use super::{
    file_name, folder, is_digest, is_file_name, is_module_folder, session_folder, SavedOutput,
    FOLDER, KEEP, MAX_FOLDER_BYTES,
};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// The ending of a file that is still being written.
const PART_ENDING: &str = ".part";

/// The saved outputs of one runner (CONTRACT §11.3.1, "The saved output").
///
/// Hand [`Self::save`] to a `finish_*_saving` function of
/// [`HookedResult`](crate::tool_result_limit::HookedResult); it gives the text
/// and puts the path into the note. Call [`Self::clean`] when the runner
/// starts and after each saved result is stored, and [`Self::forget`] when a
/// session's rows are removed.
///
/// Every failure is an error to log. None of them may stop or delay the call
/// whose result it was.
#[derive(Clone, Debug)]
pub struct SavedOutputs {
    data_folder: PathBuf,
    runner_module: String,
    harness: String,
}

impl SavedOutputs {
    /// For the runner with the module id `runner_module`, whose routes carry
    /// `harness`. Nothing is written yet. An error of the kind
    /// [`io::ErrorKind::InvalidInput`] means that `data_folder` isn't absolute
    /// or that the module id can't be a folder name ([`folder`]).
    pub fn new(
        data_folder: impl Into<PathBuf>,
        runner_module: impl Into<String>,
        harness: impl Into<String>,
    ) -> io::Result<Self> {
        let (data_folder, runner_module) = (data_folder.into(), runner_module.into());
        if !data_folder.is_absolute() {
            return Err(invalid("the data folder must be an absolute path"));
        }
        if !is_module_folder(&runner_module) {
            return Err(invalid("the module id can't be a folder name"));
        }
        Ok(Self {
            data_folder,
            runner_module,
            harness: harness.into(),
        })
    }

    fn root(&self) -> PathBuf {
        self.data_folder.join(FOLDER)
    }

    fn own_folder(&self) -> PathBuf {
        self.root().join(&self.runner_module)
    }

    /// Write `text` to the file of this call. A file that the same call left
    /// earlier is replaced. The text is written to a new file, which then
    /// takes the final name, so nobody ever sees half a text under it.
    ///
    /// Folders and files belong to the current user alone. A link among the
    /// folders, or a folder with another owner, is an error, and so is a text
    /// that is over [`MAX_FOLDER_BYTES`] by itself.
    pub fn save(&self, session: &str, call_key: &str, text: &str) -> io::Result<SavedOutput> {
        if text.len() as u64 > MAX_FOLDER_BYTES {
            return Err(invalid("the text is larger than the whole folder may be"));
        }
        let folder = folder(
            &self.data_folder,
            &self.runner_module,
            &self.harness,
            session,
        )
        .ok_or_else(|| invalid("the module id can't be a folder name"))?;
        let path = folder.join(file_name(call_key));
        // Built first: a path that a note can't name isn't worth a file.
        let saved = SavedOutput::new(path.clone(), SystemTime::now())
            .ok_or_else(|| invalid("the data folder's path isn't Unicode"))?;

        let (part_path, part) = match self.new_part(&folder) {
            // `clean` may have removed the empty folder in between.
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.new_part(&folder)?,
            other => other?,
        };
        let written = write_and_rename(part, &part_path, &path, text);
        if written.is_err() {
            // The first error is the one to report.
            let _ = fs::remove_file(&part_path);
        }
        written.map(|()| saved)
    }

    /// Make the folders that are missing and a new file in the last one.
    fn new_part(&self, folder: &Path) -> io::Result<(PathBuf, File)> {
        for folder in [&self.root(), &self.own_folder(), folder] {
            // Step by step, because a check of the last folder alone wouldn't
            // notice a link above it.
            cortexkit_lease::create_private_dir(folder)?;
            cortexkit_lease::verify_private(folder).map_err(|problem| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{}: {problem}", folder.display()),
                )
            })?;
        }
        let path = folder.join(part_name());
        let file = cortexkit_lease::create_private_file(&path)?;
        Ok((path, file))
    }

    /// Remove a session's folder with its files. Nothing there is fine.
    pub fn forget(&self, session: &str) -> io::Result<()> {
        if !self.own_folder_exists()? {
            return Ok(());
        }
        let folder = self
            .own_folder()
            .join(session_folder(&self.harness, session));
        // It removes a link itself and never what the link points to.
        found(fs::remove_dir_all(folder)).map(drop)
    }

    /// Remove files that are seven days old at `now`, and then the oldest
    /// ones until this runner's folder is within [`MAX_FOLDER_BYTES`]. Other
    /// runners' folders are never touched, nor is anything here that doesn't
    /// have a name this writer makes.
    ///
    /// A file that can't be removed doesn't stop the rest; the first such
    /// error is returned at the end.
    pub fn clean(&self, now: SystemTime) -> io::Result<()> {
        if !self.own_folder_exists()? {
            return Ok(());
        }
        let mut problem = None;
        let sessions = self.sessions(&mut problem);
        let mut files: Vec<Stored> = Vec::new();
        for session in &sessions {
            if let Err(error) = list_files(session, &mut files) {
                problem.get_or_insert(error);
            }
        }
        files.sort_by(|a, b| (a.written, &a.path).cmp(&(b.written, &b.path)));

        let mut total: u64 = files.iter().map(|file| file.bytes).sum();
        for file in files {
            // A clock that was set back gives files from the future; they stay.
            let too_old = now
                .duration_since(file.written)
                .is_ok_and(|age| age >= KEEP);
            if !too_old && total <= MAX_FOLDER_BYTES {
                continue;
            }
            match found(fs::remove_file(&file.path)) {
                Ok(_) => total -= file.bytes,
                Err(error) => {
                    problem.get_or_insert(error);
                }
            }
        }
        for session in sessions {
            // It fails for a folder that still has files, as it should.
            let _ = fs::remove_dir(session);
        }
        problem.map_or(Ok(()), Err)
    }

    /// Whether this runner has a folder. A link in its place, or in place of
    /// the folder above it, is an error: the files behind it aren't ours.
    fn own_folder_exists(&self) -> io::Result<bool> {
        for folder in [self.root(), self.own_folder()] {
            match found(fs::symlink_metadata(&folder))? {
                None => return Ok(false),
                Some(metadata) if metadata.is_dir() => {}
                Some(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        format!("{} isn't a folder of its own", folder.display()),
                    ))
                }
            }
        }
        Ok(true)
    }

    /// The session folders of this runner, without links.
    fn sessions(&self, problem: &mut Option<io::Error>) -> Vec<PathBuf> {
        let mut sessions = Vec::new();
        let listed = fs::read_dir(self.own_folder()).and_then(|entries| {
            for entry in entries {
                let entry = entry?;
                if entry.file_name().to_str().is_some_and(is_digest) && entry.file_type()?.is_dir()
                {
                    sessions.push(entry.path());
                }
            }
            Ok(())
        });
        if let Err(error) = listed {
            problem.get_or_insert(error);
        }
        sessions
    }
}

struct Stored {
    path: PathBuf,
    written: SystemTime,
    bytes: u64,
}

/// Add the files in `session` that this writer made, finished or not.
fn list_files(session: &Path, files: &mut Vec<Stored>) -> io::Result<()> {
    let Some(entries) = found(fs::read_dir(session))? else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry?;
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| is_file_name(name) || name.ends_with(PART_ENDING));
        // The metadata of the entry itself: a link isn't a file here.
        let Some(metadata) = found(entry.metadata())? else {
            continue;
        };
        if ours && metadata.is_file() {
            files.push(Stored {
                path: entry.path(),
                written: metadata.modified()?,
                bytes: metadata.len(),
            });
        }
    }
    Ok(())
}

/// A name no other writer uses. It is short, because it has to fit where the
/// final name fits.
fn part_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros());
    format!(
        "{:x}-{started:x}-{:x}{PART_ENDING}",
        process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn write_and_rename(mut part: File, part_path: &Path, path: &Path, text: &str) -> io::Result<()> {
    part.write_all(text.as_bytes())?;
    // Windows doesn't rename a file that is open.
    drop(part);
    // It flushes the text before the rename: after a power cut the final name
    // could otherwise stand on an empty file.
    cortexkit_lease::durable_replace(part_path, path)
}

/// `None` for something that isn't there (any more).
fn found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests;
