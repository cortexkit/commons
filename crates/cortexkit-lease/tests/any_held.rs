//! `FileLeaseStore::any_held` as seen from another process than the holder.

#![cfg(any(target_os = "linux", target_vendor = "apple", windows))]

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use cortexkit_lease::{FileLeaseStore, LeaseError, LeaseKey, LeaseStore};

const HOLDER_DIR: &str = "CORTEXKIT_LEASE_TEST_HOLDER_DIR";

fn key() -> LeaseKey {
    LeaseKey::new("held-tests", "sqlite", "main")
}

/// Not a test of its own: other tests start this binary again to run it as the
/// second process. It takes the lease, says so, and holds it until its stdin
/// closes.
#[test]
fn holder_process() {
    let Some(dir) = std::env::var_os(HOLDER_DIR) else {
        return;
    };
    let lease = FileLeaseStore::new(dir).acquire(&key()).unwrap();
    println!("\nheld");
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_line(&mut String::new()).unwrap();
    drop(lease);
}

/// A second process that holds the lease. Dropping it kills only that child.
struct Holder(Child);

impl Holder {
    fn start(dir: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "holder_process", "--nocapture"])
            .env(HOLDER_DIR, dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let held = BufReader::new(child.stdout.as_mut().unwrap())
            .lines()
            .any(|line| line.unwrap() == "held");
        assert!(held, "the second process did not get the lease");
        Self(child)
    }

    fn stop(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().unwrap().success());
    }

    fn kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cortexkit-lease-held-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn held(&self) -> bool {
        FileLeaseStore::new(&self.0).any_held().unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_running_holder_is_seen_and_a_stopped_or_killed_one_is_not() {
    let dir = Dir::new();
    assert!(!dir.held(), "nobody ever took a lease here");

    let holder = Holder::start(&dir.0);
    assert!(dir.held(), "running");
    holder.stop();
    assert!(!dir.held(), "stopped normally");

    let holder = Holder::start(&dir.0);
    assert!(dir.held(), "running again");
    holder.kill();
    assert!(!dir.held(), "killed");
}

/// A module locks its lease file before it writes the first epoch, so for a
/// moment the held file is empty.
#[test]
fn a_held_lease_that_is_still_empty_is_seen() {
    let dir = Dir::new();
    let path = dir.0.join("0123456789abcdef.lease");
    let file = std::fs::File::create(&path).unwrap();
    assert!(!dir.held());
    fs2::FileExt::try_lock_exclusive(&file).unwrap();
    assert!(dir.held());
}

#[test]
fn shared_holders_and_other_files_are_not_reported() {
    let dir = Dir::new();
    let shared = FileLeaseStore::new(&dir.0).acquire_shared(&key()).unwrap();
    assert!(!dir.held(), "a shared lease");
    drop(shared);

    let file = std::fs::File::create(dir.0.join("other.lock")).unwrap();
    fs2::FileExt::try_lock_exclusive(&file).unwrap();
    assert!(!dir.held(), "a locked file that is no lease");
}

#[test]
fn a_missing_directory_holds_no_lease() {
    let dir = Dir::new();
    assert!(!FileLeaseStore::new(dir.0.join("absent"))
        .any_held()
        .unwrap());
}

/// Linux tells about locks in one list for the whole computer. A held lease must
/// be found in it however long the list is and however fast it changes.
#[test]
fn a_held_lease_is_seen_while_many_other_locks_come_and_go() {
    let dir = Dir::new();
    let others = Dir::new();
    let locked = |name: String| {
        let file = std::fs::File::create(others.0.join(name)).unwrap();
        fs2::FileExt::try_lock_exclusive(&file).unwrap();
        file
    };
    for count in [0, 60, 200] {
        let mut kept: Vec<_> = (0..count / 2).map(|n| locked(format!("a{n}"))).collect();
        let lease = FileLeaseStore::new(&dir.0).acquire(&key()).unwrap();
        kept.extend((0..count / 2).map(|n| locked(format!("b{n}"))));
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for thread in 0..3 {
                let (locked, done) = (&locked, &done);
                scope.spawn(move || {
                    while !done.load(Ordering::Relaxed) {
                        // Closing isn't enough while another test starts a
                        // process: until it runs its program, the new process
                        // has a copy of every open file.
                        fs2::FileExt::unlock(&locked(format!("c{thread}"))).unwrap();
                    }
                });
            }
            let missed = (0..1_000).filter(|_| !dir.held()).count();
            done.store(true, Ordering::Relaxed);
            assert_eq!(missed, 0, "with {count} other locks");
        });
        drop(lease);
    }
}

/// Asking all the time never costs a module its lease, and changes no file.
#[test]
fn a_module_that_starts_while_somebody_asks_always_gets_its_lease() {
    let dir = Dir::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    dir.held();
                }
            });
        }
        let store = FileLeaseStore::new(&dir.0);
        let mut refused = Vec::new();
        for attempt in 0..5_000 {
            match store.acquire(&key()) {
                Ok(lease) => drop(lease),
                Err(LeaseError::Held { .. }) => refused.push(attempt),
                Err(error) => panic!("{error}"),
            }
        }
        done.store(true, Ordering::Relaxed);
        assert!(refused.is_empty(), "refused at {refused:?}");
    });
}
