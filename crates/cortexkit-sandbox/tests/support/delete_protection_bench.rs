use super::{launcher, profile, read_failure};
use cortexkit_sandbox::{DeleteRule, SandboxOptionalRules};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const DELETES: usize = 20_000;
const CHECKOUT: usize = 10_000;

#[test]
#[ignore = "performance measurement; run with --release on an idle Linux host"]
fn delete_protection_benchmark() {
    let fixture = tempfile::tempdir_in("/dev/shm").unwrap();
    let mut profile = profile(fixture.path());
    let protected = profile.temp_dir.join("protected");
    let work = protected.join("work");
    fs::create_dir_all(&work).unwrap();
    profile.read_allow.push(PathBuf::from("/"));
    let target = std::env::current_exe().unwrap();
    let mut rules = SandboxOptionalRules::default();
    let baseline = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    rules.delete = Some(DeleteRule {
        within: vec![protected.clone()],
        allow: vec![work.clone()],
        ..Default::default()
    });
    let guarded = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    let sentinel = protected.join("kept");
    fs::File::create(&sentinel).unwrap();
    let (_, output) = timed(
        &guarded,
        &work,
        &["/usr/bin/rm", sentinel.to_str().unwrap()],
    );
    assert!(!output.status.success() && sentinel.exists(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("delete_refusals=1"),
        "{output:?}"
    );

    let repo = work.join("repo");
    fs::create_dir(&repo).unwrap();
    git_run(&repo, &["init", "-q"]);
    git_run(&repo, &["config", "user.name", "Delete benchmark"]);
    git_run(&repo, &["config", "user.email", "bench@example.test"]);
    let first = revision(&repo, "first");
    fs::remove_dir_all(repo.join("first")).unwrap();
    let second = revision(&repo, "second");

    let mut removes = [Vec::new(), Vec::new()];
    let mut checkouts = [Vec::new(), Vec::new()];
    for mode in [0, 1, 1, 0, 0, 1] {
        let bytes = [&baseline, &guarded][mode];
        let files = work.join("delete-fixture");
        create_files(&files, DELETES);
        let (elapsed, output) = timed(
            bytes,
            &work,
            &[
                target.to_str().unwrap(),
                "--exact",
                "delete_protection::bench::delete_protection_benchmark_child",
            ],
        );
        assert!(output.status.success(), "{output:?}");
        print_profile(&output);
        fs::remove_dir(&files).unwrap();
        removes[mode].push(elapsed);

        git_run(&repo, &["checkout", "-q", "--detach", &first]);
        let (elapsed, output) = timed(
            bytes,
            &repo,
            &["/usr/bin/git", "checkout", "-q", "--detach", &second],
        );
        assert!(output.status.success(), "{output:?}");
        print_profile(&output);
        checkouts[mode].push(elapsed);
    }
    for (name, mut results) in [
        ("20,000 unlinks", removes),
        ("git checkout (10,000 removed and 10,000 added)", checkouts),
    ] {
        results[0].sort_unstable();
        results[1].sort_unstable();
        println!(
            "{name}: baseline {:?}, guarded {:?}; medians {:?}, {:?}",
            results[0], results[1], results[0][1], results[1][1]
        );
    }
}

#[test]
fn delete_protection_benchmark_child() {
    if std::env::var_os("CK_SANDBOX_TEST_DELETE_BENCH").is_some() {
        for index in 0..DELETES {
            fs::remove_file(format!("delete-fixture/{index}")).unwrap();
        }
    }
}

fn create_files(path: &Path, count: usize) {
    fs::create_dir(path).unwrap();
    for index in 0..count {
        fs::File::create(path.join(index.to_string())).unwrap();
    }
}

fn revision(repo: &Path, directory: &str) -> String {
    create_files(&repo.join(directory), CHECKOUT);
    git_run(repo, &["add", "-A"]);
    git_run(repo, &["commit", "-qm", directory]);
    String::from_utf8(git_run(repo, &["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned()
}

fn git_run(directory: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("/usr/bin/git");
    let output = git_environment(&mut command)
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

fn git_environment(command: &mut Command) -> &mut Command {
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
}

fn timed(bytes: &[u8], cwd: &Path, target: &[&str]) -> (Duration, Output) {
    let (mut command, failure) = launcher(bytes, None, &[], target);
    let start = Instant::now();
    let output = git_environment(&mut command)
        .current_dir(cwd)
        .env("CK_SANDBOX_TEST_DELETE_BENCH", "1")
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    drop(command);
    assert_eq!(read_failure(failure), "", "{output:?}");
    (elapsed, output)
}

fn print_profile(output: &Output) {
    if !output.stderr.is_empty() {
        println!("{}", String::from_utf8_lossy(&output.stderr));
    }
}
