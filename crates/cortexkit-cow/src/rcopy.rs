//! Cross-platform fallback isolation: git worktree, or plain recursive copy.
//!
//! When `lower` is a git working tree, [`start`](IsolationBackend::start)
//! materializes `merged` via `git worktree add --detach <merged> HEAD`.
//! Stop tears it down with `git worktree remove --force`. This lets git
//! itself manage refs/index/HEAD inside `merged`, keeping
//! [`diff`](IsolationBackend::diff) on the `git diff` path.
//!
//! Otherwise we do a vanilla recursive copy, preserving file modes and
//! mtimes so that build tools see unchanged files as unchanged. There is no
//! file-system magic; the caller pays full filesystem-copy cost up front
//! and an `rm -rf` on teardown.

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use crate::{
    diff::PATCH_FORMAT, reservation::Reservation, BackendKind, IsoError, IsoResult,
    IsolationBackend, ProbeResult,
};

pub struct RcopyBackend;

#[async_trait]
impl IsolationBackend for RcopyBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Rcopy
    }

    fn probe(&self) -> ProbeResult {
        // Pure-stdlib fallback path is always available. We don't probe for
        // `git` here because the non-git branch doesn't need it; the git
        // branch will surface a clear unavailable-error if `lower` is a git
        // tree but `git` is missing from PATH.
        ProbeResult::available()
    }

    fn start(&self, lower: &Path, merged: &Path) -> IsoResult<()> {
        let lower = canonical_existing_dir(lower)?;
        let merged = crate::overlap::separate_destination(&lower, merged)?;
        let _reservation = Reservation::take(&merged)?;
        let from_git = is_git_worktree(&lower);
        if from_git {
            forget_previous_checkout(&lower, &merged)?;
        }
        prepare_destination(&merged)?;
        let created = if from_git {
            // `worktree add --detach HEAD` lands on a clean checkout. omp
            // (and friends) expect `merged` to mirror `lower`'s **live**
            // working tree, so seed the index + working tree + untracked
            // files exactly as they exist in lower. No applyBaseline call
            // in the caller: every backend's post-`start` invariant is
            // the same.
            git_worktree_add(&lower, &merged).and_then(|()| seed_dirty_state(&lower, &merged))
        } else {
            recursive_copy(&lower, &merged)
        };
        created.map_err(|failure| discard_unfinished(&lower, &merged, failure))
    }

    fn stop(&self, merged: &Path) -> IsoResult<()> {
        // Best-effort: if we recognise this path as a registered worktree,
        // use git to remove it (so the parent repo's worktree list stays
        // consistent). Otherwise just rm -rf.
        if is_git_worktree(merged) {
            let _ = git_worktree_remove(merged, merged, FORCE);
        }
        remove_tree(merged)
    }
}

fn remove_tree(merged: &Path) -> IsoResult<()> {
    match std::fs::remove_dir_all(merged) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(IsoError::other(format!(
            "unable to remove {}: {err}",
            merged.display()
        ))),
    }
}

/// Remove what a failed start has created. The caller gets no workspace, so it
/// has no reason to call `stop`, and Git would keep listing the checkout.
/// `prepare_destination` has cleared the place, and the reservation keeps other
/// starts away from it, so nothing older and nobody else's workspace is lost.
fn discard_unfinished(lower: &Path, merged: &Path, failure: IsoError) -> IsoError {
    let unlisted = if is_git_worktree(merged) {
        git_worktree_remove(lower, merged, FORCE)
    } else {
        Ok(())
    };
    let leftovers: Vec<String> = [unlisted, remove_tree(merged)]
        .into_iter()
        .filter_map(Result::err)
        .map(|err| err.to_string())
        .collect();
    if leftovers.is_empty() {
        return failure;
    }
    let message = format!("{failure}; cleanup failed: {}", leftovers.join("; "));
    match failure {
        IsoError::Unavailable(_) => IsoError::unavailable(message),
        IsoError::Other(_) => IsoError::other(message),
    }
}

fn canonical_existing_dir(path: &Path) -> IsoResult<PathBuf> {
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    };
    let meta = std::fs::metadata(&resolved).map_err(|err| {
        IsoError::other(format!(
            "invalid rcopy source {}: {err}",
            resolved.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(IsoError::other(format!(
            "rcopy source {} is not a directory",
            resolved.display()
        )));
    }
    Ok(std::fs::canonicalize(&resolved).unwrap_or(resolved))
}

fn prepare_destination(merged: &Path) -> IsoResult<()> {
    match std::fs::remove_dir_all(merged) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(IsoError::other(format!(
                "unable to clear {} before rcopy: {err}",
                merged.display()
            )));
        }
    }
    Ok(())
}

fn is_git_worktree(path: &Path) -> bool {
    // A regular working tree has `.git` as a dir; a linked worktree has it
    // as a `gitdir: …` text file. Either way, presence of `.git` is the
    // signal git itself uses.
    std::fs::symlink_metadata(path.join(".git")).is_ok()
}

/// Take an earlier checkout at `merged` off the source repository's list, with
/// its files. A process that ends without calling `stop` leaves the entry behind,
/// and Git adds no checkout where it still lists one. Only this entry goes:
/// others whose files are missing can belong to a disk that isn't connected.
fn forget_previous_checkout(lower: &Path, merged: &Path) -> IsoResult<()> {
    let refused = |reason: &str| {
        IsoError::other(format!(
            "refusing to create a workspace at {}: {reason}",
            merged.display()
        ))
    };
    let repository = git_capture(lower, &["rev-parse", "--git-common-dir"])?;
    let repository = lower.join(path_from_git(&repository));
    let holds_repository = crate::overlap::holds(merged, &repository)
        .map_err(|err| refused(&format!("compare with {}: {err}", repository.display())))?;
    if holds_repository {
        return Err(refused("it holds the Git repository of its source"));
    }
    let Some((record, checkout)) = find_checkout_record(&repository, merged)? else {
        return Ok(());
    };
    // Git itself locks a checkout with this reason while it creates it, and
    // leaves the lock behind if it is killed. The reservation rules out that a
    // start is still at work there.
    match std::fs::read(record.join("locked")) {
        Ok(reason) if reason.trim_ascii_end() == b"initializing" => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(refused("Git lists a locked worktree there")),
    }
    // Git takes a checkout off its list if the whole folder is missing, but not
    // if only the `.git` in it is, or if that belongs to another repository.
    remove_tree(merged)?;
    git_worktree_remove(lower, &checkout, EVEN_IF_LOCKED)
}

/// The folder in which `repository` keeps its notes about a checkout at `merged`,
/// and the checkout's path as noted there.
///
/// Read from the files that gitrepository-layout(5) describes, because
/// `git worktree list` doesn't say before Git 2.31 whether a checkout is locked.
fn find_checkout_record(repository: &Path, merged: &Path) -> IsoResult<Option<(PathBuf, PathBuf)>> {
    let records = repository.join("worktrees");
    let unreadable =
        |err: std::io::Error| IsoError::other(format!("read_dir {}: {err}", records.display()));
    let entries = match std::fs::read_dir(&records) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(unreadable(err)),
    };
    for entry in entries {
        let record = entry.map_err(unreadable)?.path();
        let Ok(link) = std::fs::read(record.join("gitdir")) else {
            continue;
        };
        // Names the checkout's `.git`, in newer versions of Git perhaps relative
        // to the record.
        let mut checkout = record.join(path_from_git(&link));
        checkout.pop();
        // A path that can't be examined is somebody else's.
        if crate::overlap::same_place(&checkout, merged).unwrap_or(false) {
            return Ok(Some((record, checkout)));
        }
    }
    Ok(None)
}

/// A path that Git has written on a line of its own.
fn path_from_git(line: &[u8]) -> PathBuf {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(line))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(line).as_ref())
}

fn git_worktree_add(lower: &Path, merged: &Path) -> IsoResult<()> {
    let spawn_error = |err: std::io::Error| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IsoError::unavailable(
                "`git` not on PATH; rcopy cannot materialise a worktree from a git source",
            )
        } else {
            IsoError::other(format!("spawn git worktree add: {err}"))
        }
    };
    let mut command = crate::spawn::command("git").map_err(spawn_error)?;
    command
        .arg("-C")
        .arg(lower)
        .args(["worktree", "add", "--detach"])
        .arg(merged)
        .arg("HEAD")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = crate::spawn::output(command).map_err(spawn_error)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(IsoError::other(format!(
        "git worktree add (exit {}): {stderr}",
        output.status.code().unwrap_or(-1)
    )))
}

/// Remove a checkout in spite of changes in it.
const FORCE: &str = "--force";
/// The option given twice also overrides a lock.
const EVEN_IF_LOCKED: &str = "-ff";

/// Take the checkout at `merged` off Git's list and remove its files if there
/// are any. `repository` is any checkout that shares the list.
fn git_worktree_remove(repository: &Path, merged: &Path, force: &str) -> IsoResult<()> {
    let mut command =
        crate::spawn::command("git").map_err(|err| IsoError::other(format!("spawn git: {err}")))?;
    command
        .arg("-C")
        .arg(repository)
        .args(["worktree", "remove", force])
        .arg(merged)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = crate::spawn::output(command)
        .map_err(|err| IsoError::other(format!("spawn git worktree remove: {err}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(IsoError::other(format!(
        "git worktree remove (exit {}): {stderr}",
        output.status.code().unwrap_or(-1)
    )))
}

/// Replicate `lower`'s live working tree on top of a freshly-checked-out
/// worktree at `merged`. Three passes mirror what `git status` would
/// report at `lower`:
///
///  1. **Staged**: `git diff --binary --cached` from lower, applied to both
///     the index and the working tree of `merged`.
///  2. **Unstaged**: `git diff --binary` from lower, applied to the working
///     tree only.
///  3. **Untracked**: every path listed by `git ls-files --others
///     --exclude-standard -z` from lower, recursively copied into the same
///     relative location under `merged`.
///
/// Result: `git status` inside `merged` reports the same dirty set as
/// `lower` at the moment `start()` was called, so the rest of the PAL
/// contract ("merged mirrors lower's live working tree") holds for
/// rcopy on git inputs too.
fn seed_dirty_state(lower: &Path, merged: &Path) -> IsoResult<()> {
    let seed_diff = [&["diff", "--binary"], PATCH_FORMAT].concat();
    let staged = git_capture(lower, &[&seed_diff[..], &["--cached"]].concat())?;
    if !staged.is_empty() {
        git_apply(merged, &staged, &["--cached"])?;
        git_apply(merged, &staged, &[])?;
    }

    let unstaged = git_capture(lower, &seed_diff)?;
    if !unstaged.is_empty() {
        git_apply(merged, &unstaged, &[])?;
    }

    let untracked = git_capture(lower, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path_bytes in untracked.split(|b| *b == 0) {
        if path_bytes.is_empty() {
            continue;
        }
        let rel = std::str::from_utf8(path_bytes)
            .map_err(|err| IsoError::other(format!("untracked path is not valid UTF-8: {err}")))?;
        let src = lower.join(rel);
        let dst = merged.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| IsoError::other(format!("create {}: {err}", parent.display())))?;
        }
        copy_path(&src, &dst)?;
    }

    Ok(())
}

fn git_capture(cwd: &Path, args: &[&str]) -> IsoResult<Vec<u8>> {
    let spawn_error = |err: std::io::Error| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IsoError::unavailable(
                "`git` not on PATH; rcopy cannot seed dirty state from a git source",
            )
        } else {
            IsoError::other(format!(
                "spawn git {}: {err}",
                args.first().unwrap_or(&"<args>")
            ))
        }
    };
    let mut command = crate::spawn::command("git").map_err(spawn_error)?;
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = crate::spawn::output(command).map_err(spawn_error)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(IsoError::other(format!(
            "git {} (exit {}): {stderr}",
            args.join(" "),
            output.status.code().unwrap_or(-1)
        )));
    }
    Ok(output.stdout)
}

fn git_apply(cwd: &Path, patch: &[u8], extra: &[&str]) -> IsoResult<()> {
    use std::io::Write as _;
    let spawn_error = |err: std::io::Error| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IsoError::unavailable(
                "`git` not on PATH; rcopy cannot seed dirty state from a git source",
            )
        } else {
            IsoError::other(format!("spawn git apply: {err}"))
        }
    };
    let mut command = crate::spawn::command("git").map_err(spawn_error)?;
    command
        .arg("-C")
        .arg(cwd)
        .args(["apply", "--binary", "--whitespace=nowarn"])
        .args(extra)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = crate::spawn::spawn(command).map_err(spawn_error)?;
    {
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| IsoError::other("git apply: child stdin was not piped".to_string()))?;
        stdin
            .write_all(patch)
            .map_err(|err| IsoError::other(format!("write patch to git apply: {err}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|err| IsoError::other(format!("wait git apply: {err}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(IsoError::other(format!(
        "git apply (exit {}): {stderr}",
        output.status.code().unwrap_or(-1)
    )))
}

/// Copy a single path (regular file, symlink, or directory) from `src`
/// to `dst`, preserving mode and mtime on supported platforms. Used by
/// the untracked-files pass; directories are recursed via the existing
/// [`copy_dir_contents`] helper.
fn copy_path(src: &Path, dst: &Path) -> IsoResult<()> {
    let meta = std::fs::symlink_metadata(src)
        .map_err(|err| IsoError::other(format!("stat {}: {err}", src.display())))?;
    if meta.file_type().is_symlink() {
        copy_symlink(src, dst)
    } else if meta.file_type().is_dir() {
        std::fs::create_dir_all(dst)
            .map_err(|err| IsoError::other(format!("create {}: {err}", dst.display())))?;
        copy_dir_contents(src, dst)?;
        copy_dir_mtime(src, dst);
        Ok(())
    } else {
        std::fs::copy(src, dst).map_err(|err| {
            IsoError::other(format!(
                "copy {} -> {}: {err}",
                src.display(),
                dst.display()
            ))
        })?;
        copy_file_mtime(src, dst);
        Ok(())
    }
}

/// Recursive copy preserving file modes (unix) and mtimes on both unix
/// and windows. We don't use `std::fs::copy` for the final mtime fix-up
/// because `copy` already preserves mtime on the macOS/Linux platforms we
/// care about, but we still set it explicitly to keep behaviour
/// consistent across hosts where the stdlib promise is weaker.
fn recursive_copy(lower: &Path, merged: &Path) -> IsoResult<()> {
    std::fs::create_dir_all(merged)
        .map_err(|err| IsoError::other(format!("create {}: {err}", merged.display())))?;
    copy_dir_contents(lower, merged)
}

fn copy_dir_contents(src: &Path, dst: &Path) -> IsoResult<()> {
    let entries = std::fs::read_dir(src)
        .map_err(|err| IsoError::other(format!("read_dir {}: {err}", src.display())))?;
    for entry in entries {
        let entry = entry
            .map_err(|err| IsoError::other(format!("dir entry in {}: {err}", src.display())))?;
        let file_type = entry.file_type().map_err(|err| {
            IsoError::other(format!("file_type {}: {err}", entry.path().display()))
        })?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if file_type.is_symlink() {
            copy_symlink(&src_path, &dst_path)?;
        } else if file_type.is_dir() {
            std::fs::create_dir_all(&dst_path)
                .map_err(|err| IsoError::other(format!("create {}: {err}", dst_path.display())))?;
            copy_dir_contents(&src_path, &dst_path)?;
            copy_dir_mtime(&src_path, &dst_path);
        } else {
            std::fs::copy(&src_path, &dst_path).map_err(|err| {
                IsoError::other(format!(
                    "copy {} -> {}: {err}",
                    src_path.display(),
                    dst_path.display()
                ))
            })?;
            copy_file_mtime(&src_path, &dst_path);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(src: &Path, dst: &Path) -> IsoResult<()> {
    let target = std::fs::read_link(src)
        .map_err(|err| IsoError::other(format!("read_link {}: {err}", src.display())))?;
    std::os::unix::fs::symlink(target, dst)
        .map_err(|err| IsoError::other(format!("symlink {}: {err}", dst.display())))
}

#[cfg(windows)]
fn copy_symlink(src: &Path, dst: &Path) -> IsoResult<()> {
    let target = std::fs::read_link(src)
        .map_err(|err| IsoError::other(format!("read_link {}: {err}", src.display())))?;
    let meta = std::fs::symlink_metadata(src)
        .map_err(|err| IsoError::other(format!("symlink_metadata {}: {err}", src.display())))?;
    let res = if meta.file_type().is_dir() {
        std::os::windows::fs::symlink_dir(target, dst)
    } else {
        std::os::windows::fs::symlink_file(target, dst)
    };
    res.map_err(|err| IsoError::other(format!("symlink {}: {err}", dst.display())))
}

#[cfg(not(any(unix, windows)))]
fn copy_symlink(_src: &Path, _dst: &Path) -> IsoResult<()> {
    Err(IsoError::other("symlink copy unsupported on this platform"))
}

/// Mirror `src`'s mtime onto `dst`. Failures are silently ignored: the
/// mtime saves build tools some work, and [`crate::diff`] doesn't rely on it.
fn copy_file_mtime(src: &Path, dst: &Path) {
    let Ok(meta) = std::fs::metadata(src) else {
        return;
    };
    let Ok(mtime) = meta.modified() else { return };
    let _ = filetime_set(dst, mtime);
}

fn copy_dir_mtime(src: &Path, dst: &Path) {
    let Ok(meta) = std::fs::metadata(src) else {
        return;
    };
    let Ok(mtime) = meta.modified() else { return };
    let _ = filetime_set(dst, mtime);
}

#[cfg(unix)]
#[allow(unsafe_code, reason = "utimensat is confined to this metadata helper")]
fn filetime_set(path: &Path, mtime: std::time::SystemTime) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let dur = mtime
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    let times = [
        libc::timespec {
            tv_sec: dur.as_secs() as _,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: dur.as_secs() as _,
            tv_nsec: dur.subsec_nanos() as libc::c_long,
        },
    ];
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `c_path` and `times` outlive the syscall; the kernel does
    // not retain the pointers.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
#[allow(
    unsafe_code,
    reason = "SetFileTime is confined to this metadata helper"
)]
fn filetime_set(path: &Path, mtime: std::time::SystemTime) -> std::io::Result<()> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };

    use windows_sys::Win32::{
        Foundation::FILETIME,
        Storage::FileSystem::{SetFileTime, FILE_FLAG_BACKUP_SEMANTICS},
    };

    let dur = mtime
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    // Windows FILETIME = 100-ns ticks since 1601-01-01.
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let ticks = EPOCH_DIFF_100NS + dur.as_secs() * 10_000_000 + u64::from(dur.subsec_nanos() / 100);
    let ft = FILETIME {
        dwLowDateTime: (ticks & 0xffff_ffff) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };

    let mut opts = OpenOptions::new();
    opts.write(true);
    opts.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    let file = opts.open(path)?;
    // SAFETY: file owns the HANDLE for the duration of the call.
    let ok = unsafe {
        SetFileTime(
            file.as_raw_handle() as _,
            std::ptr::null(),
            std::ptr::null(),
            &raw const ft,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(unix, windows)))]
fn filetime_set(_path: &Path, _mtime: std::time::SystemTime) -> std::io::Result<()> {
    Ok(())
}
