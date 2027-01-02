#![cfg(any(target_os = "macos", target_os = "linux"))]

use cortexkit_sandbox::{
    probe, FailureReason, NetworkPolicy, ReadPolicy, SandboxOptionalRules, SandboxProfile,
};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, PipeReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::{fs::PermissionsExt, net::UnixStream, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[cfg(target_os = "linux")]
#[path = "support/delete_protection.rs"]
mod delete_protection;
#[path = "support/descriptor_target.rs"]
mod descriptor_probe;

fn profile(root: &Path) -> SandboxProfile {
    let write = root.join("writable");
    fs::create_dir_all(&write).unwrap();
    let read = [
        "/bin",
        "/usr/bin",
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/etc/ld.so.cache",
        "/dev/null",
    ]
    .into_iter()
    .map(PathBuf::from)
    .filter(|path| path.exists())
    .chain([write.clone()])
    .collect();
    SandboxProfile::build(
        vec![write.clone()],
        vec![],
        vec![],
        read,
        vec![],
        vec![],
        vec![],
        write,
    )
    .unwrap()
}

fn launcher(
    bytes: &[u8],
    extra: Option<&File>,
    flags: &[&str],
    command: &[&str],
) -> (Command, PipeReader) {
    let extra: Vec<_> = extra.into_iter().map(AsRawFd::as_raw_fd).collect();
    launcher_with_fds(bytes, &extra, command, |child, _| {
        child.args(flags);
    })
}

fn launcher_with_fds(
    bytes: &[u8],
    extra: &[RawFd],
    command: &[&str],
    flags: impl FnOnce(&mut Command, [RawFd; 2]),
) -> (Command, PipeReader) {
    // Keep both channels open through the launcher exec. All other inherited
    // descriptors, including the optional leak, must close before target exec.
    let mut profile = tempfile::tempfile().unwrap();
    profile.write_all(bytes).unwrap();
    std::io::Seek::rewind(&mut profile).unwrap();
    let (reader, writer) = io::pipe().unwrap();
    let channels = [profile.as_raw_fd(), writer.as_raw_fd()];
    let mut fds = channels.to_vec();
    fds.extend_from_slice(extra);
    let mut child = Command::new(env!("CARGO_BIN_EXE_ck-sandbox-launch"));
    child
        .args(["--profile-fd", &channels[0].to_string()])
        .args(["--failure-fd", &channels[1].to_string()]);
    flags(&mut child, channels);
    child.arg("--").args(command);
    unsafe {
        child.pre_exec(move || {
            // The closure keeps the channels alive until spawn forks the child.
            std::hint::black_box((&profile, &writer));
            for &fd in &fds {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    (child, reader)
}

fn read_failure(mut failure: PipeReader) -> String {
    let mut message = String::new();
    failure.read_to_string(&mut message).unwrap();
    message
}

fn expect_failure(bytes: &[u8], flags: &[&str], target: &[&str], reason: &str) {
    let (mut child, failure) = launcher(bytes, None, flags, target);
    let output = child.output().unwrap();
    // Command owns a copy of the writer for its pre-exec closure.
    drop(child);
    assert_eq!(output.status.code(), Some(78), "{output:?}");
    assert_eq!(read_failure(failure), format!("{reason}\n"));
    assert!(output.stdout.is_empty(), "the target started: {output:?}");
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostics.ends_with(&format!("ck-sandbox-launch: {reason}\n")),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains("sensitive-"));
    assert!(!diagnostics.contains("/sensitive/"));
}

#[test]
fn launcher_contract_rejects_bad_profile_data_without_leaking_arguments() {
    let target = ["/bin/echo", "sensitive-argument"];
    expect_failure(b"{invalid secret", &[], &target, "profile_invalid");
    expect_failure(
        b"{\"v\":99999,\"old_field\":42}",
        &[],
        &target,
        "profile_version_mismatch",
    );
    expect_failure(
        b"{}",
        &["--profile-file", "/sensitive/path"],
        &target,
        "profile_invalid",
    );
}

#[test]
fn sandbox_v2_refuses_malformed_profiles_before_target_exec() {
    let root = tempfile::tempdir().unwrap();
    let profile = serde_json::to_string(&profile(root.path())).unwrap();
    let envelope = |p: &str, r: &str| format!(r#"{{"v":2,"profile":{p},"rules":{r}}}"#);
    for (input, reason) in [
        (
            format!(r#"{{"v":2,"profile":{profile}}}"#),
            "profile_invalid",
        ),
        (
            format!(r#"{{"v":2,"v":1,"profile":{profile},"rules":{{}}}}"#),
            "profile_invalid",
        ),
        (
            format!(r#"{{"v":2,"profile":{profile},"rules":{{}},"rules":{{}}}}"#),
            "profile_invalid",
        ),
        (
            format!(r#"{{"v":2,"profile":{profile},"rules":{{}},"extra":0}}"#),
            "profile_invalid",
        ),
        (format!(r#"[2,{profile},{{}}]"#), "profile_invalid"),
        (envelope("[]", "{}"), "profile_invalid"),
        (envelope(&profile, "[]"), "profile_invalid"),
        (
            envelope(
                &profile,
                r#"{"nested_socket_scopes":[["/tmp","call-","sock",[]]]}"#,
            ),
            "profile_invalid",
        ),
        (
            envelope(
                &profile,
                r#"{"loopback_tcp_connect_allow":[],"loopback_tcp_connect_allow":[]}"#,
            ),
            "profile_invalid",
        ),
        (
            envelope(&profile, r#"{"read_only_paths":[]}"#),
            "profile_invalid",
        ),
        (
            envelope(&profile, r#"{"loopback_tcp_connect_allow":[0]}"#),
            "profile_invalid",
        ),
        (
            envelope(&profile, r#"{"loopback_tcp_connect_allow":["*"]}"#),
            "profile_invalid",
        ),
        (
            envelope(&profile.replacen(r#""v":1"#, r#""v":2"#, 1), "{}"),
            "profile_version_mismatch",
        ),
        (
            envelope(&profile.replacen(r#""v":1"#, r#""v":1,"v":1"#, 1), "{}"),
            "profile_invalid",
        ),
        (
            envelope(
                &format!(
                    r#"{},"socket_scope":["/tmp",".sock",[]]}}"#,
                    profile.strip_suffix('}').unwrap()
                ),
                "{}",
            ),
            "profile_invalid",
        ),
    ] {
        expect_failure(
            input.as_bytes(),
            &[],
            &["/bin/echo", "must not run"],
            reason,
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn sandbox_v2_direct_landlock_refuses_read_only_file_in_writable_tree() {
    let root = tempfile::tempdir().unwrap();
    let profile = profile(root.path());
    let file = profile.temp_dir.join("marker");
    fs::write(&file, b"original").unwrap();
    let mut rules = SandboxOptionalRules::default();
    rules.read_only_files = vec![file.clone()];
    let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    expect_failure(&bytes, &[], &["/bin/echo", "must not run"], "rule_rejected");
    assert_eq!(fs::read(file).unwrap(), b"original");
}

/// Without bubblewrap root is a normal owner, so there is nothing to do and
/// nothing to report, even for entries that bubblewrap would skip.
#[test]
fn launcher_without_bubblewrap_ignores_user_owned_files() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.reads = ReadPolicy::DenyList;
    let run = |rules: &SandboxOptionalRules| {
        let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
        let (mut child, failure) = launcher(&bytes, None, &[], &["/bin/echo", "started"]);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(read_failure(failure), "", "{output:?}");
        assert_eq!(output.stdout, b"started\n");
        String::from_utf8(output.stderr).unwrap()
    };
    let mut rules = SandboxOptionalRules::default();
    let without = run(&rules);
    rules.user_owned_files = vec!["relative".into(), root.path().join("missing")];
    assert_eq!(run(&rules), without);
}

#[test]
fn launcher_cli_rejects_the_private_setup_only_descriptor() {
    let root = tempfile::tempdir().unwrap();
    let bytes = serde_json::to_vec(&profile(root.path())).unwrap();
    expect_failure(
        &bytes,
        &["--setup-fd=9"],
        &["/bin/echo", "must not run"],
        "profile_invalid",
    );
}

#[test]
fn launcher_default_failure_output_is_exact() {
    let (mut child, failure) = launcher(b"invalid JSON", None, &[], &["/bin/echo", "must not run"]);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(output.status.code(), Some(78));
    assert_eq!(output.stderr, b"ck-sandbox-launch: profile_invalid\n");
    assert_eq!(read_failure(failure), "profile_invalid\n");
    assert!(output.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn launcher_legacy_refuses_missing_mount_assertion_before_probing() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(root.path());
    profile.linux_mounts = Some(Default::default());
    profile.landlock_fallback = cortexkit_sandbox::LandlockFallback::Degrade;
    profile.denied_when_mounts_apply = vec![root.path().join("missing")];
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(&bytes, None, &[], &["/bin/echo", "must not run"]);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(output.status.code(), Some(78));
    assert_eq!(output.stderr, b"ck-sandbox-launch: profile_invalid\n");
    assert_eq!(read_failure(failure), "profile_invalid\n");
    assert!(output.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native Landlock"]
fn landlock_default_output_and_target_exec_status_are_exact() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(root.path());
    profile.reads = ReadPolicy::DenyList;
    profile.scope_signals = true;
    profile.loopback_tcp_connect_deny = vec![1776];
    let abi = cortexkit_sandbox::probe_native()
        .effective_landlock_abi
        .expect("this case requires native Landlock");
    let scope = if abi >= 6 {
        "same_command"
    } else {
        "not_enforced"
    };
    let bytes = serde_json::to_vec(&profile).unwrap();
    let missing = root.path().join("missing");
    let (mut child, failure) = launcher(&bytes, None, &[], &[missing.to_str().unwrap()]);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(output.status.code(), Some(78));
    assert_eq!(output.stderr, format!("sandbox-launch: signal_scope={scope}\nsandbox-launch: reads=deny_list backend=landlock unenforced=[loopback_tcp_connect_deny]\nck-sandbox-launch: target_exec_failed\n").as_bytes());
    assert_eq!(read_failure(failure), "target_exec_failed\n");
    assert!(output.stdout.is_empty());
}

#[test]
fn launcher_rejects_invalid_kept_fds_before_starting_target() {
    let root = tempfile::tempdir().unwrap();
    let bytes = serde_json::to_vec(&profile(root.path())).unwrap();
    let target = ["/bin/echo", "must not run"];
    let open = File::open("/dev/null").unwrap();
    let fd = open.as_raw_fd().to_string();
    for flags in [
        vec!["--keep-fd"],
        vec!["--keep-fd=invalid"],
        vec!["--keep-fd=0"],
        vec!["--keep-fd=1"],
        vec!["--keep-fd=2"],
        vec!["--keep-fd=2147483647"],
        vec!["--keep-fd", &fd, "--keep-fd", &fd],
    ] {
        let (mut child, failure) =
            launcher_with_fds(&bytes, &[open.as_raw_fd()], &target, |child, _| {
                child.args(&flags);
            });
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(output.status.code(), Some(78), "{flags:?}: {output:?}");
        assert_eq!(read_failure(failure), "profile_invalid\n", "{flags:?}");
        assert!(output.stdout.is_empty(), "the target started: {flags:?}");
    }
    for channel in [0, 1] {
        let (mut child, failure) = launcher_with_fds(&bytes, &[], &target, |child, channels| {
            child.args(["--keep-fd", &channels[channel].to_string()]);
        });
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(output.status.code(), Some(78), "{output:?}");
        assert_eq!(read_failure(failure), "profile_invalid\n");
        assert!(output.stdout.is_empty(), "the target started");
    }
}

const STDOUT_MARKER: &str = "target stdout follows:\n";

#[test]
fn descriptor_target() {
    let Some(mode) = std::env::var_os("CK_SANDBOX_DESCRIPTOR_TARGET") else {
        return;
    };
    descriptor_probe::report_open_fds();
    if mode == "stdio" {
        print!("{STDOUT_MARKER}");
        let mut entry = String::new();
        io::stdin().read_line(&mut entry).unwrap();
        print!("{}:{entry}", std::env::var("SANDBOX_FIXTURE").unwrap());
        eprintln!("stderr");
        std::process::exit(78);
    }
    let fd: RawFd = mode.to_str().unwrap().parse().unwrap();
    let message = b"kept descriptor works\n";
    // SAFETY: write only borrows the inherited socket and the live buffer.
    let written = unsafe { libc::write(fd, message.as_ptr().cast(), message.len()) };
    assert_eq!(written, message.len() as isize);
}

fn descriptor_target_profile(profile: &SandboxProfile, executable: &Path) -> Vec<u8> {
    let mut profile = profile.clone();
    profile.read_allow.push(executable.to_owned());
    serde_json::to_vec(&profile).unwrap()
}

fn descriptor_target_command(executable: &Path) -> [&str; 5] {
    [
        executable.to_str().unwrap(),
        "--exact",
        "descriptor_target",
        "--nocapture",
        "--quiet",
    ]
}

fn assert_kept_fds(profile: &SandboxProfile) {
    let (mut reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let also_kept = File::open("/dev/null").unwrap();
    let unnamed = File::open("/dev/null").unwrap();
    let keep = writer.as_raw_fd().to_string();
    let keep_again = also_kept.as_raw_fd().to_string();
    let executable = std::env::current_exe().unwrap();
    let target = descriptor_target_command(&executable);
    let bytes = descriptor_target_profile(profile, &executable);
    let (mut child, failure) = launcher_with_fds(
        &bytes,
        &[
            writer.as_raw_fd(),
            also_kept.as_raw_fd(),
            unnamed.as_raw_fd(),
        ],
        &target,
        |child, _| {
            child.args(["--keep-fd", &keep, &format!("--keep-fd={keep_again}")]);
        },
    );
    let output = child
        .env("CK_SANDBOX_DESCRIPTOR_TARGET", &keep)
        .output()
        .unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    descriptor_probe::assert_open_fds(&output, &[writer.as_raw_fd(), also_kept.as_raw_fd()]);
    drop(writer);
    let mut message = String::new();
    reader.read_to_string(&mut message).unwrap();
    assert_eq!(message, "kept descriptor works\n");
}

fn process_io_contract(profile: &SandboxProfile) {
    let leak = File::open("/dev/null").unwrap();
    let executable = std::env::current_exe().unwrap();
    let target = descriptor_target_command(&executable);
    let bytes = descriptor_target_profile(profile, &executable);
    let (mut command, failure) = launcher(&bytes, Some(&leak), &[], &target);
    let mut child = command
        .env_clear()
        .env("CK_SANDBOX_DESCRIPTOR_TARGET", "stdio")
        .env("SANDBOX_FIXTURE", "unchanged")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(command);
    // The target waits for stdin. EOF here proves the channel closed at exec,
    // not when the launched command reached its own exit status 78.
    assert!(is_readable(&failure, Duration::from_secs(10)));
    assert_eq!(read_failure(failure), "");
    child.stdin.take().unwrap().write_all(b"stdin\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(78), "{output:?}");
    // Separate the target's payload from the test harness header.
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert_eq!(
        stdout.split_once(STDOUT_MARKER).map(|(_, payload)| payload),
        Some("unchanged:stdin\n"),
        "{output:?}"
    );
    assert!(output.stderr.ends_with(b"stderr\n"), "{output:?}");
    descriptor_probe::assert_open_fds(&output, &[]);
}

fn assert_target_exec_failures(profile: &SandboxProfile) {
    let missing = profile.temp_dir.join("sensitive-missing-program");
    let non_executable = profile.temp_dir.join("sensitive-non-executable-program");
    fs::write(&non_executable, b"#!/bin/sh\necho unexpected exec\n").unwrap();
    fs::set_permissions(&non_executable, fs::Permissions::from_mode(0o600)).unwrap();
    let bytes = serde_json::to_vec(profile).unwrap();
    for program in [&missing, &non_executable] {
        expect_failure(
            &bytes,
            &[],
            &[program.to_str().unwrap(), "sensitive-argument"],
            "target_exec_failed",
        );
    }
}

fn is_readable(fd: &impl AsRawFd, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    unsafe { libc::poll(&mut poll, 1, timeout.as_millis().try_into().unwrap()) > 0 }
}

struct FreshGroup(Child);

impl FreshGroup {
    fn terminate(&self) {
        let group = i32::try_from(self.0.id()).unwrap();
        // This is the unreaped child we started with process_group(0), so
        // its PID cannot have been reused. Never signal the runner's group.
        if unsafe { libc::getpgid(group) } == group && group != unsafe { libc::getpgrp() } {
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
    }
}

impl Drop for FreshGroup {
    fn drop(&mut self) {
        self.terminate();
        let _ = self.0.wait();
    }
}

fn termination_reach(profile: &SandboxProfile) {
    let bytes = serde_json::to_vec(profile).unwrap();
    let (mut command, failure) = launcher(
        &bytes,
        None,
        &[],
        &[
            "/bin/sh",
            "-c",
            "/bin/sleep 15 & printf '%s %s\\n' \"$$\" \"$!\"; wait",
        ],
    );
    let mut group = FreshGroup(
        command
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    drop(command);
    assert!(is_readable(&failure, Duration::from_secs(10)));
    assert_eq!(read_failure(failure), "");
    let mut stdout = BufReader::new(group.0.stdout.take().unwrap());
    assert!(is_readable(stdout.get_ref(), Duration::from_secs(10)));
    let mut ready = String::new();
    stdout.read_line(&mut ready).unwrap();
    let pids: Vec<i32> = ready
        .split_ascii_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "target and grandchild must both start: {ready:?}"
    );
    let pgid = i32::try_from(group.0.id()).unwrap();
    for pid in pids {
        assert_eq!(
            unsafe { libc::getpgid(pid) },
            pgid,
            "PID {pid} left the caller's group"
        );
    }
    group.terminate();
    assert!(
        is_readable(stdout.get_ref(), Duration::from_secs(3)),
        "target or grandchild still holds stdout after group termination"
    );
    assert_eq!(stdout.read_line(&mut ready).unwrap(), 0);
}

fn write_and_read_controls(profile: &SandboxProfile, root: &Path) {
    let private = root.join("private");
    let outside = root.join("outside");
    fs::create_dir_all(&private).unwrap();
    fs::write(private.join("input"), b"not readable").unwrap();
    fs::write(&outside, b"original").unwrap();
    let mut profile = profile.clone();
    profile.read_deny.push(private.clone());
    profile
        .must_be_denied_after_apply
        .push(private.join("input"));
    let mut mount_case = false;
    if let Some(mounts) = &mut profile.linux_mounts {
        mounts.no_search_dirs.push(private);
        mount_case = true;
    }
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(&bytes, None, &[], &[
        "/bin/sh", "-c",
        "printf changed > writable/out || exit 81; if (printf changed > outside); then exit 82; fi; if cat private/input; then exit 83; fi",
    ]);
    let output = child.current_dir(root).output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(root.join("writable/out")).unwrap(), b"changed");
    assert_eq!(fs::read(outside).unwrap(), b"original");
    if mount_case {
        assert!(String::from_utf8_lossy(&output.stderr).contains("backend=bwrap+landlock"));
    }
}

fn readable_check_refuses(profile: &SandboxProfile) {
    let mut profile = profile.clone();
    let still_readable = profile.temp_dir.join("readable");
    fs::write(&still_readable, b"fixture").unwrap();
    profile
        .must_be_denied_after_apply
        .push(still_readable.clone());
    expect_failure(
        &serde_json::to_vec(&profile).unwrap(),
        &[],
        &["/bin/echo", "must not run"],
        "deny_check_failed",
    );
    assert_eq!(fs::read(still_readable).unwrap(), b"fixture");
}

fn loopback_stays_available(profile: &SandboxProfile) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let bytes = serde_json::to_vec(profile).unwrap();
    let (mut child, failure) = launcher(
        &bytes,
        None,
        &[],
        &[
            "/bin/bash",
            "-c",
            "exec 3<>/dev/tcp/127.0.0.1/\"$1\"",
            "connect",
            &port,
        ],
    );
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    assert!(listener.accept().is_ok(), "the target did not connect");
}

fn assert_network_off(mut profile: SandboxProfile, udp_host: Ipv4Addr) {
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    tcp.set_nonblocking(true).unwrap();
    let udp = UdpSocket::bind((udp_host, 0)).unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

    let tcp_port = tcp.local_addr().unwrap().port().to_string();
    let udp_port = udp.local_addr().unwrap().port().to_string();
    let udp_host = udp_host.to_string();
    let command = [
        "/bin/bash",
        "-c",
        r#"
        if (exec 3<>/dev/tcp/127.0.0.1/"$1"); then echo tcp-connected; else echo tcp-denied; fi
        if printf fixture >/dev/udp/"$2"/"$3"; then echo udp-sent; else echo udp-denied; fi
        "#,
        "network-fixture",
        &tcp_port,
        &udp_host,
        &udp_port,
    ];
    let run = |profile: &SandboxProfile| {
        let bytes = serde_json::to_vec(profile).unwrap();
        let (mut child, failure) = launcher(&bytes, None, &[], &command);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(read_failure(failure), "", "{output:?}");
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };

    // Both operations must work through the same launcher when network access
    // is inherited, so a missing tool or broken host network cannot pass.
    assert_eq!(run(&profile), b"tcp-connected\nudp-sent\n");
    assert!(tcp.accept().is_ok(), "the target did not connect");
    let mut packet = [0; 32];
    let size = udp.recv(&mut packet).unwrap();
    assert_eq!(&packet[..size], b"fixture");

    profile.network = NetworkPolicy::Off;
    assert_eq!(
        String::from_utf8(run(&profile)).unwrap(),
        "tcp-denied\nudp-denied\n",
    );
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_read_allow_list_limits_reads() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    // Do not list /bin or the script's parent. Both the script and its shebang
    // interpreter must be readable from their implicit exact-path grants.
    let allowed_dir = root.join("allowed");
    fs::create_dir(&allowed_dir).unwrap();
    let allowed = allowed_dir.join("readable");
    let listed = root.join("listed");
    let denied = allowed_dir.join("denied");
    let outside = root.join("outside");
    for (path, text) in [
        (&allowed, "inside\n"),
        (&listed, "listed\n"),
        (&denied, "explicit deny\n"),
        (&outside, "outside\n"),
    ] {
        fs::write(path, text).unwrap();
    }
    profile.read_allow = vec![allowed_dir, listed.clone()];
    profile.read_allow_listed = vec![listed.clone()];
    profile.read_deny = vec![denied.clone()];
    let script = root.join("check-reads");
    fs::write(
        &script,
        r#"#!/bin/sh
        read -r inside < "$1" && read -r listed < "$2" || exit 91
        printf '%s %s\n' "$inside" "$listed"
        if ( read -r value < "$3" ) 2>/dev/null; then echo 'explicit deny failed'; exit 92; fi
        if ( read -r value < "$4" ) 2>/dev/null; then echo 'outside readable'; else echo 'outside denied'; fi
        "#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let target = [&script, &allowed, &listed, &denied, &outside].map(|p| p.to_str().unwrap());
    let run = |profile: &SandboxProfile| {
        let bytes = serde_json::to_vec(profile).unwrap();
        let (mut child, failure) = launcher(&bytes, None, &[], &target);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(read_failure(failure), "", "{output:?}");
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    profile.network = NetworkPolicy::Off;
    assert_eq!(run(&profile), b"inside listed\noutside readable\n");
    profile.enforce_macos_read_allow_list = true;
    assert_eq!(run(&profile), b"inside listed\noutside denied\n");
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_kept_fds_with_network_off() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(root.path());
    profile.read_allow.clear();
    profile.enforce_macos_read_allow_list = true;
    profile.network = NetworkPolicy::Off;
    assert_kept_fds(&profile);
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_network_off_blocks_tcp_and_udp() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    assert_network_off(profile.clone(), Ipv4Addr::LOCALHOST);
    profile.network = NetworkPolicy::Off;
    process_io_contract(&profile);
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_availability_reports_network_off() {
    let availability = probe(Path::new(env!("CARGO_BIN_EXE_ck-sandbox-launch")));
    assert_eq!(availability.network_on, Ok(()));
    assert_eq!(availability.network_off, Ok(()));
}

#[cfg(target_os = "macos")]
fn sandbox_v2_native_run(
    profile: &SandboxProfile,
    rules: &SandboxOptionalRules,
    action: &str,
    allowed: &str,
    denied: &str,
) {
    let exe = std::env::current_exe().unwrap();
    let bytes = serde_json::to_vec(&rules.with_profile(profile)).unwrap();
    let target = [exe.to_str().unwrap(), "--exact", "sandbox_v2_native_target"];
    let (mut child, failure) = launcher(&bytes, None, &[], &target);
    let output = child
        .env("CK_TEST_OPTIONAL_ACTION", action)
        .env("CK_TEST_OPTIONAL_ALLOWED", allowed)
        .env("CK_TEST_OPTIONAL_DENIED", denied)
        .output()
        .unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{action}: {output:?}");
    assert!(
        output.status.success(),
        "{action}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("test sandbox_v2_native_target ... ok")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_v2_native_target() {
    let Ok(action) = std::env::var("CK_TEST_OPTIONAL_ACTION") else {
        return;
    };
    let allowed = std::env::var("CK_TEST_OPTIONAL_ALLOWED").unwrap();
    let denied = std::env::var("CK_TEST_OPTIONAL_DENIED").unwrap();
    let check_denied = |result: io::Result<()>| {
        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied,
            "{action}: {denied}"
        );
    };
    match action.as_str() {
        "unix" => {
            UnixStream::connect(&allowed).expect(&allowed);
            check_denied(UnixStream::connect(&denied).map(drop));
        }
        "tcp" => {
            let connect = |endpoint: &str| {
                std::net::TcpStream::connect_timeout(
                    &endpoint.parse().unwrap(),
                    Duration::from_secs(2),
                )
            };
            connect(&allowed).expect(&allowed);
            check_denied(connect(&denied).map(drop));
        }
        "file" => {
            assert_eq!(fs::read(&allowed).unwrap(), b"fixture");
            check_denied(fs::OpenOptions::new().write(true).open(&allowed).map(drop));
            check_denied(fs::read(&denied).map(drop));
        }
        _ => panic!("unknown probe action {action}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_v2_native_unix_scope_and_relaxed_exact_deny() {
    use cortexkit_sandbox::NestedSocketScope;
    use std::os::unix::net::UnixListener;

    // Darwin's sockaddr_un has a short path limit. Use a short temporary root
    // and only listeners created by this test.
    let root = tempfile::Builder::new()
        .prefix("ck")
        .tempdir_in("/tmp")
        .unwrap();
    let root = root.path().canonicalize().unwrap();
    let own = root.join("call-own/endpoint.sock");
    let sibling = root.join("call-neighbor/endpoint.sock");
    let outside = root.join("call-own/deep/endpoint.sock");
    for path in [&own, &sibling, &outside] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let _listeners = [&own, &sibling, &outside].map(|path| UnixListener::bind(path).unwrap());
    let mut profile = profile(&root);
    profile.reads = ReadPolicy::DenyList;
    let mut rules = SandboxOptionalRules::default();
    rules.nested_socket_scopes = vec![NestedSocketScope::new(
        root,
        "call-",
        "endpoint.sock",
        vec![own.clone()],
    )];
    for deny_matching_writes in [false, true] {
        profile.deny_writes_to_read_denied = deny_matching_writes;
        profile.socket_deny.clear();
        sandbox_v2_native_run(
            &profile,
            &rules,
            "unix",
            own.to_str().unwrap(),
            sibling.to_str().unwrap(),
        );
        profile.socket_deny = vec![own.clone()];
        sandbox_v2_native_run(
            &profile,
            &rules,
            "unix",
            outside.to_str().unwrap(),
            own.to_str().unwrap(),
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_v2_native_loopback_allow_and_deny_including_off() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(root.path());
    let allowed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let denied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let allowed = allowed.local_addr().unwrap();
    let denied = denied.local_addr().unwrap();
    let mut rules = SandboxOptionalRules::default();
    rules.loopback_tcp_connect_allow = vec![allowed.port()];
    profile.loopback_tcp_connect_deny = vec![denied.port()];
    for (reads, deny_matching_writes) in [
        (ReadPolicy::DenyList, false),
        (ReadPolicy::DenyList, true),
        (ReadPolicy::AllowList, false),
    ] {
        profile.reads = reads;
        profile.deny_writes_to_read_denied = deny_matching_writes;
        for network in [NetworkPolicy::Inherit, NetworkPolicy::Off] {
            profile.network = network;
            sandbox_v2_native_run(
                &profile,
                &rules,
                "tcp",
                &allowed.to_string(),
                &denied.to_string(),
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_v2_native_exact_read_only_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut profile = profile(dir.path());
    let parent = profile.temp_dir.join("private");
    fs::create_dir(&parent).unwrap();
    let file = parent.join("marker");
    let neighbor = parent.join("neighbor");
    fs::write(&file, b"fixture").unwrap();
    fs::write(&neighbor, b"neighbor").unwrap();
    profile.reads = ReadPolicy::DenyList;
    profile.read_deny = vec![parent];
    let mut rules = SandboxOptionalRules::default();
    rules.read_only_files = vec![file.clone()];
    sandbox_v2_native_run(
        &profile,
        &rules,
        "file",
        file.to_str().unwrap(),
        neighbor.to_str().unwrap(),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn delete_protection_seatbelt_checks_rename_source_and_existing_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut profile = profile(dir.path());
    let protected = profile.temp_dir.join("protected");
    let free = protected.join("allowed");
    fs::create_dir_all(&free).unwrap();
    fs::write(protected.join("kept"), b"kept").unwrap();
    fs::write(free.join("source"), b"source").unwrap();
    std::os::unix::fs::symlink(protected.join("kept"), protected.join(".kept-link")).unwrap();
    let existing_deny = free.join("other-rule");
    fs::write(&existing_deny, b"base policy still wins").unwrap();
    // The test executable calls rename directly: `mv` could retry by copying
    // and truncating an existing file, which remains permitted by this rule.
    profile.reads = ReadPolicy::DenyList;
    profile.write_deny.push(existing_deny);
    let mut rules = SandboxOptionalRules::default();
    rules.delete = Some(cortexkit_sandbox::DeleteRule {
        within: vec![protected.clone()],
        allow: vec![free],
        hidden_in: vec![protected.clone()],
        deny: vec![protected.join(".kept-link")],
    });
    let executable = std::env::current_exe().unwrap();
    let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    let (mut child, failure) = launcher(
        &bytes,
        None,
        &[],
        &[
            executable.to_str().unwrap(),
            "--exact",
            "delete_protection_seatbelt_child",
        ],
    );
    let output = child
        .env("SANDBOX_TEST_DELETE", &protected)
        .output()
        .unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn delete_protection_seatbelt_child() {
    let Some(protected) = std::env::var_os("SANDBOX_TEST_DELETE") else {
        return;
    };
    let protected = PathBuf::from(protected);
    let kept = protected.join("kept");
    let source = protected.join("allowed/source");
    let fresh = protected.join("fresh");
    assert_eq!(
        fs::rename(&kept, &fresh).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    assert_eq!(
        fs::rename(&source, &kept).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    fs::rename(&source, &fresh).unwrap();
    fs::write(&kept, b"writing stays possible").unwrap();
    let uppercase = protected.join("KEPT");
    if uppercase.is_file() {
        assert_eq!(
            fs::remove_file(uppercase).unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );
    }
    let hidden = protected.join(".hidden");
    fs::write(&hidden, b"hidden entry").unwrap();
    fs::remove_file(&hidden).unwrap();
    assert_eq!(
        fs::remove_file(protected.join(".kept-link"))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EPERM)
    );
    let already_denied = protected.join("allowed/other-rule");
    assert_eq!(
        fs::remove_file(already_denied).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    assert_eq!(
        fs::remove_file(&fresh).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
}

/// An app opened through macOS doesn't inherit the sandbox of whoever opened it.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "opens a background app of its own; needs a logged-in macOS session"]
fn seatbelt_v2_app_launch_is_denied_only_with_the_rule() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.reads = ReadPolicy::DenyList;
    // Outside every writable folder, so only an unconfined program can write it.
    let outside = tempfile::tempdir().unwrap();
    let marker = outside.path().canonicalize().unwrap().join("escaped");
    let app = profile.temp_dir.join("Probe.app");
    let program = app.join("Contents/MacOS/probe");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(
        &program,
        format!("#!/bin/sh\necho escaped > '{}'\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleExecutable</key><string>probe</string>\
             <key>CFBundleIdentifier</key><string>io.cortexkit.sandbox-probe-{}</string>\
             <key>CFBundlePackageType</key><string>APPL</string>\
             <key>LSBackgroundOnly</key><true/></dict></plist>",
            std::process::id()
        ),
    )
    .unwrap();

    let app = app.to_str().unwrap();
    let run = |rules: &SandboxOptionalRules, target: &[&str]| {
        let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
        let (mut child, failure) = launcher(&bytes, None, &[], target);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(read_failure(failure), "", "{output:?}");
        output
    };
    let appears = || {
        (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            marker.exists()
        })
    };
    let open = ["/usr/bin/open", "-g", "-j", "-n", app];

    let mut rules = SandboxOptionalRules::default();
    let output = run(&rules, &open);
    assert!(output.status.success(), "{output:?}");
    assert!(
        appears(),
        "the app must start here for this test to mean anything"
    );
    fs::remove_file(&marker).unwrap();

    rules.deny_app_launch = true;
    let output = run(&rules, &open);
    assert!(!output.status.success(), "{output:?}");
    assert!(!appears(), "the app ran outside the sandbox");

    // A program that left its parent and session is still confined.
    let detach = "exit 0 if fork; setsid(); exec @ARGV";
    let mut detached = vec!["/usr/bin/perl", "-MPOSIX", "-e", detach];
    detached.extend(open);
    run(&rules, &detached);
    assert!(!appears(), "a detached program opened the app");

    // Another app can open it on request. This runs only with the rule: without
    // it, macOS would show the person a permission prompt.
    let script = format!("tell application \"Finder\" to open POSIX file \"{app}\"");
    let output = run(&rules, &["/usr/bin/osascript", "-e", &script]);
    assert!(!output.status.success(), "{output:?}");
    assert!(!appears(), "Finder opened the app");
}

#[test]
fn availability_probe_requires_the_supplied_launcher() {
    let root = tempfile::tempdir().unwrap();
    let availability = probe(&root.path().join("missing-launcher"));
    assert_eq!(availability.network_on, Err(FailureReason::RuleRejected));
    assert_eq!(availability.network_off, Err(FailureReason::RuleRejected));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires native Seatbelt"]
fn seatbelt_lets_ps_out_only_when_asked_and_nothing_with_it() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let outside = tempfile::tempdir_in(std::env::var_os("HOME").unwrap()).unwrap();
    let marker = outside.path().canonicalize().unwrap().join("marker");
    let mut profile = profile(&root);
    for reads in [ReadPolicy::AllowList, ReadPolicy::DenyList] {
        profile.reads = reads;
        let run = |allow: bool, script: &str| {
            let mut rules = SandboxOptionalRules::default();
            rules.allow_ps = allow;
            let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
            let (mut command, failure) = launcher(&bytes, None, &[], &["/bin/sh", "-c", script]);
            let output = command.output().unwrap();
            drop(command);
            assert_eq!(read_failure(failure), "", "{output:?}");
            output
        };
        let list = "/bin/ps -o pid= -p 1";
        assert!(!run(false, list).status.success(), "{reads:?}");
        let output = run(true, list);
        assert!(output.status.success(), "{reads:?}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1");
        if reads == ReadPolicy::AllowList {
            // The way into a file is opened by the shell, which stays inside.
            let into = format!("{list} > '{}'", marker.display());
            assert!(!run(true, &into).status.success());
            assert!(!marker.exists());
        }
        // Another setuid program stays closed.
        assert!(!run(true, "/usr/bin/top -l 1 -n 0").status.success());
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires native Seatbelt"]
fn seatbelt_controls_and_handoff() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let profile = profile(&root);
    write_and_read_controls(&profile, &root);
    process_io_contract(&profile);
    readable_check_refuses(&profile);
    loopback_stays_available(&profile);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "signals a fresh process group; run on the macOS acceptance runner only"]
fn seatbelt_termination_reaches_target_and_grandchild() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.scope_signals = true;
    termination_reach(&profile);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the disposable keychain seeded by the Seatbelt CI lane"]
fn seatbelt_denies_keychain_items_without_hiding_the_file() {
    let path = std::env::var("CK_SANDBOX_TEST_KEYCHAIN").expect("disposable CI fixture required");
    let query = [
        "/usr/bin/security",
        "find-generic-password",
        "-s",
        "ck-sandbox-fixture",
        "-w",
        &path,
    ];
    let output = Command::new(query[0]).args(&query[1..]).output().unwrap();
    assert!(
        output.status.success(),
        "fixture is not readable before sandboxing: {output:?}"
    );
    assert_eq!(output.stdout, b"disposable fixture\n");

    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.reads = ReadPolicy::DenyList;
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(&bytes, None, &[], &query);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");

    let (mut child, failure) = launcher(
        &bytes,
        None,
        &[],
        &["/bin/sh", "-c", "test -r \"$1\"", "readable", &path],
    );
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap and Landlock"]
fn bubblewrap_controls_and_handoff() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.linux_mounts = Some(Default::default());
    write_and_read_controls(&profile, &root);
    process_io_contract(&profile);
    readable_check_refuses(&profile);
    loopback_stays_available(&profile);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap and Landlock"]
fn bubblewrap_v2_read_only_files_are_exact() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.reads = ReadPolicy::DenyList;
    profile.linux_mounts = Some(Default::default());

    let private = root.join("private");
    fs::create_dir(&private).unwrap();
    profile.data_policy.deny = vec![private.clone()];
    let in_writable = profile.temp_dir.join("read-only.txt");
    let writable_sibling = profile.temp_dir.join("editable.txt");
    let in_private = private.join("read-only.txt");
    let hidden_neighbor = private.join("hidden.txt");
    for (path, contents) in [
        (&in_writable, "writable directory fixture"),
        (&writable_sibling, "editable fixture"),
        (&in_private, "private directory fixture"),
        (&hidden_neighbor, "hidden fixture"),
    ] {
        fs::write(path, contents).unwrap();
    }

    let mut rules = SandboxOptionalRules::default();
    rules
        .read_only_files
        .extend([in_writable.clone(), in_private.clone()]);
    let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    let script = r#"
import errno
import sys
from pathlib import Path

in_writable, writable_sibling, in_private, hidden_neighbor = map(Path, sys.argv[1:])
for path, original in ((in_writable, b'writable directory fixture'),
                       (in_private, b'private directory fixture')):
    assert path.read_bytes() == original, path
    try:
        path.write_bytes(b'changed')
    except OSError as error:
        assert error.errno == errno.EROFS, error
    else:
        raise AssertionError(f'mount allowed writing {path}')

assert writable_sibling.read_bytes() == b'editable fixture'
writable_sibling.write_bytes(b'sibling changed')
try:
    hidden_neighbor.read_bytes()
except FileNotFoundError:
    pass
else:
    raise AssertionError(f'private mount exposed {hidden_neighbor}')
print('read-only bind and writable sibling verified')
"#;
    let target = [
        "/usr/bin/python3",
        "-I",
        "-c",
        script,
        in_writable.to_str().unwrap(),
        writable_sibling.to_str().unwrap(),
        in_private.to_str().unwrap(),
        hidden_neighbor.to_str().unwrap(),
    ];
    let (mut child, failure) = launcher(&bytes, None, &[], &target);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        b"read-only bind and writable sibling verified\n"
    );
    assert_eq!(
        fs::read(in_writable).unwrap(),
        b"writable directory fixture"
    );
    assert_eq!(fs::read(writable_sibling).unwrap(), b"sibling changed");
    assert_eq!(fs::read(in_private).unwrap(), b"private directory fixture");
    assert_eq!(fs::read(hidden_neighbor).unwrap(), b"hidden fixture");
}

/// A root-owned file in `/etc/ssh/ssh_config.d`, removed again on drop.
#[cfg(target_os = "linux")]
struct SshInclude(PathBuf);

#[cfg(target_os = "linux")]
impl SshInclude {
    fn new(text: &str) -> Self {
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(text.as_bytes()).unwrap();
        let path = format!(
            "/etc/ssh/ssh_config.d/90-ck-sandbox-{}.conf",
            std::process::id()
        );
        let include = Self(path.into());
        let status = Command::new("sudo")
            .args(["-n", "install", "-o", "root", "-g", "root", "-m", "0644"])
            .args([source.path(), include.0.as_path()])
            .status()
            .unwrap();
        assert!(status.success(), "this case needs sudo without a password");
        include
    }
}

#[cfg(target_os = "linux")]
impl Drop for SshInclude {
    fn drop(&mut self) {
        let _ = Command::new("sudo")
            .args(["-n", "rm", "-f"])
            .arg(&self.0)
            .status();
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap, ssh and sudo; writes a file below /etc/ssh, so run it on a disposable machine only"]
fn bubblewrap_v2_user_owned_files_let_ssh_read_its_included_files() {
    use std::os::unix::fs::MetadataExt;

    let include = SshInclude::new("Host example.invalid\n  User ck-sandbox-fixture\n");
    let include = &include.0;
    // ssh checks every included file, so list the ones of the system as well.
    let included: Vec<_> = fs::read_dir(include.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|name| name == "conf"))
        .map(|path| path.canonicalize().unwrap())
        .collect();
    assert!(included.contains(include));
    assert!(included
        .iter()
        .all(|path| fs::metadata(path).unwrap().uid() == 0));

    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.reads = ReadPolicy::DenyList;
    let mut rules = SandboxOptionalRules::default();
    let run = |rules: &SandboxOptionalRules, masks: Vec<PathBuf>, target: &[&str]| {
        let mut profile = profile.clone();
        profile.linux_mounts = Some(cortexkit_sandbox::LinuxMountPolicy {
            read_masks: masks,
            ..Default::default()
        });
        let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
        let (mut child, failure) = launcher(&bytes, None, &[], target);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(read_failure(failure), "", "{output:?}");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    // A mask below /etc makes bubblewrap bind /etc again, which must not bring
    // back the files with their original owner.
    let other = vec![PathBuf::from("/etc/hosts")];
    assert!(other[0].is_file());
    let ssh = ["/usr/bin/ssh", "-G", "example.invalid"];

    let (accepted, _, stderr) = run(&rules, other.clone(), &ssh);
    assert!(!accepted, "{stderr}");
    assert!(stderr.contains("Bad owner or permissions"), "{stderr}");
    assert!(!stderr.contains("skipped="), "{stderr}");

    rules.user_owned_files = included;
    for masks in [vec![], other] {
        let (accepted, stdout, stderr) = run(&rules, masks, &ssh);
        assert!(accepted, "{stderr}");
        assert!(
            stdout.lines().any(|line| line == "user ck-sandbox-fixture"),
            "{stdout}"
        );
        assert!(!stderr.contains("skipped="), "{stderr}");
    }

    let name = include.to_str().unwrap();
    let stat = ["/usr/bin/stat", "-c", "%u %a", name];
    let (_, stdout, _) = run(&rules, vec![], &stat);
    // SAFETY: geteuid has no preconditions and cannot fail.
    assert_eq!(stdout, format!("{} 444\n", unsafe { libc::geteuid() }));

    // A mask still hides the text, and one file of the user doesn't stop the rest.
    let own = root.path().canonicalize().unwrap().join("own");
    fs::write(&own, b"own file").unwrap();
    rules.user_owned_files = vec![include.clone(), own.clone()];
    let cat = ["/bin/cat", name, own.to_str().unwrap()];
    let (read, stdout, stderr) = run(&rules, vec![include.clone()], &cat);
    assert!(read, "{stderr}");
    assert_eq!(stdout, "own file");
    let skipped = format!(
        "sandbox-launch: skipped=[user_owned_file_masked:{name},user_owned_file_not_root_owned:{}]\n",
        own.display()
    );
    assert!(stderr.ends_with(&skipped), "{stderr}");
    assert!(stderr.contains("unenforced=[]"), "{stderr}");
}

/// The text travels in a descriptor that must be closed before the target runs.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap"]
fn bubblewrap_v2_user_owned_files_leave_no_descriptor_open() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.reads = ReadPolicy::DenyList;
    profile.linux_mounts = Some(Default::default());
    let mut rules = SandboxOptionalRules::default();
    rules.user_owned_files = vec!["/etc/passwd".into()];
    let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    let executable = std::env::current_exe().unwrap();
    let target = descriptor_target_command(&executable);
    let (mut child, failure) = launcher(&bytes, None, &[], &target);
    let output = child
        .env("CK_SANDBOX_DESCRIPTOR_TARGET", "stdio")
        .env("SANDBOX_FIXTURE", "unchanged")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("skipped="), "{stderr}");
    descriptor_probe::assert_open_fds(&output, &[]);
}

/// Connects to each named socket, waits for a line on stdin, and connects again.
#[cfg(target_os = "linux")]
const SOCKET_CLIENT: &str = r#"
import os
import socket
import sys

def connect(label):
    for name in sys.argv[2:]:
        address = '\0' + name[1:] if name.startswith('@') else name
        with socket.socket(socket.AF_UNIX) as client:
            try:
                client.connect(address)
                result = 'reached'
            except OSError as error:
                result = type(error).__name__
        print(label, os.path.basename(name), result, flush=True)

if sys.argv[1]:
    open(os.path.join(sys.argv[1], 'created-by-target'), 'w').close()
connect('first')
print('ready', flush=True)
sys.stdin.readline()
connect('second')
"#;

/// Run `SOCKET_CLIENT` on `sockets`, calling `after_launch` between its two
/// rounds, and return its results and the launcher's report.
#[cfg(target_os = "linux")]
fn run_socket_client(
    profile: &SandboxProfile,
    deny_app_launch: bool,
    runtime: &Path,
    sockets: &[&str],
    after_launch: impl FnOnce(),
) -> (Vec<String>, String) {
    let mut rules = SandboxOptionalRules::default();
    rules.deny_app_launch = deny_app_launch;
    let bytes = serde_json::to_vec(&rules.with_profile(profile)).unwrap();
    let mut target = vec![
        "/usr/bin/python3",
        "-I",
        "-c",
        SOCKET_CLIENT,
        if deny_app_launch {
            runtime.to_str().unwrap()
        } else {
            ""
        },
    ];
    target.extend(sockets);
    let (mut command, failure) = launcher(&bytes, None, &[], &target);
    // The launcher reads the runtime directory from its environment, so the
    // test's folder stands in for the user's real one.
    let mut child = command
        .env("XDG_RUNTIME_DIR", runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(command);
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut results: Vec<_> = lines
        .by_ref()
        .map(Result::unwrap)
        .take_while(|line| line != "ready")
        .collect();
    after_launch();
    // A target that never started closed the pipe; the report below says why.
    let _ = child.stdin.take().unwrap().write_all(b"\n");
    results.extend(lines.map(Result::unwrap));
    let output = child.wait_with_output().unwrap();
    let report = String::from_utf8(output.stderr).unwrap();
    assert_eq!(read_failure(failure), "", "{report}");
    assert!(output.status.success(), "{report}");
    (results, report)
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap, Landlock and Python"]
fn bubblewrap_v2_app_launch_hides_session_sockets_present_or_later() {
    use std::os::unix::{fs::DirBuilderExt, net::UnixListener};

    let listen = |path: &Path| UnixListener::bind(path).unwrap();
    for deny in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut profile = profile(&root);
        profile.reads = ReadPolicy::DenyList;
        profile.linux_mounts = Some(Default::default());
        let runtime = root.join("runtime");
        fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        fs::create_dir(runtime.join("systemd")).unwrap();
        std::os::unix::fs::symlink(&runtime, root.join("alias")).unwrap();

        // `bus` appears only after launch. `private` is replaced after launch,
        // as it is when its service restarts.
        let bus = runtime.join("bus");
        let private = runtime.join("systemd/private");
        let neighbor = runtime.join("neighbor");
        let first = listen(&private);
        let _neighbor = listen(&neighbor);
        let mut later = None;
        let names = [
            bus.clone(),
            root.join("alias/bus"),
            private.clone(),
            neighbor.clone(),
        ];
        let names: Vec<_> = names.iter().map(|path| path.to_str().unwrap()).collect();
        let (results, report) = run_socket_client(&profile, deny, &runtime, &names, || {
            drop(first);
            fs::remove_file(&private).unwrap();
            later = Some([listen(&bus), listen(&private)]);
        });
        let expected = if deny {
            [
                "first bus FileNotFoundError",
                "first bus FileNotFoundError",
                "first private FileNotFoundError",
                "first neighbor reached",
                "second bus FileNotFoundError",
                "second bus FileNotFoundError",
                "second private FileNotFoundError",
                "second neighbor reached",
            ]
        } else {
            [
                "first bus FileNotFoundError",
                "first bus FileNotFoundError",
                "first private reached",
                "first neighbor reached",
                "second bus reached",
                "second bus reached",
                "second private reached",
                "second neighbor reached",
            ]
        };
        assert_eq!(results, expected, "deny_app_launch={deny}: {report}");
        assert!(
            !report.contains(runtime.to_str().unwrap()),
            "the runtime directory is fully covered: {report}"
        );
        assert!(!runtime.join("created-by-target").exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap, Landlock and Python"]
fn bubblewrap_v2_app_launch_denies_abstract_sockets_where_supported() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.reads = ReadPolicy::DenyList;
    profile.linux_mounts = Some(Default::default());
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let name = format!("ck-sandbox-abstract-{}", std::process::id());
    let _listener =
        UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    let socket = format!("@{name}");
    let connect = |profile: &SandboxProfile, deny| {
        let (results, report) = run_socket_client(profile, deny, &runtime, &[&socket], || {});
        assert_eq!(results.len(), 2, "{results:?}");
        let result = results[0].rsplit(' ').next().unwrap().to_owned();
        (result, report)
    };

    let (result, report) = connect(&profile, false);
    assert_eq!(result, "reached", "{report}");
    assert!(!report.contains("app_launch"), "{report}");

    // The kernel release that added the signal scope also added this one.
    let supported = cortexkit_sandbox::probe_native().signal_scope
        == cortexkit_sandbox::SignalScope::SameCommand;
    let (result, report) = connect(&profile, true);
    assert_eq!(
        report.contains("app_launch_abstract_sockets"),
        !supported,
        "{report}"
    );
    if supported {
        assert_eq!(result, "PermissionError", "{report}");
    } else {
        writeln!(io::stderr(), "This kernel lacks the Landlock abstract socket scope (ABI 6); checked only that it is reported as missing.").unwrap();
        assert_eq!(result, "reached", "{report}");
    }

    // A private network namespace has abstract sockets of its own.
    profile.network = NetworkPolicy::Off;
    let (result, report) = connect(&profile, true);
    assert_ne!(result, "reached", "{report}");
    assert!(!report.contains("app_launch_abstract_sockets"), "{report}");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap and Landlock"]
fn bubblewrap_default_mount_output_is_exact() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.reads = ReadPolicy::DenyList;
    let prefix = root.join("credential-prefix");
    profile.linux_mounts = Some(cortexkit_sandbox::LinuxMountPolicy {
        credential_mask_prefixes: vec![prefix.clone()],
        ..Default::default()
    });
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(&bytes, None, &[], &["/bin/echo", "mounted"]);
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"mounted\n");
    assert_eq!(read_failure(failure), "");
    assert_eq!(output.stderr, format!("sandbox-launch: reads=deny_list backend=bwrap unenforced=[credential_filename_prefix_future_entries_unenforced_on_bwrap:{}*]\n", prefix.display()).as_bytes());
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_kept_fds_with_network_off() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(root.path());
    profile.linux_mounts = Some(Default::default());
    profile.enforce_macos_read_allow_list = true;
    profile.network = NetworkPolicy::Off;
    let preflight = Command::new("/usr/bin/bwrap")
        .env("LC_ALL", "C")
        .args([
            "--unshare-user",
            "--disable-userns",
            "--unshare-net",
            "--dev-bind",
            "/",
            "/",
            "--",
            "/usr/bin/true",
        ])
        .output()
        .expect("kept-fd acceptance requires /usr/bin/bwrap");
    if preflight.status.code() == Some(1) && namespaces_blocked(&preflight.stderr) {
        writeln!(io::stderr(), "Skipping the bubblewrap descriptor handoff: unprivileged user namespaces are unavailable. Testing fail-closed launch instead.").unwrap();
        let file = File::open("/dev/null").unwrap();
        let flags = ["--keep-fd", &file.as_raw_fd().to_string()];
        let bytes = serde_json::to_vec(&profile).unwrap();
        let (mut child, failure) =
            launcher(&bytes, Some(&file), &flags, &["/bin/echo", "must not run"]);
        let output = child.output().unwrap();
        drop(child);
        assert_eq!(output.status.code(), Some(78), "{output:?}");
        assert_eq!(read_failure(failure), "network_off_unenforceable\n");
        assert!(output.stdout.is_empty(), "the target started");
        return;
    }
    assert!(preflight.status.success(), "{preflight:?}");
    assert_kept_fds(&profile);
}

/// The refusals of the build servers and of a stock Ubuntu. Another error must
/// fail the test instead of skipping it.
#[cfg(target_os = "linux")]
fn namespaces_blocked(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr);
    stderr.contains("the kernel does not allow non-privileged user namespaces")
        || stderr.trim_end() == "bwrap: setting up uid map: Permission denied"
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_network_off_blocks_tcp_and_udp() {
    // Check user namespaces independently of the network-off code. Only a
    // kernel refusal to create a user namespace skips the TCP/UDP assertions.
    let preflight = Command::new("/usr/bin/bwrap")
        .env("LC_ALL", "C")
        .current_dir("/")
        .args([
            "--unshare-user",
            "--disable-userns",
            "--dev-bind",
            "/",
            "/",
            "--",
            "/usr/bin/true",
        ])
        .output()
        .expect("network-off acceptance requires /usr/bin/bwrap");
    if preflight.status.code() == Some(1) && namespaces_blocked(&preflight.stderr) {
        writeln!(io::stderr(), "Skipping the TCP/UDP assertions: unprivileged user namespaces are unavailable. Testing fail-closed launch instead.").unwrap();
        assert_network_off_refuses_unavailable_bubblewrap();
        return;
    }
    assert!(preflight.status.success(), "{preflight:?}");

    // Connecting a UDP socket selects the host's address without sending
    // packets. The actual datagram is sent only to a listener on this host.
    let route = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    route.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).unwrap();
    let std::net::SocketAddr::V4(local) = route.local_addr().unwrap() else {
        panic!("expected an IPv4 address");
    };
    assert!(!local.ip().is_loopback());

    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.linux_mounts = Some(Default::default());
    assert_network_off(profile, *local.ip());

    let availability = probe(Path::new(env!("CARGO_BIN_EXE_ck-sandbox-launch")));
    assert_eq!(availability.network_on, Ok(()));
    assert_eq!(availability.network_off, Ok(()));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "signals a fresh process group; run on the bubblewrap acceptance runner only"]
fn bubblewrap_termination_reaches_target_and_grandchild() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.linux_mounts = Some(Default::default());
    profile.die_with_parent = true;
    profile.scope_signals = true;
    termination_reach(&profile);
}

#[test]
#[ignore = "requires native mount or Seatbelt controls"]
#[cfg(target_os = "macos")]
fn seatbelt_controls_keep_link_target_and_missing_path_read_only() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    let target = profile.temp_dir.join("editable");
    let alias = profile.temp_dir.join("control-link");
    let future = profile.temp_dir.join("future-control");
    fs::write(&target, b"original").unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    profile.case_insensitive_nested_write_denies = true;
    profile.write_deny_nested = vec![alias.clone(), future.clone()];
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(&bytes, None, &[], &["/bin/sh", "-c",
        "if (echo change > editable); then exit 81; fi; if (echo change > FUTURE-CONTROL); then exit 82; fi; if rm control-link; then exit 83; fi; echo allowed > ordinary"]);
    let output = child.current_dir(&profile.temp_dir).output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(target).unwrap(), b"original");
    assert!(alias.is_symlink());
    assert!(!future.exists());
    assert!(!profile.temp_dir.join("FUTURE-CONTROL").exists());
    assert!(profile.temp_dir.join("ordinary").exists());
}

#[test]
#[ignore = "requires active bubblewrap"]
#[cfg(target_os = "linux")]
fn bubblewrap_refuses_replaceable_read_only_control_alias() {
    use cortexkit_sandbox::LinuxMountPolicy;
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    let target = profile.temp_dir.join("editable");
    let alias = profile.temp_dir.join("control-link");
    fs::write(&target, b"original").unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    profile.linux_mounts = Some(LinuxMountPolicy {
        read_only: vec![alias],
        ..Default::default()
    });
    expect_failure(
        &serde_json::to_vec(&profile).unwrap(),
        &[],
        &["/bin/echo", "must not run"],
        "rule_rejected",
    );
    assert_eq!(fs::read(target).unwrap(), b"original");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native Landlock"]
fn landlock_direct_controls_and_handoff() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let profile = profile(&root);
    write_and_read_controls(&profile, &root);
    process_io_contract(&profile);
    readable_check_refuses(&profile);
    loopback_stays_available(&profile);
}

#[cfg(target_os = "linux")]
#[test]
fn landlock_direct_kept_fds() {
    let root = tempfile::tempdir().unwrap();
    assert_kept_fds(&profile(root.path()));
}

#[cfg(target_os = "linux")]
#[test]
fn landlock_network_off_refuses_direct_launch() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.network = NetworkPolicy::Off;
    expect_failure(
        &serde_json::to_vec(&profile).unwrap(),
        &[],
        &["/bin/echo", "must not run"],
        "network_off_unenforceable",
    );
}

#[cfg(target_os = "linux")]
fn assert_network_off_refuses_unavailable_bubblewrap() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.network = NetworkPolicy::Off;
    profile.linux_mounts = Some(Default::default());
    for fallback in [
        cortexkit_sandbox::LandlockFallback::Refuse,
        cortexkit_sandbox::LandlockFallback::Degrade,
    ] {
        profile.landlock_fallback = fallback;
        expect_failure(
            &serde_json::to_vec(&profile).unwrap(),
            &[],
            &["/bin/echo", "must not run"],
            "network_off_unenforceable",
        );
    }

    let availability = probe(Path::new(env!("CARGO_BIN_EXE_ck-sandbox-launch")));
    assert_eq!(availability.network_on, Ok(()));
    assert_eq!(
        availability.network_off,
        Err(FailureReason::NetworkOffUnenforceable)
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native Landlock"]
fn landlock_direct_listing_does_not_grant_file_reads() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    let directory = profile.temp_dir.clone();
    let public = directory.join("public");
    let private = directory.join("private");
    fs::write(&public, "visible contents").unwrap();
    fs::write(&private, "contents must stay hidden").unwrap();
    profile.read_allow.retain(|path| path != &directory);
    profile.read_allow.push(public);
    profile.read_deny.push(private);
    profile.list_directories.push(directory.clone());
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(
        &bytes,
        None,
        &[],
        &[
            "/bin/sh",
            "-c",
            "ls . && cat public || exit 81; if cat private; then exit 82; fi",
        ],
    );
    let output = child.current_dir(directory).output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.lines().any(|line| line == "private"));
    assert!(stdout.contains("visible contents"));
    assert!(!stdout.contains("contents must stay hidden"));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap and Python"]
fn bubblewrap_mount_namespace_blocks_peer_metadata() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.reads = ReadPolicy::DenyList;
    profile.linux_mounts = Some(Default::default());
    let peer = std::process::id().to_string();
    let code = r#"
import errno, os, sys
path = '/proc/' + sys.argv[1] + '/ns/mnt'
assert os.readlink('/proc/self/ns/mnt').startswith('mnt:[')
try:
    os.readlink(path)
except OSError as error:
    assert error.errno in (errno.EACCES, errno.EPERM, errno.ENOENT), error
else:
    raise AssertionError('the parent mount namespace was readable')
"#;
    assert!(fs::read_link(format!("/proc/{peer}/ns/mnt")).is_ok());
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut child, failure) = launcher(
        &bytes,
        None,
        &[],
        &["/usr/bin/python3", "-I", "-B", "-c", code, &peer],
    );
    let output = child.output().unwrap();
    drop(child);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Landlock and absent or namespace-blocked bubblewrap"]
fn landlock_fallback_is_opt_in_and_only_skips_mount_checks() {
    use cortexkit_sandbox::LandlockFallback;

    assert_network_off_refuses_unavailable_bubblewrap();
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let mut profile = profile(&root);
    profile.linux_mounts = Some(Default::default());
    let check = profile.temp_dir.join("mount-only-check");
    fs::write(&check, b"fixture").unwrap();
    profile.denied_when_mounts_apply.push(check.clone());

    let bytes = serde_json::to_vec(&profile).unwrap();
    let reason = if Path::new("/usr/bin/bwrap").exists() {
        "user_namespaces_blocked"
    } else {
        "bubblewrap_missing"
    };
    expect_failure(&bytes, &[], &["/bin/echo", "must not run"], reason);

    profile.landlock_fallback = LandlockFallback::Degrade;
    profile.reads = ReadPolicy::DenyList;
    let masked = root.join("mount-only-directory");
    fs::create_dir(&masked).unwrap();
    profile.linux_mounts.as_mut().unwrap().no_search_dirs = vec![masked.clone()];
    let bytes = serde_json::to_vec(&profile).unwrap();
    let (mut command, failure) =
        launcher(&bytes, None, &[], &["/bin/cat", check.to_str().unwrap()]);
    let output = command.output().unwrap();
    drop(command);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"fixture");
    let dropped = format!(
        "denied_when_mounts_apply:{},mask:{}",
        check.display(),
        masked.display()
    );
    let entries = if reason == "bubblewrap_missing" {
        format!("bubblewrap_missing,{dropped}")
    } else {
        format!("{dropped},user_namespaces_blocked")
    };
    assert_eq!(
        output.stderr,
        format!("sandbox-launch: profile=deny_list unenforced=[{entries}] (bubblewrap unavailable; using direct Landlock)\n").as_bytes()
    );

    profile.must_be_denied_after_apply.push(check);
    expect_failure(
        &serde_json::to_vec(&profile).unwrap(),
        &[],
        &["/bin/echo", "must not run"],
        "deny_check_failed",
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires native Seatbelt"]
fn seatbelt_target_exec_failures() {
    let root = tempfile::tempdir().unwrap();
    assert_target_exec_failures(&profile(&root.path().canonicalize().unwrap()));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires active bubblewrap and Landlock"]
fn bubblewrap_target_exec_failures() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.linux_mounts = Some(Default::default());
    assert_target_exec_failures(&profile);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native Landlock"]
fn landlock_direct_target_exec_failures() {
    let root = tempfile::tempdir().unwrap();
    assert_target_exec_failures(&profile(&root.path().canonicalize().unwrap()));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Landlock and absent or namespace-blocked bubblewrap"]
fn landlock_fallback_target_exec_failures() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = profile(&root.path().canonicalize().unwrap());
    profile.linux_mounts = Some(Default::default());
    profile.landlock_fallback = cortexkit_sandbox::LandlockFallback::Degrade;
    assert_target_exec_failures(&profile);
}
