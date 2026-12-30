//! The handoff folder (`restore.json`) and first-start files (contract section 2).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use cortexkit_causes::Causes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::answer::{
    codes, progress_json_bytes, valid_code, AnswerError, ProgressLine, ProgressStatus,
};
use crate::path_rule::check_relative_path;
use crate::plan::Plan;
use crate::{hex_lower, is_lower_hex_64, sha256_hex, What};

pub const FORMAT: &str = "engram-restore/v1";
pub const DOCUMENT_NAME: &str = "restore.json";
pub const RESTORED_NAME: &str = "restored.json";
pub const REFUSED_NAME: &str = "restored-refused.json";
pub const PROGRESS_NAME: &str = "restored-progress.json";
pub const UNDONE_NAME: &str = "undone.json";

/// 1 MiB: a document larger than this is refused.
pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
/// At most this many entries in `entries`.
pub const MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Computer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Identity of the source computer. Never adopt it as this computer's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// One entry of `restore.json`. `path` is kept exactly as written and is never
/// rebuilt from `id`. Unknown members (including an older per-entry `format`)
/// pass over and are kept in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FolderEntry {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Whether `to` names a file or a folder. Kept as sent; read it with
    /// [`FolderEntry::destination`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_is: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub formats: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl FolderEntry {
    pub fn new(id: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            ..Self::default()
        }
    }

    /// Where the entry goes in the module's data folder. `None` if the document
    /// doesn't say it completely, or in a word that this version doesn't know:
    /// then nobody may guess it from a file name or from what lies there now.
    pub fn destination(&self) -> Option<Destination<'_>> {
        let to = self.to.as_deref()?;
        match self.to_is.as_deref()? {
            "file" => Some(Destination::File(to)),
            "folder" => Some(Destination::Folder(to)),
            _ => None,
        }
    }
}

/// A place relative to the module's data folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Destination<'a> {
    /// The entry's folder holds exactly one file, which becomes this file.
    File(&'a str),
    /// What the entry's folder holds becomes the content of this folder.
    Folder(&'a str),
}

impl<'a> Destination<'a> {
    /// The value of `to`.
    pub fn path(&self) -> &'a str {
        match self {
            Self::File(path) | Self::Folder(path) => path,
        }
    }

    /// The value of `to_is`.
    pub fn word(&self) -> &'static str {
        match self {
            Self::File(_) => "file",
            Self::Folder(_) => "folder",
        }
    }
}

#[derive(Deserialize)]
struct HandoffWire {
    format: String,
    module: String,
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    restore_run: Option<String>,
    #[serde(default)]
    undo: Option<String>,
    #[serde(default)]
    computer: Option<Computer>,
    #[serde(default)]
    made_at_ms: Option<u64>,
    #[serde(default)]
    this_computer: bool,
    entries: Vec<FolderEntry>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// A checked `restore.json` and the folder it was opened from.
///
/// # What a path check can and cannot promise
///
/// The caller supplies the path to its private folder and trusts its ancestors.
/// Entry path checks inspect that folder and walk each part below it with
/// [`fs::symlink_metadata`], which does not follow the final component, so a
/// link or (on Windows) reparse point is seen as itself and never traversed. On
/// Windows every reparse point (junction, mount point, symlink) is treated as a
/// link. That rules out a path *at the moment it was checked*. It cannot promise
/// the folder stays that way afterwards: somebody who can write into the private
/// handoff folder can exchange a directory or entry after the check and before
/// the caller opens a file. Keep the handoff folder private, check it before
/// anything else touches it, and use [`Handoff::verify`] to hash entry contents
/// against their recorded digests where digests are present.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Handoff {
    pub format: String,
    pub module: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<Computer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub this_computer: bool,
    pub entries: Vec<FolderEntry>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    #[serde(skip)]
    root: PathBuf,
    #[serde(skip)]
    document_sha256: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Default for Handoff {
    fn default() -> Self {
        Self {
            format: FORMAT.to_owned(),
            module: String::new(),
            run: None,
            restore_run: None,
            undo: None,
            computer: None,
            made_at_ms: None,
            this_computer: false,
            entries: Vec::new(),
            extra: BTreeMap::new(),
            root: PathBuf::new(),
            document_sha256: String::new(),
        }
    }
}

impl Handoff {
    /// Builds a document to write with [`Handoff::write`] for whoever prepares
    /// the handoff. `format` starts as `engram-restore/v1`.
    pub fn new(module: impl Into<String>, entries: Vec<FolderEntry>) -> Self {
        Self {
            module: module.into(),
            entries,
            ..Self::default()
        }
    }

    /// Opens `folder/restore.json` for `own_module` and checks every rule of
    /// section 2 that does not need hashing entry file contents: format, module,
    /// `entries` presence and count, duplicate ids, duplicate or nested paths,
    /// path syntax, document size (at most 1 MiB), link-free entry paths and the
    /// shapes of `run` and `digest` where present. Unknown members are ignored
    /// by the checks and preserved in `extra`.
    ///
    /// This does not hash gigabytes of entry files. Call [`Handoff::verify`]
    /// before taking over data whose entries carry `digest` (or whenever the
    /// step's `document_sha256` check has proved the document is the one Backup
    /// and Restore wrote and the entry contents must be proved as well).
    pub fn open(folder: impl AsRef<Path>, own_module: &str) -> Result<Self, FolderError> {
        let folder = folder.as_ref();
        let root = std::path::absolute(folder).map_err(|error| FolderError::Io {
            path: folder.to_path_buf(),
            message: error.to_string(),
        })?;
        let root: PathBuf = root.components().collect();
        check_root(&root)?;

        let doc_path = root.join(DOCUMENT_NAME);
        let bytes =
            read_bounded_no_link(&doc_path)?.ok_or_else(|| FolderError::DocumentUnreadable {
                path: doc_path.clone(),
                message: "restore.json does not exist".to_owned(),
            })?;
        let document_sha256 = sha256_hex(&bytes);
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|error| FolderError::MalformedDocument {
                message: format!("restore.json is not valid JSON: {error}"),
            })?;

        let mut handoff = parse_handoff_value(value, Some(own_module))?;
        for entry in &handoff.entries {
            check_entry_links(&root, entry)?;
        }
        handoff.root = root;
        handoff.document_sha256 = document_sha256;
        Ok(handoff)
    }

    /// Parses a `restore.json` value without reading a folder from disk. Entry
    /// paths are checked lexically and for duplicates/overlap; link checks run
    /// when [`Handoff::open`] or [`Handoff::entry`] touches the folder. Useful
    /// for vector tests of the document rules.
    pub fn from_value(value: Value, own_module: &str) -> Result<Self, FolderError> {
        parse_handoff_value(value, Some(own_module))
    }

    /// The absolute folder this handoff was opened from (empty for a handoff
    /// built with [`Handoff::new`] that has not been written and opened).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the checked absolute path of the entry named `id`. Re-checks the
    /// path components with no-follow metadata at call time to narrow (though,
    /// as documented on the type, never eliminate) the exchange window.
    pub fn entry(&self, id: &str) -> Result<PathBuf, FolderError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| FolderError::UnknownEntry { id: id.to_owned() })?;
        self.checked_entry_path(entry)
    }

    fn checked_entry_path(&self, entry: &FolderEntry) -> Result<PathBuf, FolderError> {
        if let Err(reason) = check_relative_path(&entry.path) {
            return Err(FolderError::InvalidEntryPath {
                path: entry.path.clone(),
                reason,
            });
        }
        if self.root.as_os_str().is_empty() {
            return Err(FolderError::NotOpened);
        }
        check_root(&self.root)?;
        check_entry_links(&self.root, entry)?;
        Ok(self.root.join(&entry.path))
    }

    /// Writes `restore.json` into `folder` for whoever prepares the handoff.
    /// Validates document-only rules first and refuses to write through a
    /// symlink at `restore.json`.
    pub fn write(&self, folder: impl AsRef<Path>) -> Result<(), FolderError> {
        let folder = folder.as_ref();
        fs::create_dir_all(folder).map_err(|error| FolderError::Io {
            path: folder.to_path_buf(),
            message: error.to_string(),
        })?;
        check_root(&folder.components().collect::<PathBuf>())?;
        self.write_document(&folder.join(DOCUMENT_NAME), self)
    }

    fn write_document(&self, path: &Path, document: &impl Serialize) -> Result<(), FolderError> {
        if self.format != FORMAT {
            return Err(FolderError::WrongFormat {
                found: Some(self.format.clone()),
            });
        }
        validate_document_fields(&self.entries, self.run.as_deref())?;
        let bytes =
            serde_json::to_vec(document).map_err(|error| FolderError::MalformedDocument {
                message: format!("could not encode {}: {error}", path.display()),
            })?;
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(FolderError::DocumentTooLarge {
                bytes: bytes.len() as u64,
            });
        }
        write_file_no_link(path, &bytes)
    }

    /// SHA-256 hex of the exact `restore.json` bytes read by [`Handoff::open`].
    /// Section 5's `step.document_sha256` is compared against this value (or
    /// against hashing the file bytes directly). For a handoff not opened from
    /// disk, returns the hash of the JSON [`Handoff::write`] would emit.
    pub fn document_sha256(&self) -> Result<String, FolderError> {
        if !self.document_sha256.is_empty() {
            return Ok(self.document_sha256.clone());
        }
        let bytes = serde_json::to_vec(self).map_err(|error| FolderError::MalformedDocument {
            message: format!("could not encode restore.json: {error}"),
        })?;
        Ok(sha256_hex(&bytes))
    }

    /// Checks `entries[].digest` for every entry that has a `digest`.
    ///
    /// For each entry folder, every regular file is hashed with SHA-256. Files
    /// become lines `<sha256 of file>  <path>\n` with two spaces, where `path` is
    /// UTF-8 relative to the entry with `/` separators and no leading `./`. Lines
    /// are sorted by `path` as bytes and the entry digest is the SHA-256 of all
    /// lines concatenated, in lowercase hex. A missing digest is skipped.
    ///
    /// Call this before using the entry's data whenever digests must be proved;
    /// [`Handoff::open`] alone proves only the document and path/link rules. A
    /// file name with a line break or non-UTF-8 name, or a link/reparse point or
    /// non-regular file inside an entry being hashed, is refused rather than
    /// hashed or followed.
    pub fn verify(&self) -> Result<(), FolderError> {
        self.verify_with(|_| ())
    }

    /// [`Self::verify`], which calls `read` with the bytes read so far, over all
    /// entries, after each part of a file. A command writes its progress lines
    /// from it, at most one a second: hashing a large database from a slow disk
    /// takes longer than a command may be quiet.
    pub fn verify_with(&self, mut read: impl FnMut(u64)) -> Result<(), FolderError> {
        let mut bytes = 0;
        for entry in &self.entries {
            let Some(expected) = &entry.digest else {
                continue;
            };
            if !is_lower_hex_64(expected) {
                return Err(FolderError::InvalidDigest {
                    id: entry.id.clone(),
                });
            }
            let start = self.checked_entry_path(entry)?;
            let actual = entry_digest(&start, &entry.id, &mut |more| {
                bytes += more;
                read(bytes);
            })?;
            if &actual != expected {
                return Err(FolderError::DigestMismatch {
                    id: entry.id.clone(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }
        Ok(())
    }

    /// Whether this folder comes from the computer that the confirmed plan names
    /// (section 6). Every phase that is given both calls this before it uses the
    /// folder: check, replace, undo and the first start. A folder of another
    /// backup is refused as `folder_unreadable`.
    ///
    /// With `this_computer: true` only that word is compared: the folder names this
    /// computer, and the plan has a `lost` only if the account has a second entry
    /// for it.
    pub fn check_source(&self, plan: &Plan) -> Result<(), FolderError> {
        let from = |id: Option<&String>| id.filter(|id| !id.is_empty()).cloned();
        let folder = from(self.computer.as_ref().and_then(|c| c.machine_id.as_ref()));
        let confirmed = from(plan.lost.as_ref().map(|lost| &lost.machine_id));
        if self.this_computer == plan.this_computer && (self.this_computer || folder == confirmed) {
            return Ok(());
        }
        Err(FolderError::MalformedDocument {
            message: format!(
                "it is from another computer than the plan says \
                 (this_computer {}/{}, machine_id {folder:?}/{confirmed:?})",
                self.this_computer, plan.this_computer,
            ),
        })
    }

    /// Convenience builder-style setter for `restore_run` on a maker's handoff.
    pub fn with_restore_run(mut self, restore_run: impl Into<String>) -> Self {
        self.restore_run = Some(restore_run.into());
        self
    }

    pub fn with_run(mut self, run: impl Into<String>) -> Self {
        self.run = Some(run.into());
        self
    }

    pub fn with_undo(mut self, undo: impl Into<String>) -> Self {
        self.undo = Some(undo.into());
        self
    }

    pub fn with_computer(mut self, computer: Computer) -> Self {
        self.computer = Some(computer);
        self
    }
}

fn parse_handoff_value(value: Value, own_module: Option<&str>) -> Result<Handoff, FolderError> {
    let map = value
        .as_object()
        .ok_or_else(|| FolderError::MalformedDocument {
            message: "restore.json root is not a JSON object".to_owned(),
        })?;

    match map.get("format") {
        Some(Value::String(text)) if text == FORMAT => {}
        Some(Value::String(other)) => {
            return Err(FolderError::WrongFormat {
                found: Some(other.clone()),
            })
        }
        Some(other) => {
            return Err(FolderError::WrongFormat {
                found: Some(other.to_string()),
            })
        }
        None => return Err(FolderError::WrongFormat { found: None }),
    }

    let module = match map.get("module") {
        Some(Value::String(module)) => module.clone(),
        Some(_) => {
            return Err(FolderError::MalformedDocument {
                message: "module must be a string".to_owned(),
            })
        }
        None => return Err(FolderError::MissingModule),
    };
    if let Some(own) = own_module {
        if module != own {
            return Err(FolderError::OtherModule {
                expected: own.to_owned(),
                found: module,
            });
        }
    }

    match map.get("entries") {
        None => return Err(FolderError::MissingEntries),
        Some(Value::Array(items)) => {
            if items.len() > MAX_ENTRIES {
                return Err(FolderError::TooManyEntries { count: items.len() });
            }
        }
        Some(_) => {
            return Err(FolderError::MalformedDocument {
                message: "entries must be an array".to_owned(),
            })
        }
    }

    let wire: HandoffWire =
        serde_json::from_value(value).map_err(|error| FolderError::MalformedDocument {
            message: format!("restore.json member has the wrong type: {error}"),
        })?;
    validate_document_fields(&wire.entries, wire.run.as_deref())?;

    Ok(Handoff {
        format: wire.format,
        module: wire.module,
        run: wire.run,
        restore_run: wire.restore_run,
        undo: wire.undo,
        computer: wire.computer,
        made_at_ms: wire.made_at_ms,
        this_computer: wire.this_computer,
        entries: wire.entries,
        extra: wire.extra,
        root: PathBuf::new(),
        document_sha256: String::new(),
    })
}

fn validate_document_fields(entries: &[FolderEntry], run: Option<&str>) -> Result<(), FolderError> {
    if entries.len() > MAX_ENTRIES {
        return Err(FolderError::TooManyEntries {
            count: entries.len(),
        });
    }
    if let Some(run) = run {
        if !valid_run_text(run) {
            return Err(FolderError::InvalidRun {
                value: run.to_owned(),
            });
        }
    }

    let mut ids = HashSet::with_capacity(entries.len());
    let mut paths = HashSet::with_capacity(entries.len());
    for entry in entries {
        if !ids.insert(entry.id.as_str()) {
            return Err(FolderError::DuplicateEntryId {
                id: entry.id.clone(),
            });
        }
        if let Err(reason) = check_relative_path(&entry.path) {
            return Err(FolderError::InvalidEntryPath {
                path: entry.path.clone(),
                reason,
            });
        }
        if let Some(to) = &entry.to {
            check_relative_path(to).map_err(|reason| FolderError::InvalidEntryPath {
                path: to.clone(),
                reason,
            })?;
        }
        // A case-insensitive filesystem can alias these names even when the
        // backup came from one that treats them as distinct.
        if !paths.insert(entry.path.to_ascii_lowercase()) {
            return Err(FolderError::DuplicateEntryPath {
                path: entry.path.clone(),
            });
        }

        if let Some(digest) = &entry.digest {
            if !is_lower_hex_64(digest) {
                return Err(FolderError::InvalidDigest {
                    id: entry.id.clone(),
                });
            }
        }
    }
    for entry in entries {
        let path = entry.path.to_ascii_lowercase();
        if path
            .match_indices('/')
            .any(|(i, _)| paths.contains(&path[..i]))
        {
            return Err(FolderError::DuplicateEntryPath {
                path: entry.path.clone(),
            });
        }
    }
    Ok(())
}

fn valid_run_text(run: &str) -> bool {
    !run.is_empty()
        && run.len() <= 64
        && run.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_uppercase()
                || b.is_ascii_digit()
                || b == b'-'
                || b == b'_'
        })
}

fn check_entry_links(root: &Path, entry: &FolderEntry) -> Result<(), FolderError> {
    let parts: Vec<&str> = entry.path.split('/').collect();
    let mut current = root.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_link_or_reparse(&meta) {
                    if index + 1 == parts.len() {
                        return Err(FolderError::EntryLink {
                            id: entry.id.clone(),
                            path: current,
                        });
                    }
                    return Err(FolderError::LinkInPath { path: current });
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                // No component below a missing path exists right now, so there
                // is no link below it to traverse. `open` can therefore also
                // read a document before its entry folders are materialized.
                return Ok(());
            }
            Err(error) => {
                return Err(FolderError::Io {
                    path: current,
                    message: error.to_string(),
                });
            }
        }
    }
    Ok(())
}

fn check_root(root: &Path) -> Result<(), FolderError> {
    let meta = fs::symlink_metadata(root).map_err(|error| FolderError::Io {
        path: root.to_path_buf(),
        message: error.to_string(),
    })?;
    if is_link_or_reparse(&meta) {
        return Err(FolderError::LinkInPath {
            path: root.to_path_buf(),
        });
    }
    if !meta.is_dir() {
        return Err(FolderError::NotAFolder {
            path: root.to_path_buf(),
        });
    }
    Ok(())
}

#[cfg(windows)]
fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT; covers junctions, mount points and symlinks.
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn read_bounded_no_link(path: &Path) -> Result<Option<Vec<u8>>, FolderError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) {
                return Err(FolderError::LinkInPath {
                    path: path.to_path_buf(),
                });
            }
            if !meta.is_file() {
                return Err(FolderError::DocumentUnreadable {
                    path: path.to_path_buf(),
                    message: "not a regular file".to_owned(),
                });
            }
            if meta.len() > MAX_DOCUMENT_BYTES as u64 {
                return Err(FolderError::DocumentTooLarge { bytes: meta.len() });
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(FolderError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            })
        }
    }

    let file = File::open(path).map_err(|error| FolderError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut bytes = Vec::new();
    file.take((MAX_DOCUMENT_BYTES as u64) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| FolderError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(FolderError::DocumentTooLarge {
            bytes: bytes.len() as u64,
        });
    }
    Ok(Some(bytes))
}

fn write_file_no_link(path: &Path, bytes: &[u8]) -> Result<(), FolderError> {
    let io_error = |error: io::Error| FolderError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    };
    match fs::symlink_metadata(path) {
        Ok(meta) if is_link_or_reparse(&meta) => {
            return Err(FolderError::LinkInPath {
                path: path.to_path_buf(),
            });
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }

    // A sibling can be renamed over the destination without exposing partial
    // JSON to pollers. Each writer gets a new name even after a crash.
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::Builder::new()
        .prefix(".restore-")
        .tempfile_in(parent)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.as_file().sync_all().map_err(io_error)?;
    let staged = file.into_temp_path();
    // On Windows a reader can still have the destination open. The ordinary
    // rename cannot replace that file, even when the reader allows delete sharing.
    subc_os::durable_replace(&staged, path).map_err(|error| FolderError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    Ok(())
}

fn entry_digest(
    start: &Path,
    entry_id: &str,
    more: &mut dyn FnMut(u64),
) -> Result<String, FolderError> {
    let start_meta = fs::symlink_metadata(start).map_err(|error| FolderError::Io {
        path: start.to_path_buf(),
        message: error.to_string(),
    })?;
    if is_link_or_reparse(&start_meta) {
        return Err(FolderError::EntryLink {
            id: entry_id.to_owned(),
            path: start.to_path_buf(),
        });
    }
    if !start_meta.is_dir() {
        return Err(FolderError::Io {
            path: start.to_path_buf(),
            message: "entry path is not a folder".to_owned(),
        });
    }

    let mut files: Vec<(String, String)> = Vec::new();
    let mut stack = vec![(start.to_path_buf(), String::new())];
    while let Some((dir_abs, dir_rel)) = stack.pop() {
        let read_dir = fs::read_dir(&dir_abs).map_err(|error| FolderError::Io {
            path: dir_abs.clone(),
            message: error.to_string(),
        })?;
        for item in read_dir {
            let item = item.map_err(|error| FolderError::Io {
                path: dir_abs.clone(),
                message: error.to_string(),
            })?;
            let child_abs = item.path();
            let meta = fs::symlink_metadata(&child_abs).map_err(|error| FolderError::Io {
                path: child_abs.clone(),
                message: error.to_string(),
            })?;
            if is_link_or_reparse(&meta) {
                return Err(FolderError::LinkInsideEntry {
                    id: entry_id.to_owned(),
                    path: child_abs,
                });
            }
            let raw_name = item.file_name();
            let name = raw_name
                .to_str()
                .ok_or_else(|| FolderError::InvalidFileName {
                    id: entry_id.to_owned(),
                    path: child_abs.clone(),
                    reason: "file name is not UTF-8",
                })?;
            if name
                .chars()
                .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            {
                return Err(FolderError::InvalidFileName {
                    id: entry_id.to_owned(),
                    path: child_abs,
                    reason: "file name has a line break",
                });
            }
            let rel = if dir_rel.is_empty() {
                name.to_owned()
            } else {
                format!("{dir_rel}/{name}")
            };
            if meta.is_dir() {
                stack.push((child_abs, rel));
            } else if meta.is_file() {
                let file_hash = hash_file(&child_abs, more)?;
                files.push((rel, file_hash));
            } else {
                return Err(FolderError::UnsupportedFile {
                    id: entry_id.to_owned(),
                    path: child_abs,
                });
            }
        }
    }

    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut hasher = Sha256::new();
    for (rel, file_hash) in files {
        hasher.update(file_hash.as_bytes());
        hasher.update(b"  ");
        hasher.update(rel.as_bytes());
        hasher.update(b"\n");
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hash_file(path: &Path, more: &mut dyn FnMut(u64)) -> Result<String, FolderError> {
    let mut file = File::open(path).map_err(|error| FolderError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| FolderError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        more(read as u64);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// The module's view of `restored.json` placed in its data folder by `ck` for
/// `copy` or when a command finishes at first start.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Restored {
    #[serde(flatten)]
    pub handoff: Handoff,
    pub restored_at_ms: u64,
    #[serde(skip)]
    path: PathBuf,
}

impl Restored {
    /// Publishes `restored.json` in an existing data folder before first start.
    pub fn write(
        data_folder: impl AsRef<Path>,
        handoff: &Handoff,
        restored_at_ms: u64,
    ) -> Result<(), FolderError> {
        #[derive(Serialize)]
        struct Document<'a> {
            #[serde(flatten)]
            handoff: &'a Handoff,
            restored_at_ms: u64,
        }

        handoff.write_document(
            &data_folder.as_ref().join(RESTORED_NAME),
            &Document {
                handoff,
                restored_at_ms,
            },
        )
    }

    /// Reads `data_folder/restored.json`. `Ok(None)` means there is no pending
    /// first-start handoff in this data folder. Entry paths on disk are not
    /// checked here because they belong to the handoff folder, not the data
    /// folder.
    pub fn take(data_folder: impl AsRef<Path>) -> Result<Option<Self>, FolderError> {
        let path = data_folder.as_ref().join(RESTORED_NAME);
        let Some(bytes) = read_bounded_no_link(&path)? else {
            return Ok(None);
        };
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|error| FolderError::MalformedDocument {
                message: format!("restored.json is not valid JSON: {error}"),
            })?;
        let mut map = value
            .as_object()
            .cloned()
            .ok_or_else(|| FolderError::MalformedDocument {
                message: "restored.json root is not a JSON object".to_owned(),
            })?;
        let restored_at_ms = map
            .get("restored_at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| FolderError::MalformedDocument {
                message: "restored_at_ms is missing or is not a non-negative integer".to_owned(),
            })?;
        map.remove("restored_at_ms");
        let mut handoff = parse_handoff_value(Value::Object(map), None)?;
        handoff.document_sha256 = sha256_hex(&bytes);
        Ok(Some(Self {
            handoff,
            restored_at_ms,
            path,
        }))
    }

    /// Ending 1: the module took the data over. Deletes `restored.json`, which
    /// is how `ck` knows. Idempotent if the file is already gone.
    pub fn done(&self) -> Result<(), FolderError> {
        remove_if_there(&self.path)
    }

    /// Ending 2: the module cannot use the data. Leaves `restored.json` in
    /// place and writes `restored-refused.json` with `{"code": ...}` beside it,
    /// so `ck` puts the old state back.
    pub fn refuse(&self, code: &str) -> Result<(), FolderError> {
        self.refuse_with(&Refusal::new(code))
    }

    /// [`Self::refuse`] with more than the code, so that `ck` can tell the
    /// person why the module kept its old data.
    pub fn refuse_with(&self, refusal: &Refusal) -> Result<(), FolderError> {
        write_refusal(&self.sibling(REFUSED_NAME), refusal)
    }

    /// [`Self::refuse`] for a `restored.json` that [`Self::take`] can't read: a
    /// newer format, another module's document, broken JSON.
    pub fn refuse_in(data_folder: impl AsRef<Path>, code: &str) -> Result<(), FolderError> {
        write_refusal(
            &data_folder.as_ref().join(REFUSED_NAME),
            &Refusal::new(code),
        )
    }

    /// The code of an earlier start that refused this data. Ask this right after
    /// [`Self::take`]: with a code, the module opens nothing and doesn't try
    /// again, because `ck` is already putting the old state back.
    ///
    /// A refusal file that can't be read is an error, never "not refused".
    pub fn already_refused(&self) -> Result<Option<String>, FolderError> {
        Ok(read_refusal(&self.sibling(REFUSED_NAME))?.map(|refusal| refusal.code))
    }

    /// The whole refusal in a module's data folder, for `ck`.
    pub fn refusal(data_folder: impl AsRef<Path>) -> Result<Option<Refusal>, FolderError> {
        read_refusal(&data_folder.as_ref().join(REFUSED_NAME))
    }

    /// Writes `restored-progress.json` with `{"progress": ...}` to reset `ck`'s
    /// five-minute timer while the module needs longer to take the data over.
    pub fn write_progress(
        &self,
        done: u64,
        total: impl Into<Option<u64>>,
        what: impl Into<What>,
    ) -> Result<(), FolderError> {
        self.write_progress_status(&ProgressStatus::new(done, total, what))
    }

    pub fn write_progress_status(&self, progress: &ProgressStatus) -> Result<(), FolderError> {
        let bytes = progress_json_bytes(progress).map_err(|error: AnswerError| {
            FolderError::InvalidProgress {
                message: error.to_string(),
            }
        })?;
        write_file_no_link(&self.sibling(PROGRESS_NAME), &bytes)
    }

    /// Reads the current first-start state for `ck`.
    pub fn status(data_folder: impl AsRef<Path>) -> Result<RestoredStatus, FolderError> {
        RestoredStatus::read(data_folder)
    }

    fn sibling(&self, name: &str) -> PathBuf {
        self.path.with_file_name(name)
    }
}

/// `undone.json`: `ck` put the old data of a `copy` module back after the module
/// had run on the restored data. The next start moves everything that was due
/// between the two times to its next regular time and then calls [`Self::done`].
///
/// A module that doesn't know the file leaves it, and `ck` waits for nobody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Undone {
    pub v: u64,
    pub restore_run: String,
    pub restored_at_ms: u64,
    pub undone_at_ms: u64,
    #[serde(skip)]
    path: PathBuf,
}

impl Undone {
    /// Publishes `undone.json` in an existing data folder before the module starts.
    pub fn write(
        data_folder: impl AsRef<Path>,
        restore_run: impl Into<String>,
        restored_at_ms: u64,
        undone_at_ms: u64,
    ) -> Result<(), FolderError> {
        let path = data_folder.as_ref().join(UNDONE_NAME);
        let undone = Self {
            v: 1,
            restore_run: restore_run.into(),
            restored_at_ms,
            undone_at_ms,
            path: path.clone(),
        };
        let bytes =
            serde_json::to_vec(&undone).map_err(|error| FolderError::MalformedDocument {
                message: format!("could not encode undone.json: {error}"),
            })?;
        write_file_no_link(&path, &bytes)
    }

    /// Reads `data_folder/undone.json`. `Ok(None)` means that no undo waits here.
    /// A file that can't be read is an error: the module then still moves
    /// everything that is due now, because work may have been done already.
    pub fn take(data_folder: impl AsRef<Path>) -> Result<Option<Self>, FolderError> {
        #[derive(Deserialize)]
        struct Document {
            v: u64,
            restore_run: String,
            restored_at_ms: u64,
            undone_at_ms: u64,
        }

        let path = data_folder.as_ref().join(UNDONE_NAME);
        let Some(bytes) = read_bounded_no_link(&path)? else {
            return Ok(None);
        };
        let malformed = |message: String| FolderError::MalformedDocument { message };
        let read: Document = serde_json::from_slice(&bytes)
            .map_err(|error| malformed(format!("undone.json is not valid: {error}")))?;
        if read.v != 1 {
            return Err(malformed(format!("undone.json has version {}", read.v)));
        }
        Ok(Some(Self {
            v: read.v,
            restore_run: read.restore_run,
            restored_at_ms: read.restored_at_ms,
            undone_at_ms: read.undone_at_ms,
            path,
        }))
    }

    /// The due times are moved. Deletes the file; it's no error if it's already gone.
    pub fn done(&self) -> Result<(), FolderError> {
        remove_if_there(&self.path)
    }
}

fn remove_if_there(path: &Path) -> Result<(), FolderError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(FolderError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        }),
        _ => Ok(()),
    }
}

/// What `restored-refused.json` holds. Only the code is always there: `values`
/// and `causes` mean the same as in the answer of a command that refuses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Refusal {
    pub code: String,
    #[serde(
        default,
        deserialize_with = "values_or_none",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub values: BTreeMap<String, Value>,
    /// Rows of `cortexkit.causes/v1`, as they were written. A reader that can't
    /// use them still has the code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<Value>,
}

/// Values in a shape that this version doesn't know must not hide the code.
fn values_or_none<'de, D>(deserializer: D) -> Result<BTreeMap<String, Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match Value::deserialize(deserializer)? {
        Value::Object(values) => values.into_iter().collect(),
        _ => BTreeMap::new(),
    })
}

impl Refusal {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            values: BTreeMap::new(),
            causes: None,
        }
    }

    /// Such as `needs_bytes` and `free_bytes` with `no_room`.
    pub fn with_value(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.values.insert(name.into(), value.into());
        self
    }

    /// A refusal with a code of the module's own needs this, because only the
    /// module's list says what the code means.
    pub fn with_causes(mut self, causes: &Causes) -> Self {
        self.causes = Some(serde_json::to_value(causes).expect("causes are plain data"));
        self
    }
}

fn write_refusal(path: &Path, refusal: &Refusal) -> Result<(), FolderError> {
    if !valid_code(&refusal.code) {
        return Err(FolderError::InvalidRefusalCode {
            code: refusal.code.clone(),
        });
    }
    let bytes = serde_json::to_vec(refusal).map_err(|error| FolderError::MalformedDocument {
        message: format!("could not encode restored-refused.json: {error}"),
    })?;
    write_file_no_link(path, &bytes)
}

fn read_refusal(path: &Path) -> Result<Option<Refusal>, FolderError> {
    let Some(bytes) = read_bounded_no_link(path)? else {
        return Ok(None);
    };
    let refusal: Refusal =
        serde_json::from_slice(&bytes).map_err(|error| FolderError::MalformedDocument {
            message: format!("restored-refused.json is not valid: {error}"),
        })?;
    if !valid_code(&refusal.code) {
        return Err(FolderError::InvalidRefusalCode { code: refusal.code });
    }
    Ok(Some(refusal))
}

/// What [`Restored::status`] reports to `ck` about a module's first start.
#[derive(Debug, Clone, PartialEq)]
pub enum RestoredStatus {
    /// `restored.json` is gone: the module took its data over (or no handoff is pending).
    TakenOver,
    /// `restored.json` is still there and no refusal has been written, with the
    /// last progress written to `restored-progress.json` if any was readable.
    Pending { progress: Option<ProgressStatus> },
    /// `restored-refused.json` is present; `ck` puts the old state back.
    /// Checked first because `restored.json` also remains on a refusal.
    /// [`Restored::refusal`] has the values and causes, too.
    Refused { code: String },
}

impl RestoredStatus {
    pub fn read(data_folder: impl AsRef<Path>) -> Result<Self, FolderError> {
        let folder = data_folder.as_ref();
        if let Some(refusal) = read_refusal(&folder.join(REFUSED_NAME))? {
            return Ok(Self::Refused { code: refusal.code });
        }

        let restored_path = folder.join(RESTORED_NAME);
        match fs::symlink_metadata(&restored_path) {
            Ok(meta) => {
                if is_link_or_reparse(&meta) {
                    return Err(FolderError::LinkInPath {
                        path: restored_path.clone(),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::TakenOver),
            Err(error) => {
                return Err(FolderError::Io {
                    path: restored_path,
                    message: error.to_string(),
                })
            }
        }

        // Progress is advisory; malformed data from an older writer does not
        // invalidate the pending restore or reset its timer.
        let progress = read_bounded_no_link(&folder.join(PROGRESS_NAME))?
            .and_then(|bytes| serde_json::from_slice::<ProgressLine>(&bytes).ok())
            .map(|line| line.progress)
            .filter(|p| !p.what.as_str().is_empty());

        Ok(Self::Pending { progress })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderError {
    WrongFormat {
        found: Option<String>,
    },
    OtherModule {
        expected: String,
        found: String,
    },
    MissingModule,
    MissingEntries,
    MalformedDocument {
        message: String,
    },
    TooManyEntries {
        count: usize,
    },
    DuplicateEntryId {
        id: String,
    },
    DuplicateEntryPath {
        path: String,
    },
    InvalidEntryPath {
        path: String,
        reason: &'static str,
    },
    EntryLink {
        id: String,
        path: PathBuf,
    },
    LinkInPath {
        path: PathBuf,
    },
    DocumentTooLarge {
        bytes: u64,
    },
    InvalidRun {
        value: String,
    },
    InvalidDigest {
        id: String,
    },
    DigestMismatch {
        id: String,
        expected: String,
        actual: String,
    },
    InvalidFileName {
        id: String,
        path: PathBuf,
        reason: &'static str,
    },
    LinkInsideEntry {
        id: String,
        path: PathBuf,
    },
    UnsupportedFile {
        id: String,
        path: PathBuf,
    },
    UnknownEntry {
        id: String,
    },
    NotOpened,
    NotAFolder {
        path: PathBuf,
    },
    DocumentUnreadable {
        path: PathBuf,
        message: String,
    },
    InvalidRefusalCode {
        code: String,
    },
    InvalidProgress {
        message: String,
    },
    Io {
        path: PathBuf,
        message: String,
    },
}

impl FolderError {
    /// Shared refusal code for section 2 refusals: `other_module` when the
    /// document belongs to another module, `folder_unreadable` for every other
    /// section 2 folder refusal. `update_required` is never produced here: the
    /// module decides that itself from its own database `formats`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::OtherModule { .. } => codes::OTHER_MODULE,
            _ => codes::FOLDER_UNREADABLE,
        }
    }

    /// Stable snake_case identifier of the variant for vectors and tests.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::WrongFormat { .. } => "wrong_format",
            Self::OtherModule { .. } => "other_module",
            Self::MissingModule => "missing_module",
            Self::MissingEntries => "missing_entries",
            Self::MalformedDocument { .. } => "malformed_document",
            Self::TooManyEntries { .. } => "too_many_entries",
            Self::DuplicateEntryId { .. } => "duplicate_entry_id",
            Self::DuplicateEntryPath { .. } => "duplicate_entry_path",
            Self::InvalidEntryPath { .. } => "invalid_entry_path",
            Self::EntryLink { .. } => "entry_link",
            Self::LinkInPath { .. } => "link_in_path",
            Self::DocumentTooLarge { .. } => "document_too_large",
            Self::InvalidRun { .. } => "invalid_run",
            Self::InvalidDigest { .. } => "invalid_digest",
            Self::DigestMismatch { .. } => "digest_mismatch",
            Self::InvalidFileName { .. } => "invalid_file_name",
            Self::LinkInsideEntry { .. } => "link_inside_entry",
            Self::UnsupportedFile { .. } => "unsupported_file",
            Self::UnknownEntry { .. } => "unknown_entry",
            Self::NotOpened => "not_opened",
            Self::NotAFolder { .. } => "not_a_folder",
            Self::DocumentUnreadable { .. } => "document_unreadable",
            Self::InvalidRefusalCode { .. } => "invalid_refusal_code",
            Self::InvalidProgress { .. } => "invalid_progress",
            Self::Io { .. } => "io",
        }
    }
}

impl fmt::Display for FolderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongFormat { found } => write!(f, "unsupported format {found:?}"),
            Self::OtherModule { expected, found } => {
                write!(f, "document is for module {found:?}, not {expected:?}")
            }
            Self::MissingModule => f.write_str("restore.json has no module member"),
            Self::MissingEntries => f.write_str("restore.json has no entries member"),
            Self::MalformedDocument { message } => {
                write!(f, "restore.json is malformed: {message}")
            }
            Self::TooManyEntries { count } => {
                write!(f, "{count} entries, at most {MAX_ENTRIES} allowed")
            }
            Self::DuplicateEntryId { id } => write!(f, "entry id {id:?} stands twice"),
            Self::DuplicateEntryPath { path } => {
                write!(
                    f,
                    "entry path {path:?} stands twice or inside another entry"
                )
            }
            Self::InvalidEntryPath { path, reason } => {
                write!(f, "entry path {path:?} is invalid: {reason}")
            }
            Self::EntryLink { id, path } => {
                write!(f, "entry {id:?} is itself a link at {}", path.display())
            }
            Self::LinkInPath { path } => {
                write!(
                    f,
                    "path component {} is a link or reparse point",
                    path.display()
                )
            }
            Self::DocumentTooLarge { bytes } => write!(
                f,
                "document is {bytes} bytes, over {MAX_DOCUMENT_BYTES} bytes"
            ),
            Self::InvalidRun { value } => write!(f, "run id {value:?} has an invalid form"),
            Self::InvalidDigest { id } => write!(f, "entry {id:?} digest is not 64 lowercase hex"),
            Self::DigestMismatch { id, .. } => {
                write!(f, "entry {id:?} content differs from its digest")
            }
            Self::InvalidFileName { path, reason, .. } => {
                write!(f, "file {} refused: {reason}", path.display())
            }
            Self::LinkInsideEntry { path, .. } => write!(
                f,
                "{} inside an entry is a link or reparse point",
                path.display()
            ),
            Self::UnsupportedFile { path, .. } => write!(
                f,
                "{} inside an entry is neither a regular file nor a folder",
                path.display()
            ),
            Self::UnknownEntry { id } => write!(f, "handoff has no entry with id {id:?}"),
            Self::NotOpened => f.write_str("handoff is not open from a folder on disk"),
            Self::NotAFolder { path } => write!(f, "{} is not a folder", path.display()),
            Self::DocumentUnreadable { path, message } => {
                write!(f, "cannot read {}: {message}", path.display())
            }
            Self::InvalidRefusalCode { code } => write!(f, "invalid refusal code {code:?}"),
            Self::InvalidProgress { message } => write!(f, "invalid progress: {message}"),
            Self::Io { path, message } => write!(f, "I/O error on {}: {message}", path.display()),
        }
    }
}

impl std::error::Error for FolderError {}

/// Computes the SHA-256 hex of a `restore.json` file's exact bytes as written,
/// for comparing against `step.document_sha256` before trusting entries.
pub fn restore_json_sha256(folder: impl AsRef<Path>) -> Result<String, FolderError> {
    let path = folder.as_ref().join(DOCUMENT_NAME);
    let bytes = read_bounded_no_link(&path)?.ok_or_else(|| FolderError::DocumentUnreadable {
        path: path.clone(),
        message: "restore.json does not exist".to_owned(),
    })?;
    Ok(sha256_hex(&bytes))
}
