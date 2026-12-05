#![cfg(feature = "sqlite")]

use cortexkit_store::{open_sqlite, Isolation, StorageBackend, StorageDescriptor};
use std::{sync::Barrier, thread};

#[test]
fn sqlite_initialization_concurrent_first_opens_smoke() {
    const THREADS: usize = 16;
    let start = Barrier::new(THREADS);
    let descriptor = StorageDescriptor {
        module_id: "initialization-tests".into(),
        storage_namespace: "main".into(),
        isolation: Isolation::Module,
        backend: StorageBackend::Sqlite {
            path: ":memory:".into(),
        },
    };

    // This test has its own process so these threads contend on the first store
    // open. It is a smoke test, not proof against an arm64 timing-dependent race.
    thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                start.wait();
                open_sqlite(&descriptor).expect("open private in-memory store");
            });
        }
    });
}
