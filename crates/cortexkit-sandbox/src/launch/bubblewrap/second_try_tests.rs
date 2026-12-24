//! The `bubblewrap_` tests run the real program. This test binary is their
//! launcher: it starts itself as the outer launcher, and bubblewrap starts it
//! again as the inner one. Without a working bubblewrap they are skipped, or
//! fail if `CK_HOOK_REQUIRE_BACKEND=bubblewrap` is set.

use super::test_hook::{self, Moment};
use super::*;
use crate::{
    run_launcher_with, HookError, InnerFailure, LaunchError, LaunchEvent, LaunchHooks, LaunchPhase,
    LinuxMountPolicy, MountPlan, NativeBackend, ReadPolicy, ReadableNames, SandboxOptionalRules,
};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitCode, Output, Stdio};

const OUTER: &str = "launch::bubblewrap::second_try::tests::outer_launcher";
const INNER: &str = "launch::bubblewrap::second_try::tests::inner_launcher";

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    /// Read-only for the target.
    control: PathBuf,
    /// The only visible file of a hidden folder.
    granted: PathBuf,
    /// Its hidden neighbour.
    secret: PathBuf,
    profile: SandboxProfile,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [control, granted, secret] =
        ["control", "store/granted", "store/secret"].map(|name| root.join(name));
    fs::create_dir(root.join("store")).unwrap();
    for file in [&control, &granted, &secret] {
        fs::write(file, file.file_name().unwrap().as_encoded_bytes()).unwrap();
    }
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        root.clone(),
    )
    .unwrap();
    profile.reads = ReadPolicy::DenyList;
    profile.data_policy.deny = vec![root.join("store")];
    profile.data_policy.read_allow = vec![granted.clone()];
    profile.linux_mounts = Some(LinuxMountPolicy {
        read_only: vec![control.clone()],
        ..Default::default()
    });
    Fixture {
        _temp: temp,
        root,
        control,
        granted,
        secret,
        profile,
    }
}

fn policy(profile: &mut SandboxProfile) -> &mut LinuxMountPolicy {
    profile.linux_mounts.as_mut().unwrap()
}

/// Plan, let `change` act as another program, and plan again.
fn plan_twice(
    profile: SandboxProfile,
    rules: Option<SandboxOptionalRules>,
    change: impl FnOnce(),
) -> (BTreeMap<PathBuf, Mount>, Result<Plan, Rejected>) {
    let profile = canonicalize_mount_profile(profile, true).unwrap();
    let mut rules = rules;
    canonicalize_rules(&profile, &mut rules).unwrap();
    let executable = std::env::current_exe().unwrap();
    let first = Plan::take(LaunchProfile { profile, rules }, executable).unwrap();
    let mounts = first.snapshot.mounts.clone();
    change();
    (mounts, first.again(true))
}

#[track_caller]
fn assert_refused(plan: Result<Plan, Rejected>, words: &str) {
    let error = plan.err().expect("the second plan must be refused");
    assert!(error.detail.contains(words), "{error:?}");
}

#[test]
fn second_plan_is_the_same_after_a_replacement_and_smaller_after_a_deletion() {
    let f = fixture();
    let (first, second) = plan_twice(f.profile.clone(), None, || {
        fs::write(f.root.join("new"), b"new").unwrap();
        fs::rename(f.root.join("new"), &f.control).unwrap();
    });
    assert_eq!(second.unwrap().snapshot.mounts, first);

    let (mut first, second) = plan_twice(f.profile.clone(), None, || {
        fs::remove_file(&f.control).unwrap();
    });
    let second = second.unwrap();
    assert_eq!(first.remove(&f.control), Some(Mount::ReadOnly));
    // The folders above it are still guarded for the private store.
    assert_eq!(second.snapshot.mounts, first);
    assert_eq!(
        second.snapshot.unenforced,
        [format!(
            "standard_control_target_absent_on_bwrap:{}",
            f.control.display()
        )]
    );
}

#[test]
fn second_plan_drops_a_vanished_inventory_entry_but_not_a_required_grant() {
    let f = fixture();
    let mut profile = f.profile.clone();
    let listed = f.root.join("listed");
    fs::write(&listed, b"").unwrap();
    profile.reads = ReadPolicy::AllowList;
    profile.read_allow = vec![f.control.clone(), listed.clone()];
    profile.read_allow_listed = vec![listed.clone()];
    let (_, second) = plan_twice(profile.clone(), None, || {
        fs::remove_file(&listed).unwrap();
    });
    let second = second.unwrap().launch.profile;
    assert_eq!(second.read_allow, std::slice::from_ref(&f.control));
    assert!(second.read_allow_listed.is_empty());

    let (_, second) = plan_twice(profile, None, || fs::remove_file(&f.control).unwrap());
    assert_refused(second, "read_allow path does not exist");

    fs::write(&f.control, b"").unwrap();
    let rules = SandboxOptionalRules {
        read_only_files: vec![f.control.clone()],
        ..Default::default()
    };
    let (_, second) = plan_twice(f.profile.clone(), Some(rules), || {
        fs::remove_file(&f.control).unwrap();
    });
    assert_refused(second, "cannot resolve read-only file");
}

#[test]
fn second_plan_refuses_a_file_that_became_a_folder_or_a_link() {
    let became = |change: &dyn Fn(&Path)| {
        for pick in [
            |f: &Fixture| f.control.clone(),
            |f: &Fixture| f.granted.clone(),
        ] {
            let f = fixture();
            let path = pick(&f);
            let (_, second) = plan_twice(f.profile.clone(), None, || {
                fs::remove_file(&path).unwrap();
                change(&path);
            });
            assert_refused(second, &format!("{} changed", path.display()));
        }
    };
    became(&|path| fs::create_dir(path).unwrap());
    became(&|path| symlink("/etc/passwd", path).unwrap());
    became(&|path| symlink("store/secret", path).unwrap());
    became(&|path| symlink("/nowhere", path).unwrap());
}

#[test]
fn second_plan_refuses_a_grant_reached_through_a_new_link() {
    let f = fixture();
    let [real, other] = ["real", "other"].map(|name| f.root.join(name));
    for dir in [&real, &other] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("file"), b"").unwrap();
    }
    let mut profile = f.profile.clone();
    profile.reads = ReadPolicy::AllowList;
    // Only Landlock grants this path, so no mount shows the difference, and
    // the name itself is still a file.
    profile.read_allow = vec![real.join("file")];
    let (_, second) = plan_twice(profile, None, || {
        fs::remove_dir_all(&real).unwrap();
        symlink(&other, &real).unwrap();
    });
    assert_refused(second, "led somewhere else");
}

#[test]
fn second_plan_never_has_more_than_the_first() {
    // Another saved result appears, for which the profile has a name pattern.
    let f = fixture();
    let store = f.root.join("store");
    let mut profile = f.profile.clone();
    profile.data_policy.readable_names_in = Some(ReadableNames {
        dir: store.clone(),
        prefix: "task-".into(),
        hex_digits: 2,
        directory_names: vec![],
        flat_names: vec!["out".into()],
        max_entries: 8,
    });
    fs::write(store.join("task-0a.out"), b"").unwrap();
    let new = store.join("task-0b.out");
    let (first, second) = plan_twice(profile, None, || fs::write(&new, b"").unwrap());
    assert_eq!(
        first.get(&store.join("task-0a.out")),
        Some(&Mount::ReadException)
    );
    assert_refused(second, &format!("{} changed", new.display()));

    // A link to a hidden file now leads to another one: the first is still
    // there, but would no longer be hidden.
    let f = fixture();
    let link = f.root.join("alias");
    let [hidden, other] = ["hidden", "other"].map(|name| f.root.join(name));
    fs::write(&hidden, b"").unwrap();
    fs::write(&other, b"").unwrap();
    symlink(&hidden, &link).unwrap();
    let mut profile = f.profile.clone();
    policy(&mut profile).read_masks = vec![link.clone()];
    let (first, second) = plan_twice(profile, None, || {
        fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
    });
    assert_eq!(first.get(&hidden), Some(&Mount::EmptyFile));
    assert_refused(second, &format!("{} changed", hidden.display()));
}

#[test]
fn second_plan_may_hide_more() {
    // Replacing a file often goes through a temporary file next to it, which
    // the scan for credential files can find.
    let f = fixture();
    let mut profile = f.profile.clone();
    policy(&mut profile).credential_mask_prefixes = vec![f.root.join("token")];
    let [token, temporary] = ["token", "token.tmp"].map(|name| f.root.join(name));
    fs::write(&token, b"").unwrap();
    let (mut first, second) = plan_twice(profile, None, || fs::write(&temporary, b"").unwrap());
    first.insert(temporary, Mount::EmptyFile);
    assert_eq!(second.unwrap().snapshot.mounts, first);
}

/// What another program does to a file, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    None,
    /// Delete before bubblewrap mounts it.
    Delete,
    /// The same, with a new file there for the second plan.
    Swap,
    /// The same again before the second mount.
    SwapEachTime,
    Link,
    Folder,
}

impl Change {
    const ALL: [Self; 6] = [
        Self::None,
        Self::Delete,
        Self::Swap,
        Self::SwapEachTime,
        Self::Link,
        Self::Folder,
    ];

    fn install(self, file: PathBuf, secret: PathBuf) {
        let mut tries = 0;
        test_hook::set(move |moment| {
            eprintln!("moment {moment:?}");
            match moment {
                Moment::Planned => {
                    tries += 1;
                    if self == Self::SwapEachTime || self != Self::None && tries == 1 {
                        fs::remove_file(&file).unwrap();
                    }
                }
                Moment::NothingRan => match self {
                    Self::None | Self::Delete => {}
                    Self::Swap | Self::SwapEachTime => fs::write(&file, b"new").unwrap(),
                    Self::Link => symlink(&secret, &file).unwrap(),
                    Self::Folder => fs::create_dir(&file).unwrap(),
                },
            }
        });
    }
}

struct Hooks(LaunchPhase);

impl LaunchHooks for Hooks {
    fn report(&mut self, event: &LaunchEvent<'_>) {
        match event {
            LaunchEvent::BackendSelected { backend } => eprintln!("backend {backend:?}"),
            LaunchEvent::MountReport { unenforced, .. } => eprintln!("unenforced {unenforced:?}"),
            _ => {}
        }
    }

    fn before_bubblewrap(&mut self, _: &MountPlan<'_>) -> Result<(), HookError> {
        eprintln!("before");
        Ok(())
    }

    fn after_apply(&mut self, _: &crate::AppliedChecks<'_>) -> Result<(), HookError> {
        eprintln!("after");
        if std::env::var_os("CK_TRY_REFUSE").is_some() {
            return Err(HookError::new("refused"));
        }
        Ok(())
    }

    fn on_failure(&mut self, error: &LaunchError) -> ExitCode {
        eprintln!("{:?} failure {}: {}", self.0, error.reason, error.detail);
        // The code bubblewrap uses for its own errors.
        ExitCode::from(1)
    }

    fn on_inner_failure(&mut self, failure: &InnerFailure) -> ExitCode {
        eprintln!(
            "inner failure {} code={:?} reported={}",
            failure.reason,
            failure.status.code(),
            failure.reported
        );
        ExitCode::from(52)
    }
}

/// Run the launcher with the arguments after the test harness's own `--`.
fn run_as_launcher(phase: LaunchPhase) -> ! {
    let args = std::env::args_os().skip_while(|arg| arg != "--").skip(1);
    let prefix = ["--exact", INNER, "--ignored", "--nocapture", "--"].map(OsString::from);
    // SAFETY: the process was started for this call only. Its other thread waits
    // for this one, and no Rust object owns the descriptors in the arguments.
    let result = unsafe {
        run_launcher_with(
            args,
            &prefix,
            false,
            phase,
            ReasonDelivery::FailureFd,
            &[],
            &mut Hooks(phase),
        )
    };
    // The exit code can't be read back from `ExitCode`, so repeat the hooks' choice.
    std::process::exit(match result {
        Err(failure) if failure.exit_code == ExitCode::from(52) => 52,
        _ => 1,
    });
}

#[test]
#[ignore]
fn outer_launcher() {
    let Ok(change) = std::env::var("CK_TRY_CHANGE") else {
        return;
    };
    let change = Change::ALL
        .into_iter()
        .find(|known| format!("{known:?}") == change)
        .unwrap();
    let path = |name| PathBuf::from(std::env::var_os(name).unwrap());
    change.install(path("CK_TRY_FILE"), path("CK_TRY_SECRET"));
    run_as_launcher(LaunchPhase::Outer);
}

#[test]
#[ignore]
fn inner_launcher() {
    if std::env::var_os("CK_TRY_CHANGE").is_none() {
        return;
    }
    if std::env::var_os("CK_TRY_EARLY_EXIT").is_some() {
        eprintln!("early exit");
        std::process::exit(1);
    }
    run_as_launcher(LaunchPhase::Inner);
}

fn bubblewrap_missing() -> bool {
    let support = crate::probe_native();
    let missing = support.backend != Ok(NativeBackend::Bubblewrap);
    if missing {
        assert_ne!(
            std::env::var("CK_HOOK_REQUIRE_BACKEND").as_deref(),
            Ok("bubblewrap"),
            "{support:?}"
        );
        eprintln!("skipped: bubblewrap doesn't work here ({support:?})");
    }
    missing
}

/// A launcher whose target is a Bash script. Each start of the target adds a
/// line to the file `started`.
struct Launch {
    command: Command,
    reason: File,
    started: PathBuf,
    keep: Vec<OwnedFd>,
}

fn pipe() -> (File, OwnedFd) {
    let mut fds = [-1; 2];
    // SAFETY: pipe2 fills the array with two new descriptors.
    unsafe {
        assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
        (File::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

/// Pass descriptors to the child at their own numbers.
fn inherit(command: &mut Command, fds: Vec<i32>) {
    // SAFETY: the closure only calls the async-signal-safe fcntl.
    unsafe {
        command.pre_exec(move || {
            for &fd in &fds {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

impl Launch {
    fn new(f: &Fixture, change: Change, file: &Path, keep: Vec<OwnedFd>, script: &str) -> Self {
        Self::with_rules(f, None, change, file, keep, script)
    }

    fn with_rules(
        f: &Fixture,
        rules: Option<SandboxOptionalRules>,
        change: Change,
        file: &Path,
        mut keep: Vec<OwnedFd>,
        script: &str,
    ) -> Self {
        let mut input = tempfile::tempfile().unwrap();
        match rules {
            Some(rules) => serde_json::to_writer(&mut input, &rules.with_profile(&f.profile)),
            None => serde_json::to_writer(&mut input, &f.profile),
        }
        .unwrap();
        input.rewind().unwrap();
        let (reason, writer) = pipe();
        let started = f.root.join("started");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", OUTER, "--ignored", "--nocapture", "--"])
            .args(["--profile-fd", &input.as_raw_fd().to_string()])
            .args(["--failure-fd", &writer.as_raw_fd().to_string()])
            .env("CK_TRY_CHANGE", format!("{change:?}"))
            .env("CK_TRY_FILE", file)
            .env("CK_TRY_SECRET", &f.secret)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for fd in &keep {
            command.args(["--keep-fd", &fd.as_raw_fd().to_string()]);
        }
        command
            .args(["--", "/bin/bash", "-c"])
            .arg(format!("echo started >>\"$1\"; {script}"))
            .arg("bash")
            .arg(&started)
            .arg(file)
            .arg(&f.secret);
        keep.extend([input.into(), writer]);
        inherit(&mut command, keep.iter().map(AsRawFd::as_raw_fd).collect());
        Self {
            command,
            reason,
            started,
            keep,
        }
    }

    fn spawn(mut self) -> Running {
        let child = self.command.spawn().unwrap();
        // From here on only the launcher holds them.
        drop(self.keep);
        Running {
            child,
            reason: self.reason,
            started: self.started,
        }
    }

    fn finish(self) -> Ran {
        self.spawn().finish()
    }
}

struct Running {
    child: Child,
    reason: File,
    started: PathBuf,
}

impl Running {
    fn finish(mut self) -> Ran {
        let Output {
            status,
            stdout,
            stderr,
        } = self.child.wait_with_output().unwrap();
        let mut reason = String::new();
        self.reason.read_to_string(&mut reason).unwrap();
        let stdout = String::from_utf8(stdout).unwrap();
        Ran {
            code: status.code(),
            // The test harnesses of both launchers announce their test first.
            stdout: stdout.rsplit("running 1 test\n").next().unwrap().to_owned(),
            log: String::from_utf8(stderr).unwrap(),
            reason,
            starts: fs::read_to_string(self.started).map_or(0, |text| text.lines().count()),
        }
    }
}

#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    stdout: String,
    log: String,
    reason: String,
    starts: usize,
}

impl Ran {
    fn count(&self, line: &str) -> usize {
        self.log
            .lines()
            .filter(|known| known.starts_with(line))
            .count()
    }

    #[track_caller]
    fn assert_tries(&self, tries: usize) {
        assert_eq!(self.count("moment Planned"), tries, "{self:?}");
        assert_eq!(self.count("before"), 1, "{self:?}");
        assert_eq!(self.count("backend "), 1, "{self:?}");
    }
}

#[test]
fn bubblewrap_second_try_starts_the_command_after_a_swap() {
    if bubblewrap_missing() {
        return;
    }
    for pick in [
        |f: &Fixture| f.control.clone(),
        |f: &Fixture| f.granted.clone(),
    ] {
        let f = fixture();
        let file = pick(&f);
        let script = r#"cat "$2"; echo; (echo x >>"$2") 2>/dev/null && echo writable
            [ -s "$3" ] && echo "secret visible"; exit 7"#;
        let ran = Launch::new(&f, Change::Swap, &file, vec![], script).finish();
        ran.assert_tries(2);
        assert_eq!(ran.stdout, "new\n", "{ran:?}");
        assert_eq!((ran.code, ran.starts), (Some(7), 1), "{ran:?}");
        assert_eq!(ran.reason, "");
        assert_eq!((ran.count("after"), ran.count("unenforced")), (1, 1));
        assert_eq!(ran.count("inner failure") + ran.count("Outer failure"), 0);
    }
}

#[test]
fn bubblewrap_second_try_is_the_last_one() {
    if bubblewrap_missing() {
        return;
    }
    let f = fixture();
    let ran = Launch::new(&f, Change::SwapEachTime, &f.control, vec![], "").finish();
    ran.assert_tries(2);
    assert_eq!((ran.code, ran.starts), (Some(52), 0), "{ran:?}");
    assert_eq!(ran.reason, "rule_rejected\n");
    // The caller gets the same report as from a single failed setup.
    assert_eq!(
        ran.count("inner failure rule_rejected code=Some(1) reported=false"),
        1,
        "{ran:?}"
    );
    assert_eq!(ran.count("after") + ran.count("Outer failure"), 0);
}

#[test]
fn bubblewrap_second_try_does_not_follow_a_link_or_open_a_folder() {
    if bubblewrap_missing() {
        return;
    }
    for change in [Change::Link, Change::Folder] {
        let f = fixture();
        let ran = Launch::new(&f, change, &f.granted, vec![], r#"cat "$2""#).finish();
        ran.assert_tries(1);
        assert_eq!((ran.code, ran.starts), (Some(1), 0), "{ran:?}");
        assert_eq!(ran.reason, "rule_rejected\n");
        let line = format!(
            "Outer failure rule_rejected: {} changed while the sandbox was starting",
            f.granted.display()
        );
        assert_eq!(ran.count(&line), 1, "{ran:?}");
        assert_eq!(ran.count("inner failure"), 0);
    }
}

#[test]
fn bubblewrap_second_try_counts_a_deleted_file_as_absent() {
    if bubblewrap_missing() {
        return;
    }
    let f = fixture();
    let script = r#"[ -e "$2" ] || echo absent"#;
    let ran = Launch::new(&f, Change::Delete, &f.control, vec![], script).finish();
    ran.assert_tries(2);
    assert_eq!(ran.stdout, "absent\n", "{ran:?}");
    assert_eq!((ran.code, ran.starts), (Some(0), 1), "{ran:?}");
    let entry = format!(
        "standard_control_target_absent_on_bwrap:{}",
        f.control.display()
    );
    assert!(ran.log.contains(&entry), "{ran:?}");

    // A file that must exist fails with the error of a first start.
    let f = fixture();
    let rules = SandboxOptionalRules {
        read_only_files: vec![f.control.clone()],
        ..Default::default()
    };
    let ran = Launch::with_rules(&f, Some(rules), Change::Delete, &f.control, vec![], "").finish();
    ran.assert_tries(1);
    assert_eq!((ran.code, ran.starts), (Some(1), 0), "{ran:?}");
    assert_eq!(ran.reason, "profile_invalid\n");
    assert!(ran.log.contains("cannot resolve read-only file"), "{ran:?}");
}

#[test]
fn bubblewrap_never_starts_a_command_twice_whatever_its_exit_code() {
    if bubblewrap_missing() {
        return;
    }
    // 78 is the launcher's own code for a failed sandbox, 1 is bubblewrap's.
    for code in [78, 1] {
        for change in [Change::None, Change::Swap] {
            let f = fixture();
            let script = format!("exit {code}");
            let ran = Launch::new(&f, change, &f.control, vec![], &script).finish();
            ran.assert_tries(if change == Change::None { 1 } else { 2 });
            assert_eq!((ran.code, ran.starts), (Some(code), 1), "{ran:?}");
            assert_eq!(ran.reason, "");
        }
    }
}

#[test]
fn bubblewrap_is_not_tried_again_once_the_inner_launcher_has_run() {
    if bubblewrap_missing() {
        return;
    }
    // Both end with bubblewrap's own error code. Refusing writes to the setup
    // pipe; ending early doesn't, so only bubblewrap's report tells it apart.
    for (cause, line) in [("CK_TRY_REFUSE", "after"), ("CK_TRY_EARLY_EXIT", "early")] {
        let f = fixture();
        let mut launch = Launch::new(&f, Change::None, &f.control, vec![], "");
        launch.command.env(cause, "1");
        let ran = launch.finish();
        ran.assert_tries(1);
        assert_eq!(ran.count(line), 1, "{ran:?}");
        assert_eq!((ran.code, ran.starts), (Some(52), 0), "{ran:?}");
        let reported = format!("code=Some(1) reported={}", cause == "CK_TRY_REFUSE");
        assert!(ran.log.contains(&reported), "{ran:?}");
    }
}

#[test]
fn bubblewrap_second_try_gives_the_command_the_same_surroundings() {
    if bubblewrap_missing() {
        return;
    }
    // The shell reads its own state before it starts anything: it blocks its
    // signals for a moment around every child, and that child would see it.
    let script = r#"
        state=
        while read -r name value; do
            case $name in
                Sig[BIC]*: | NoNewPrivs: | Seccomp:) state+="$name $value"$'\n' ;;
            esac
        done </proc/self/status
        cat
        for fd in /proc/$$/fd/*; do echo "fd ${fd##*/}"; done
        printf %s "$state"
        cat /proc/$$/cgroup
        read -r -a stat </proc/$$/stat; echo "group ${stat[4]} session ${stat[5]}"
        pwd; umask
    "#;
    let look = |change: Change| {
        let f = fixture();
        let (_reader, kept) = pipe();
        let number = kept.as_raw_fd();
        let mut launch = Launch::new(&f, change, &f.control, vec![kept], script);
        launch.command.stdin(Stdio::piped());
        let mut running = launch.spawn();
        let mut stdin = running.child.stdin.take().unwrap();
        stdin.write_all(b"typed before the start\n").unwrap();
        drop(stdin);
        let ran = running.finish();
        assert_eq!((ran.code, ran.starts), (Some(0), 1), "{ran:?}");
        assert!(ran.stdout.starts_with("typed before the start\n"));
        // The descriptor's number can differ between the two launches, and with
        // it its place in the shell's sorted list.
        let line = format!("fd {number}\n");
        assert_eq!(ran.stdout.matches(&line).count(), 1, "{ran:?}");
        ran.assert_tries(if change == Change::None { 1 } else { 2 });
        ran.stdout.replace(&line, "")
    };
    assert_eq!(look(Change::Swap), look(Change::None));
}

#[test]
fn bubblewrap_second_try_forwards_descriptors_and_signals() {
    if bubblewrap_missing() {
        return;
    }
    let f = fixture();
    let (mut reader, kept) = pipe();
    let script = format!(
        r#"trap 'echo interrupted; exit 5' INT
        printf kept >&{fd}; exec {fd}>&-; echo ready
        for _ in {{1..300}}; do sleep 0.1; done; exit 9"#,
        fd = kept.as_raw_fd()
    );
    let mut launch = Launch::new(&f, Change::Swap, &f.control, vec![kept], &script);
    launch.command.process_group(0);
    let mut running = launch.spawn();
    // Ends only when neither the supervisor nor bubblewrap holds a copy, while
    // the target still runs.
    let mut kept = String::new();
    reader.read_to_string(&mut kept).unwrap();
    assert_eq!(kept, "kept");
    let mut stdout = BufReader::new(running.child.stdout.take().unwrap()).lines();
    assert!(stdout.any(|line| line.unwrap() == "ready"));
    assert!(running.child.try_wait().unwrap().is_none());
    let mut reason = String::new();
    running.reason.read_to_string(&mut reason).unwrap();
    assert_eq!(reason, "");
    // Like Ctrl-C in a terminal: the whole group gets it, the target answers.
    let group = running.child.id() as libc::pid_t;
    // SAFETY: the group belongs to the child, which hasn't been waited for.
    assert_eq!(unsafe { libc::kill(-group, libc::SIGINT) }, 0);
    assert!(stdout.any(|line| line.unwrap() == "interrupted"));
    let ran = running.finish();
    ran.assert_tries(2);
    assert_eq!((ran.code, ran.starts), (Some(5), 1), "{ran:?}");
}
