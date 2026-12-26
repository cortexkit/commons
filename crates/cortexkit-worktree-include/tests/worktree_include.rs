use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use cortexkit_worktree_include::{is_credential_name, select, ListError, Options, Selection};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Fixture {
    files: BTreeMap<String, String>,
    #[serde(default)]
    tracked: Vec<String>,
    #[serde(default)]
    links: BTreeMap<String, String>,
    #[serde(default)]
    submodules: Vec<String>,
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(
        dir.path(),
        &["config", "core.excludesFile", ".fixture-no-global-excludes"],
    );
    dir
}

fn write(root: &Path, path: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[cfg(unix)]
fn dir_link(root: &Path, link: &str, target: &str) {
    std::os::unix::fs::symlink(target, root.join(link)).unwrap();
}

#[cfg(windows)]
fn dir_link(root: &Path, link: &str, target: &str) {
    // A junction does not require Administrator privileges or Developer Mode.
    let output = Command::new("cmd.exe")
        .current_dir(root)
        .args(["/C", "mklink", "/J", link, target])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mklink /J: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn result_json(result: Result<Selection, ListError>) -> Value {
    match result {
        Ok(Selection { selected, skipped }) => json!({
            "selected": selected.into_iter().map(|file| json!({"path": file.path, "bytes": file.bytes})).collect::<Vec<_>>(),
            "skipped": skipped.into_iter().map(|file| json!({"path": file.path, "reason": format!("{:?}", file.reason)})).collect::<Vec<_>>()
        }),
        Err(ListError::InvalidLine {
            line_number, line, ..
        }) => {
            json!({"error": "InvalidLine", "line_number": line_number, "line": line})
        }
        Err(ListError::EntryLimit { max_entries }) => {
            json!({"error": "EntryLimit", "max_entries": max_entries})
        }
        Err(ListError::Read { path, .. }) => {
            json!({"error": "Read", "file_name": path.file_name().unwrap().to_str().unwrap()})
        }
        Err(error) => panic!("unexpected selection error: {error}"),
    }
}

fn check_vector(name: &str) {
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-vectors/worktree-include-v1")
        .join(name);
    let fixture: Fixture =
        serde_json::from_slice(&fs::read(fixture_path.join("fixture.json")).unwrap()).unwrap();
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    for path in [".gitignore", ".worktreeinclude", "config/.gitignore"] {
        if fixture_path.join(path).is_file() {
            write(&root, path, fs::read(fixture_path.join(path)).unwrap());
        }
    }
    for (path, contents) in fixture.files {
        write(&root, &path, contents);
    }
    for path in fixture.tracked {
        git(&root, &["add", "-f", "--", &path]);
    }
    for (link, target) in fixture.links {
        dir_link(&root, &link, &target);
    }
    for path in fixture.submodules {
        let submodule = root.join(&path);
        git(&submodule, &["init", "-q"]);
        git(&submodule, &["add", ".gitignore"]);
        git(
            &submodule,
            &[
                "-c",
                "user.name=Tester",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Fixture commit",
            ],
        );
        git(&root, &["add", "-f", "--", &path]);
    }

    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(fixture_path.join("expected.json")).unwrap()).unwrap();
    for (index, mut expected) in cases.into_iter().enumerate() {
        let limits = expected
            .as_object_mut()
            .unwrap()
            .remove("options")
            .unwrap_or(Value::Null);
        let options = Options {
            exclude_credentials: limits["exclude_credentials"].as_bool().unwrap_or(false),
            max_files: limits["max_files"]
                .as_u64()
                .map(|n| usize::try_from(n).unwrap()),
            max_bytes: limits["max_bytes"].as_u64(),
            max_entries: limits["max_entries"]
                .as_u64()
                .map_or(Options::default().max_entries, |n| {
                    usize::try_from(n).unwrap()
                }),
        };
        assert_eq!(
            result_json(select(&root, &options)),
            expected,
            "vector {name} case {index}"
        );
    }
}

#[test]
fn worktree_include_basic_vector() {
    check_vector("basic");
}

#[test]
fn worktree_include_links_vector() {
    check_vector("links");
}

#[test]
fn worktree_include_linked_list_vector() {
    check_vector("linked-list");
}

#[cfg(unix)]
#[test]
fn worktree_include_list_symlink_to_regular_file_is_not_read() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".gitignore", "carry.txt\n");
    write(&root, "carry.txt", "not selected");
    write(&root, "real-list", "carry.txt\n");
    std::os::unix::fs::symlink("real-list", root.join(".worktreeinclude")).unwrap();

    assert!(matches!(select(&root, &Options::default()),
        Err(ListError::Read { path, .. }) if path.ends_with(".worktreeinclude")
    ));
}

#[test]
fn worktree_include_discovery_vector() {
    check_vector("discovery");
}

#[test]
fn worktree_include_unanchored_folder_vector() {
    check_vector("folders");
}

#[test]
fn worktree_include_submodule_vector() {
    check_vector("submodule");
}

#[test]
fn worktree_include_invalid_vector() {
    check_vector("invalid");
}

#[test]
fn worktree_include_absent_vector() {
    check_vector("absent");
}

#[test]
fn worktree_include_git_info_and_global_excludes() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".worktreeinclude", "/*.txt\n");
    write(&root, ".git/info/exclude", "info.txt\n");
    write(&root, ".git/global-excludes", "global.txt\n");
    git(
        &root,
        &["config", "core.excludesFile", ".git/global-excludes"],
    );
    for file in ["info.txt", "global.txt", "visible.txt"] {
        write(&root, file, "x");
    }
    assert_eq!(
        result_json(select(&root, &Options::default())),
        json!({
            "selected": [{"path": "global.txt", "bytes": 1}, {"path": "info.txt", "bytes": 1}],
            "skipped": []
        })
    );
}

#[test]
fn worktree_include_ignores_inherited_git_repository() {
    const ROOT_ENV: &str = "CK_TEST_WORKTREE_INCLUDE_ROOT";
    if let Some(root) = std::env::var_os(ROOT_ENV) {
        assert_eq!(
            result_json(select(Path::new(&root), &Options::default())),
            json!({"selected": [{"path": "chosen/local.txt", "bytes": 5}], "skipped": []})
        );
        return;
    }

    let checkout = repo();
    let other = repo();
    let root = checkout.path().canonicalize().unwrap();
    write(&root, ".git/info/exclude", "chosen/\n");
    write(&root, ".worktreeinclude", "/chosen/\n");
    write(&root, "chosen/local.txt", "local");

    // Give only the test subprocess a conflicting Git environment.
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "worktree_include_ignores_inherited_git_repository",
        ])
        .env(ROOT_ENV, root)
        .env("GIT_DIR", other.path().join(".git"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn worktree_include_does_not_run_repo_fsmonitor() {
    use std::os::unix::fs::PermissionsExt;

    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".gitignore", "chosen/\n");
    write(&root, ".worktreeinclude", "/chosen/\n");
    write(&root, "chosen/local.txt", "local");
    write(&root, "tracked.txt", "tracked");
    git(&root, &["add", "--", "tracked.txt"]);
    write(
        &root,
        "monitor",
        "#!/bin/sh\nprintf ran > .git/monitor-ran\n",
    );
    fs::set_permissions(root.join("monitor"), fs::Permissions::from_mode(0o700)).unwrap();
    git(&root, &["config", "core.fsmonitor", "./monitor"]);

    assert_eq!(
        result_json(select(&root, &Options::default())),
        json!({"selected": [{"path": "chosen/local.txt", "bytes": 5}], "skipped": []})
    );
    assert!(!root.join(".git/monitor-ran").exists());
}

#[test]
fn worktree_include_literal_prefixes_prune_before_entry_limit() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".gitignore", "/one/\n/two/\n/unrelated/\n");
    write(&root, ".worktreeinclude", "/one/a/*.txt\n/two/b/*.txt\n");
    write(&root, "one/a/yes.txt", "x");
    write(&root, "two/b/yes.txt", "x");
    for index in 0..24 {
        write(&root, &format!("one/ab/padding-{index}.txt"), "x");
        write(&root, &format!("unrelated/padding-{index}.txt"), "x");
    }
    let options = Options {
        max_entries: 8,
        ..Options::default()
    };
    assert_eq!(
        result_json(select(&root, &options)),
        json!({
            "selected": [{"path": "one/a/yes.txt", "bytes": 1}, {"path": "two/b/yes.txt", "bytes": 1}],
            "skipped": []
        })
    );
    write(
        &root,
        ".worktreeinclude",
        "/one/a/*.txt\n/two/b/*.txt\n/unrelated/\n",
    );
    assert!(matches!(
        select(&root, &options),
        Err(ListError::EntryLimit { max_entries: 8 })
    ));
}

#[test]
fn worktree_include_escaped_names_reach_into_ignored_folders() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(
        &root,
        ".gitignore",
        "/!cache/\n/#notes/\n/\\[old\\]/\n/unrelated/\n",
    );
    write(
        &root,
        ".worktreeinclude",
        "\\!cache/item.txt\n\\#notes/item.txt\n/\\[old\\]/deep\\ er/*.txt\n",
    );
    for file in [
        "!cache/item.txt",
        "!cache/other.txt",
        "#notes/item.txt",
        "[old]/deep er/item.txt",
    ] {
        write(&root, file, "x");
    }
    for index in 0..24 {
        write(&root, &format!("[old]/else/padding-{index}.txt"), "x");
        write(&root, &format!("unrelated/item-{index}.txt"), "x");
    }
    // The padding alone exceeds the limit if either of its folders is entered.
    let options = Options {
        max_entries: 16,
        ..Options::default()
    };
    assert_eq!(
        result_json(select(&root, &options)),
        json!({
            "selected": [
                {"path": "!cache/item.txt", "bytes": 1},
                {"path": "#notes/item.txt", "bytes": 1},
                {"path": "[old]/deep er/item.txt", "bytes": 1}
            ],
            "skipped": []
        })
    );
}

#[test]
fn worktree_include_final_wildcard_does_not_walk_unrelated_folders() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".gitignore", "/!cache/\n/logs/\n/notes/\n/two/\n");
    // The other patterns do match something further down, and keep doing so.
    write(
        &root,
        ".worktreeinclude",
        "\\!cache/*.txt\n/logs/2*\n/notes/**/*.txt\n/two/*/*.txt\n/two/*.txt\n",
    );
    for file in [
        "!cache/item.txt",
        "logs/2026/day/log",
        "notes/a/b/note.txt",
        "two/a/item.txt",
    ] {
        write(&root, file, "x");
    }
    for index in 0..40 {
        write(&root, &format!("!cache/build/{index}/part.txt"), "x");
        write(&root, &format!("logs/1999/{index}"), "x");
    }
    // The padding alone exceeds the limit if either of its folders is entered.
    let options = Options {
        max_entries: 32,
        ..Options::default()
    };
    assert_eq!(
        result_json(select(&root, &options)),
        json!({
            "selected": [
                {"path": "!cache/item.txt", "bytes": 1},
                {"path": "logs/2026/day/log", "bytes": 1},
                {"path": "notes/a/b/note.txt", "bytes": 1},
                {"path": "two/a/item.txt", "bytes": 1}
            ],
            "skipped": []
        })
    );
}

#[test]
fn worktree_include_credential_names_are_ascii_case_insensitive() {
    for name in [
        ".ENV",
        ".Env.dev",
        "host.PEM",
        "host.Key",
        "host.p12",
        "host.pfx",
        "id_RSA.pub",
        "ID_ED25519-backup",
        "Credentials.txt",
        "xSECRET",
        "apiToken.json",
    ] {
        assert!(is_credential_name(name), "{name}");
    }
    for name in [
        "env",
        ".envrc",
        ".environment",
        "host.pub",
        "id_dsa",
        "id_ed255",
        "public.pem.txt",
    ] {
        assert!(!is_credential_name(name), "{name}");
    }
}

#[test]
fn worktree_include_linked_root_ancestor_selects_normally() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let root = parent.join("real/project");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    write(&root, ".gitignore", "ignored.txt\n");
    write(&root, ".worktreeinclude", "ignored.txt\n");
    write(&root, "ignored.txt", "pick me");
    dir_link(&parent, "alias", "real");

    assert_eq!(
        result_json(select(&parent.join("alias/project"), &Options::default())),
        json!({"selected": [{"path": "ignored.txt", "bytes": 7}], "skipped": []})
    );
}

#[test]
fn worktree_include_named_ignored_scripts_with_tracked_siblings() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".gitignore", "/.cortexkit/\n");
    write(&root, ".worktreeinclude", ".cortexkit/scripts/\n");
    write(&root, ".cortexkit/rules.toml", "tracked");
    write(&root, ".cortexkit/scripts/local.sh", "local");
    git(&root, &["add", "-f", "--", ".cortexkit/rules.toml"]);

    assert_eq!(
        result_json(select(&root, &Options::default())),
        json!({"selected": [{"path": ".cortexkit/scripts/local.sh", "bytes": 5}], "skipped": []})
    );
}

#[test]
fn worktree_include_list_reports_invalid_utf8_at_its_line() {
    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(
        &root,
        ".worktreeinclude",
        b"first\r\nsecond\r\nthird\xff\r\n",
    );
    assert!(matches!(select(&root, &Options::default()),
        Err(ListError::InvalidLine { line_number: 3, line, .. }) if line == "third\u{fffd}"
    ));
}

#[cfg(unix)]
#[test]
fn worktree_include_git_path_input_is_nul_delimited_and_literal() {
    use std::os::unix::ffi::OsStrExt;

    let dir = repo();
    let root = dir.path().canonicalize().unwrap();
    write(&root, ".worktreeinclude", "*.txt\n");
    write(&root, ".gitignore", "*.txt\n");
    write(&root, ":magic.txt", "x");
    write(&root, "with\nnewline.txt", "x");
    // Some filesystems (APFS on macOS) refuse a name that isn't UTF-8 with
    // EILSEQ, so the non-UTF-8 skip is checked only where such a name exists.
    let name = std::ffi::OsStr::from_bytes(b"byte-\xff.txt");
    let non_utf8 = match fs::write(root.join(name), "x") {
        Ok(()) => true,
        Err(error) if error.raw_os_error() == Some(libc::EILSEQ) => false,
        Err(error) => panic!("creating the non-UTF-8 name failed: {error}"),
    };
    let selected = select(&root, &Options::default()).unwrap();
    assert_eq!(
        selected
            .selected
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        [":magic.txt", "with\nnewline.txt"]
    );
    if non_utf8 {
        assert_eq!(selected.skipped.len(), 1);
        assert_eq!(
            selected.skipped[0].reason,
            cortexkit_worktree_include::SkipReason::NonUtf8Path
        );
    } else {
        assert!(selected.skipped.is_empty());
    }
}
