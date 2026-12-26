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
    use std::os::unix::fs::PermissionsExt;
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
        let hooks = root.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let script = hooks.join("post-checkout");
        std::fs::write(&script, format!("#!/bin/sh\n{hook}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        common::git(
            &lower,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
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
