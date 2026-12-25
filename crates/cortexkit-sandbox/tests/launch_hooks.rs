#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> std::process::ExitCode {
    unix::run()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "support/descriptor_target.rs"]
mod descriptor_probe;

// The executable re-enters at main, without the test harness creating a
// second thread or owning descriptors that the launcher closes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    #[cfg(target_os = "linux")]
    use cortexkit_sandbox::NativeBackend;
    use cortexkit_sandbox::{
        probe_native, run_launcher_with, AppliedChecks, DenyChecks, HookError, InnerFailure,
        LaunchError, LaunchEvent, LaunchHooks, LaunchPhase, MountPlan, ReadPolicy, ReasonDelivery,
        SandboxProfile,
    };
    use std::fs::File;
    use std::io::{self, BufRead, BufReader, Read, Seek, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, ExitCode, Output, Stdio};

    const OUTER: &str = "--hooks-child-outer";
    const INNER: &str = "--hooks-child-inner";
    const MISMATCH: &str = "--hooks-child-mismatch";
    const DESCRIPTOR_TARGET: &str = "--hooks-descriptor-target";
    #[cfg(target_os = "linux")]
    const KEY_TARGET: &str = "--hooks-key-target";
    type TestCase = (&'static str, fn() -> bool);

    pub fn run() -> ExitCode {
        let mut args = std::env::args_os().skip(1);
        let first = args.next();
        if first.as_deref().is_some_and(|arg| arg == DESCRIPTOR_TARGET) {
            super::descriptor_probe::report_open_fds();
            return ExitCode::SUCCESS;
        }
        #[cfg(target_os = "linux")]
        if first.as_deref().is_some_and(|arg| arg == KEY_TARGET) {
            print!("{}", key_memory());
            return ExitCode::SUCCESS;
        }
        if let Some(phase) = match first.as_deref().and_then(|arg| arg.to_str()) {
            Some(OUTER) => Some(LaunchPhase::Outer),
            Some(INNER | MISMATCH) => Some(LaunchPhase::Inner),
            _ => None,
        } {
            if phase == LaunchPhase::Inner && std::env::var_os("CK_HOOK_EARLY_EXIT").is_some() {
                return ExitCode::from(43);
            }
            let reasons = if std::env::var_os("CK_HOOK_CALLER_REASONS").is_some() {
                ReasonDelivery::Caller
            } else {
                ReasonDelivery::FailureFd
            };
            let marker_fd = std::env::var("CK_HOOK_CALLER_FD")
                .ok()
                .map(|fd| fd.parse().unwrap());
            #[cfg(target_os = "linux")]
            if let Some(fd) = marker_fd.filter(|_| phase == LaunchPhase::Inner) {
                let expected = std::env::var_os("CK_HOOK_CALLER_FILE").unwrap();
                assert_ne!(
                    std::fs::read_link(format!("/proc/self/fd/{fd}"))
                        .ok()
                        .as_deref(),
                    Some(Path::new(&expected)),
                    "Outer caller descriptor survived re-entry"
                );
            }
            let caller_fd = marker_fd.filter(|_| phase == LaunchPhase::Outer);
            let mut hooks = Hooks { phase, caller_fd };
            // SAFETY: this is the dedicated single-threaded entry point. Its
            // trusted test parent supplied the inherited channels and arguments.
            return match unsafe {
                run_launcher_with(
                    args,
                    &[INNER.into()],
                    false,
                    phase,
                    reasons,
                    caller_fd.as_slice(),
                    &mut hooks,
                )
            } {
                Ok(()) => ExitCode::SUCCESS,
                Err(failure) => failure.exit_code,
            };
        }

        let filters: Vec<_> = first.into_iter().chain(args).collect();
        if filters.iter().any(|arg| arg == "--ignored") {
            return ExitCode::SUCCESS;
        }
        let cases: &[TestCase] = &[
            (
                "phase_mismatch_calls_failure_before_writing_reason",
                phase_mismatch_calls_failure_before_writing_reason,
            ),
            (
                "post_apply_refusal_stops_direct_launch",
                post_apply_refusal_stops_direct_launch,
            ),
            (
                "reason_delivery_mode_rejects_wrong_descriptor_option",
                reason_delivery_mode_rejects_wrong_descriptor_option,
            ),
            (
                "target_descriptor_set_matches_keep_list_in_both_reason_modes",
                target_descriptor_set_matches_keep_list_in_both_reason_modes,
            ),
            #[cfg(target_os = "linux")]
            (
                "caller_descriptor_does_not_reach_direct_landlock_target",
                caller_descriptor_does_not_reach_direct_landlock_target,
            ),
            #[cfg(target_os = "linux")]
            (
                "caller_descriptor_does_not_reach_bubblewrap_target",
                caller_descriptor_does_not_reach_bubblewrap_target,
            ),
            #[cfg(target_os = "linux")]
            (
                "caller_inner_setup_refusal_is_distinct_from_early_exit",
                caller_inner_setup_refusal_is_distinct_from_early_exit,
            ),
            #[cfg(target_os = "linux")]
            (
                "caller_bubblewrap_distinguishes_setup_and_target_outcomes",
                caller_bubblewrap_distinguishes_setup_and_target_outcomes,
            ),
            #[cfg(target_os = "linux")]
            (
                "bubblewrap_reentry_owns_its_hooks_and_forwards_failure",
                bubblewrap_reentry_owns_its_hooks_and_forwards_failure,
            ),
            #[cfg(target_os = "linux")]
            ("a_command_reaches_no_key_memory_under_landlock", || {
                a_command_reaches_no_key_memory(false)
            }),
            #[cfg(target_os = "linux")]
            ("a_command_reaches_no_key_memory_under_bubblewrap", || {
                a_command_reaches_no_key_memory(true)
            }),
            #[cfg(target_os = "linux")]
            (
                "fallback_reports_dropped_mounts_without_running_before_hook",
                fallback_reports_dropped_mounts_without_running_before_hook,
            ),
        ];
        // nextest discovers names with libtest's terse listing and runs a
        // single selected test with --exact.
        if filters.iter().any(|arg| arg == "--list") {
            for &(name, _) in cases {
                println!("{name}: test");
            }
            return ExitCode::SUCCESS;
        }
        let exact = filters.iter().any(|arg| arg == "--exact");
        let filters: Vec<_> = filters
            .iter()
            .filter_map(|arg| arg.to_str())
            .filter(|arg| !arg.starts_with('-'))
            .collect();
        let selected: Vec<_> = cases
            .iter()
            .filter(|(name, _)| {
                filters.is_empty()
                    || filters.iter().any(|&filter| {
                        if exact {
                            *name == filter
                        } else {
                            name.contains(filter)
                        }
                    })
            })
            .collect();
        println!("running {} tests", selected.len());
        let filtered = cases.len() - selected.len();
        let mut passed = 0;
        let mut skipped = 0;
        for &&(name, case) in &selected {
            if case() {
                println!("test {name} ... ok");
                passed += 1;
            } else {
                println!("test {name} ... skipped (native backend unavailable for this case)");
                skipped += 1;
            }
        }
        println!("test result: ok. {passed} passed; 0 failed; {skipped} ignored; 0 measured; {filtered} filtered out");
        ExitCode::SUCCESS
    }

    struct Hooks {
        phase: LaunchPhase,
        caller_fd: Option<i32>,
    }

    impl Hooks {
        fn assert_caller_fd(&self) {
            if let Some(fd) = self.caller_fd {
                // SAFETY: F_GETFD only inspects the supplied descriptor number.
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
                assert!(
                    flags >= 0 && flags & libc::FD_CLOEXEC != 0,
                    "caller fd must be open and sealed in the launcher"
                );
            }
        }
    }

    impl LaunchHooks for Hooks {
        fn report(&mut self, event: &LaunchEvent<'_>) {
            match event {
                LaunchEvent::BackendSelected { backend } => {
                    eprintln!("{:?}: backend {backend:?}", self.phase)
                }
                LaunchEvent::Fallback { cause, dropped, .. } => {
                    assert_eq!(dropped.len(), 3);
                    assert!(
                        dropped[0].starts_with("denied_when_mounts_apply:")
                            && dropped[0].ends_with("anchor/marker")
                    );
                    assert!(dropped[1].starts_with("mask:") && dropped[1].ends_with("/anchor"));
                    assert!(
                        dropped[2].starts_with("mask:") && dropped[2].ends_with("before-mask*")
                    );
                    eprintln!("{:?}: fallback {cause}", self.phase);
                }
                LaunchEvent::SignalScope { .. } => eprintln!("{:?}: signal", self.phase),
                LaunchEvent::LandlockReport {
                    effective_abi,
                    required_abi,
                    ..
                } => {
                    assert!(*effective_abi >= *required_abi);
                    eprintln!("{:?}: landlock", self.phase);
                }
                LaunchEvent::MountReport { .. } => eprintln!("{:?}: mounts", self.phase),
                _ => panic!("unexpected event: {event:?}"),
            }
        }

        fn before_bubblewrap(&mut self, plan: &MountPlan<'_>) -> Result<(), HookError> {
            eprintln!("{:?}: before", self.phase);
            self.assert_caller_fd();
            let Some(mask) = std::env::var_os("CK_HOOK_MASK") else {
                assert!(
                    self.caller_fd.is_some(),
                    "expected a mount or descriptor fixture"
                );
                return Ok(());
            };
            assert!(Path::new(&mask).starts_with(&plan.profile().temp_dir));
            let [prefix] = plan.policy().credential_mask_prefixes.as_slice() else {
                panic!("expected one mask prefix")
            };
            assert!(mask
                .as_encoded_bytes()
                .starts_with(prefix.as_os_str().as_encoded_bytes()));
            if std::env::var_os("CK_HOOK_BEFORE_REFUSE").is_some() {
                return Err(HookError::new("before hook refused"));
            }
            let [marker] = plan.profile().denied_when_mounts_apply.as_slice() else {
                panic!("expected one mount assertion")
            };
            let anchor = marker.parent().unwrap();
            assert_eq!(plan.policy().no_search_dirs, [anchor]);
            std::fs::create_dir(anchor)
                .and_then(|()| std::fs::write(marker, "no-search fixture"))
                .and_then(|()| std::fs::write(mask, "unmasked fixture"))
                .map_err(|error| HookError::new(error.to_string()))
        }

        fn deny_checks(&self) -> DenyChecks {
            if std::env::var_os("CK_HOOK_CALLER_CHECK").is_some() {
                DenyChecks::Caller
            } else {
                DenyChecks::Library
            }
        }

        fn after_apply(&mut self, checks: &AppliedChecks<'_>) -> Result<(), HookError> {
            eprintln!("{:?}: after", self.phase);
            self.assert_caller_fd();
            if let Some(path) = std::env::var_os("CK_HOOK_CALLER_CHECK") {
                assert_eq!(checks.must_be_denied, [Path::new(&path)]);
                assert!(checks.denied_when_mounts_apply.is_none());
                assert_eq!(std::fs::read(&path).unwrap(), b"readable fixture");
                return Err(HookError::new("caller deny check found a readable path"));
            }
            if let Some(mask) = std::env::var_os("CK_HOOK_MASK") {
                assert_eq!(
                    std::fs::read(mask).unwrap(),
                    b"",
                    "snapshot missed the new mask source"
                );
            }
            if std::env::var_os("CK_HOOK_AFTER_REFUSE").is_some() {
                return Err(HookError::new("local-only after hook detail"));
            }
            if let Ok(fd) = std::env::var("CK_HOOK_CLOSE_KEPT_FD") {
                assert_eq!(self.phase, LaunchPhase::Inner);
                // Force the final inheritance step to fail after this hook succeeds.
                assert_eq!(unsafe { libc::close(fd.parse().unwrap()) }, 0);
            }
            Ok(())
        }

        fn on_failure(&mut self, error: &LaunchError) -> ExitCode {
            assert_eq!(error.phase, self.phase);
            eprintln!(
                "{:?}: failure {}: {}",
                error.phase, error.reason, error.detail
            );
            if std::env::var_os("CK_HOOK_FAILURE_GATE").is_some() {
                let _ = io::stdin().read(&mut [0]).unwrap();
            }
            if error.phase == LaunchPhase::Inner
                && error.reason == cortexkit_sandbox::FailureReason::TargetExecFailed
            {
                return ExitCode::from(1);
            }
            match error.phase {
                LaunchPhase::Outer => ExitCode::from(42),
                LaunchPhase::Inner => ExitCode::from(43),
                _ => unreachable!(),
            }
        }

        fn on_inner_failure(&mut self, failure: &InnerFailure) -> ExitCode {
            assert_eq!(self.phase, LaunchPhase::Outer);
            self.assert_caller_fd();
            eprintln!(
                "Outer: inner failure {} ({}) reported={}",
                failure.reason, failure.status, failure.reported
            );
            if let Some(fd) = self.caller_fd {
                let marker = b"setup failure";
                // The caller-owned file is still open only in this process.
                let written = unsafe { libc::write(fd, marker.as_ptr().cast(), marker.len()) };
                assert_eq!(written, marker.len() as isize);
            }
            ExitCode::from(52)
        }
    }

    fn profile(root: &Path) -> SandboxProfile {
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
        profile.scope_signals = true;
        profile
    }

    fn launcher(
        profile: &SandboxProfile,
        mode: &str,
        target: &[&str],
    ) -> (Command, io::PipeReader) {
        launcher_with_descriptors(profile, mode, target, true, None, None)
    }

    fn launcher_with_descriptors(
        profile: &SandboxProfile,
        mode: &str,
        target: &[&str],
        external: bool,
        caller: Option<File>,
        kept: Option<File>,
    ) -> (Command, io::PipeReader) {
        let mut input = tempfile::tempfile().unwrap();
        let setup = !external && mode == INNER;
        if setup {
            // Exercise the real Inner setup and exec without a mount namespace.
            serde_json::to_writer(
                &mut input,
                &serde_json::json!({
                    "profile": profile,
                    "unenforced": [],
                    "signals": { "ignore_int": false, "ignore_quit": false },
                }),
            )
            .unwrap();
        } else {
            serde_json::to_writer(&mut input, profile).unwrap();
        }
        input.flush().unwrap();
        input.rewind().unwrap();
        let (reader, writer) = io::pipe().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args([mode, "--profile-fd", &input.as_raw_fd().to_string()]);
        if external {
            child.args(["--failure-fd", &writer.as_raw_fd().to_string()]);
        } else {
            child.env("CK_HOOK_CALLER_REASONS", "1");
        }
        if setup {
            child.args([
                "--bwrap-inner",
                "--setup-fd",
                &writer.as_raw_fd().to_string(),
            ]);
        }
        if let Some(file) = &caller {
            child.env("CK_HOOK_CALLER_FD", file.as_raw_fd().to_string());
        }
        if let Some(file) = &kept {
            child.args(["--keep-fd", &file.as_raw_fd().to_string()]);
        }
        child.arg("--").args(target);
        // SAFETY: The closure owns the files through spawn, and in the child
        // only uses async-signal-safe fcntl to change their descriptor flags.
        unsafe {
            child.pre_exec(move || {
                for fd in [
                    Some(input.as_raw_fd()),
                    (external || setup).then(|| writer.as_raw_fd()),
                    caller.as_ref().map(AsRawFd::as_raw_fd),
                    kept.as_ref().map(AsRawFd::as_raw_fd),
                ]
                .into_iter()
                .flatten()
                {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        (child, reader)
    }

    fn output(mut command: Command, mut pipe: io::PipeReader) -> (Output, String) {
        let output = command.output().unwrap();
        drop(command);
        let mut reason = String::new();
        pipe.read_to_string(&mut reason).unwrap();
        (output, reason)
    }

    fn phase_mismatch_calls_failure_before_writing_reason() -> bool {
        let root = tempfile::tempdir().unwrap();
        let (mut command, mut pipe) = launcher(
            &profile(root.path()),
            MISMATCH,
            &["/bin/echo", "must not run"],
        );
        command
            .env("CK_HOOK_FAILURE_GATE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        drop(command);
        let mut diagnostic = String::new();
        BufReader::new(child.stderr.as_mut().unwrap())
            .read_line(&mut diagnostic)
            .unwrap();
        assert_eq!(diagnostic, "Inner: failure profile_invalid: launcher phase does not match the re-entry arguments\n");
        assert_eq!(
            unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) },
            0
        );
        let before = pipe.read(&mut [0]).unwrap_err();
        assert_eq!(before.kind(), io::ErrorKind::WouldBlock);
        drop(child.stdin.take());
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(43));
        assert!(output.stdout.is_empty());
        let mut reason = String::new();
        pipe.read_to_string(&mut reason).unwrap();
        assert_eq!(reason, "profile_invalid\n");
        true
    }

    fn reason_delivery_mode_rejects_wrong_descriptor_option() -> bool {
        let root = tempfile::tempdir().unwrap();
        let profile = profile(root.path());
        let target = ["/bin/echo", "must not run"];
        let (mut child, pipe) = launcher(&profile, OUTER, &target);
        child.env("CK_HOOK_CALLER_REASONS", "1");
        let (out, reason) = output(child, pipe);
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(out.stderr, b"Outer: failure profile_invalid: --failure-fd is forbidden with caller-owned reason delivery\n");
        assert!(reason.is_empty() && out.stdout.is_empty());

        let (mut child, pipe) =
            launcher_with_descriptors(&profile, OUTER, &target, false, None, None);
        child.env_remove("CK_HOOK_CALLER_REASONS");
        let (out, reason) = output(child, pipe);
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(
            out.stderr,
            b"Outer: failure profile_invalid: reason delivery requires --failure-fd\n"
        );
        assert!(reason.is_empty() && out.stdout.is_empty());
        true
    }

    fn target_descriptor_set_matches_keep_list_in_both_reason_modes() -> bool {
        let root = tempfile::tempdir().unwrap();
        let mut profile = profile(root.path());
        if cfg!(target_os = "macos") {
            profile.reads = ReadPolicy::AllowList;
            profile.enforce_macos_read_allow_list = true;
            profile.network = cortexkit_sandbox::NetworkPolicy::Off;
        }
        let executable = std::env::current_exe().unwrap();
        let target = [executable.to_str().unwrap(), DESCRIPTOR_TARGET];
        let cases = [
            (OUTER, true, ""),
            (OUTER, false, ""),
            // Exercise the private setup channel even without a mount namespace.
            #[cfg(target_os = "linux")]
            (INNER, false, "C"),
        ];
        for (phase, failure_fd, expected_channel) in cases {
            let kept = File::open("/dev/null").unwrap();
            let kept_fd = kept.as_raw_fd();
            let caller = (phase == OUTER).then(|| File::open("/dev/null").unwrap());
            let (child, channel) =
                launcher_with_descriptors(&profile, phase, &target, failure_fd, caller, Some(kept));
            let (out, message) = output(child, channel);
            assert!(
                out.status.success(),
                "{phase}, failure fd={failure_fd}: {out:?}"
            );
            assert_eq!(message, expected_channel, "{out:?}");
            super::descriptor_probe::assert_open_fds(&out, &[kept_fd]);
        }
        true
    }

    fn post_apply_refusal_stops_direct_launch() -> bool {
        let support = probe_native();
        if support.backend.is_err() {
            assert!(
                std::env::var_os("CK_HOOK_REQUIRE_BACKEND").is_none(),
                "{support:?}"
            );
            return false;
        }
        let root = tempfile::tempdir().unwrap();
        let profile = profile(root.path());
        let (mut command, pipe) = launcher(&profile, OUTER, &["/bin/echo", "must not run"]);
        command.env("CK_HOOK_AFTER_REFUSE", "1");
        let (out, reason) = output(command, pipe);
        let events = if cfg!(target_os = "linux") {
            "Outer: backend Landlock\nOuter: signal\nOuter: landlock\nOuter: after\n"
        } else {
            "Outer: backend Seatbelt\nOuter: signal\nOuter: after\n"
        };
        assert_eq!(
            out.stderr,
            format!("{events}Outer: failure deny_check_failed: local-only after hook detail\n")
                .into_bytes()
        );
        assert_eq!(reason, "deny_check_failed\n");
        assert_eq!(out.status.code(), Some(42));
        assert!(out.stdout.is_empty());

        let missing = root.path().join("does-not-exist");
        let (command, pipe) = launcher(&profile, OUTER, &[missing.to_str().unwrap()]);
        let (out, reason) = output(command, pipe);
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(reason, "target_exec_failed\n");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.starts_with(&format!(
                "{events}Outer: failure target_exec_failed: failed to exec target {}: ",
                missing.display()
            )),
            "{stderr}"
        );

        let mut profile = profile;
        let readable = root.path().canonicalize().unwrap().join("readable");
        std::fs::write(&readable, b"readable fixture").unwrap();
        profile.must_be_denied_after_apply = vec![readable.clone()];
        let (mut child, pipe) = launcher(&profile, OUTER, &["/bin/echo", "must not run"]);
        child.env("CK_HOOK_CALLER_CHECK", readable);
        let (out, reason) = output(child, pipe);
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(out.stderr, format!("{events}Outer: failure deny_check_failed: caller deny check found a readable path\n").as_bytes());
        assert_eq!(reason, "deny_check_failed\n");
        assert!(out.stdout.is_empty());
        true
    }

    #[cfg(target_os = "linux")]
    fn mount_fixture(root: &Path) -> SandboxProfile {
        let mut profile = profile(root);
        profile.linux_mounts = Some(cortexkit_sandbox::LinuxMountPolicy {
            credential_mask_prefixes: vec![root.join("before-mask")],
            no_search_dirs: vec![root.join("anchor")],
            ..Default::default()
        });
        profile.denied_when_mounts_apply = vec![root.join("anchor/marker")];
        profile.landlock_fallback = cortexkit_sandbox::LandlockFallback::Degrade;
        profile
    }

    #[cfg(target_os = "linux")]
    fn bubblewrap_reentry_owns_its_hooks_and_forwards_failure() -> bool {
        let support = probe_native();
        if support.backend != Ok(NativeBackend::Bubblewrap) {
            assert!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref() != Ok("bubblewrap"),
                "{support:?}"
            );
            return false;
        }
        let root = tempfile::tempdir().unwrap();
        let profile = mount_fixture(root.path());
        let mask = root.path().join("before-mask-file");
        let (mut command, pipe) = launcher(&profile, OUTER, &["/bin/echo", "must not run"]);
        command
            .env("CK_HOOK_MASK", &mask)
            .env("CK_HOOK_BEFORE_REFUSE", "1");
        let (out, reason) = output(command, pipe);
        assert_eq!(out.stderr, b"Outer: backend Bubblewrap\nOuter: before\nOuter: failure rule_rejected: before hook refused\n");
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(reason, "rule_rejected\n");
        assert!(out.stdout.is_empty());
        assert!(!mask.exists());

        let (mut command, pipe) = launcher(&profile, OUTER, &["/bin/echo", "must not run"]);
        command
            .env("CK_HOOK_MASK", mask)
            .env("CK_HOOK_AFTER_REFUSE", "1");
        let (out, reason) = output(command, pipe);
        assert_eq!(out.stderr, b"Outer: backend Bubblewrap\nOuter: before\nInner: signal\nInner: landlock\nInner: mounts\nInner: after\nInner: failure deny_check_failed: local-only after hook detail\nOuter: inner failure deny_check_failed (exit status: 43) reported=true\n");
        assert_eq!(out.status.code(), Some(52));
        assert_eq!(reason, "deny_check_failed\n");
        assert!(out.stdout.is_empty());
        true
    }

    #[cfg(target_os = "linux")]
    fn caller_descriptor_does_not_reach_direct_landlock_target() -> bool {
        let support = probe_native();
        if support.backend.is_err() {
            assert_ne!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
                Ok("landlock"),
                "{support:?}"
            );
            return false;
        }
        assert_caller_descriptor_is_local(false);
        true
    }

    #[cfg(target_os = "linux")]
    fn caller_descriptor_does_not_reach_bubblewrap_target() -> bool {
        let support = probe_native();
        if support.backend != Ok(NativeBackend::Bubblewrap) {
            assert_ne!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
                Ok("bubblewrap"),
                "{support:?}"
            );
            return false;
        }
        assert_caller_descriptor_is_local(true);
        true
    }

    #[cfg(target_os = "linux")]
    fn assert_caller_descriptor_is_local(mounts: bool) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut profile = profile(&root);
        if mounts {
            profile.linux_mounts = Some(Default::default());
        }
        let marker = root.join("caller-only");
        let file = File::create(&marker).unwrap();
        let target = [
            "/bin/bash",
            "-c",
            r#"
                saw_stdout=no
                for descriptor in /proc/$$/fd/*; do
                    destination=$(readlink "$descriptor") || continue
                    if [ "$destination" = "$1" ]; then exit 90; fi
                    if [ "$descriptor" = "/proc/$$/fd/1" ]; then saw_stdout=yes; fi
                done
                [ "$saw_stdout" = yes ] || exit 91
                printf 'no caller descriptor\n'
            "#,
            "descriptor inventory",
            marker.to_str().unwrap(),
        ];
        let (mut child, pipe) =
            launcher_with_descriptors(&profile, OUTER, &target, false, Some(file), None);
        child.env("CK_HOOK_CALLER_FILE", &marker);
        let (out, reason) = output(child, pipe);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(out.stdout, b"no caller descriptor\n");
        assert!(reason.is_empty());
    }

    #[cfg(target_os = "linux")]
    fn caller_inner_setup_refusal_is_distinct_from_early_exit() -> bool {
        let support = probe_native();
        if support.backend.is_err() {
            assert_ne!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
                Ok("landlock"),
                "{support:?}"
            );
            return false;
        }
        assert_caller_setup_and_target_outcomes(INNER);
        true
    }

    #[cfg(target_os = "linux")]
    fn caller_bubblewrap_distinguishes_setup_and_target_outcomes() -> bool {
        let support = probe_native();
        if support.backend != Ok(NativeBackend::Bubblewrap) {
            assert_ne!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
                Ok("bubblewrap"),
                "{support:?}"
            );
            return false;
        }
        assert_caller_setup_and_target_outcomes(OUTER);
        true
    }

    #[cfg(target_os = "linux")]
    fn assert_caller_setup_and_target_outcomes(mode: &str) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut profile = profile(&root);
        if mode == OUTER {
            profile.linux_mounts = Some(Default::default());
        }
        let marker = root.join("caller-marker");
        let missing = root.join("missing-target");
        type OutcomeCase<'a> = (&'static str, &'a [&'a str], i32, &'static str, Option<bool>);
        let cases: &[OutcomeCase<'_>] = &[
            (
                "refused",
                &["/bin/echo", "must not run"],
                43,
                "F",
                Some(true),
            ),
            ("early", &["/bin/echo", "must not run"], 43, "", Some(false)),
            (
                "kept fd",
                &["/bin/echo", "must not run"],
                43,
                "F",
                Some(true),
            ),
            ("exec", &[missing.to_str().unwrap()], 1, "C", None),
            (
                "target",
                &["/bin/sh", "-c", "echo target ran; exit 78"],
                78,
                "C",
                None,
            ),
        ];
        for &(case, target, status, setup_bytes, reported) in cases {
            let caller = (mode == OUTER).then(|| File::create(&marker).unwrap());
            let kept = (case == "kept fd").then(|| tempfile::tempfile().unwrap());
            let kept_fd = kept.as_ref().map(AsRawFd::as_raw_fd);
            let (mut child, pipe) =
                launcher_with_descriptors(&profile, mode, target, false, caller, kept);
            match case {
                "refused" => child.env("CK_HOOK_AFTER_REFUSE", "1"),
                "early" => child.env("CK_HOOK_EARLY_EXIT", "1"),
                "kept fd" => child.env("CK_HOOK_CLOSE_KEPT_FD", kept_fd.unwrap().to_string()),
                _ => &mut child,
            };
            child.env("CK_HOOK_CALLER_FILE", &marker);
            let (out, bytes) = output(child, pipe);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let local_failure = match case {
                "refused" => Some("Inner: failure deny_check_failed: local-only after hook detail"),
                "kept fd" => Some("Inner: failure rule_rejected: cannot inherit kept descriptors:"),
                "exec" => Some("Inner: failure target_exec_failed: failed to exec target"),
                _ => None,
            };
            assert_eq!(
                stderr
                    .lines()
                    .any(|line| line.starts_with("Inner: failure ")),
                local_failure.is_some(),
                "{case}: {stderr}"
            );
            if let Some(prefix) = local_failure {
                assert!(
                    stderr.lines().any(|line| line.starts_with(prefix)),
                    "{case}: {stderr}"
                );
            }
            let expected_stdout: &[u8] = if case == "target" {
                b"target ran\n"
            } else {
                b""
            };
            assert_eq!(out.stdout, expected_stdout, "{case}: {out:?}");
            if mode == INNER {
                assert_eq!(out.status.code(), Some(status), "{case}: {out:?}");
                assert_eq!(bytes, setup_bytes, "{case}: private setup pipe");
            } else {
                assert!(bytes.is_empty(), "{case}: unexpected public reason");
                let expected_status = if reported.is_some() { 52 } else { status };
                assert_eq!(out.status.code(), Some(expected_status), "{case}: {out:?}");
                let outer_failure = reported.map(|reported| {
                    format!("Outer: inner failure rule_rejected (exit status: {status}) reported={reported}")
                });
                assert_eq!(
                    stderr
                        .lines()
                        .find(|line| line.starts_with("Outer: inner failure ")),
                    outer_failure.as_deref(),
                    "{case}: {stderr}"
                );
                let expected_marker: &[u8] = if reported.is_some() {
                    b"setup failure"
                } else {
                    b""
                };
                assert_eq!(std::fs::read(&marker).unwrap(), expected_marker, "{case}");
            }
        }
    }

    /// What this process gets from the three calls for the kernel's key memory, and how many
    /// system call filters it has. The calls ask for harmless things: the session's keyring,
    /// a key that doesn't exist, and a key of a kind that doesn't exist.
    #[cfg(target_os = "linux")]
    fn key_memory() -> String {
        let (kind, name) = (c"ck-no-such-kind".as_ptr(), c"ck-no-such-key".as_ptr());
        let nothing = std::ptr::null::<libc::c_void>();
        let error = |answer: libc::c_long| match answer {
            0.. => 0,
            _ => io::Error::last_os_error().raw_os_error().unwrap(),
        };
        // SAFETY: the calls only read the two strings, which live as long as the program.
        let answers = unsafe {
            [
                error(libc::syscall(libc::SYS_keyctl, 0, -3, 0)),
                error(libc::syscall(libc::SYS_request_key, kind, name, nothing, 0)),
                error(libc::syscall(libc::SYS_add_key, kind, name, nothing, 0, -3)),
            ]
        };
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let filters = status
            .lines()
            .find_map(|line| line.strip_prefix("Seccomp_filters:"))
            .map_or("0", str::trim);
        format!("{answers:?} {filters}")
    }

    #[cfg(target_os = "linux")]
    fn a_command_reaches_no_key_memory(mounts: bool) -> bool {
        let support = probe_native();
        let (backend, required) = if mounts {
            (NativeBackend::Bubblewrap, "bubblewrap")
        } else {
            (NativeBackend::Landlock, "landlock")
        };
        let available = support.backend == Ok(backend) || !mounts && support.backend.is_ok();
        if !available {
            assert_ne!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
                Ok(required),
                "{support:?}"
            );
            return false;
        }
        let root = tempfile::tempdir().unwrap();
        let profile = if mounts {
            mount_fixture(root.path())
        } else {
            profile(root.path())
        };
        let executable = std::env::current_exe().unwrap();
        let target = [executable.to_str().unwrap(), KEY_TARGET];
        let (mut command, pipe) = launcher(&profile, OUTER, &target);
        if mounts {
            // The hooks of this test program make the fixture's files under this name.
            command.env("CK_HOOK_MASK", root.path().join("before-mask-file"));
        }
        let (out, reason) = output(command, pipe);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(reason, "");
        let said = String::from_utf8(out.stdout).unwrap();
        let (answers, filters) = said.rsplit_once(' ').unwrap();
        assert_eq!(answers, format!("{:?}", [libc::EPERM; 3]));
        // A test machine can refuse the calls itself. So the command must have a filter more
        // than this process.
        let own = key_memory();
        let own: u32 = own.rsplit_once(' ').unwrap().1.parse().unwrap();
        let filters: u32 = filters.parse().unwrap();
        assert!(
            filters > own,
            "{filters} filters, and {own} without the launcher"
        );
        true
    }

    #[cfg(target_os = "linux")]
    fn fallback_reports_dropped_mounts_without_running_before_hook() -> bool {
        let support = probe_native();
        if support.backend != Ok(NativeBackend::Landlock) {
            assert!(
                std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref() != Ok("landlock"),
                "{support:?}"
            );
            return false;
        }
        let root = tempfile::tempdir().unwrap();
        let (command, pipe) = launcher(
            &mount_fixture(root.path()),
            OUTER,
            &["/bin/echo", "ran confined"],
        );
        let (out, reason) = output(command, pipe);
        let cause = if Path::new("/usr/bin/bwrap").exists() {
            "user_namespaces_blocked"
        } else {
            "bubblewrap_missing"
        };
        assert_eq!(out.stderr, format!("Outer: backend Landlock\nOuter: fallback {cause}\nOuter: signal\nOuter: landlock\nOuter: after\n").into_bytes());
        assert_eq!(reason, "");
        assert!(out.status.success());
        assert_eq!(out.stdout, b"ran confined\n");
        true
    }
}
