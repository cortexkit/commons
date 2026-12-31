use cortexkit_sandbox::{confine_self_to_open_files, open_files, OpenFileKind, SelfConfineError};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

type Case = (&'static str, fn());
const DOCUMENT: usize = 50_000_000;

pub(super) fn run() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut cases: Vec<Case> = vec![
        ("self_confine_inventory", inventory),
        ("self_confine_existing_descriptors", existing_descriptors),
        ("self_confine_memory_clocks_random", memory_clocks_random),
        ("self_confine_paths", paths),
        ("self_confine_network", network),
        ("self_confine_no_fork_or_exec", no_fork_or_exec),
        ("self_confine_other_processes", other_processes),
        ("self_confine_parser", parser),
        ("self_confine_panic", panic_with_backtrace),
    ];
    cases.extend_from_slice(platform::CASES);

    if let [mode, name] = args.as_slice() {
        if mode == "--self-confine-child" {
            let (_, run) = cases.into_iter().find(|(case, _)| case == name).unwrap();
            run();
            return;
        }
    }
    if args.iter().any(|arg| arg == "--self-confine-victim") {
        io::stdin().read_to_end(&mut Vec::new()).unwrap();
        return;
    }
    if args.iter().any(|arg| arg == "--unexpected-exec") {
        std::process::exit(99);
    }

    // nextest first asks for the names in libtest's terse form, and once more for the
    // ignored tests, of which there are none. Then it runs one name with --exact.
    // "terse" is the value of its --format, not a filter.
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    let (list, exact) = (flag("--list"), flag("--exact"));
    if flag("--ignored") {
        return;
    }
    let filters: Vec<_> = args
        .iter()
        .filter(|arg| !arg.starts_with('-') && *arg != "terse")
        .collect();
    let (mut passed, mut failed) = (0, 0);
    for (name, _) in cases {
        let named = |filter: &&String| {
            if exact {
                name == filter.as_str()
            } else {
                name.contains(filter.as_str())
            }
        };
        if !filters.is_empty() && !filters.iter().any(named) {
            continue;
        }
        if list {
            println!("{name}: test");
            continue;
        }
        let mut command = self_command();
        let fixture = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::write(fixture.path().join("existing"), b"fixture").unwrap();
        let listener = (name == "self_confine_network")
            .then(|| UnixListener::bind(fixture.path().join("listener")).unwrap());
        if let Some(listener) = &listener {
            let _client = UnixStream::connect(fixture.path().join("listener")).unwrap();
            listener.accept().unwrap();
        }
        command
            .args(["--self-confine-child", name])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env("SELF_CONFINE_FIXTURE", fixture.path());
        #[cfg(target_os = "macos")]
        let network =
            (name == "self_confine_network").then(|| platform::network_control(&mut command));
        #[cfg(target_os = "macos")]
        if name == "self_confine_macos_socket_controls" {
            platform::kernel_control(&mut command);
        }
        #[cfg(target_os = "macos")]
        let _dns = (name == "self_confine_macos_dns").then(|| platform::dns_control(&mut command));
        let victim = matches!(
            name,
            "self_confine_other_processes" | "self_confine_macos_kqueue"
        )
        .then(|| {
            let child = self_command()
                .arg("--self-confine-victim")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            command.env("SELF_CONFINE_VICTIM", child.id().to_string());
            child
        });
        if name == "self_confine_panic" {
            command.env("RUST_BACKTRACE", "1");
        }
        let parser = name == "self_confine_parser";
        if parser {
            command.stdin(Stdio::piped());
        }
        #[cfg(target_os = "macos")]
        keep_control_sockets_in_runner();
        let mut child = command.spawn().unwrap();
        let mut input_result = Ok(());
        if parser {
            let mut input = child.stdin.take().unwrap();
            let bytes = [7; 64 * 1024];
            for offset in (0..DOCUMENT).step_by(bytes.len()) {
                input_result = input.write_all(&bytes[..bytes.len().min(DOCUMENT - offset)]);
                if input_result.is_err() {
                    break;
                }
            }
        }
        let output = child.wait_with_output().unwrap();
        #[cfg(target_os = "macos")]
        if let Some(network) = network {
            network.check_no_datagrams();
        }
        if let Some(mut victim) = victim {
            if !output.status.success() {
                let _ = victim.kill();
            }
            drop(victim.stdin.take());
            victim.wait().unwrap();
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut ok = if name == "self_confine_panic" {
            output.status.code() == Some(101)
                && stderr.contains("panic after confinement")
                && stderr.contains("stack backtrace:")
        } else {
            output.status.success()
        };
        if parser {
            ok &= input_result.is_ok() && stdout.trim() == "50000000 bytes; sum 350000000";
        }
        if ok {
            passed += 1;
            println!("test {name} ... ok");
        } else {
            failed += 1;
            eprintln!(
                "test {name} ... FAILED ({}):\n{stdout}{stderr}",
                output.status
            );
        }
    }
    if list {
        return;
    }
    println!("self_confine: {passed} child tests passed; {failed} failed");
    if failed != 0 {
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
fn keep_control_sockets_in_runner() {
    // Frameworks used by the control, including DNS-SD, do not guarantee
    // close-on-exec. Retain the endpoints only in the unconfined runner.
    for socket in open_files()
        .unwrap()
        .into_iter()
        .filter(|file| file.kind == OpenFileKind::Socket)
    {
        // SAFETY: both commands operate on a descriptor in the runner, and
        // F_SETFD affects only the descriptor flags, not the socket itself.
        unsafe {
            let flags = libc::fcntl(socket.number, libc::F_GETFD);
            assert!(flags >= 0, "{}", io::Error::last_os_error());
            assert_eq!(
                libc::fcntl(socket.number, libc::F_SETFD, flags | libc::FD_CLOEXEC),
                0,
                "{}",
                io::Error::last_os_error()
            );
        }
    }
}

fn self_command() -> Command {
    Command::new(std::env::current_exe().unwrap())
}

fn inventory() {
    let file = tempfile::tempfile().unwrap();
    let directory = std::fs::File::open(".").unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    let (reader, writer) = io::pipe().unwrap();
    let files = open_files().unwrap();
    assert_eq!(files, open_files().unwrap());
    for (number, kind, writable) in [
        (file.as_raw_fd(), OpenFileKind::File, true),
        (directory.as_raw_fd(), OpenFileKind::Directory, false),
        (a.as_raw_fd(), OpenFileKind::Socket, true),
        (b.as_raw_fd(), OpenFileKind::Socket, true),
        (reader.as_raw_fd(), OpenFileKind::Pipe, false),
        (writer.as_raw_fd(), OpenFileKind::Pipe, true),
    ] {
        let entry = files.iter().find(|file| file.number == number).unwrap();
        assert_eq!((entry.kind, entry.writable), (kind, writable));
    }
}

fn existing_descriptors() {
    let mut file = tempfile::tempfile().unwrap();
    let (mut reader, mut writer) = io::pipe().unwrap();
    confine_self_to_open_files().unwrap();
    file.write_all(b"text").unwrap();
    file.seek(io::SeekFrom::Start(0)).unwrap();
    let mut text = [0; 4];
    file.read_exact(&mut text).unwrap();
    assert_eq!(&text, b"text");
    let fd = file.as_raw_fd();
    drop(file);
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
    writer.write_all(&text).unwrap();
    drop(writer);
    reader.read_exact(&mut text).unwrap();
    assert_eq!(&text, b"text");
    assert_eq!(reader.read(&mut text).unwrap(), 0);
}

fn memory_clocks_random() {
    confine_self_to_open_files().unwrap();
    let now = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(1));
    assert!(now.elapsed() >= std::time::Duration::from_millis(1));
    assert!(std::time::SystemTime::now() > std::time::UNIX_EPOCH);
    let mut entropy = [0u8; 32];
    platform::entropy(&mut entropy);
    assert_ne!(entropy, [0; 32]);
    // SAFETY: this allocates anonymous private memory; only the mapping owned
    // by this function is touched and released below.
    unsafe {
        let p = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        );
        assert_ne!(p, libc::MAP_FAILED);
        p.cast::<u8>().write(entropy[0]);
        assert_eq!(libc::mprotect(p, 4096, libc::PROT_READ), 0);
        assert_eq!(p.cast::<u8>().read(), entropy[0]);
        assert_eq!(libc::munmap(p, 4096), 0);
    }
}

fn fixture() -> PathBuf {
    std::env::var_os("SELF_CONFINE_FIXTURE").unwrap().into()
}

fn denied(label: &str, result: libc::c_long, expected: libc::c_int) {
    let error = io::Error::last_os_error();
    assert_eq!(result, -1, "{label} unexpectedly returned {result}");
    assert_eq!(error.raw_os_error(), Some(expected), "{label}: {error}");
}

fn paths() {
    let root = fixture();
    let directory = std::fs::File::open(&root).unwrap();
    let c_path = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let existing = c_path(&root.join("existing"));
    let missing = c_path(&root.join("new"));
    let mut stat = std::mem::MaybeUninit::uninit();
    confine_self_to_open_files().unwrap();
    // SAFETY: paths are NUL-terminated, and stat points to writable storage.
    unsafe {
        let fd = directory.as_raw_fd();
        let p = existing.as_ptr();
        let q = missing.as_ptr();
        let refused = |name, rc| denied(name, rc, libc::EPERM);
        refused("open", libc::open(p, libc::O_RDONLY) as _);
        refused(
            "open create",
            libc::open(q, libc::O_CREAT | libc::O_WRONLY, 0o600) as _,
        );
        refused(
            "openat relative",
            libc::openat(fd, c"existing".as_ptr(), libc::O_RDONLY) as _,
        );
        refused("openat absolute", libc::openat(fd, p, libc::O_RDONLY) as _);
        refused("unlink", libc::unlink(p) as _);
        refused("rename", libc::rename(p, q) as _);
        refused("stat", libc::stat(p, stat.as_mut_ptr()) as _);
        refused(
            "fstatat",
            libc::fstatat(fd, c"existing".as_ptr(), stat.as_mut_ptr(), 0) as _,
        );
        platform::extra_path_checks(fd, p, stat.as_mut_ptr());
    }
}

fn unix_addr(path: &Path) -> libc::sockaddr_un {
    // SAFETY: zero is a valid initial state for all fields of sockaddr_un.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    #[cfg(target_os = "macos")]
    {
        address.sun_len = std::mem::size_of_val(&address) as u8;
    }
    let bytes = path.as_os_str().as_bytes();
    assert!(bytes.len() < address.sun_path.len());
    for (to, &from) in address.sun_path.iter_mut().zip(bytes) {
        *to = from as _;
    }
    address
}

fn network() {
    let root = fixture();
    let listener = unix_addr(&root.join("listener"));
    let bind = unix_addr(&root.join("bind"));
    let size = std::mem::size_of_val(&listener) as libc::socklen_t;
    #[cfg(target_os = "linux")]
    let socket = platform::unconnected_socket();
    confine_self_to_open_files().unwrap();
    #[cfg(target_os = "macos")]
    let socket = {
        platform::check_network();
        let Some(socket) = platform::unix_socket() else {
            return;
        };
        socket
    };
    let fd = socket.as_raw_fd();
    #[cfg(target_os = "linux")]
    let network_denied = |label, rc| denied(label, rc, libc::EPERM);
    #[cfg(target_os = "macos")]
    let network_denied = platform::network_denied;
    // SAFETY: addresses are initialized unix socket addresses and fd is open.
    unsafe {
        #[cfg(target_os = "linux")]
        denied(
            "socket",
            libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) as _,
            libc::EPERM,
        );
        network_denied(
            "Unix socket connect",
            libc::connect(fd, std::ptr::from_ref(&listener).cast(), size) as _,
        );
        network_denied(
            "Unix socket bind",
            libc::bind(fd, std::ptr::from_ref(&bind).cast(), size) as _,
        );
    }
}

fn no_fork_or_exec() {
    let program =
        std::ffi::CString::new(std::env::current_exe().unwrap().as_os_str().as_bytes()).unwrap();
    let argv = [
        program.as_ptr(),
        c"--unexpected-exec".as_ptr(),
        std::ptr::null(),
    ];
    confine_self_to_open_files().unwrap();
    // SAFETY: this test is single-threaded, and a forked child would only call
    // _exit. The exec arguments are NUL-terminated and the array is sentinel-terminated.
    unsafe {
        let pid = libc::fork();
        if pid == 0 {
            libc::_exit(98);
        }
        denied("fork", pid as _, libc::EPERM);
        denied(
            "execv",
            libc::execv(program.as_ptr(), argv.as_ptr()) as _,
            libc::EPERM,
        );
    }
}

fn other_processes() {
    // The runner starts and reaps this dedicated signal target.
    let pid = std::env::var("SELF_CONFINE_VICTIM")
        .unwrap()
        .parse()
        .unwrap();
    confine_self_to_open_files().unwrap();
    denied(
        "kill other process",
        unsafe { libc::kill(pid, libc::SIGCONT) } as _,
        libc::EPERM,
    );
    platform::other_process_checks(pid);
}

fn parser() {
    confine_self_to_open_files().unwrap();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                let mut reader = io::stdin();
                let mut buffer = vec![0u8; 64 * 1024];
                let (mut length, mut sum) = (0usize, 0usize);
                let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
                denied("open from a newly started thread", fd as _, libc::EPERM);
                loop {
                    let count = reader.read(&mut buffer).unwrap();
                    if count == 0 {
                        return (length, sum);
                    }
                    length += count;
                    sum += buffer[..count]
                        .iter()
                        .map(|&byte| usize::from(byte))
                        .sum::<usize>();
                }
            })
        })
        .collect();
    let (length, sum) = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .fold((0, 0), |(length, sum), (l, s)| (length + l, sum + s));
    println!("{length} bytes; sum {sum}");
}

fn panic_with_backtrace() {
    confine_self_to_open_files().unwrap();
    panic!("panic after confinement");
}
