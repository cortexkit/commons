use super::*;
use std::cell::RefCell;

thread_local! {
    static AFTER_PIPES: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static AFTER_READABLE_DIRECTORY: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    #[cfg(windows)]
    static AFTER_CACHE_CHUNK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

pub(super) fn after_readable_directory() {
    if let Some(hook) = AFTER_READABLE_DIRECTORY.with_borrow_mut(Option::take) {
        hook();
    }
}

#[test]
fn confined_helper_readable_cancel_during_validation() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    AFTER_READABLE_DIRECTORY.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || flag.store(true, Ordering::Release)));
    });
    let directory = tempfile::tempdir().unwrap();
    let canonical = directory.path().canonicalize().unwrap();
    let mut options = ConfinedHelperOptions::new(NonZeroU64::MIN);
    options.cancel = Some(cancel);
    options.readable = vec![canonical.clone(), canonical.join("missing")];
    options.windows_cache_dir = Some(canonical.join("cache"));
    let error =
        start_confined_helper(&std::env::current_exe().unwrap(), &[], &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::Cancelled, "{error}");
    assert!(AFTER_READABLE_DIRECTORY.with_borrow(Option::is_none));
    assert!(!canonical.join("cache").exists());
}

pub(super) fn after_pipes() {
    if let Some(hook) = AFTER_PIPES.with_borrow_mut(Option::take) {
        hook();
    }
}

#[cfg(windows)]
pub(super) fn after_cache_chunk() {
    if let Some(hook) = AFTER_CACHE_CHUNK.with_borrow_mut(Option::take) {
        hook();
    }
}

#[cfg(windows)]
#[test]
fn confined_helper_cancel_deletes_partial_cache_copy() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    AFTER_CACHE_CHUNK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || flag.store(true, Ordering::Release)));
    });
    let directory = tempfile::tempdir().unwrap();
    let cache = directory.path().join("cache");
    let mut options = ConfinedHelperOptions::new(NonZeroU64::MIN);
    options.cancel = Some(cancel);
    options.windows_cache_dir = Some(cache.clone());
    let error =
        start_confined_helper(&std::env::current_exe().unwrap(), &[], &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::Cancelled, "{error}");
    assert!(AFTER_CACHE_CHUNK.with_borrow(Option::is_none));
    let entries: Vec<_> = std::fs::read_dir(cache)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert!(std::fs::read_dir(entries[0].path())
        .unwrap()
        .next()
        .is_none());
}

#[test]
fn confined_helper_cancel_between_pipes_and_spawn() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    AFTER_PIPES.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || flag.store(true, Ordering::Release)));
    });
    let directory = tempfile::tempdir().unwrap();
    let cache = directory.path().join("cache");
    let mut options = ConfinedHelperOptions::new((512_u64 * 1024 * 1024).try_into().unwrap());
    options.cancel = Some(cancel);
    options.windows_cache_dir = Some(cache.clone());
    let error = platform::start(&std::env::current_exe().unwrap(), &[], &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::Cancelled, "{error}");
    assert!(AFTER_PIPES.with_borrow(Option::is_none));
    #[cfg(windows)]
    assert!(std::fs::read_dir(cache)
        .unwrap()
        .all(|entry| entry.unwrap().path().is_dir()));
}

#[test]
fn confined_helper_cancel_while_readiness_pipe_is_idle() {
    let (reader, _writer) = io::pipe().unwrap();
    #[cfg(unix)]
    let reader = File::from(std::os::fd::OwnedFd::from(reader));
    #[cfg(windows)]
    let reader = File::from(std::os::windows::io::OwnedHandle::from(reader));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut options = ConfinedHelperOptions::new(NonZeroU64::MIN);
    options.cancel = Some(cancel.clone());
    let signal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        let signalled = Instant::now();
        cancel.store(true, Ordering::Release);
        signalled
    });
    let error =
        wait_readable(&reader, Instant::now() + Duration::from_secs(2), &options).unwrap_err();
    let observed = Instant::now();
    let signalled = signal.join().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted, "{error}");
    assert!(observed.saturating_duration_since(signalled) < Duration::from_millis(250));
}
