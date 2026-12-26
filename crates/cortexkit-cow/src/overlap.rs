//! Keeps a workspace apart from its source.
//!
//! Every backend clears the destination before it fills it. When the two
//! directories are the same one, or one lies inside the other, clearing removes
//! the caller's own files, or the copy reads what it is writing.

#![forbid(unsafe_code)]

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::{IsoError, IsoResult};

/// The absolute path of a workspace at `merged`. Refuses a destination that is
/// `lower`, lies inside it, or contains it.
///
/// `lower` must be resolved already. Backends call this before they create or
/// remove anything, so a refusal leaves the disk as it was. They must clear and
/// fill the returned path, not `merged`: Windows drops a `..` together with the
/// name before it and only then follows links, so `link\..\project` is not
/// where the link's parent folder would lead. In the returned path that has
/// happened, and what was checked is what will be cleared.
pub fn separate_destination(lower: &Path, merged: &Path) -> IsoResult<PathBuf> {
    let unresolved = |err: io::Error| {
        IsoError::other(format!(
            "unable to compare {} with its source {}: {err}",
            merged.display(),
            lower.display()
        ))
    };
    let absolute = std::path::absolute(merged).map_err(unresolved)?;
    let destination = resolve(&absolute).map_err(unresolved)?;
    for path in [&destination.place, &destination.target] {
        if contains(lower, path).map_err(unresolved)?
            || contains(path, lower).map_err(unresolved)?
            || shares_files(lower, path).map_err(unresolved)?
        {
            return Err(IsoError::other(format!(
                "refusing to create a workspace at {}: it overlaps its source {}",
                merged.display(),
                lower.display()
            )));
        }
    }
    Ok(absolute)
}

/// Whether both paths name the same entry of the same directory. A link counts
/// as itself, not as the directory it leads to.
pub fn same_place(a: &Path, b: &Path) -> io::Result<bool> {
    // Settles most cases without touching the disk, which may be one that no
    // longer answers.
    let name = |path: &Path| Some(path.file_name()?.to_string_lossy().to_lowercase());
    if name(a) != name(b) {
        return Ok(false);
    }
    let (a, b) = (resolve(a)?.place, resolve(b)?.place);
    let is_link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    Ok(a == b || (!is_link(&a) && !is_link(&b) && same_directory(&a, &b)?))
}

/// Whether clearing `merged` would delete the existing directory `inner`.
pub fn holds(merged: &Path, inner: &Path) -> io::Result<bool> {
    contains(&resolve(merged)?.place, &fs::canonicalize(inner)?)
}

struct Destination {
    /// The directory entry itself, with links resolved in its parents only.
    place: PathBuf,
    /// Where that entry leads if it is a link. Some tools that clear the
    /// destination follow it, others remove the link.
    target: PathBuf,
}

/// Resolve links in every part of an absolute `path` that exists. What doesn't exist yet
/// is appended as it is written, because it will be created as real directories.
fn resolve(path: &Path) -> io::Result<Destination> {
    let mut place = PathBuf::new();
    let mut target = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) => target.push(component),
            Component::CurDir => {}
            Component::ParentDir => {
                target.pop();
                place.clone_from(&target);
            }
            Component::RootDir | Component::Normal(_) => {
                target.push(component);
                place.clone_from(&target);
                match fs::canonicalize(&target) {
                    Ok(real) => target = real,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
    }
    Ok(Destination { place, target })
}

/// Whether `inner` is `outer` or lies anywhere below it.
fn contains(outer: &Path, inner: &Path) -> io::Result<bool> {
    for directory in inner.ancestors() {
        if same_directory(outer, directory)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a bind mount shows files of one directory in the other. Comparing the
/// directories above them can't tell: a folder of the source that is mounted
/// elsewhere has other parents there.
#[cfg(target_os = "linux")]
fn shares_files(lower: &Path, path: &Path) -> io::Result<bool> {
    let answer = fs::read("/proc/self/mountinfo")
        .and_then(|table| crate::mounts::share_files(&table, lower, path));
    match (answer, fs::symlink_metadata(path)) {
        // Nothing is there that clearing the destination could delete.
        (Err(_), Err(err)) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        (answer, _) => answer,
    }
}

#[cfg(not(target_os = "linux"))]
fn shares_files(_lower: &Path, _path: &Path) -> io::Result<bool> {
    Ok(false)
}

/// The file system knows its directories by number, so this also recognizes
/// one directory under names that differ in case or are mounted twice.
#[cfg(unix)]
fn same_directory(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let identity = |path: &Path| match fs::metadata(path) {
        Ok(meta) => Ok(Some((meta.dev(), meta.ino()))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    };
    if a == b {
        return Ok(true);
    }
    let a = identity(a)?;
    Ok(a.is_some() && a == identity(b)?)
}

/// Resolved names are compared without case, as Windows compares them.
#[cfg(not(unix))]
fn same_directory(a: &Path, b: &Path) -> io::Result<bool> {
    let name = |path: &Path| path.to_string_lossy().to_lowercase();
    Ok(name(a) == name(b))
}
