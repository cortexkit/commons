use cortexkit_sandbox::{
    ready_confined_helper, start_confined_helper, ConfineWall, ConfinedHelper,
    ConfinedHelperEndReason, ConfinedHelperOptions,
};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

#[path = "confined_helper/readable.rs"]
mod readable;
#[cfg(windows)]
#[path = "confined_helper/windows.rs"]
mod windows;

const DATA_SIZE: usize = 50 * 1024 * 1024;
const MEMORY: u64 = 512 * 1024 * 1024;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    if args.first().is_some_and(|arg| arg == "--profile-launcher") {
        windows::profile_launcher(Path::new(&args[1]));
        return;
    }
    #[cfg(windows)]
    if args.first().is_some_and(|arg| arg == "--foreign-probe") {
        windows::foreign_probe();
        return;
    }
    if args.first().is_some_and(|arg| arg == "--helper") {
        child(&args[1..]);
        return;
    }
    let cases: &[(&str, fn())] = &[
        ("confined_helper_io", transfer),
        ("confined_helper_unready", refuses_unready),
        ("confined_helper_cancel_start", cancel_start),
        ("confined_helper_exit", exit_and_kill),
        ("confined_helper_cpu", cpu),
        ("confined_helper_memory", memory),
        ("confined_helper_files_and_network", files_and_network),
        (
            "confined_helper_readable_loads_library",
            readable::loads_library,
        ),
        (
            "confined_helper_readable_refuses_mutation",
            readable::refuses_mutation,
        ),
        (
            "confined_helper_readable_refuses_other_paths",
            readable::refuses_other_paths,
        ),
        (
            "confined_helper_readable_refuses_program_start",
            readable::refuses_program_start,
        ),
        (
            "confined_helper_readable_still_denies_network",
            readable::still_denies_network,
        ),
        (
            "confined_helper_readable_refuses_invalid_paths",
            readable::refuses_invalid_paths,
        ),
        #[cfg(windows)]
        (
            "confined_helper_readable_windows_acl_scope",
            readable::windows_acl_scope,
        ),
        #[cfg(unix)]
        ("confined_helper_inheritance", inheritance),
        #[cfg(windows)]
        ("confined_helper_windows_boundaries", windows::boundaries),
        #[cfg(windows)]
        ("confined_helper_windows_mitigations", windows::mitigations),
        #[cfg(windows)]
        ("confined_helper_windows_inheritance", windows::inheritance),
        #[cfg(windows)]
        (
            "confined_helper_windows_no_pipes_in_concurrent_commands",
            windows::no_pipes_in_concurrent_commands,
        ),
        #[cfg(windows)]
        (
            "confined_helper_windows_holder_cleanup",
            windows::holder_cleanup,
        ),
        #[cfg(windows)]
        ("confined_helper_windows_cache", windows::cache),
        #[cfg(windows)]
        (
            "confined_helper_profile_recovery",
            windows::profile_recovery,
        ),
        #[cfg(all(windows, feature = "test-support"))]
        ("confined_helper_standalone", windows::standalone),
    ];
    let list = args.iter().any(|arg| arg == "--list");
    let exact = args.iter().any(|arg| arg == "--exact");
    if args.iter().any(|arg| arg == "--ignored") {
        return;
    }
    let (mut passed, mut failed) = (0, 0);
    for (name, test) in cases {
        let mut filters = args
            .iter()
            .filter(|arg| !arg.to_string_lossy().starts_with('-') && *arg != "terse")
            .peekable();
        if filters.peek().is_some()
            && !filters.any(|filter| {
                if exact {
                    filter == *name
                } else {
                    name.contains(filter.to_string_lossy().as_ref())
                }
            })
        {
            continue;
        }
        if list {
            println!("{name}: test");
        } else if std::panic::catch_unwind(test).is_ok() {
            println!("test {name} ... ok");
            passed += 1;
        } else {
            println!("test {name} ... FAILED");
            failed += 1;
        }
    }
    if !list {
        println!("confined_helper: {passed} tests passed; {failed} failed");
    }
    if failed != 0 {
        std::process::exit(1);
    }
}

fn options(directory: &Path) -> ConfinedHelperOptions {
    let mut options = ConfinedHelperOptions::new(MEMORY.try_into().unwrap());
    options.windows_cache_dir = Some(directory.join("cache"));
    options.capture_stderr = true;
    options
}

fn start(mode: &str, options: &ConfinedHelperOptions) -> ConfinedHelper {
    let executable = std::env::current_exe().unwrap();
    start_confined_helper(
        &executable,
        &[OsStr::new("--helper"), OsStr::new(mode)],
        options,
    )
    .unwrap()
}

fn child(args: &[std::ffi::OsString]) {
    match args[0].to_str().unwrap() {
        "no-ready" => return,
        "legacy-ready" => {
            io::stdout().write_all(&[0xc3]).unwrap();
            io::stdout().flush().unwrap();
            return;
        }
        "incorrect-marker" => {
            io::stdout().write_all(b"!").unwrap();
            io::stdout().flush().unwrap();
            return;
        }
        "no-ready-hang" => loop {
            std::thread::park();
        },
        _ => {}
    }
    ready_confined_helper().unwrap();
    match args[0].to_str().unwrap() {
        "readable" => readable::probe(&args[1..]),
        "transfer" => {
            std::thread::spawn(|| {
                let mut count = 0;
                let mut buffer = [0; 8192];
                let mut input = io::stdin().lock();
                let mut output = io::stdout().lock();
                loop {
                    let size = input.read(&mut buffer).unwrap();
                    if size == 0 {
                        break;
                    }
                    count += size;
                    for byte in &mut buffer[..size] {
                        *byte ^= 0x55;
                    }
                    output.write_all(&buffer[..size]).unwrap();
                }
                assert_eq!(count, DATA_SIZE);
                output.flush().unwrap();
            })
            .join()
            .unwrap();
            eprintln!("done");
        }
        "read" => {
            assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
        }
        "spin" => loop {
            std::hint::black_box(17);
        },
        "memory" => {
            #[cfg(target_os = "macos")]
            {
                // Merely reserving address space doesn't add to the footprint.
                // Dirty every page and keep it resident for the monitor to see.
                let mut allocation = vec![0u8; 64 * 1024 * 1024];
                for byte in allocation.iter_mut().step_by(4096) {
                    // SAFETY: each byte is in the live allocation.
                    unsafe { std::ptr::write_volatile(byte, 1) };
                }
                loop {
                    std::hint::black_box(&allocation);
                    std::thread::park();
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let layout = std::alloc::Layout::array::<u8>(MEMORY as usize * 2).unwrap();
                // SAFETY: layout is nonzero and the returned pointer is deallocated
                // with the same layout if the budget was not enforced.
                let allocation = unsafe { std::alloc::alloc_zeroed(layout) };
                if !allocation.is_null() {
                    unsafe { std::alloc::dealloc(allocation, layout) };
                    panic!("the helper allocated twice its memory budget");
                }
            }
        }
        "files-and-network" => {
            for path in &args[1..3] {
                assert!(std::fs::read(path).is_err(), "read access to {path:?}");
            }
            for path in &args[3..5] {
                assert!(
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)
                        .is_err(),
                    "write access to {path:?}"
                );
            }
            #[cfg(windows)]
            assert!(
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open("helper-write-probe")
                    .is_err(),
                "write access to the staged executable directory"
            );
            let loopback = args[5]
                .to_str()
                .unwrap()
                .parse::<std::net::SocketAddr>()
                .unwrap();
            let external = "1.1.1.1:443".parse::<std::net::SocketAddr>().unwrap();
            #[cfg(windows)]
            windows::probe_network([loopback, external]);
            #[cfg(not(windows))]
            probe_tcp([loopback, external]);
            #[cfg(unix)]
            assert!(std::os::unix::net::UnixStream::connect(&args[7]).is_err());
            #[cfg(target_os = "linux")]
            {
                assert!(std::fs::read_dir("/proc").is_err(), "listed host processes");
                let parent = format!("/proc/{}/status", args[8].to_str().unwrap());
                assert!(
                    std::fs::File::open(parent).is_err(),
                    "opened the parent process status"
                );
            }
            let spawned = std::process::Command::new(&args[6])
                .args(["--helper", "no-ready"])
                .spawn();
            if let Ok(mut child) = spawned {
                let _ = child.wait();
                panic!("spawned a descendant");
            }
        }
        #[cfg(windows)]
        "windows-boundaries" => windows::probe(&args[1..]),
        #[cfg(windows)]
        "windows-mitigations" => windows::probe_mitigations(args[1] == "jit"),
        #[cfg(windows)]
        "handle-observe" => {
            println!("{}", std::process::id());
            io::stdout().flush().unwrap();
            assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
        }
        #[cfg(windows)]
        "pipe-witness" => windows::pipe_witness(),
        #[cfg(windows)]
        "profile-witness" => windows::profile_witness(),
        #[cfg(unix)]
        "inheritance" => {
            assert!(std::env::vars_os().next().is_none());
            assert_eq!(
                cortexkit_sandbox::open_files().unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        _ => panic!("unknown helper mode"),
    }
}

fn probe_tcp(targets: [std::net::SocketAddr; 2]) {
    for target in targets {
        let error =
            std::net::TcpStream::connect_timeout(&target, Duration::from_secs(2)).unwrap_err();
        assert_eq!(
            error.kind(),
            io::ErrorKind::PermissionDenied,
            "network access to {target}: {error}"
        );
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn transfer() {
    let directory = tempfile::tempdir().unwrap();
    let mut helper = start("transfer", &options(directory.path()));
    let mut input = helper.stdin.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let payload = [0xa5; 8192];
            for _ in 0..DATA_SIZE / payload.len() {
                input.write_all(&payload).unwrap();
            }
        });
        let mut buffer = [0; 8192];
        let mut received = 0;
        loop {
            let len = helper.stdout.read(&mut buffer).unwrap();
            if len == 0 {
                break;
            }
            assert!(buffer[..len].iter().all(|&byte| byte == 0xf0));
            received += len;
        }
        assert_eq!(received, DATA_SIZE);
    });
    let mut stderr = String::new();
    helper
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(stderr.trim_end(), "done");
    assert!(helper.wait(deadline()).unwrap().unwrap().status.success());
}

fn refuses_unready() {
    let executable = std::env::current_exe().unwrap();
    let directory = tempfile::tempdir().unwrap();
    for mode in ["no-ready", "incorrect-marker"] {
        let error = start_confined_helper(
            &executable,
            &[OsStr::new("--helper"), OsStr::new(mode)],
            &options(directory.path()),
        )
        .unwrap_err();
        assert_eq!(error.wall, ConfineWall::Readiness, "{error}");
    }
    let mut options = options(directory.path());
    options.ready_timeout = Duration::from_millis(100);
    let error = start_confined_helper(
        &executable,
        &[OsStr::new("--helper"), OsStr::new("no-ready-hang")],
        &options,
    )
    .unwrap_err();
    assert_eq!(error.wall, ConfineWall::Readiness);
    assert_eq!(error.source.kind(), io::ErrorKind::TimedOut);
}

fn cancel_start() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let executable = std::env::current_exe().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut options = options(directory.path());
    let flag = Arc::new(AtomicBool::new(true));
    options.cancel = Some(flag.clone());
    let args = [OsStr::new("--helper"), OsStr::new("no-ready-hang")];
    let error = start_confined_helper(&executable, &args, &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::Cancelled, "{error}");
    assert!(!options.windows_cache_dir.as_ref().unwrap().exists());

    // Warm the Windows image cache so the running helper—not the first copy
    // of its executable—is normally waiting when cancellation arrives.
    flag.store(false, Ordering::Release);
    let mut helper = start("read", &options);
    drop(helper.stdin.take());
    assert_success(&mut helper);
    drop(helper);

    let signal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        flag.store(true, Ordering::Release);
    });
    let result = start_confined_helper(&executable, &args, &options);
    signal.join().unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.wall, ConfineWall::Cancelled, "{error}");
    #[cfg(windows)]
    windows::assert_no_holder();
    #[cfg(windows)]
    assert!(
        std::fs::read_dir(options.windows_cache_dir.as_ref().unwrap())
            .unwrap()
            .all(|entry| entry.unwrap().path().is_dir())
    );
}

fn exit_and_kill() {
    let directory = tempfile::tempdir().unwrap();
    let mut helper = start("read", &options(directory.path()));
    assert!(helper.wait(Instant::now()).unwrap().is_none());
    drop(helper.stdin.take());
    let exit = helper.wait(deadline()).unwrap().unwrap();
    assert!(exit.status.success());
    assert_eq!(exit.reason, ConfinedHelperEndReason::Ended);
    let mut helper = start("read", &options(directory.path()));
    helper.kill().unwrap();
    assert_eq!(
        helper.wait(deadline()).unwrap().unwrap().reason,
        ConfinedHelperEndReason::Killed
    );
}

fn cpu() {
    let directory = tempfile::tempdir().unwrap();
    let mut options = options(directory.path());
    options.cpu_time_limit = Some(Duration::from_secs(1));
    let mut helper = start("spin", &options);
    let exit = helper
        .wait(deadline())
        .unwrap()
        .expect("CPU limit must terminate the helper");
    assert_eq!(exit.reason, ConfinedHelperEndReason::TimeLimit, "{exit:?}");
}

fn memory() {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(not(target_os = "macos"))]
    {
        let mut helper = start("memory", &options(directory.path()));
        assert_success(&mut helper);
    }
    #[cfg(target_os = "macos")]
    {
        let mut options = options(directory.path());
        options.memory_limit_bytes = (32_u64 * 1024 * 1024).try_into().unwrap();
        let mut helper = start("memory", &options);
        let exit = helper
            .wait(deadline())
            .unwrap()
            .expect("memory monitor must terminate the helper");
        assert_eq!(
            exit.reason,
            ConfinedHelperEndReason::MemoryLimit,
            "{exit:?}"
        );
    }
}

fn files_and_network() {
    let directory = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let beside = tempfile::NamedTempFile::new_in(executable.parent().unwrap()).unwrap();
    std::fs::write(beside.path(), b"executable neighbor").unwrap();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    let in_home = tempfile::NamedTempFile::new_in(Path::new(&home)).unwrap();
    std::fs::write(in_home.path(), b"private profile data").unwrap();
    let home_write = in_home.path().with_extension("probe-write");
    let beside_write = beside.path().with_extension("probe-write");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    #[cfg(unix)]
    let socket = directory.path().join("listener");
    #[cfg(unix)]
    let _local_listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    #[cfg(target_os = "linux")]
    let pid = std::process::id().to_string();
    let mut helper = start_confined_helper(
        &executable,
        &[
            OsStr::new("--helper"),
            OsStr::new("files-and-network"),
            in_home.path().as_os_str(),
            beside.path().as_os_str(),
            home_write.as_os_str(),
            beside_write.as_os_str(),
            OsStr::new(&addr),
            executable.as_os_str(),
            #[cfg(unix)]
            socket.as_os_str(),
            #[cfg(target_os = "linux")]
            OsStr::new(&pid),
        ],
        &options(directory.path()),
    )
    .unwrap();
    assert_success(&mut helper);
    assert!(!home_write.exists() && !beside_write.exists());
}

#[cfg(unix)]
fn inheritance() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let directory = tempfile::tempdir().unwrap();
    let file = tempfile::tempfile().unwrap();
    // SAFETY: F_DUPFD creates a live, non-CLOEXEC duplicate above the stdio slots.
    let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 32) };
    assert!(fd >= 32, "{}", io::Error::last_os_error());
    let _ambient = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut helper = start("inheritance", &options(directory.path()));
    assert_success(&mut helper);
}

fn assert_success(helper: &mut ConfinedHelper) {
    let exit = helper
        .wait(deadline())
        .unwrap()
        .expect("helper did not exit");
    let mut stderr = String::new();
    helper
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(exit.status.success(), "{exit:?}: {stderr}");
}
