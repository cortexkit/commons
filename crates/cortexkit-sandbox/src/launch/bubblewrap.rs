use super::{
    after_apply, apply_linux_sandbox, canonicalize_mount_profile, canonicalize_rules, check_denies,
    exec_target, landlock_backend, landlock_error, local_sockets, read_profile_fd, report_landlock,
    version_mismatch, AppliedChecks, Fault, LaunchArgs, LaunchEvent, LaunchHooks, LaunchProfile,
    MountPlan, ReasonDelivery, Rejected,
};
use crate::profile::session::SessionDirs;
use crate::{
    DeleteRule, FailureReason, LandlockFallback, LinuxMountPolicy, NativeBackend, NetworkPolicy,
    ReadPolicy, SandboxOptionalRules, SandboxProfile, SANDBOX_PROFILE_VERSION,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Seek};
use std::os::fd::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::Command;

mod mounts;
use mounts::{Mount, Snapshot};
pub(super) mod handoff;
mod plan;
mod second_try;
use second_try::Plan;
mod session;
mod user_owned;

#[cfg(any(test, feature = "test-support"))]
pub use plan::{plan_bubblewrap, DescriptorRole, Reentry};
#[cfg(feature = "test-support")]
pub use plan::{BubblewrapPlan, DescriptorArg};

const BWRAP: &str = "/usr/bin/bwrap";

pub(super) fn launch(
    args: &LaunchArgs,
    launch_profile: LaunchProfile,
    reentry_prefix: &[OsString],
    hooks: &mut dyn LaunchHooks,
    defer_mount_assertions: bool,
    reasons: ReasonDelivery,
) -> Result<(), Fault> {
    launch_with_probe(
        args,
        launch_profile,
        reentry_prefix,
        hooks,
        defer_mount_assertions,
        reasons,
        |network| probe_at(Path::new(BWRAP), network),
    )
}

fn launch_with_probe(
    args: &LaunchArgs,
    launch_profile: LaunchProfile,
    reentry_prefix: &[OsString],
    hooks: &mut dyn LaunchHooks,
    defer_mount_assertions: bool,
    reasons: ReasonDelivery,
    probe: impl FnOnce(NetworkPolicy) -> Result<Option<FailureReason>, Rejected>,
) -> Result<(), Fault> {
    let LaunchProfile { profile, mut rules } = launch_profile;
    let availability = probe(profile.network);
    if profile.network == NetworkPolicy::Off && !matches!(&availability, Ok(None)) {
        let detail = match availability {
            Ok(Some(cause)) => cause.to_string(),
            Err(error) => error.detail,
            Ok(None) => unreachable!(),
        };
        return Err(Rejected::new(FailureReason::NetworkOffUnenforceable, detail).into());
    }
    if let Some(reason) = availability? {
        let (profile, dropped) = fallback_profile(profile, reason, defer_mount_assertions)?;
        hooks.report(&LaunchEvent::BackendSelected {
            backend: NativeBackend::Landlock,
        });
        hooks.report(&LaunchEvent::Fallback {
            cause: reason,
            reads: profile.reads,
            dropped: &dropped,
        });
        let local_sockets = apply_linux_sandbox(
            &profile,
            fallback_exact_write_denies(&profile),
            rules.as_ref(),
            &args.keep_fds,
            hooks,
        )?;
        return exec_target(args, args.target_command(), local_sockets, hooks).map_err(Into::into);
    }
    // The mounts decide which sockets are there.
    local_sockets::ignore(&mut rules);
    hooks.report(&LaunchEvent::BackendSelected {
        backend: mount_backend(&profile),
    });
    hooks
        .before_bubblewrap(&MountPlan { profile: &profile })
        .map_err(Rejected::rule)?;
    if defer_mount_assertions {
        profile
            .validate_deferred_mount_assertions()
            .map_err(Rejected::invalid)?;
    }
    exec_bwrap(
        args,
        LaunchProfile { profile, rules },
        reentry_prefix,
        defer_mount_assertions,
        reasons,
        hooks,
    )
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

pub(super) fn probe_native() -> Result<Option<FailureReason>, FailureReason> {
    probe_at(Path::new(BWRAP), NetworkPolicy::Inherit).map_err(|error| error.reason)
}

fn probe_at(path: &Path, network: NetworkPolicy) -> Result<Option<FailureReason>, Rejected> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Some(FailureReason::BubblewrapMissing))
        }
        Err(error) => {
            return Err(Rejected::rule(format!(
                "cannot inspect {}: {error}",
                path.display()
            )))
        }
        Ok(_) => {}
    }
    let output = bwrap_command(path, network)
        .current_dir("/")
        .env("LC_ALL", "C")
        .args(["--", "/usr/bin/true"])
        .output()
        .map_err(|error| Rejected::rule(format!("cannot execute {}: {error}", path.display())))?;
    if output.status.success() {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(1) && namespaces_blocked(&stderr) {
        return Ok(Some(FailureReason::UserNamespacesBlocked));
    }
    // `--disable-userns` came with bubblewrap 0.8.0. Ubuntu 22.04, Debian 11
    // and RHEL 9 have older releases, which stop at the option they don't know.
    if output.status.code() == Some(1)
        && stderr.trim_end() == "bwrap: Unknown option --disable-userns"
    {
        return Ok(Some(FailureReason::BubblewrapTooOld));
    }
    Err(Rejected::rule(format!(
        "bubblewrap namespace probe failed: {} ({})",
        stderr.trim_end(),
        output.status
    )))
}

/// Whether bubblewrap's error says that this computer refuses user namespaces.
///
/// bubblewrap has no exit code for this, only text, and the text differs by
/// release and by what refuses: the kernel setting, the namespace limit, or
/// AppArmor, which lets the namespace start and then blocks its user map
/// (the default on Ubuntu since 24.04). Anything else is a real failure.
fn namespaces_blocked(stderr: &str) -> bool {
    let Some(message) = stderr.strip_prefix("bwrap: ") else {
        return false;
    };
    let kernel_setting = ["create a new", "create new", "creating new"].iter().any(|verb| {
        message.starts_with(&format!(
            "No permissions to {verb} namespace, likely because the kernel does not allow non-privileged user namespaces"
        ))
    });
    kernel_setting
        || message.starts_with(
            "Creating new namespace failed, likely because the kernel does not support user namespaces",
        )
        || message.starts_with("Creating new namespace failed: nesting depth or /proc/sys/user/max_")
        || message.trim_end() == "setting up uid map: Permission denied"
}

fn fallback_profile(
    mut profile: SandboxProfile,
    reason: FailureReason,
    defer_mount_assertions: bool,
) -> Result<(SandboxProfile, Vec<String>), Rejected> {
    if profile.landlock_fallback == LandlockFallback::Refuse {
        return Err(Rejected::new(
            reason,
            format!("bubblewrap unavailable ({reason}); direct Landlock fallback is not permitted"),
        ));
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
    let profile = canonicalize_mount_profile(profile, defer_mount_assertions)?;
    let dropped = mounts
        .as_ref()
        .map_or_else(Vec::new, |policy| for_blocked_mount_layer(&profile, policy));
    Ok((profile, dropped))
}

fn fallback_exact_write_denies(profile: &SandboxProfile) -> &[PathBuf] {
    if profile.reads == ReadPolicy::AllowList {
        &profile.write_deny_nested
    } else {
        &[]
    }
}

fn for_blocked_mount_layer(profile: &SandboxProfile, policy: &LinuxMountPolicy) -> Vec<String> {
    let mut unenforced = Vec::new();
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
    unenforced
}

#[derive(Deserialize, Serialize)]
struct InnerProfile {
    profile: SandboxProfile,
    unenforced: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deny_app_launch: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    user_owned_files_skipped: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delete: Option<DeleteRule>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    delete_service_available: bool,
}

#[derive(Deserialize, Serialize)]
struct InnerLaunch {
    #[serde(flatten)]
    inner: InnerProfile,
    signals: handoff::PayloadSignals,
}

fn mount_backend(profile: &SandboxProfile) -> NativeBackend {
    if profile.reads == ReadPolicy::AllowList {
        NativeBackend::BubblewrapLandlock
    } else {
        NativeBackend::Bubblewrap
    }
}

fn prepare_inner(
    mut profile: SandboxProfile,
    snapshot: &Snapshot,
    rules: Option<&SandboxOptionalRules>,
) -> InnerProfile {
    let protected = |path: &Path| {
        path.ancestors()
            .find_map(|ancestor| snapshot.mounts.get(ancestor))
            .is_some_and(|mount| !mount.host_writable())
    };
    profile.linux_mounts = None;
    profile.write_deny_nested.retain(|path| !protected(path));
    profile.socket_deny.retain(|path| !protected(path));
    // The mount report names the prefix rather than describing Landlock's
    // inability to enforce it. Landlock itself does not use prefix rules.
    profile.deny_prefixes.clear();
    let mut unenforced = snapshot.unenforced.clone();
    if let Some(rules) = rules {
        if profile.reads == ReadPolicy::AllowList {
            for path in &rules.read_only_files {
                // The namespace mount enforces the write restriction. Give the
                // inner Landlock ruleset the exact read carve-out, not its parent.
                profile.read_allow.push(path.clone());
                profile.data_policy.read_allow.push(path.clone());
            }
            profile
                .writable_files
                .retain(|file| !rules.read_only_files.contains(file));
        }
        // Landlock reports surviving legacy socket rules. Report v2 scopes
        // here when that report would otherwise omit the connect-time gap.
        if profile.socket_scope.is_none()
            && profile.socket_deny.is_empty()
            && !rules.nested_socket_scopes.is_empty()
        {
            unenforced.push("unix_socket_connect".into());
        }
        if !rules.loopback_tcp_connect_allow.is_empty() {
            unenforced.push("loopback_tcp_connect_allow".into());
        }
    }
    // Landlock refuses a grant for a path that doesn't exist. Dropping one for
    // an entry hidden with the session sockets only removes access.
    profile
        .read_allow
        .retain(|path| !snapshot.hidden_with_session(path));
    let delete = rules
        .and_then(|rules| rules.delete.as_ref())
        .filter(|rule| !rule.is_empty())
        .cloned();
    InnerProfile {
        profile,
        unenforced,
        deny_app_launch: rules.is_some_and(|rules| rules.deny_app_launch),
        user_owned_files_skipped: snapshot.user_owned_files_skipped.clone(),
        delete_service_available: delete.is_some() && local_sockets::service_available(),
        delete,
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn trace_inner_profile(
    profile: &SandboxProfile,
    executable: &Path,
) -> Result<SandboxProfile, String> {
    if profile.linux_mounts.is_none() {
        return Err("a Linux mount policy is required".into());
    }
    let snapshot = Snapshot::take(profile, executable)?;
    Ok(prepare_inner(profile.clone(), &snapshot, None).profile)
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn trace_fallback(
    profile: &SandboxProfile,
    cause: FailureReason,
    inventory: &mut impl crate::profile::read_split::ReadDirectoryLister,
) -> Result<landlock_backend::LandlockTrace, String> {
    if profile.network == NetworkPolicy::Off
        || profile.linux_mounts.is_none()
        || !matches!(
            cause,
            FailureReason::BubblewrapMissing
                | FailureReason::BubblewrapTooOld
                | FailureReason::UserNamespacesBlocked
        )
    {
        return Err("the supplied launch cannot take the direct Landlock fallback".into());
    }
    let (profile, _) =
        fallback_profile(profile.clone(), cause, true).map_err(|error| error.detail)?;
    landlock_backend::trace_direct(&profile, fallback_exact_write_denies(&profile), inventory)
        .map_err(|error| error.to_string())
}

fn exec_bwrap(
    args: &LaunchArgs,
    launch_profile: LaunchProfile,
    reentry_prefix: &[OsString],
    defer_mount_assertions: bool,
    reasons: ReasonDelivery,
    hooks: &mut dyn LaunchHooks,
) -> Result<(), Fault> {
    let executable = std::env::current_exe().map_err(Rejected::rule)?;
    let plan = Plan::take(launch_profile, executable)?;
    let ended = run_bwrap(plan, args, reentry_prefix, defer_mount_assertions, reasons);
    // Once the target takes over, the supervisor has already closed them.
    if !matches!(ended, Err(Fault::AfterPipeClosed(_))) {
        handoff::close_kept(&args.keep_fds);
    }
    Err(Fault::Inner(ended?.report(hooks)))
}

/// Start bubblewrap, and once more if it ended without having started anything.
/// That happens when another program replaces or deletes a planned file before
/// bubblewrap has mounted it.
fn run_bwrap(
    first: Plan,
    args: &LaunchArgs,
    reentry_prefix: &[OsString],
    defer_mount_assertions: bool,
    reasons: ReasonDelivery,
) -> Result<handoff::SetupFailure, Fault> {
    let ended = first.run(args, reentry_prefix, reasons)?;
    if !ended.nothing_ran {
        return Ok(ended.failure);
    }
    let second = first.again(defer_mount_assertions)?;
    Ok(second.run(args, reentry_prefix, reasons)?.failure)
}

fn write_inner_launch(
    inner: InnerProfile,
    signals: handoff::PayloadSignals,
) -> Result<File, Rejected> {
    let mut fd = memfd(c"ck-bwrap-profile").map_err(Rejected::rule)?;
    serde_json::to_writer(&mut fd, &InnerLaunch { inner, signals }).map_err(Rejected::rule)?;
    fd.rewind().map_err(Rejected::rule)?;
    Ok(fd)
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

pub(super) fn apply_inner(
    args: &LaunchArgs,
    hooks: &mut dyn LaunchHooks,
) -> Result<Option<local_sockets::LocalSockets>, Rejected> {
    let fd = args
        .profile_fd
        .ok_or_else(|| Rejected::invalid("bubblewrap re-entry requires a profile descriptor"))?;
    if args.channel_fd().is_none() {
        return Err(Rejected::invalid(
            "bubblewrap re-entry requires a setup descriptor",
        ));
    }
    let bytes = read_profile_fd(fd)?;
    let InnerLaunch { inner, signals } = serde_json::from_slice(&bytes).map_err(|error| {
        Rejected::invalid(format!("invalid bubblewrap re-entry envelope: {error}"))
    })?;
    let profile = &inner.profile;
    if profile.v != SANDBOX_PROFILE_VERSION {
        return Err(version_mismatch(profile.v));
    }
    if profile.linux_mounts.is_some() {
        return Err(Rejected::invalid(
            "bubblewrap re-entry cannot carry a mount policy",
        ));
    }
    let service = if inner.delete.is_some() {
        local_sockets::LocalSockets::prepare_rules(
            &SandboxOptionalRules {
                delete: inner.delete.clone(),
                ..Default::default()
            },
            &args.keep_fds,
            inner.delete_service_available,
        )?
    } else {
        None
    };
    let applied = landlock_backend::apply_inside_bubblewrap(profile).map_err(landlock_error)?;
    let mut unenforced = inner.unenforced;
    let delete_applied = service
        .as_ref()
        .is_some_and(local_sockets::LocalSockets::serves_deletes);
    if inner.delete.is_some() && !delete_applied {
        unenforced.push("delete".into());
    }
    if inner.deny_app_launch {
        let scoped = landlock_backend::scope_abstract_sockets().map_err(landlock_error)?;
        // Abstract sockets belong to a network namespace, so a private one
        // already hides the host's.
        session::report(
            &mut unenforced,
            scoped || profile.network == NetworkPolicy::Off,
        );
    }
    let checks = AppliedChecks::new(profile, true);
    check_denies(hooks, &checks)?;
    report_landlock(profile, &applied, None, false, hooks);
    report_mounts(profile, &unenforced, &inner.user_owned_files_skipped, hooks);
    after_apply(hooks, &checks)?;
    if inner.delete.is_some() {
        hooks.report(&LaunchEvent::DeleteProtection {
            applied: delete_applied,
        });
    }
    signals.restore().map_err(|error| {
        Rejected::rule(format!(
            "cannot restore payload signal dispositions: {error}"
        ))
    })?;
    Ok(service)
}

fn report_mounts(
    profile: &SandboxProfile,
    unenforced: &[String],
    user_owned_files_skipped: &[String],
    hooks: &mut dyn LaunchHooks,
) {
    hooks.report(&LaunchEvent::MountReport {
        backend: mount_backend(profile),
        profile,
        unenforced,
    });
    if !user_owned_files_skipped.is_empty() {
        hooks.report(&LaunchEvent::UserOwnedFilesSkipped {
            skipped: user_owned_files_skipped,
        });
    }
}

pub(super) fn acknowledge_setup(args: &LaunchArgs) -> Result<(), Rejected> {
    // Acknowledge only once the next fallible operation is target exec, so
    // Caller mode can distinguish sandbox setup failures from exec failures.
    let fd = args.channel_fd().expect("validated re-entry descriptor");
    super::write_marker_fd(fd, handoff::COMPLETE)
        .map_err(|error| Rejected::rule(format!("cannot acknowledge bubblewrap setup: {error}")))
}

pub(super) fn mark_setup_failure(fd: RawFd) {
    let _ = super::write_marker_fd(fd, handoff::FAILED);
}

#[cfg(test)]
mod hook_tests {
    use super::*;
    use std::cell::RefCell;
    use std::{fs, os::unix::fs::symlink};

    fn mount_fixture(root: &Path) -> SandboxProfile {
        let mut profile = SandboxProfile::build(
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            root.to_owned(),
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.linux_mounts = Some(Default::default());
        profile
    }

    #[test]
    fn sandbox_v2_refuses_forced_fallback_even_with_a_writable_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("read-only");
        let started = root.join("started");
        fs::write(&file, b"original").unwrap();
        let mut profile = mount_fixture(&root);
        profile.landlock_fallback = LandlockFallback::Degrade;
        assert!(profile.write_allow_roots().contains(&root.as_path()));
        let rules = SandboxOptionalRules {
            read_only_files: vec![file.clone()],
            ..Default::default()
        };
        let args = LaunchArgs {
            command: [
                "/bin/sh",
                "-c",
                "touch \"$1\"; exit 97",
                "sh",
                started.to_str().unwrap(),
            ]
            .map(OsString::from)
            .to_vec(),
            ..Default::default()
        };
        let Fault::Local(error) = launch_with_probe(
            &args,
            LaunchProfile {
                profile,
                rules: Some(rules),
            },
            &[],
            &mut super::super::DefaultHooks,
            false,
            ReasonDelivery::FailureFd,
            |_| Ok(Some(FailureReason::UserNamespacesBlocked)),
        )
        .unwrap_err() else {
            panic!("expected a refusal before re-entry");
        };
        assert_eq!(error.reason, FailureReason::RuleRejected);
        assert!(error
            .detail
            .contains("requires a bubblewrap read-only bind"));
        assert!(!started.exists());
        assert_eq!(fs::read(file).unwrap(), b"original");
    }

    #[test]
    fn a_refused_user_namespace_and_an_old_release_are_told_apart_from_a_broken_bubblewrap() {
        let dir = tempfile::tempdir().unwrap();
        let bwrap = dir.path().join("bwrap");
        // A shell writes the program, never this process: a child that another test starts
        // at that moment would inherit the open file, and Linux refuses to run a program
        // that somebody has open for writing.
        let written = std::process::Command::new("/bin/sh")
            .args(["-c", "printf '%s\\n' '#!/bin/sh' 'cat \"$0.message\" >&2' 'exit \"$(cat \"$0.code\")\"' >\"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(&bwrap)
            .status()
            .unwrap();
        assert!(written.success());
        let probe = |stderr: &str, code: i32| {
            fs::write(dir.path().join("bwrap.message"), format!("{stderr}\n")).unwrap();
            fs::write(dir.path().join("bwrap.code"), code.to_string()).unwrap();
            probe_at(&bwrap, NetworkPolicy::Inherit).map_err(|error| error.reason)
        };
        let setting = "likely because the kernel does not allow non-privileged user namespaces. On e.g. debian this can be enabled with 'sysctl kernel.unprivileged_userns_clone=1'.";
        let blocked = Ok(Some(FailureReason::UserNamespacesBlocked));
        for message in [
            format!("bwrap: No permissions to create a new namespace, {setting}"),
            format!("bwrap: No permissions to create new namespace, {setting}"),
            format!("bwrap: No permissions to creating new namespace, {setting}"),
            "bwrap: Creating new namespace failed, likely because the kernel does not support user namespaces.  bwrap must be installed setuid on such systems.".into(),
            "bwrap: Creating new namespace failed: nesting depth or /proc/sys/user/max_*_namespaces exceeded (ENOSPC)".into(),
            "bwrap: setting up uid map: Permission denied".into(),
        ] {
            assert_eq!(probe(&message, 1), blocked, "{message}");
            assert_eq!(probe(&message, 2), Err(FailureReason::RuleRejected));
        }
        let old = "bwrap: Unknown option --disable-userns";
        assert_eq!(probe(old, 1), Ok(Some(FailureReason::BubblewrapTooOld)));
        assert_eq!(probe(old, 2), Err(FailureReason::RuleRejected));
        for message in [
            "bwrap: setting up uid map: No space left on device",
            "bwrap: Can't mkdir /x: Permission denied",
            "setting up uid map: Permission denied",
            "bwrap: Unknown option --unshare-user",
        ] {
            assert_eq!(
                probe(message, 1),
                Err(FailureReason::RuleRejected),
                "{message}"
            );
        }
    }

    #[test]
    fn sandbox_v2_inner_keeps_exact_file_grants_and_reports_unsupported_network_rules() {
        use crate::NestedSocketScope;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("read-only");
        fs::write(&file, b"marker").unwrap();
        let mut profile = mount_fixture(&root);
        profile.reads = ReadPolicy::AllowList;
        profile.writable_files = vec![file.clone()];
        let mut rules = SandboxOptionalRules::default();
        let exe = Path::new("/bin/true");
        let legacy = prepare_inner(
            profile.clone(),
            &Snapshot::take(&profile, exe).unwrap(),
            None,
        );
        let empty = prepare_inner(
            profile.clone(),
            &Snapshot::take_with_read_only_files(&profile, exe, &[]).unwrap(),
            Some(&rules),
        );
        assert_eq!(
            serde_json::to_vec(&legacy).unwrap(),
            serde_json::to_vec(&empty).unwrap()
        );
        rules.nested_socket_scopes = vec![NestedSocketScope::new(
            root,
            "call-",
            "endpoint.sock",
            vec![],
        )];
        rules.loopback_tcp_connect_allow = vec![4200];
        rules.read_only_files = vec![file.clone()];
        let snapshot =
            Snapshot::take_with_read_only_files(&profile, exe, &rules.read_only_files).unwrap();
        assert_eq!(snapshot.mounts.get(&file), Some(&Mount::ReadException));
        let inner = prepare_inner(profile, &snapshot, Some(&rules));
        assert_eq!(inner.profile.read_allow, [file]);
        assert!(inner.profile.writable_files.is_empty());
        assert_eq!(
            inner.unenforced,
            ["unix_socket_connect", "loopback_tcp_connect_allow"]
        );
    }

    #[test]
    fn bubblewrap_before_hook_runs_after_probe_and_can_refuse_before_snapshot() {
        struct Hooks<'a> {
            order: &'a RefCell<Vec<&'static str>>,
            refuse: bool,
        }

        impl LaunchHooks for Hooks<'_> {
            fn report(&mut self, event: &LaunchEvent<'_>) {
                assert!(matches!(
                    event,
                    LaunchEvent::BackendSelected {
                        backend: NativeBackend::Bubblewrap
                    }
                ));
                self.order.borrow_mut().push("selected");
            }

            fn before_bubblewrap(
                &mut self,
                plan: &MountPlan<'_>,
            ) -> Result<(), super::super::HookError> {
                assert_eq!(plan.policy().no_search_dirs.len(), 1);
                assert_eq!(plan.profile().denied_when_mounts_apply.len(), 1);
                self.order.borrow_mut().push("before");
                if self.refuse {
                    return Err(super::super::HookError::new("refused before snapshot"));
                }
                Ok(())
            }

            fn after_apply(
                &mut self,
                _: &AppliedChecks<'_>,
            ) -> Result<(), super::super::HookError> {
                panic!("a refused launch did not apply confinement");
            }
        }

        let root = tempfile::tempdir().unwrap();
        let mut profile = mount_fixture(root.path());
        profile.linux_mounts = Some(LinuxMountPolicy {
            // A snapshot refuses this nonexistent anchor. Getting the hook's
            // diagnostic instead proves it was called before that snapshot.
            no_search_dirs: vec![root.path().join("absent")],
            ..Default::default()
        });
        profile.denied_when_mounts_apply = vec![root.path().join("absent/assertion")];
        let profile = canonicalize_mount_profile(profile, true).unwrap();
        for (refuse, reason, detail) in [
            (true, FailureReason::RuleRejected, "refused before snapshot"),
            (
                false,
                FailureReason::ProfileInvalid,
                "denied_when_mounts_apply path does not exist:",
            ),
        ] {
            let order = RefCell::new(Vec::new());
            let error = launch_with_probe(
                &LaunchArgs::default(),
                LaunchProfile {
                    profile: profile.clone(),
                    rules: None,
                },
                &[],
                &mut Hooks {
                    order: &order,
                    refuse,
                },
                true,
                ReasonDelivery::FailureFd,
                |_| {
                    order.borrow_mut().push("probe");
                    Ok(None)
                },
            )
            .unwrap_err();
            let Fault::Local(error) = error else {
                panic!("expected a local refusal")
            };
            assert_eq!(error.reason, reason);
            assert!(error.detail.starts_with(detail), "{error:?}");
            assert_eq!(order.into_inner(), ["probe", "selected", "before"]);
        }
    }

    fn assert_noncanonical_mount_assertion(
        declaration: &str,
        mut prepare: impl FnMut(&Path, &Path),
    ) {
        struct Prepare<F>(F);

        impl<F: FnMut(&Path)> LaunchHooks for Prepare<F> {
            fn before_bubblewrap(
                &mut self,
                plan: &MountPlan<'_>,
            ) -> Result<(), super::super::HookError> {
                (self.0)(&plan.profile().denied_when_mounts_apply[0]);
                Ok(())
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut profile = mount_fixture(&root);
        profile.denied_when_mounts_apply = vec![root.join(declaration)];
        // If validation accepts the assertion, the missing no-search directory
        // fails snapshotting before the test can start bubblewrap.
        profile.linux_mounts.as_mut().unwrap().no_search_dirs = vec![root.join("missing-anchor")];
        let profile = canonicalize_mount_profile(profile, true).unwrap();
        let error = launch_with_probe(
            &LaunchArgs::default(),
            LaunchProfile {
                profile,
                rules: None,
            },
            &[],
            &mut Prepare(|path: &Path| prepare(&root, path)),
            true,
            ReasonDelivery::FailureFd,
            |_| Ok(None),
        )
        .unwrap_err();
        let Fault::Local(error) = error else {
            panic!("expected a local refusal")
        };
        assert_eq!(error.reason, FailureReason::ProfileInvalid, "{error:?}");
        assert_eq!(
            error.detail,
            format!(
                "denied_when_mounts_apply requires a canonical absolute path: {}",
                root.join(declaration).display()
            )
        );
    }

    #[test]
    fn deferred_mount_assertion_rejects_symlink_leaf() {
        assert_noncanonical_mount_assertion("marker", |root, path| {
            let file = root.join("different-file");
            fs::write(&file, b"fixture").unwrap();
            symlink(file, path).unwrap();
        });
    }

    #[test]
    fn deferred_mount_assertion_rejects_symlink_ancestor() {
        assert_noncanonical_mount_assertion("alias/marker", |root, _| {
            let dir = root.join("real-directory");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("marker"), b"fixture").unwrap();
            symlink(dir, root.join("alias")).unwrap();
        });
    }

    #[test]
    fn deferred_mount_assertion_rejects_noncanonical_spelling() {
        assert_noncanonical_mount_assertion("child/../marker", |root, _| {
            fs::create_dir(root.join("child")).unwrap();
            fs::write(root.join("marker"), b"fixture").unwrap();
        });
        assert_noncanonical_mount_assertion("./marker", |root, _| {
            fs::write(root.join("marker"), b"fixture").unwrap();
        });
    }

    #[test]
    fn deferred_mount_assertion_keeps_declared_regular_file_in_inner_profile() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let file = root.join("marker");
        let mut profile = mount_fixture(&root);
        profile.denied_when_mounts_apply = vec![file.clone()];
        let profile = canonicalize_mount_profile(profile, true).unwrap();
        fs::write(&file, b"fixture").unwrap();
        profile.validate_deferred_mount_assertions().unwrap();
        let mounts = Snapshot::take(&profile, &std::env::current_exe().unwrap()).unwrap();
        let inner = prepare_inner(profile, &mounts, None);
        assert_eq!(inner.profile.denied_when_mounts_apply, [file]);
    }
}
