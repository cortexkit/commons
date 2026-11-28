//! Select Git-ignored files using the repository's `.worktreeinclude`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

mod git;
mod patterns;

/// Limits and exclusions applied to an otherwise matching Git-ignored file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Skip credential-looking file names; see [`is_credential_name`].
    pub exclude_credentials: bool,
    pub max_files: Option<usize>,
    pub max_bytes: Option<u64>,
    /// Fail if the Git listing and directory walk together exceed this many entries.
    pub max_entries: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exclude_credentials: false,
            max_files: None,
            max_bytes: None,
            max_entries: 100_000,
        }
    }
}

/// Results in bytewise path order within each list.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Selection {
    pub selected: Vec<Selected>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// UTF-8 path relative to the repository root, with `/` separators.
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Report-only path with `/` separators. Invalid UTF-8 is shown lossily.
    pub path: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    Symlink,
    OutsideRoot,
    NotRegularFile,
    NonUtf8Path,
    CredentialName,
    OverCap,
}

/// Failure to read the list or complete selection. No partial result is returned.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ListError {
    #[error("cannot read {path:?}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid .worktreeinclude line {line_number}: {line:?} ({message})")]
    InvalidLine {
        line_number: usize,
        line: String,
        message: String,
    },
    #[error(".worktreeinclude selection exceeded the limit of {max_entries} entries")]
    EntryLimit { max_entries: usize },
    #[error("cannot examine {path:?}: {source}")]
    Walk { path: PathBuf, source: io::Error },
    #[error("git {operation} failed: {source}")]
    Git {
        operation: &'static str,
        source: io::Error,
    },
}

/// Select existing regular files matching `.worktreeinclude` and ignored by Git.
///
/// A missing list returns an empty result. Credentials and file/byte limits
/// are opt-in. The result describes the checkout at selection time; callers
/// must re-check paths when they open or copy them.
pub fn select(root: &Path, options: &Options) -> Result<Selection, ListError> {
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Selection::default()),
        Err(source) => return Err(walk_error(root, source)),
    };
    let Some(patterns) = patterns::Patterns::read(&root.join(".worktreeinclude"))? else {
        return Ok(Selection::default());
    };
    let mut budget = EntryBudget {
        limit: options.max_entries,
        remaining: options.max_entries,
    };
    let listed = git::listed(&root, &mut budget)?;
    let candidates = collect_listed(&root, &patterns, listed, &mut budget)?;

    let mut result = Selection::default();
    let mut bytes = 0u64;
    for (raw, candidate) in candidates {
        let size = match candidate {
            Ok(size) => size,
            Err(reason) => {
                result.skip(String::from_utf8_lossy(&raw).into_owned(), reason);
                continue;
            }
        };
        let path = match String::from_utf8(raw) {
            Ok(path) => path,
            Err(err) => {
                result.skip(
                    String::from_utf8_lossy(err.as_bytes()).into_owned(),
                    SkipReason::NonUtf8Path,
                );
                continue;
            }
        };
        let file_name = path
            .rsplit_once('/')
            .map_or(path.as_str(), |(_, name)| name);
        let reason = if options.exclude_credentials && is_credential_name(file_name) {
            SkipReason::CredentialName
        } else if options
            .max_files
            .is_some_and(|cap| result.selected.len() >= cap)
            || options.max_bytes.is_some_and(|cap| size > cap - bytes)
        {
            SkipReason::OverCap
        } else {
            bytes = bytes.saturating_add(size);
            result.selected.push(Selected { path, bytes: size });
            continue;
        };
        result.skip(path, reason);
    }
    result.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

/// Classify a file name (not a whole path), ignoring ASCII case. Matches `.env`
/// and `.env.*`, key/certificate extensions `.pem`, `.key`, `.p12` and `.pfx`,
/// prefixes `id_rsa` and `id_ed25519`, and names containing `credential`,
/// `secret` or `token`.
pub fn is_credential_name(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    name == ".env"
        || name.starts_with(".env.")
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        || ["id_rsa", "id_ed25519"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || ["credential", "secret", "token"]
            .iter()
            .any(|part| name.contains(part))
}

impl Selection {
    fn skip(&mut self, path: String, reason: SkipReason) {
        self.skipped.push(Skipped { path, reason });
    }
}

fn walk_error(path: &Path, source: io::Error) -> ListError {
    ListError::Walk {
        path: path.to_path_buf(),
        source,
    }
}

struct EntryBudget {
    limit: usize,
    remaining: usize,
}

impl EntryBudget {
    fn examine(&mut self) -> Result<(), ListError> {
        self.remaining = self.remaining.checked_sub(1).ok_or(ListError::EntryLimit {
            max_entries: self.limit,
        })?;
        Ok(())
    }
}

type Candidates = BTreeMap<Vec<u8>, Result<u64, SkipReason>>;

fn collect_listed(
    root: &Path,
    patterns: &patterns::Patterns,
    listed: Vec<Vec<u8>>,
    budget: &mut EntryBudget,
) -> Result<Candidates, ListError> {
    let mut candidates = BTreeMap::new();
    let mut directories = Vec::new();
    let mut directory_links = Vec::new();
    for record in listed {
        let raw = record.strip_suffix(b"/").unwrap_or(&record);
        let listed_as_dir = raw.len() != record.len();
        let Some(relative) = git_path(raw) else {
            if !listed_as_dir {
                candidates.insert(record, Err(SkipReason::NonUtf8Path));
            }
            continue;
        };
        if raw.is_empty()
            || !relative
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
        {
            if !listed_as_dir {
                candidates.insert(record, Err(SkipReason::OutsideRoot));
            }
            continue;
        }
        let may_expand = listed_as_dir && patterns.reaches_into(relative, raw);
        let matches_leaf = patterns.matches_leaf(relative);
        if !may_expand && !matches_leaf {
            continue;
        }
        let Some(stat) = stat_below(root, relative)? else {
            continue;
        };
        match stat {
            Ok(metadata) if listed_as_dir => {
                if is_link(&metadata) && matches_leaf {
                    // Git for Windows can list a reparse point as a directory.
                    // Check whether Git ignores the link itself before reporting it.
                    directory_links.push(raw.to_vec());
                } else if may_expand && metadata.is_dir() && !is_link(&metadata) {
                    directories.push(record);
                }
            }
            Ok(metadata) => {
                candidates.insert(record, leaf(&metadata));
            }
            Err(reason) if !listed_as_dir => {
                candidates.insert(record, Err(reason));
            }
            Err(_) => (),
        }
    }

    // Git can list an unignored, untracked ancestor as well as its ignored contents.
    // Only a directory ignored by Git can be expanded without checking each file.
    let confirmed = git::ignored(
        root,
        directories
            .iter()
            .chain(&directory_links)
            .map(Vec::as_slice),
    )?;
    for raw in directory_links {
        if confirmed.contains(&raw) {
            candidates.insert(raw, Err(SkipReason::Symlink));
        }
    }
    for raw in directories {
        if confirmed.contains(&raw) {
            let relative =
                git_path(&raw[..raw.len() - 1]).expect("directory path was already decoded");
            walk_ignored(root, root.join(relative), patterns, budget, &mut candidates)?;
        }
    }
    Ok(candidates)
}

fn git_path(raw: &[u8]) -> Option<&Path> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(Path::new(std::ffi::OsStr::from_bytes(raw)))
    }
    #[cfg(not(unix))]
    std::str::from_utf8(raw).ok().map(Path::new)
}

// Inspect each component before opening its children, including Git paths
// that may have changed since they were listed.
fn stat_below(
    root: &Path,
    relative: &Path,
) -> Result<Option<Result<Metadata, SkipReason>>, ListError> {
    let mut path = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Ok(Some(Err(SkipReason::OutsideRoot)));
        };
        if name.eq_ignore_ascii_case(".git") {
            return Ok(None);
        }
        path.push(name);
        let Some(metadata) = if_present(&path, fs::symlink_metadata(&path))? else {
            return Ok(None);
        };
        if components.peek().is_none() {
            return Ok(Some(Ok(metadata)));
        }
        if is_link(&metadata) {
            return Ok(Some(Err(SkipReason::Symlink)));
        }
        if !metadata.is_dir() {
            return Ok(None);
        }
    }
    Ok(None)
}

fn leaf(metadata: &Metadata) -> Result<u64, SkipReason> {
    if is_link(metadata) {
        Err(SkipReason::Symlink)
    } else if !metadata.is_file() {
        Err(SkipReason::NotRegularFile)
    } else {
        Ok(metadata.len())
    }
}

fn if_present<T>(path: &Path, result: io::Result<T>) -> Result<Option<T>, ListError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(source) => Err(walk_error(path, source)),
    }
}

fn walk_ignored(
    root: &Path,
    start: PathBuf,
    patterns: &patterns::Patterns,
    budget: &mut EntryBudget,
    candidates: &mut Candidates,
) -> Result<(), ListError> {
    let mut directories = vec![start];
    while let Some(directory) = directories.pop() {
        let Some(metadata) = if_present(&directory, fs::symlink_metadata(&directory))? else {
            continue;
        };
        if is_link(&metadata) || !metadata.is_dir() {
            continue;
        }
        let Some(entries) = if_present(&directory, fs::read_dir(&directory))? else {
            continue;
        };
        for entry in entries {
            budget.examine()?;
            let entry = entry.map_err(|source| walk_error(&directory, source))?;
            if entry.file_name().eq_ignore_ascii_case(".git") {
                continue;
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("walk paths are rooted at the checkout");
            let Some(metadata) = if_present(&path, entry.metadata())? else {
                continue;
            };
            let slash_path = slash_bytes(relative);
            if metadata.is_dir() && !is_link(&metadata) {
                if patterns.reaches_into(relative, &slash_path) {
                    directories.push(path);
                }
            } else if patterns.matches_leaf(relative) {
                candidates.insert(slash_path, leaf(&metadata));
            }
        }
    }
    Ok(())
}

fn slash_bytes(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    for component in path.components() {
        if !bytes.is_empty() {
            bytes.push(b'/');
        }
        bytes.extend_from_slice(component.as_os_str().as_encoded_bytes());
    }
    bytes
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_include_file_missing_after_listing_is_ignored_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let list = root.join(".worktreeinclude");
        fs::write(&list, "*.txt\n").unwrap();
        let patterns = patterns::Patterns::read(&list).unwrap().unwrap();
        fs::write(root.join("remaining.txt"), "present").unwrap();
        let listed = vec![b"gone.txt".to_vec(), b"remaining.txt".to_vec()];
        let mut budget = EntryBudget {
            limit: 10,
            remaining: 8,
        };

        let candidates = collect_listed(root, &patterns, listed, &mut budget).unwrap();
        assert_eq!(
            candidates,
            BTreeMap::from([(b"remaining.txt".to_vec(), Ok(7))])
        );
    }
}
