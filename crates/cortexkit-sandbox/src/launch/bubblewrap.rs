use super::{
    apply_linux_sandbox, emit_linux_warning, exec_target, landlock_backend, landlock_error,
    read_profile_fd, verify_denies, LaunchArgs,
};
use crate::{
    FailureReason, LandlockFallback, LinuxMountPolicy, NetworkPolicy, ReadPolicy, SandboxProfile,
    SANDBOX_PROFILE_VERSION,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

mod mounts;
use mounts::{Mount, Snapshot};
mod handoff;

const BWRAP: &str = "/usr/bin/bwrap";

pub(super) fn launch(
    args: &LaunchArgs,
    profile: SandboxProfile,
    reentry_prefix: &[OsString],
) -> Result<(), FailureReason> {
    launch_with_probe(args, profile, reentry_prefix, |network| {
        probe_at(Path::new(BWRAP), network)
    })
}

fn launch_with_probe(
    args: &LaunchArgs,
    profile: SandboxProfile,
    reentry_prefix: &[OsString],
    probe: impl FnOnce(NetworkPolicy) -> Result<Option<FailureReason>, FailureReason>,
) -> Result<(), FailureReason> {
    let availability = probe(profile.network);
    if profile.network == NetworkPolicy::Off && availability != Ok(None) {
        return Err(FailureReason::NetworkOffUnenforceable);
    }
    if let Some(reason) = availability? {
        let profile = fallback_profile(profile, reason)?;
        apply_linux_sandbox(&profile, fallback_exact_write_denies(&profile))?;
        return exec_target(args, args.target_command());
    }
    exec_bwrap(args, profile, reentry_prefix)
}

fn bwrap_command(path: &Path, network: NetworkPolicy) -> Command {
    let mut command = Command::new(path);
    // Keep the PID namespace, devices and terminal the command had before
    // launch. Prevent the payload from creating a user namespace of its own.
    command.args(["--unshare-user", "--disable-userns", "--dev-bind", "/", "/"]);
    if network == NetworkPolicy::Off {
        command.arg("--unshare-net");
    }
    command
}

fn probe_at(path: &Path, network: NetworkPolicy) -> Result<Option<FailureReason>, FailureReason> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Some(FailureReason::BubblewrapMissing))
        }
        Err(_) => return Err(FailureReason::RuleRejected),
        Ok(_) => {}
    }
    let output = bwrap_command(path, network)
        .current_dir("/")
        .env("LC_ALL", "C")
        .args(["--", "/usr/bin/true"])
        .output()
        .map_err(|_| FailureReason::RuleRejected)?;
    if output.status.success() {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(1)
        && stderr.starts_with("bwrap: No permissions to create a new namespace, likely because the kernel does not allow non-privileged user namespaces.")
    {
        return Ok(Some(FailureReason::UserNamespacesBlocked));
    }
    Err(FailureReason::RuleRejected)
}

fn fallback_profile(
    mut profile: SandboxProfile,
    reason: FailureReason,
) -> Result<SandboxProfile, FailureReason> {
    if profile.landlock_fallback == LandlockFallback::Refuse {
        return Err(reason);
    }
    let broad_writes = profile.reads == ReadPolicy::DenyList;
    let mut mounts = profile.linux_mounts.take();
    if let Some(mounts) = &mut mounts {
        profile.write_deny.append(&mut mounts.fallback_write_deny);
        if broad_writes {
            // The mount policy can supply additional read denies.
            // Keep socket masks separate: Landlock cannot block a connection.
            profile.read_deny.extend(
                mounts
                    .credential_masks
                    .iter()
                    .filter(|path| !landlock_backend::is_unix_socket(path))
                    .cloned(),
            );
        }
    }
    let profile = profile
        .canonicalize_for_launch()
        .map_err(|_| FailureReason::ProfileInvalid)?;
    if let Some(mounts) = &mounts {
        for_blocked_mount_layer(&profile, mounts, reason);
    }
    Ok(profile)
}

fn fallback_exact_write_denies(profile: &SandboxProfile) -> &[PathBuf] {
    if profile.reads == ReadPolicy::AllowList {
        &profile.write_deny_nested
    } else {
        &[]
    }
}

fn for_blocked_mount_layer(
    profile: &SandboxProfile,
    policy: &LinuxMountPolicy,
    reason: FailureReason,
) {
    let mut unenforced = vec![reason.code().to_string()];
    for path in policy.credential_masks.iter().chain(&policy.read_masks) {
        if profile.reads == ReadPolicy::DenyList
            && profile.read_deny.contains(path)
            && !landlock_backend::is_unix_socket(path)
        {
            // The direct Landlock report covers these read denies instead.
            continue;
        }
        unenforced.push(format!("mask:{}", path.display()));
    }
    let exact_write_denies = fallback_exact_write_denies(profile);
    let write_roots = profile.write_allow_roots();
    for path in policy.read_only.iter().chain(&policy.deferred_read_only) {
        // Omitting an exact write rule protects the file only if no directory
        // grant still allows writes to it.
        if exact_write_denies.contains(path)
            && profile.writable_files.contains(path)
            && !write_roots.iter().any(|root| path.starts_with(root))
        {
            continue;
        }
        unenforced.push(format!("read_only_bind:{}", path.display()));
    }
    for path in &profile.data_policy.deny {
        unenforced.push(format!("mask:{}", path.display()));
    }
    for path in &profile.socket_deny {
        unenforced.push(format!("socket_deny:{}", path.display()));
    }
    if profile.reads != ReadPolicy::AllowList && !profile.loopback_tcp_connect_deny.is_empty() {
        unenforced.push("loopback_tcp_connect_deny".to_string());
    }
    for path in &policy.credential_mask_prefixes {
        unenforced.push(format!("mask:{}*", path.display()));
    }
    for path in &policy.no_search_dirs {
        unenforced.push(format!("mask:{}", path.display()));
    }
    for path in &profile.denied_when_mounts_apply {
        unenforced.push(format!("denied_when_mounts_apply:{}", path.display()));
    }
    unenforced.sort_unstable();
    unenforced.dedup();
    eprintln!("sandbox-launch: profile={} unenforced=[{}] (bubblewrap unavailable; using direct Landlock)", profile.reads, unenforced.join(","));
}

#[derive(Deserialize, Serialize)]
struct InnerProfile {
    profile: SandboxProfile,
    unenforced: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct InnerLaunch {
    #[serde(flatten)]
    inner: InnerProfile,
    signals: handoff::PayloadSignals,
}

impl InnerProfile {
    fn mount_report(&self) -> String {
        let backend = if self.profile.reads == ReadPolicy::AllowList {
            "bwrap+landlock"
        } else {
            "bwrap"
        };
        format!(
            "sandbox-launch: reads={} backend={backend} unenforced=[{}]",
            self.profile.reads,
            self.unenforced.join(",")
        )
    }
}

fn prepare_inner(mut profile: SandboxProfile, snapshot: &Snapshot) -> InnerProfile {
    let protected = |path: &Path| {
        path.ancestors()
            .find_map(|ancestor| snapshot.mounts.get(ancestor))
            .is_some_and(|mount| !matches!(mount, Mount::Guard | Mount::WriteException))
    };
    profile.linux_mounts = None;
    profile.write_deny_nested.retain(|path| !protected(path));
    profile.socket_deny.retain(|path| !protected(path));
    // The mount report names the prefix rather than describing Landlock's
    // inability to enforce it. Landlock itself does not use prefix rules.
    profile.deny_prefixes.clear();
    InnerProfile {
        profile,
        unenforced: snapshot.unenforced.clone(),
    }
}

fn exec_bwrap(
    args: &LaunchArgs,
    profile: SandboxProfile,
    reentry_prefix: &[OsString],
) -> Result<(), FailureReason> {
    let rejected = |_| FailureReason::RuleRejected;
    let executable = std::env::current_exe().map_err(rejected)?;
    let snapshot =
        Snapshot::take(&profile, &executable).map_err(|_| FailureReason::RuleRejected)?;
    let die_with_parent = profile.die_with_parent;
    let network = profile.network;
    let inner = prepare_inner(profile, &snapshot);
    let handoff = handoff::Handoff::new().map_err(rejected)?;
    let profile_fd = write_inner_launch(inner, handoff.payload_signals())?;
    let mut command = bwrap_command(Path::new(BWRAP), network);
    if die_with_parent {
        command.arg("--die-with-parent");
    }
    let (_mount_args, _empty_files) = append_mounts(&mut command, snapshot).map_err(rejected)?;
    command
        .arg("--")
        .arg(executable)
        .args(reentry_prefix)
        .args(["--bwrap-inner", "--profile-fd"])
        .arg(profile_fd.as_raw_fd().to_string())
        .arg("--failure-fd")
        .arg(handoff.writer_fd().to_string());
    for fd in &args.keep_fds {
        command.arg("--keep-fd").arg(fd.to_string());
    }
    command.arg("--").args(&args.command);
    handoff.supervise(&mut command, args.failure_fd, network, &args.keep_fds)
}

fn write_inner_launch(
    inner: InnerProfile,
    signals: handoff::PayloadSignals,
) -> Result<File, FailureReason> {
    let unavailable = |_| FailureReason::RuleRejected;
    let mut fd = memfd(c"ck-bwrap-profile").map_err(unavailable)?;
    serde_json::to_writer(&mut fd, &InnerLaunch { inner, signals })
        .map_err(|_| FailureReason::RuleRejected)?;
    fd.rewind().map_err(unavailable)?;
    Ok(fd)
}

fn append_mounts(command: &mut Command, snapshot: Snapshot) -> io::Result<(File, Vec<File>)> {
    // Each ro-bind-data operation consumes and closes its own source FD. The
    // kernel keeps the sources alive across exec without putting them on disk.
    let mut files = Vec::new();
    let mut argv = Vec::new();
    for (path, mount) in &snapshot.mounts {
        let path = path.as_os_str().as_bytes();
        let mut append = |args: &[&[u8]]| {
            for arg in args {
                argv.extend_from_slice(arg);
                argv.push(0);
            }
        };
        match mount {
            Mount::Guard => append(&[b"--dev-bind", path, path]),
            Mount::WriteException => append(&[b"--bind", path, path]),
            Mount::ReadOnly | Mount::DeferredReadOnly | Mount::ReadException => {
                append(&[b"--ro-bind", path, path])
            }
            Mount::EmptyDir => {
                append(&[b"--perms", b"0555", b"--tmpfs", path, b"--remount-ro", path])
            }
            Mount::NoSearchDir => {
                append(&[b"--perms", b"0000", b"--tmpfs", path, b"--remount-ro", path])
            }
            // Bubblewrap sources binds in the host mount tree. On the destination
            // side it needs to create only placeholders inside this private tmpfs.
            Mount::PrivateDir => append(&[b"--perms", b"0755", b"--tmpfs", path]),
            Mount::EmptyFile => {
                let file = memfd(c"ck-bwrap-mask")?;
                let fd = file.as_raw_fd().to_string();
                append(&[b"--perms", b"0444", b"--ro-bind-data", fd.as_bytes(), path]);
                files.push(file);
            }
        }
    }
    if let Some((source, alias)) = &snapshot.executable_bind {
        for arg in [
            b"--ro-bind".as_slice(),
            source.as_os_str().as_bytes(),
            alias.as_os_str().as_bytes(),
        ] {
            argv.extend_from_slice(arg);
            argv.push(0);
        }
    }
    // Remount only the tmpfs, not its writable exception submounts.
    for (path, mount) in &snapshot.mounts {
        if *mount == Mount::PrivateDir {
            argv.extend_from_slice(b"--remount-ro\0");
            argv.extend_from_slice(path.as_os_str().as_bytes());
            argv.push(0);
        }
    }
    // The inventory can outgrow execve's argument-vector limit on large homes.
    let mut mount_args = memfd(c"ck-bwrap-args")?;
    mount_args.write_all(&argv)?;
    mount_args.rewind()?;
    command
        .arg("--args")
        .arg(mount_args.as_raw_fd().to_string());
    Ok((mount_args, files))
}

#[cfg(test)]
pub(super) fn golden_mount_args(profile: &SandboxProfile, root: &Path) -> String {
    use std::io::Read;
    let exe = std::env::current_exe().unwrap();
    let snapshot = Snapshot::take(profile, &exe).unwrap();
    let mut command = bwrap_command(Path::new(BWRAP), profile.network);
    let (mut file, _data) = append_mounts(&mut command, snapshot).unwrap();
    let mut args = Vec::new();
    file.read_to_end(&mut args).unwrap();
    let root = root.to_str().unwrap();
    let fields = args
        .split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| std::str::from_utf8(arg).unwrap())
        .collect::<Vec<_>>();
    // Drop the host temp directory's ancestor guards, not the fixture's guard.
    let start = fields.iter().position(|&arg| arg == root).unwrap() - 1;
    let mut redact = false;
    // Arguments before --args are not in the file holding the mount arguments.
    let base = command
        .get_args()
        .take_while(|arg| *arg != "--args")
        .map(|arg| format!("{}\n", arg.to_str().unwrap()))
        .collect::<String>();
    base + &fields[start..]
        .iter()
        .map(|arg| {
            let value = if redact {
                "<data-fd>".into()
            } else {
                arg.replace(root, "/fixture")
            };
            redact = *arg == "--ro-bind-data";
            value + "\n"
        })
        .collect::<String>()
}

fn memfd(name: &std::ffi::CStr) -> io::Result<File> {
    // The glibc wrapper was added in 2.27. Leave MFD_CLOEXEC unset so the
    // descriptor survives the immediately following bubblewrap exec.
    // SAFETY: name is a C string and zero is a valid flag bitmask.
    let fd = unsafe { libc::syscall(libc::SYS_memfd_create, name.as_ptr(), 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: memfd_create returns a new file descriptor on success.
    Ok(unsafe { File::from_raw_fd(fd as RawFd) })
}

pub(super) fn apply_inner(args: &LaunchArgs) -> Result<(), FailureReason> {
    let fd = args.profile_fd.ok_or(FailureReason::ProfileInvalid)?;
    let failure_fd = args.failure_fd.ok_or(FailureReason::ProfileInvalid)?;
    let bytes = read_profile_fd(fd)?;
    let InnerLaunch { inner, signals } =
        serde_json::from_slice(&bytes).map_err(|_| FailureReason::ProfileInvalid)?;
    let profile = &inner.profile;
    if profile.v != SANDBOX_PROFILE_VERSION {
        return Err(FailureReason::ProfileVersionMismatch);
    }
    if profile.linux_mounts.is_some() {
        return Err(FailureReason::ProfileInvalid);
    }
    let applied = landlock_backend::apply_inside_bubblewrap(profile).map_err(landlock_error)?;
    verify_denies(&profile.must_be_denied_after_apply)?;
    verify_denies(&profile.denied_when_mounts_apply)?;
    emit_linux_warning(profile, &applied);
    eprintln!("{}", inner.mount_report());
    // Distinguish an early bubblewrap exit from an empty pipe at target exec.
    super::write_marker_fd(failure_fd, handoff::COMPLETE)
        .map_err(|_| FailureReason::RuleRejected)?;
    signals.restore().map_err(|_| FailureReason::RuleRejected)
}
