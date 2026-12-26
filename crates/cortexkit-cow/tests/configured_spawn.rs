#![forbid(unsafe_code)]

mod common;

use cortexkit_cow::{backend, configure_spawn_trampoline, BackendKind, ChangeKind};
use std::path::PathBuf;

// Each integration test file is its own executable, so the trampoline this file
// configures (a process-wide OnceLock) can't leak into the unconfigured tests.
#[tokio::test]
async fn configured_trampoline_runs_worktree_dirty_seeding_and_async_diff() {
    configure_for_tests();
    #[cfg(target_os = "macos")]
    assert_eq!(
        configure_spawn_trampoline(env!("CARGO_BIN_EXE_cortexkit-cow-spawn-fixture"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );

    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    std::fs::create_dir(&lower).unwrap();
    common::seed_repo(&lower);
    std::fs::write(lower.join("file.txt"), "staged\n").unwrap();
    common::git(&lower, &["add", "file.txt"]);
    std::fs::write(lower.join("file.txt"), "unstaged\n").unwrap();
    std::fs::write(lower.join("new.txt"), "fresh\n").unwrap();

    let cow = backend(BackendKind::Rcopy);
    cow.start(&lower, &merged).unwrap();
    assert_eq!(
        std::fs::read(merged.join("file.txt")).unwrap(),
        b"unstaged\n"
    );
    assert_eq!(std::fs::read(merged.join("new.txt")).unwrap(), b"fresh\n");
    let diff = cow.diff(&lower, &merged).await.unwrap();
    assert_eq!(diff.files.len(), 2);
    assert_eq!(diff.files[0].path, PathBuf::from("file.txt"));
    assert_eq!(diff.files[0].op, ChangeKind::Modified);
    assert_eq!(diff.files[1].path, PathBuf::from("new.txt"));
    assert_eq!(diff.files[1].op, ChangeKind::Added);
    cow.stop(&merged).unwrap();
    assert!(!merged.exists());
}

// A repository with diff.noprefix=true or diff.external configured used to
// erase the modification. The command must pin the patch format itself.
#[tokio::test]
async fn a_repository_with_diff_noprefix_still_reports_its_changes() {
    // The other configured-spawn test may be running concurrently; initialize
    // configuration once for both tests without treating an existing value as
    // proof that initialization succeeded.
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    common::seed_repo(dir);
    common::git(dir, &["config", "diff.noprefix", "true"]);
    common::git(
        dir,
        &["config", "diff.external", "printf external-diff-output"],
    );
    std::fs::write(dir.join("file.txt"), "after\n").unwrap();
    std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();
    let diff = backend(BackendKind::Rcopy).diff(dir, dir).await.unwrap();
    let paths: Vec<_> = diff.files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("file.txt"), PathBuf::from("new.txt")],
        "the tracked modification and the untracked file both survive diff.noprefix"
    );
}

// The workspace is seeded from `git diff`. With a viewer that prints nothing,
// the changes of the source used to vanish without an error.
#[test]
fn a_workspace_has_the_local_changes_whatever_the_diff_settings_are() {
    configure_for_tests();
    let settings = [
        ("diff.external", "true"),
        ("diff.shout.textconv", "sed s/^/converted:/"),
        ("diff.noprefix", "true"),
        ("diff.context", "0"),
    ];
    for (name, value) in settings {
        let root = tempfile::tempdir().unwrap();
        let lower = root.path().join("lower");
        let merged = root.path().join("merged");
        std::fs::create_dir(&lower).unwrap();
        common::seed_repo(&lower);
        std::fs::write(lower.join(".git/info/attributes"), "*.txt diff=shout\n").unwrap();
        common::git(&lower, &["config", name, value]);
        std::fs::write(lower.join("file.txt"), "staged\n").unwrap();
        common::git(&lower, &["add", "file.txt"]);
        std::fs::write(lower.join("file.txt"), "unstaged\n").unwrap();

        let cow = backend(BackendKind::Rcopy);
        cow.start(&lower, &merged).unwrap();
        assert_eq!(
            git_output(&merged, &["show", ":file.txt"]),
            "staged\n",
            "{name}"
        );
        assert_eq!(
            std::fs::read(merged.join("file.txt")).unwrap(),
            b"unstaged\n",
            "{name}"
        );
        cow.stop(&merged).unwrap();
    }
}

#[tokio::test]
async fn a_captured_patch_has_the_real_text_of_a_file_with_a_text_conversion() {
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    common::seed_repo(dir);
    std::fs::write(dir.join(".git/info/attributes"), "*.txt diff=shout\n").unwrap();
    common::git(
        dir,
        &["config", "diff.shout.textconv", "sed s/^/converted:/"],
    );
    std::fs::write(dir.join("file.txt"), "after\n").unwrap();
    std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();
    let diff = backend(BackendKind::Rcopy).diff(dir, dir).await.unwrap();
    let texts: Vec<_> = diff
        .files
        .iter()
        .map(|file| file.diff.as_deref().unwrap())
        .collect();
    assert_eq!(texts.len(), 2);
    assert!(texts[0].ends_with("\n-before\n+after\n"), "{}", texts[0]);
    assert!(texts[1].ends_with("\n+fresh\n"), "{}", texts[1]);
}

#[tokio::test]
async fn many_untracked_files_are_captured_in_the_order_of_their_names() {
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    common::seed_repo(dir);
    let names: Vec<_> = (0..11).map(|index| format!("new-{index:02}.txt")).collect();
    for name in &names {
        std::fs::write(dir.join(name), format!("text of {name}\n")).unwrap();
    }
    let diff = backend(BackendKind::Rcopy).diff(dir, dir).await.unwrap();
    assert_eq!(diff.files.len(), names.len());
    for (file, name) in diff.files.iter().zip(&names) {
        assert_eq!(file.path, PathBuf::from(name));
        assert_eq!(file.op, ChangeKind::Added);
        let text = file.diff.as_deref().unwrap();
        assert!(text.ends_with(&format!("\n+text of {name}\n")), "{text}");
    }
}

// A hook runs after Git has registered the new worktree and before the local
// changes are copied into it, so it can make either step fail.
#[cfg(unix)]
#[test]
fn a_failed_start_leaves_no_worktree_behind() {
    configure_for_tests();
    for (hook, failure) in [
        ("mkdir new.txt", "copy "),
        ("exit 7", "git worktree add (exit 7)"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let lower = root.path().join("lower");
        let merged = root.path().join("merged");
        std::fs::create_dir(&lower).unwrap();
        common::seed_repo(&lower);
        std::fs::write(lower.join("new.txt"), "fresh\n").unwrap();
        install_hook(&lower, &root.path().join("hooks"), hook);
        let before = git_output(&lower, &["worktree", "list", "--porcelain"]);

        let error = backend(BackendKind::Rcopy)
            .start(&lower, &merged)
            .unwrap_err();

        assert!(error.message().starts_with(failure), "{error}");
        assert!(!merged.exists());
        assert_eq!(
            git_output(&lower, &["worktree", "list", "--porcelain"]),
            before
        );
    }
}

#[cfg(unix)]
fn install_hook(lower: &std::path::Path, hooks: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(hooks).unwrap();
    let script = hooks.join("post-checkout");
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    common::git(
        lower,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
}

// The second start comes from a hook that Git runs in the middle of the first
// one, and from another process, so nothing here depends on timing.
#[cfg(unix)]
#[test]
fn a_start_for_the_same_place_is_refused_while_another_is_at_work() {
    const ROOT: &str = "CORTEXKIT_COW_TEST_SECOND_START";
    configure_for_tests();
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        for kind in [BackendKind::Rcopy, BackendKind::native()] {
            let error = backend(kind)
                .start(&root.join("lower"), &root.join("link/merged"))
                .unwrap_err();
            assert!(error.message().starts_with("another start is"), "{error}");
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    std::fs::create_dir(&lower).unwrap();
    common::seed_repo(&lower);
    std::os::unix::fs::symlink(".", root.path().join("link")).unwrap();
    // A process that was killed leaves its file behind. That reserves nothing.
    std::fs::write(root.path().join(".merged.cortexkit-cow-start"), "").unwrap();
    install_hook(
        &lower,
        &root.path().join("hooks"),
        &format!(
            "[ -z \"${ROOT}\" ] || exit 0\nunset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE\n\
             {ROOT}='{}' exec '{}' --exact --nocapture \
             a_start_for_the_same_place_is_refused_while_another_is_at_work",
            root.path().display(),
            std::env::current_exe().unwrap().display()
        ),
    );

    let cow = backend(BackendKind::Rcopy);
    cow.start(&lower, &merged).unwrap();

    assert_eq!(std::fs::read(merged.join("file.txt")).unwrap(), b"before\n");
    cow.stop(&merged).unwrap();
    let mut left: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["hooks", "link", "lower"]);
}

// A process that is killed never calls `stop`.
#[test]
fn a_workspace_left_behind_is_replaced_in_the_list_of_git_too() {
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    let unplugged = root.path().join("unplugged");
    std::fs::create_dir(&lower).unwrap();
    common::seed_repo(&lower);
    let cow = backend(BackendKind::Rcopy);
    // Git also misses the files of this one, but it is none of our business.
    cow.start(&lower, &unplugged).unwrap();
    std::fs::remove_dir_all(&unplugged).unwrap();
    cow.start(&lower, &merged).unwrap();
    let listed = git_output(&lower, &["worktree", "list", "--porcelain"]);
    let locked = lower.join(".git/worktrees/merged/locked");
    for left_behind in ["everything", "nothing", "no .git", "a started checkout"] {
        std::fs::write(merged.join("old.txt"), "old").unwrap();
        match left_behind {
            "nothing" => std::fs::remove_dir_all(&merged).unwrap(),
            "no .git" => std::fs::remove_file(merged.join(".git")).unwrap(),
            "a started checkout" => std::fs::write(&locked, "initializing").unwrap(),
            _ => {}
        }
        cow.start(&lower, &merged)
            .unwrap_or_else(|error| panic!("{left_behind}: {error}"));
        assert_eq!(
            std::fs::read(merged.join("file.txt")).unwrap(),
            b"before\n",
            "{left_behind}"
        );
        assert!(!merged.join("old.txt").exists(), "{left_behind}");
        assert_eq!(
            git_output(&lower, &["worktree", "list", "--porcelain"]),
            listed,
            "{left_behind}"
        );
    }
}

#[test]
fn a_locked_checkout_and_the_repository_of_the_source_are_not_replaced() {
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let linked = root.path().join("linked");
    let kept = root.path().join("kept");
    std::fs::create_dir(&project).unwrap();
    common::seed_repo(&project);
    for checkout in [&linked, &kept] {
        common::git(
            &project,
            &["worktree", "add", "--detach", checkout.to_str().unwrap()],
        );
    }
    common::git(&project, &["worktree", "lock", kept.to_str().unwrap()]);
    for (merged, reason) in [(&kept, "locked"), (&project, "repository of its source")] {
        std::fs::write(merged.join("mine.txt"), "mine").unwrap();
        let error = backend(BackendKind::Rcopy)
            .start(&linked, merged)
            .unwrap_err();
        assert!(error.message().contains(reason), "{error}");
        assert_eq!(std::fs::read(merged.join("mine.txt")).unwrap(), b"mine");
        assert_eq!(git_output(merged, &["status", "--short"]), "?? mine.txt\n");
    }
}

#[tokio::test]
async fn a_captured_patch_applies_whatever_the_diff_settings_are() {
    configure_for_tests();
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    std::fs::create_dir(&lower).unwrap();
    common::seed_repo(&lower);
    let text: String = (0..20).map(|line| format!("line {line}\n")).collect();
    std::fs::write(lower.join("file.txt"), &text).unwrap();
    common::git(
        &lower,
        &[
            "-c",
            "user.email=cow@test.invalid",
            "-c",
            "user.name=cow",
            "commit",
            "-qam",
            "longer",
        ],
    );
    common::git(&lower, &["config", "diff.context", "0"]);
    let cow = backend(BackendKind::Rcopy);
    cow.start(&lower, &merged).unwrap();
    let edited = text.replace("line 9\n", "another line\n");
    std::fs::write(merged.join("file.txt"), &edited).unwrap();
    std::fs::write(merged.join("new.txt"), "fresh\n").unwrap();

    let diff = cow.diff(&lower, &merged).await.unwrap();

    let patch: String = diff
        .files
        .iter()
        .map(|file| file.diff.as_deref().unwrap())
        .collect();
    let patch_file = root.path().join("patch");
    std::fs::write(&patch_file, patch).unwrap();
    common::git(&lower, &["apply", patch_file.to_str().unwrap()]);
    assert_eq!(
        std::fs::read_to_string(lower.join("file.txt")).unwrap(),
        edited
    );
    assert_eq!(std::fs::read(lower.join("new.txt")).unwrap(), b"fresh\n");
}

// A script in the place of Git reports when it starts and waits to be told to go
// on. Calls made one after another never bring the four starts that the test
// waits for before it lets the first one go on.
#[cfg(unix)]
#[tokio::test]
async fn four_git_calls_for_untracked_files_overlap_and_a_fifth_waits() {
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::fs::PermissionsExt,
        process::Command,
        time::Duration,
    };
    const INSIDE: &str = "CORTEXKIT_COW_TEST_CALLS";
    const FILES: usize = 11;
    let Some(root) = std::env::var_os(INSIDE).map(PathBuf::from) else {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("repository");
        std::fs::create_dir(&repository).unwrap();
        common::seed_repo(&repository);
        for index in 0..FILES {
            std::fs::write(repository.join(format!("new-{index:02}.txt")), "new\n").unwrap();
        }
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path)
            .map(|folder| folder.join("git"))
            .find(|git| git.is_file())
            .unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let script = bin.join("git");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncase \" $* \" in *' --no-index '*)\n\
                 echo start > '{0}/events'\nread _ < '{0}/turns'\necho end > '{0}/events'\n\
                 esac\nexec '{1}' \"$@\"\n",
                root.path().display(),
                git.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        for pipe in ["events", "turns"] {
            let made = Command::new("mkfifo").arg(root.path().join(pipe)).status();
            assert!(made.unwrap().success());
        }
        // PATH is set for a process of its own, not for the tests beside this one.
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "four_git_calls_for_untracked_files_overlap_and_a_fifth_waits",
                "--nocapture",
            ])
            .env(INSIDE, root.path())
            .env(
                "PATH",
                std::env::join_paths([bin].into_iter().chain(std::env::split_paths(&path)))
                    .unwrap(),
            )
            .status();
        assert!(status.unwrap().success());
        return;
    };

    configure_for_tests();
    // Open for both directions, so that neither side waits for the other to open.
    let pipe = |name: &str| {
        std::fs::File::options()
            .read(true)
            .write(true)
            .open(root.join(name))
            .unwrap()
    };
    let (events, mut turns) = (pipe("events"), pipe("turns"));
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(events).lines() {
            if sender.send(line.unwrap()).is_err() {
                return;
            }
        }
    });
    let repository = root.join("repository");
    let capture = tokio::spawn(async move {
        backend(BackendKind::Rcopy)
            .diff(&repository, &repository)
            .await
    });
    let steps = tokio::task::spawn_blocking(move || {
        // The limit only ends a run in which the call never comes.
        let expect = |event: &str| {
            let next = received.recv_timeout(Duration::from_secs(60));
            assert_eq!(next.as_deref(), Ok(event));
        };
        for _ in 0..4 {
            expect("start");
        }
        for ended in 1..=FILES {
            turns.write_all(b"\n").unwrap();
            expect("end");
            if ended + 4 <= FILES {
                expect("start");
            }
        }
    });
    steps.await.unwrap();
    let diff = capture.await.unwrap().unwrap();
    let paths: Vec<_> = diff.files.into_iter().map(|file| file.path).collect();
    let names: Vec<_> = (0..FILES)
        .map(|index| PathBuf::from(format!("new-{index:02}.txt")))
        .collect();
    assert_eq!(paths, names);
}

fn git_output(cwd: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn configure_for_tests() {
    static CONFIGURED: std::sync::Once = std::sync::Once::new();
    CONFIGURED.call_once(|| {
        configure_spawn_trampoline(env!("CARGO_BIN_EXE_cortexkit-cow-spawn-fixture")).unwrap();
    });
}
