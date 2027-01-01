#![cfg(all(any(unix, windows), feature = "runner-test-fixture"))]

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use cortexkit_doctor::runner::{self, Cancel, Crash, Limits, Options, RunError};
use cortexkit_doctor::{
    DecodeError, Finding, FixOutput, FixResult, LogSource, Manifest, Mode, ModuleId, Template,
    MAX_OUTPUT_BYTES,
};

#[path = "support/runner_fix_progress.rs"]
mod fix_progress;
#[cfg(unix)]
#[path = "support/runner_terminal.rs"]
mod terminal;
#[cfg(windows)]
#[path = "support/runner_windows.rs"]
mod windows;

struct Fixture {
    _scratch: tempfile::TempDir,
    data: PathBuf,
    config: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let data = scratch.path().join("data");
        let config = scratch.path().join("config");
        let state = scratch.path().join("state");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&config).unwrap();
        fs::create_dir(&state).unwrap();
        Self {
            _scratch: scratch,
            data,
            config,
            state,
        }
    }

    fn program(&self, mode: &str) -> PathBuf {
        let source = env!("CARGO_BIN_EXE_cortexkit-doctor-runner-fixture");
        let target = self._scratch.path().join(program_name(mode));
        // A concurrent fork can inherit an open copy's write descriptor and
        // cause exec to fail with "Text file busy". Keep the mode in argv[0]
        // without opening the executable for writing.
        if !target.exists() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(source, &target).unwrap();
            #[cfg(windows)]
            if fs::hard_link(source, &target).is_err() {
                fs::copy(source, &target).unwrap();
            }
        }
        target
    }

    fn options(&self) -> Options {
        Options::new()
            .with_data_home(&self.data)
            .with_config_home(&self.config)
            .with_state_home(&self.state)
    }

    #[cfg(unix)]
    fn start(&self) -> Start {
        let line = fs::read_to_string(self.data.join("start")).unwrap();
        let parts: Vec<_> = line.split_whitespace().collect();
        Start {
            pid: parts[0].parse().unwrap(),
            pgid: parts[1].parse().unwrap(),
            sid: parts[2].parse().unwrap(),
            tty: parts[3].parse().unwrap(),
            blocked: parts[4].parse().unwrap(),
        }
    }
}

fn program_name(mode: &str) -> String {
    format!("{mode}{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(unix)]
#[derive(Debug)]
struct Start {
    pid: libc::pid_t,
    pgid: libc::pid_t,
    sid: libc::pid_t,
    tty: bool,
    blocked: bool,
}

fn fix(program: &Path, finding: &Finding, options: &Options) -> Result<FixOutput, RunError> {
    let plan = finding.fix().plan().unwrap();
    runner::fix(
        program,
        finding.id(),
        plan.digest(),
        plan.timeout_ms(),
        Mode::Quick,
        options,
    )
}

fn finding(program: &Path, options: &Options) -> Finding {
    runner::check(program, Mode::Quick, options)
        .unwrap()
        .findings()[0]
        .clone()
}

#[test]
fn runner_helper_exit_and_output_precedence() {
    let fixture = Fixture::new();
    let mut limits = Limits::default();
    limits.check = Duration::from_secs(6);
    let options = fixture.options().with_limits(limits);

    let start = Instant::now();
    assert_eq!(
        finding(&fixture.program("probe"), &options).id().as_str(),
        "history.backlog"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "waited for grace after EOF"
    );
    #[cfg(unix)]
    let abort = RunError::Crashed(Crash::Signal(6));
    #[cfg(windows)]
    let abort = RunError::Crashed(Crash::ExitCode(0xc000_0005u32 as i32));
    for (mode, expected) in [
        ("abort", abort),
        ("exit3-text", RunError::Crashed(Crash::ExitCode(3))),
        (
            "extra-output",
            RunError::InvalidOutput(DecodeError::ExtraOutput),
        ),
        ("oversized", RunError::InvalidOutput(DecodeError::TooLarge)),
    ] {
        let start = Instant::now();
        assert_eq!(
            runner::check(fixture.program(mode), Mode::Quick, &options),
            Err(expected)
        );
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{mode} waited for the deadline"
        );
    }
    assert_eq!(
        runner::manifest(fixture.program("exit3"), &options),
        Err(RunError::NoDoctor)
    );
    assert_eq!(
        runner::manifest(fixture.program("exit3-text"), &options),
        Err(RunError::Crashed(Crash::ExitCode(3)))
    );
    #[cfg(unix)]
    let manifest_abort = abort;
    #[cfg(windows)]
    let manifest_abort = RunError::NoDoctor;
    assert_eq!(
        runner::manifest(fixture.program("abort"), &options),
        Err(manifest_abort)
    );
}

#[test]
fn runner_helper_check_no_doctor_requires_empty_usage_error() {
    let fixture = Fixture::new();
    let options = fixture.options();
    let finding = finding(&fixture.program("probe"), &options);
    for (mode, code, check_error) in [
        ("exit2", 2, RunError::NoDoctor),
        ("exit101", 101, RunError::Crashed(Crash::ExitCode(101))),
    ] {
        let program = fixture.program(mode);
        assert_eq!(
            runner::check(&program, Mode::Quick, &options),
            Err(check_error),
            "{mode}"
        );
        assert_eq!(
            runner::manifest(&program, &options),
            Err(RunError::NoDoctor)
        );
        assert_eq!(
            fix(&program, &finding, &options),
            Err(RunError::Crashed(Crash::ExitCode(code)))
        );
    }
    assert_eq!(
        runner::check(fixture.program("exit2-text"), Mode::Quick, &options),
        Err(RunError::Crashed(Crash::ExitCode(2)))
    );
}

#[test]
fn runner_helper_full_check_does_not_retry_older_helper() {
    let fixture = Fixture::new();
    let program = fixture.program("quick-only");
    let options = fixture.options();
    assert!(runner::check(&program, Mode::Quick, &options).is_ok());
    assert_eq!(
        runner::check(&program, Mode::Full, &options),
        Err(RunError::NoDoctor)
    );
}

#[test]
fn runner_helper_full_check_uses_full_deadline() {
    let fixture = Fixture::new();
    let program = fixture.program("full-only");
    let mut limits = Limits::default();
    limits.check = Duration::from_secs(6);
    limits.full_check = Duration::from_millis(100);
    limits.term_to_kill = Duration::ZERO;
    let options = fixture.options().with_limits(limits);
    assert_eq!(
        runner::check(&program, Mode::Full, &options),
        Err(RunError::TimedOut)
    );
    limits.full_check = Duration::from_secs(6);
    let options = fixture.options().with_limits(limits);
    assert!(runner::check(&program, Mode::Quick, &options)
        .unwrap()
        .findings()
        .is_empty());
    let full = runner::check(&program, Mode::Full, &options).unwrap();
    assert_eq!(full.findings()[0].id().as_str(), "history.backlog");
}

#[test]
fn runner_helper_full_fix_uses_full_flag_and_allowance() {
    let fixture = Fixture::new();
    let program = fixture.program("full-only");
    let mut limits = Limits::default();
    limits.fix_allowance = Duration::ZERO;
    limits.term_to_kill = Duration::ZERO;
    let options = fixture
        .options()
        .with_force_setsid(true)
        .with_limits(limits);
    let full = runner::check(&program, Mode::Full, &options).unwrap();
    let finding = &full.findings()[0];
    let plan = finding.fix().plan().unwrap();
    let fix = runner::fix(
        &program,
        finding.id(),
        plan.digest(),
        plan.timeout_ms(),
        Mode::Full,
        &options,
    )
    .unwrap();
    assert_eq!(fix.result(), FixResult::Fixed);
}

/// The recorded answers are what version 0.6.1 wrote for this finding, and what
/// the 0.7.0 helper wrote when the caller asked for the original extras.
#[cfg(feature = "test-vectors")]
#[test]
fn runner_helper_only_a_caller_that_asks_gets_the_optional_finding_members() {
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-vectors/doctor-v1");
    let old = fs::read(vectors.join("check-0.6.1.json")).unwrap();
    let new = fs::read(vectors.join("check-finding-extras.json")).unwrap();
    let with_causes = |bytes: &[u8]| {
        let mut doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        doc["findings"][0]["causes"] = serde_json::json!([
            {"code": "search_tool_missing", "group": "not_found"}
        ]);
        doc
    };
    let fixture = Fixture::new();
    let program = fixture.program("finding-extras");
    let stdout = |full: bool, reads: Option<&str>| {
        let mut command = Command::new(&program);
        command
            .args(["doctor", "check"])
            .args(full.then_some("--full"))
            .arg("--json")
            .env_clear()
            .env("XDG_DATA_HOME", &fixture.data)
            .env("XDG_CONFIG_HOME", &fixture.config)
            .env("XDG_STATE_HOME", &fixture.state)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(reads) = reads {
            command.env("CORTEXKIT_DOCTOR_READS", reads);
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        output.stdout
    };
    for full in [false, true] {
        assert_eq!(stdout(full, None), old, "caller asked for neither entry");
        assert_eq!(
            stdout(
                full,
                Some("other/v1,causes/v10,prefix-causes/v1, causes/v1")
            ),
            old
        );
        assert_eq!(
            stdout(full, Some("finding-extras/v1")),
            new,
            "caller asked for finding extras but not causes"
        );
        for (reads, expected) in [
            ("causes/v1", &old),
            ("other/v1,causes/v1,finding-extras/v1", &new),
        ] {
            let actual: serde_json::Value =
                serde_json::from_slice(&stdout(full, Some(reads))).unwrap();
            assert_eq!(actual, with_causes(expected), "{reads}");
        }
    }

    let checked = runner::check(&program, Mode::Quick, &fixture.options()).unwrap();
    assert_eq!(serde_json::to_value(&checked).unwrap(), with_causes(&new));
    // The digest of the plan the person sees still selects the fix.
    let fixed = fix(&program, &checked.findings()[0], &fixture.options()).unwrap();
    assert_eq!(fixed.result(), FixResult::Fixed);
}

#[test]
fn runner_helper_launch_error_preserves_io_kind() {
    let fixture = Fixture::new();
    let options = fixture.options();
    let missing = fixture.data.join("missing-program");
    let non_executable = fixture.data.join(program_name("non-executable"));
    fs::write(&non_executable, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    let not_executable_kind = {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&non_executable, fs::Permissions::from_mode(0o600)).unwrap();
        ErrorKind::PermissionDenied
    };
    #[cfg(windows)]
    let not_executable_kind = std::io::Error::from_raw_os_error(
        windows_sys::Win32::Foundation::ERROR_BAD_EXE_FORMAT as i32,
    )
    .kind();

    for (path, kind) in [
        (missing, ErrorKind::NotFound),
        (non_executable, not_executable_kind),
    ] {
        let error = runner::check(path, Mode::Quick, &options).unwrap_err();
        assert_eq!(error, RunError::LaunchFailed(kind));
        assert_eq!(error.as_str(), "launch_failed");
    }
}

#[test]
fn runner_helper_canonical_manifest_at_byte_limit() {
    let fixture = Fixture::new();
    let manifest = |extra: usize| {
        let mut templates: Vec<_> = (0..1024)
            .map(|i| {
                let len = 1 + extra.saturating_sub(i * 1023).min(1023);
                Template::new(format!("fixture::{i:04}"), "x".repeat(len), vec![]).unwrap()
            })
            .collect();
        templates.sort_by(|a, b| a.id().cmp(b.id()));
        Manifest::new(
            ModuleId::new("fixture-module").unwrap(),
            "https://github.com/example/diagnostics",
            vec![LogSource::new("*.log").unwrap()],
            templates,
        )
        .unwrap()
    };
    let base = manifest(0).to_canonical_bytes().unwrap().len();
    let exact = manifest(MAX_OUTPUT_BYTES - base);
    let mut bytes = exact.to_canonical_bytes().unwrap();
    assert_eq!(bytes.len(), MAX_OUTPUT_BYTES);
    assert_eq!(bytes.last(), Some(&b'\n'));
    let path = fixture.data.join("manifest.json");
    let program = fixture.program("from-file");
    let options = fixture.options();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(runner::manifest(&program, &options), Ok(exact));
    bytes.push(b' ');
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        runner::manifest(&program, &options),
        Err(RunError::InvalidOutput(DecodeError::TooLarge))
    );
}

#[test]
fn runner_helper_environment() {
    const HOME: &str = "CK_DOCTOR_RUNNER_ENV_CASE";
    const MARKER: &str = "CORTEXKIT_DOCTOR_CONFORMANCE";
    const SWITCH: &str = "CORTEXKIT_DOCTOR_TEST_PRESENCE";
    const READS: &str = "CORTEXKIT_DOCTOR_READS";
    if std::env::var_os("CK_DOCTOR_RUNNER_RELATIVE_CASE").is_some() {
        assert_eq!(
            runner::check("unused", Mode::Quick, &Options::new()),
            Err(RunError::HomeRelative)
        );
        return;
    }
    if let Some(root) = std::env::var_os(HOME) {
        assert_eq!(std::env::var("OTHER").as_deref(), Ok("not passed"));
        let root = PathBuf::from(root);
        let (data, config, default_state) = resolved_fixture_homes(&root);
        let state = if std::env::var_os("CK_DOCTOR_RUNNER_STATE_OVERRIDE").is_some() {
            root.join("state-override")
        } else {
            default_state
        };
        let program = root.join(program_name("probe"));
        let options = Options::new();
        let expected = BTreeMap::from([
            (
                "XDG_CONFIG_HOME".to_owned(),
                config.to_str().unwrap().to_owned(),
            ),
            (
                "XDG_DATA_HOME".to_owned(),
                data.to_str().unwrap().to_owned(),
            ),
            (
                "XDG_STATE_HOME".to_owned(),
                state.to_str().unwrap().to_owned(),
            ),
        ]);
        let env = || -> BTreeMap<String, String> {
            let vars: BTreeMap<String, String> =
                serde_json::from_slice(&fs::read(data.join("env")).unwrap()).unwrap();
            #[cfg(target_os = "macos")]
            let vars = {
                let mut vars = vars;
                // macOS adds this at process start; the runner never passes it.
                vars.remove("__CF_USER_TEXT_ENCODING");
                vars
            };
            vars
        };
        // A check on Windows needs these to understand places in the registry.
        let mut expected_unread = expected.clone();
        expected_unread.extend(fixture_prompt_env(&root).into_iter().filter(|(name, _)| {
            cfg!(windows) && ["SystemRoot", "USERPROFILE"].contains(&name.as_str())
        }));
        // A check returns findings, so it alone is told which of their members
        // this version reads.
        let mut expected_check = expected_unread.clone();
        expected_check.insert(READS.into(), "finding-extras/v1,causes/v1".into());
        let finding = finding(&program, &options);
        assert_eq!(env(), expected_check);
        runner::check(&program, Mode::Full, &options).unwrap();
        assert_eq!(env(), expected_check);
        runner::check_cancellable(&program, Mode::Quick, &options, &Cancel::new()).unwrap();
        assert_eq!(env(), expected_check);
        runner::manifest(&program, &options).unwrap();
        assert_eq!(env(), expected);
        let explicit = root.join("explicit-state");
        runner::check(
            &program,
            Mode::Quick,
            &options.clone().with_state_home(&explicit),
        )
        .unwrap();
        assert_eq!(env()["XDG_STATE_HOME"], explicit.to_str().unwrap());
        assert_eq!(
            fix(&program, &finding, &options).unwrap().result(),
            FixResult::Fixed
        );
        let mut expected_fix = expected.clone();
        expected_fix.extend(fixture_prompt_env(&root));
        expected_fix.insert(READS.into(), "fix-sentence/v1,fix-progress/v1".into());
        assert_eq!(env(), expected_fix);

        #[cfg(feature = "conformance")]
        {
            let options = options
                .with_conformance_fix_marker()
                .with_force_setsid(false);
            runner::check(&program, Mode::Quick, &options).unwrap();
            assert_eq!(env(), expected_check);
            runner::check_without_reads_probe(&program, Mode::Quick, &options).unwrap();
            assert_eq!(env(), expected_unread);
            runner::manifest(&program, &options).unwrap();
            assert_eq!(env(), expected);
            fix(&program, &finding, &options).unwrap();
            let mut expected = expected;
            expected.insert(MARKER.into(), "1".into());
            expected.insert(SWITCH.into(), "no_presence".into());
            expected.insert(READS.into(), "fix-sentence/v1,fix-progress/v1".into());
            assert_eq!(env(), expected);
        }
        return;
    }

    let fixture = Fixture::new();
    let program = fixture.program("probe");
    let root = program.parent().unwrap();
    let (data, _, _) = resolved_fixture_homes(root);
    fs::create_dir_all(&data).unwrap();
    for override_state in [false, true] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "runner_helper_environment", "--nocapture"])
            .env_clear()
            .env(HOME, root)
            .env("HOME", root)
            .env("APPDATA", root.join("AppData"))
            .env("TERM", "fixture")
            .env("OTHER", "not passed")
            .env(MARKER, "not passed")
            .env(SWITCH, "not passed")
            .env(READS, "not passed")
            .envs(fixture_prompt_env(root));
        if override_state {
            command
                .env("CK_DOCTOR_RUNNER_STATE_OVERRIDE", "1")
                .env("XDG_STATE_HOME", root.join("state-override"));
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    for options in [
        fixture.options().with_data_home("relative"),
        fixture.options().with_config_home("relative"),
        fixture.options().with_state_home("relative"),
    ] {
        assert_eq!(
            runner::check(&program, Mode::Quick, &options),
            Err(RunError::HomeRelative)
        );
        assert!(!fixture.data.join("start").exists());
    }
    for env in [
        Vec::new(),
        vec![("HOME", "/fixture"), ("XDG_CONFIG_HOME", "relative")],
        vec![
            ("XDG_DATA_HOME", root.to_str().unwrap()),
            ("XDG_CONFIG_HOME", root.to_str().unwrap()),
            ("XDG_STATE_HOME", "relative"),
        ],
    ] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runner_helper_environment", "--nocapture"])
            .env_clear()
            .env("CK_DOCTOR_RUNNER_RELATIVE_CASE", "1")
            .envs(env)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn resolved_fixture_homes(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    #[cfg(unix)]
    {
        (
            root.join(".local").join("share"),
            root.join(".config"),
            root.join(".local").join("state"),
        )
    }
    // On Windows data and state use LOCALAPPDATA, and config uses APPDATA.
    #[cfg(windows)]
    {
        (root.join("Local"), root.join("AppData"), root.join("Local"))
    }
}

/// The prompt variables the child process gets, as owned pairs. On Windows,
/// LOCALAPPDATA is both a prompt variable the runner passes on and the source
/// of the data home, so it points inside the fixture root rather than at the
/// fixed sample value.
fn fixture_prompt_env(root: &Path) -> BTreeMap<String, String> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut env: BTreeMap<String, String> = prompt_env()
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    #[cfg(windows)]
    env.insert(
        "LOCALAPPDATA".to_owned(),
        resolved_fixture_homes(root).0.to_str().unwrap().to_owned(),
    );
    #[cfg(not(windows))]
    let _ = root;
    env
}

#[cfg(target_os = "linux")]
fn prompt_env() -> &'static [(&'static str, &'static str)] {
    &[
        ("DBUS_SESSION_BUS_ADDRESS", "fixture-address"),
        ("XDG_RUNTIME_DIR", "/fixture-runtime"),
        ("DISPLAY", ":99"),
        ("WAYLAND_DISPLAY", ""),
    ]
}

#[cfg(windows)]
fn prompt_env() -> &'static [(&'static str, &'static str)] {
    &[
        ("SystemRoot", r"C:\FixtureWindows"),
        ("windir", r"C:\FixtureWindows"),
        ("USERPROFILE", r"C:\FixtureUser"),
        ("LOCALAPPDATA", r"C:\FixtureUser\Local"),
        ("TEMP", r"C:\FixtureTemp"),
    ]
}

#[cfg(not(any(target_os = "linux", windows)))]
fn prompt_env() -> &'static [(&'static str, &'static str)] {
    &[]
}

#[cfg(unix)]
fn group_test_subprocess(test: &str) -> bool {
    const CHILD: &str = "CK_DOCTOR_RUNNER_GROUP_CASES";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return false;
    }

    // A CI container's PID 1 may not reap orphans. Act as the reaper in this
    // test subprocess only, so the ESRCH check is independent of PID 1.
    #[cfg(target_os = "linux")]
    {
        // SAFETY: this only changes orphan adoption by this test subprocess.
        assert_eq!(
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) },
            0
        );
    }

    true
}

#[test]
#[cfg(unix)]
fn runner_helper_group_cleanup() {
    if !group_test_subprocess("runner_helper_group_cleanup") {
        return;
    }

    let mut limits = Limits::default();
    limits.check = Duration::from_millis(1_250);
    for mode in [
        "hold",
        "late-hold",
        "grace-large",
        "hang",
        "term-grandchild",
    ] {
        let fixture = Fixture::new();
        let options = fixture.options().with_limits(limits);
        let program = fixture.program(mode);
        let start = Instant::now();
        let output = runner::check(program, Mode::Quick, &options);
        let elapsed = start.elapsed();
        let child = fixture.start();
        assert_eq!(child.pid, child.pgid);
        assert_eq!(child.pid, child.sid);
        let grandchild: libc::pid_t = fs::read_to_string(fixture.data.join("grandchild"))
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(child.pid, grandchild);
        wait_for_group_to_empty(child.pgid);
        match mode {
            "hold" | "late-hold" => {
                assert_eq!(
                    output.unwrap().findings()[0].id().as_str(),
                    "history.backlog"
                );
                let delay = if mode == "late-hold" {
                    Duration::from_millis(750)
                } else {
                    Duration::ZERO
                };
                assert!(
                    elapsed >= delay + limits.exit_grace,
                    "{mode} ended grace early"
                );
                assert!(
                    elapsed < delay + Duration::from_secs(3),
                    "{mode} exceeded grace"
                );
            }
            "grace-large" => {
                assert_eq!(output, Err(RunError::InvalidOutput(DecodeError::TooLarge)));
                assert!(
                    elapsed < limits.exit_grace,
                    "over-cap output did not end grace"
                );
            }
            "hang" | "term-grandchild" => {
                assert_eq!(output, Err(RunError::TimedOut), "{mode}");
                assert!(
                    elapsed >= limits.check + limits.term_to_kill,
                    "{mode} cut the SIGTERM interval short"
                );
                assert!(
                    elapsed < limits.check + Duration::from_secs(3),
                    "{mode} exceeded deadline + 3 s"
                );
                if mode == "term-grandchild" {
                    assert!(
                        fixture.data.join("direct-exited").exists(),
                        "direct child did not die before SIGKILL"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
}

#[test]
#[cfg(unix)]
fn runner_helper_cancel_running_check() {
    if group_test_subprocess("runner_helper_cancel_running_check") {
        cancel_running_check("term-grandchild");
    }
}

#[test]
#[cfg(unix)]
fn runner_helper_cancel_kills_term_ignoring_check() {
    if group_test_subprocess("runner_helper_cancel_kills_term_ignoring_check") {
        cancel_running_check("hang");
    }
}

#[cfg(unix)]
fn cancel_running_check(fixture_mode: &str) {
    let fixture = Fixture::new();
    let mut limits = Limits::default();
    limits.full_check = Duration::from_secs(5);
    limits.term_to_kill = Duration::from_millis(250);
    let options = fixture.options().with_limits(limits);
    let program = fixture.program(fixture_mode);
    let cancel = Cancel::new();
    let cancel_request = cancel.clone();
    let (output, elapsed) = std::thread::scope(|scope| {
        let run = scope.spawn(|| runner::check_cancellable(program, Mode::Full, &options, &cancel));
        wait_for("the helper to set its TERM disposition", || {
            fixture.data.join("ready").exists()
        });
        let start = Instant::now();
        cancel_request.cancel();
        let output = run.join().unwrap();
        (output, start.elapsed())
    });

    assert_reaped(&fixture.start());
    assert_eq!(output, Err(RunError::Cancelled));
    assert!(
        elapsed >= limits.term_to_kill,
        "skipped TERM grace: {elapsed:?}"
    );
    assert!(
        elapsed < limits.term_to_kill + Duration::from_secs(1),
        "cancellation took {elapsed:?}"
    );
    if fixture_mode == "term-grandchild" {
        assert!(
            fixture.data.join("direct-exited").exists(),
            "TERM did not reach the leader before the group was killed"
        );
    }
}

#[test]
fn runner_helper_cancel_before_start_never_spawns() {
    let fixture = Fixture::new();
    let cancel = Cancel::new();
    cancel.cancel();
    let output = runner::check_cancellable(
        fixture.program("probe"),
        Mode::Quick,
        &fixture.options(),
        &cancel,
    );
    assert!(!fixture.data.join("start").exists(), "spawned after cancel");
    assert_eq!(output, Err(RunError::Cancelled));
    assert_eq!(RunError::Cancelled.as_str(), "cancelled");
}

#[test]
#[cfg(unix)]
fn runner_helper_cancel_after_exit_preserves_result() {
    if !group_test_subprocess("runner_helper_cancel_after_exit_preserves_result") {
        return;
    }
    let fixture = Fixture::new();
    let program = fixture.program("hold");
    let options = fixture.options();
    let cancel = Cancel::new();
    let output = std::thread::scope(|scope| {
        let run =
            scope.spawn(|| runner::check_cancellable(program, Mode::Quick, &options, &cancel));
        wait_for("the helper to fork a grandchild", || {
            fixture.data.join("grandchild").exists()
        });
        let pid = fixture.start().pid;
        // The grandchild holds stdout open past the direct child's exit.
        // Observe that exit without reaping the child or ending the read grace.
        wait_for("the helper to exit", || {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: info is writable and WNOWAIT leaves the child for the runner.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                )
            };
            if result == -1 {
                let error = std::io::Error::last_os_error();
                assert_eq!(error.kind(), ErrorKind::Interrupted, "waitid: {error}");
            }
            result == 0 && info.si_code == libc::CLD_EXITED
        });
        cancel.cancel();
        run.join().unwrap()
    });
    assert_reaped(&fixture.start());
    assert_eq!(
        output.unwrap().findings()[0].id().as_str(),
        "history.backlog"
    );
}

fn wait_for(description: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn assert_reaped(child: &Start) {
    assert_eq!(child.pid, child.pgid);
    // SAFETY: signal zero only probes the recorded direct child's PID.
    assert_eq!(unsafe { libc::kill(child.pid, 0) }, -1, "leader survived");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    wait_for_group_to_empty(child.pgid);
}

#[cfg(unix)]
fn wait_for_group_to_empty(pgid: libc::pid_t) {
    let start = Instant::now();
    loop {
        #[cfg(target_os = "linux")]
        // SAFETY: only reap this fixture group's adopted orphans, without blocking.
        while unsafe { libc::waitpid(-pgid, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}

        // SAFETY: signal 0 only checks whether the process group exists.
        if unsafe { libc::kill(-pgid, 0) } == -1 {
            let err = std::io::Error::last_os_error().raw_os_error();
            if err == Some(libc::ESRCH) {
                return;
            }
            // On macOS a group with only zombies can report EPERM until the
            // OS reaps the last member. Still insist on ESRCH within the bound.
            assert!(
                cfg!(target_os = "macos") && err == Some(libc::EPERM),
                "kill(-{pgid}, 0): {err:?}"
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "group {pgid} survived cleanup"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "real 9 s check and 119 s injected approval exercise the default limits"]
fn runner_helper_slow_default_fix() {
    let fixture = Fixture::new();
    let program = fixture.program("slow");
    let options = fixture.options().with_force_setsid(true);
    let finding = finding(&program, &options);
    let start = Instant::now();
    assert_eq!(
        fix(&program, &finding, &options).unwrap().result(),
        FixResult::Fixed
    );
    assert!(start.elapsed() >= Duration::from_secs(129));
}
