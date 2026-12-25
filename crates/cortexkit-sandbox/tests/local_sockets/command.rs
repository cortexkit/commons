//! What this program does as the command, inside the sandbox.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub fn run(step: &str) {
    match step {
        "paths" => paths(),
        "exchange-file" => exchange_file(),
        "exchange-address" => exchange_address(),
        "exchange-descriptor" => exchange_descriptor(),
        "abstract" => abstract_names(),
        "kinds" => kinds(),
        "network" => network(),
        "wrong-descriptors" => wrong_descriptors(),
        "many" => many(),
        "thread" => std::thread::spawn(|| assert_eq!(connect_to("listed/open"), 0))
            .join()
            .unwrap(),
        "leave-orphan-and-wait" => {
            std::fs::write(root("release"), b"").unwrap();
            leave_orphan("orphan");
            wait_for_file("orphan");
            assert_eq!(std::fs::read_to_string(root("orphan")).unwrap(), "0");
            // The orphan has no parent but the service, which must clear it away.
            let orphan = std::fs::read_to_string(root("orphan-number")).unwrap();
            soon(|| !PathBuf::from(format!("/proc/{orphan}")).exists());
        }
        "leave-orphan" => leave_orphan("orphan"),
        "orphan" => orphan(),
        "close-kept-and-wait" => close_kept_and_wait(),
        "move-session-socket" => move_session_socket(),
        "move-into-list" => move_into_list(),
        "replace-folder" => replace_folder(),
        "starve-service" => starve_service(),
        "relative-server" => relative_server(),
        "own-server" => own_server(),
        "serve" => {
            let _server = UnixListener::bind(root("other/server")).unwrap();
            tell("serving", "");
            std::thread::sleep(Duration::from_secs(60));
        }
        "ignored-signal" => {
            // SAFETY: the kernel writes one structure, for whose numbers zero is
            // a value.
            let action = unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut action);
                action.sa_sigaction
            };
            std::process::exit(if action == libc::SIG_IGN { 7 } else { 1 });
        }
        "look-into-service" => look_into_service(),
        "end-service" => {
            tell("command", &std::process::id().to_string());
            leave_orphan("end-service-orphan");
            std::thread::sleep(Duration::from_secs(60));
        }
        "end-service-orphan" => end_service(),
        "announced" => announced(),
        "rename-announced" => rename_announced(),
        "announced-refused" => announced_refused(),
        "look-for-channel" => look_for_channel(),
        other => panic!("unknown step {other}"),
    }
}

fn variable(name: &str) -> String {
    std::env::var(name).unwrap()
}

fn root(name: &str) -> PathBuf {
    PathBuf::from(variable("CK_ROOT")).join(name)
}

fn soon(mut happened: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !happened() {
        assert!(Instant::now() < deadline, "it didn't happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_file(name: &str) {
    let path = root(name);
    soon(|| path.exists());
}

/// Others wait for the file, so it must appear with its contents.
fn tell(name: &str, text: &str) {
    let unfinished = root(&format!("{name}.unfinished"));
    std::fs::write(&unfinished, text).unwrap();
    std::fs::rename(unfinished, root(name)).unwrap();
}

/// 0, or the error number of the last call.
fn error(answer: libc::c_long) -> i32 {
    if answer >= 0 {
        return 0;
    }
    io::Error::last_os_error().raw_os_error().unwrap()
}

fn socket(family: i32, kind: i32) -> OwnedFd {
    // SAFETY: the call returns a new descriptor, which is checked.
    unsafe {
        let socket = libc::socket(family, kind, 0);
        assert!(socket >= 0, "{}", io::Error::last_os_error());
        OwnedFd::from_raw_fd(socket)
    }
}

fn local_address(path: &[u8]) -> libc::sockaddr_un {
    // SAFETY: the structure has only numbers, for which zero is a value.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    assert!(path.len() < address.sun_path.len());
    for (to, from) in address.sun_path.iter_mut().zip(path) {
        *to = *from as libc::c_char;
    }
    address
}

fn connect(socket: RawFd, address: *const libc::sockaddr_un) -> i32 {
    let length = size_of::<libc::sockaddr_un>() as libc::socklen_t;
    // SAFETY: callers pass a whole address, which outlives the call. That another
    // thread can write to it meanwhile is what some steps are about, and only the
    // kernel reads it.
    error(unsafe { libc::connect(socket, address.cast(), length) }.into())
}

fn connect_path(path: &str) -> i32 {
    let socket = socket(libc::AF_UNIX, libc::SOCK_STREAM);
    connect(socket.as_raw_fd(), &local_address(path.as_bytes()))
}

fn connect_to(name: &str) -> i32 {
    connect_path(root(name).to_str().unwrap())
}

fn paths() {
    std::env::set_current_dir(root("listed")).unwrap();
    let cases: Vec<(String, i32)> = serde_json::from_str(&variable("CK_CASES")).unwrap();
    let answers: Vec<_> = cases
        .iter()
        .map(|(path, _)| (path.clone(), connect_path(path)))
        .collect();
    assert_eq!(answers, cases);

    // A folder that is gone has no path in the list, whatever is said about it.
    let gone = root("listed/gone");
    std::fs::create_dir_all(&gone).unwrap();
    std::env::set_current_dir(&gone).unwrap();
    std::fs::remove_dir(&gone).unwrap();
    assert_eq!(connect_path("x"), libc::EPERM);
}

fn move_session_socket() {
    let session = PathBuf::from(variable("CK_SESSION"));
    let connect = |name: &str| connect_path(session.join(name).to_str().unwrap());
    assert_eq!(connect("bus"), libc::EPERM);
    std::fs::hard_link(session.join("bus"), session.join("listed/link")).unwrap();
    assert_eq!(connect("listed/link"), libc::EPERM);
    std::fs::rename(session.join("bus"), session.join("listed/moved")).unwrap();
    assert_eq!(connect("listed/moved"), libc::EPERM);
    assert_eq!(connect("listed/open"), 0);
}

fn move_into_list() {
    tell("ready", "");
    wait_for_file("go");
    for name in ["server", "quiet"] {
        let there = root("other").join(name);
        std::fs::hard_link(&there, root("listed/link")).unwrap();
        assert_eq!(connect_to("listed/link"), libc::EPERM, "{name}, linked");
        std::fs::remove_file(root("listed/link")).unwrap();
        std::fs::rename(&there, root("listed/moved")).unwrap();
        assert_eq!(connect_to("listed/moved"), libc::EPERM, "{name}, renamed");
    }
    std::fs::rename(root("listed/gone/server"), root("listed/left")).unwrap();
    std::fs::remove_dir(root("listed/gone")).unwrap();
    assert_eq!(connect_to("listed/left"), libc::EPERM);
    assert_eq!(connect_to("listed/open"), 0);
}

fn replace_folder() {
    std::fs::rename(root("other/agent/socket"), root("listed/socket")).unwrap();
    std::fs::remove_dir(root("other/agent")).unwrap();
    std::os::unix::fs::symlink(root("listed"), root("other/agent")).unwrap();
    for name in ["listed/socket", "other/agent/socket"] {
        assert_eq!(connect_to(name), libc::EPERM, "{name}");
    }
    assert_eq!(connect_to("listed/open"), 0);
}

/// The service has this program's user, so this program may lower its limits.
fn starve_service() {
    let limit = |files: u64| {
        // SAFETY: the kernel writes one structure, for whose numbers zero is a value,
        // and reads one.
        unsafe {
            let mut limit: libc::rlimit64 = std::mem::zeroed();
            let now = libc::prlimit64(service(), libc::RLIMIT_NOFILE, std::ptr::null(), &mut limit);
            assert_eq!(error(now.into()), 0);
            limit.rlim_cur = files.min(limit.rlim_max);
            let set = libc::prlimit64(service(), libc::RLIMIT_NOFILE, &limit, std::ptr::null_mut());
            assert_eq!(error(set.into()), 0);
        }
    };
    std::fs::rename(root("other/server"), root("listed/moved")).unwrap();
    let mut open = Vec::new();
    // With fewer than three the service can't even wait for a call, and ends.
    for files in 3..64 {
        limit(files);
        assert_eq!(connect_to("listed/moved"), libc::EPERM, "{files} files");
        open.push(connect_to("listed/open"));
    }
    // Otherwise no limit was between too few and enough.
    assert!(open.contains(&libc::EPERM) && open.contains(&0), "{open:?}");
}

fn relative_server() {
    std::env::set_current_dir(root("listed")).unwrap();
    let _server = UnixListener::bind("server").unwrap();
    assert_eq!(connect_path("server"), 0);
    assert_eq!(connect_to("listed/server"), 0);
}

fn own_server() {
    let _server = UnixListener::bind(root("listed/server")).unwrap();
    assert_eq!(connect_to("listed/server"), 0);
}

/// Connect from several threads, a few thousand times in all, while `exchange`
/// runs again and again. Only success and refusal may come out, and both must,
/// or the threads have not met the exchange.
fn while_exchanging(exchange: impl Fn() + Sync, attempt: impl Fn() -> i32 + Sync) {
    let done = AtomicBool::new(false);
    let answers: Vec<i32> = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                exchange();
            }
        });
        let threads: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| (0..500).map(|_| attempt()).collect::<Vec<_>>()))
            .collect();
        let answers = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        done.store(true, Ordering::Relaxed);
        answers
    });
    let count = |answer| answers.iter().filter(|other| **other == answer).count();
    let (reached, refused) = (count(0), count(libc::EPERM));
    println!("{reached} reached, {refused} refused of {}", answers.len());
    assert!(reached > 0 && refused > 0, "the threads didn't meet");
}

fn exchange_file() {
    let (swap, spare) = (root("listed/swap"), root("listed/spare"));
    let socket = root("listed/kept");
    std::fs::hard_link(&swap, &socket).unwrap();
    while_exchanging(
        || {
            std::os::unix::fs::symlink(root("listed2/one"), &spare).unwrap();
            std::fs::rename(&spare, &swap).unwrap();
            std::fs::hard_link(&socket, &spare).unwrap();
            std::fs::rename(&spare, &swap).unwrap();
        },
        || connect_to("listed/swap"),
    );
}

/// An address that one thread writes while the kernel reads it for another one.
struct Shared(std::cell::UnsafeCell<libc::sockaddr_un>);

// SAFETY: this program only writes to it, whole and with volatile writes, and
// from one thread. Everybody else only hands its address to the kernel.
unsafe impl Sync for Shared {}

fn exchange_address() {
    let [allowed, forbidden] = ["listed/./././one", "listed2/././one"]
        .map(|name| local_address(root(name).to_str().unwrap().as_bytes()));
    let new = || socket(libc::AF_UNIX, libc::SOCK_STREAM);
    assert_eq!(connect(new().as_raw_fd(), &forbidden), libc::EPERM);
    let shared = Shared(std::cell::UnsafeCell::new(allowed));
    let shared = &shared;
    while_exchanging(
        move || {
            for address in [forbidden, allowed] {
                // SAFETY: see `Shared`.
                unsafe { shared.0.get().write_volatile(address) };
            }
        },
        move || connect(new().as_raw_fd(), shared.0.get()),
    );
}

/// The number means a network socket and a local one in turn. The address is
/// always the forbidden one, for which only a network socket needs no look.
fn exchange_descriptor() {
    let network = socket(libc::AF_INET, libc::SOCK_STREAM);
    let number = socket(libc::AF_UNIX, libc::SOCK_STREAM);
    let address = local_address(root("listed2/one").to_str().unwrap().as_bytes());
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                let local = socket(libc::AF_UNIX, libc::SOCK_STREAM);
                for new in [&network, &local] {
                    // SAFETY: both numbers are open descriptors of this program.
                    assert!(unsafe { libc::dup2(new.as_raw_fd(), number.as_raw_fd()) } >= 0);
                }
            }
        });
        let answers: Vec<_> = (0..4000)
            .map(|_| connect(number.as_raw_fd(), &address))
            .collect();
        done.store(true, Ordering::Relaxed);
        assert!(!answers.contains(&0), "a connection was made");
        assert!(answers.contains(&libc::EPERM), "never the local socket");
        assert!(
            answers.iter().any(|answer| *answer != libc::EPERM),
            "never the network socket"
        );
    });
    assert_eq!(connect_to("listed/one"), 0);
}

fn abstract_names() {
    let connect = |name: &str| {
        let address = SocketAddr::from_abstract_name(name).unwrap();
        UnixStream::connect_addr(&address)
            .map(drop)
            .map_err(|error| error.raw_os_error().unwrap())
    };
    assert_eq!(connect(&variable("CK_FOREIGN")), Err(libc::EPERM));
    let own = format!("ck-own-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&own).unwrap();
    let _listener = UnixListener::bind_addr(&address).unwrap();
    let expected = if variable("CK_SCOPED") == "yes" {
        Ok(())
    } else {
        Err(libc::EPERM)
    };
    assert_eq!(connect(&own), expected);
}

fn kinds() {
    for kind in [libc::SOCK_DGRAM, libc::SOCK_RAW] {
        let mut ends = [-1; 2];
        // SAFETY: the calls take numbers, and room for two of them.
        unsafe {
            assert_eq!(
                error(libc::socket(libc::AF_UNIX, kind, 0).into()),
                libc::EPERM
            );
            assert_eq!(
                error(libc::socketpair(libc::AF_UNIX, kind, 0, ends.as_mut_ptr()).into()),
                libc::EPERM
            );
        }
    }
    for kind in [libc::SOCK_STREAM, libc::SOCK_SEQPACKET] {
        let mut ends = [-1; 2];
        // SAFETY: the call writes two new descriptors into `ends`.
        let (mut one, mut two) = unsafe {
            let made = libc::socketpair(libc::AF_UNIX, kind, 0, ends.as_mut_ptr());
            assert_eq!(made, 0);
            (
                std::fs::File::from_raw_fd(ends[0]),
                std::fs::File::from_raw_fd(ends[1]),
            )
        };
        one.write_all(b"pair").unwrap();
        let mut bytes = [0; 4];
        two.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"pair");
        drop(socket(libc::AF_UNIX, kind));
    }
    drop(socket(libc::AF_INET, libc::SOCK_DGRAM));
    for call in [
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
    ] {
        // SAFETY: the kernel refuses these arguments, if it looks at them at all:
        // no size, no descriptor and no memory.
        let answer = unsafe { libc::syscall(call, -1, 0, 0, 0, 0, 0) };
        assert_eq!(error(answer), libc::ENOSYS, "call {call}");
    }
}

fn wrong_descriptors() {
    let address = local_address(root("listed/open").to_str().unwrap().as_bytes());
    let file = std::fs::File::open("/dev/null").unwrap();
    assert_eq!(connect(file.as_raw_fd(), &address), libc::ENOTSOCK);
    let closed = file.as_raw_fd();
    drop(file);
    assert_eq!(connect(closed, &address), libc::EBADF);
    assert_eq!(connect(-1, &address), libc::EBADF);
}

fn port(name: &str) -> (Ipv4Addr, u16) {
    (Ipv4Addr::LOCALHOST, variable(name).parse().unwrap())
}

/// Connect a socket that doesn't wait.
fn connect_at_once(port: (Ipv4Addr, u16)) -> i32 {
    // SAFETY: the structure has only numbers, for which zero is a value; the
    // address outlives the call, which is told its size.
    unsafe {
        let mut address: libc::sockaddr_in = std::mem::zeroed();
        address.sin_family = libc::AF_INET as libc::sa_family_t;
        address.sin_addr.s_addr = u32::from_ne_bytes(port.0.octets());
        address.sin_port = port.1.to_be();
        let socket = socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_NONBLOCK);
        let length = size_of_val(&address) as libc::socklen_t;
        error(libc::connect(socket.as_raw_fd(), (&raw const address).cast(), length).into())
    }
}

fn network() {
    TcpStream::connect(port("CK_OPEN")).unwrap();
    let refused = TcpStream::connect(port("CK_NOBODY")).unwrap_err();
    assert_eq!(refused.raw_os_error(), Some(libc::ECONNREFUSED));
    let datagrams = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    datagrams.connect(port("CK_DATAGRAMS")).unwrap();
    datagrams.send(b"datagram").unwrap();

    assert_eq!(connect_at_once(port("CK_STUCK")), libc::EINPROGRESS);
    // The way in which `std` connects with a time limit: at once, and then waits.
    TcpStream::connect_timeout(&port("CK_OPEN").into(), Duration::from_secs(5)).unwrap();

    let waiting = std::thread::spawn(|| TcpStream::connect(port("CK_STUCK")));
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    TcpStream::connect(port("CK_OPEN")).unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!waiting.is_finished(), "nothing was slow");
}

fn service() -> libc::pid_t {
    // SAFETY: getppid has no preconditions and can't fail.
    unsafe { libc::getppid() }
}

fn many() {
    // The kernel's table names the other end by its port, and has state 2 for a
    // connection that waits for an answer.
    let other = format!(":{:04X} 02", port("CK_STUCK").1);
    let waiting = || {
        let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
        table.lines().filter(|line| line.contains(&other)).count()
    };
    assert_eq!(waiting(), 0);
    for _ in 0..300 {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| TcpStream::connect(port("CK_STUCK")))
            .unwrap();
    }
    soon(|| waiting() == 256);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(waiting(), 256);
}

/// Start this program once more, as a child of a shell that ends at once.
fn leave_orphan(step: &str) {
    tell("service", &service().to_string());
    let own = std::env::current_exe().unwrap();
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            r#""$0" --exact command --ignored --nocapture </dev/null &"#,
        ])
        .arg(own)
        .env("CK_COMMAND", step)
        .env("CK_SERVICE", service().to_string())
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

fn orphan() {
    let expected: libc::pid_t = variable("CK_SERVICE").parse().unwrap();
    // It must become a child of the service, not of whoever takes in others.
    soon(|| service() == expected);
    tell("orphan-number", &std::process::id().to_string());
    wait_for_file("release");
    tell("orphan", &connect_to("listed/open").to_string());
}

fn end_service() {
    let service: libc::pid_t = variable("CK_SERVICE").parse().unwrap();
    assert_eq!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, 1))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECONNREFUSED)
    );
    // SAFETY: the service is an ancestor of this process.
    assert_eq!(unsafe { libc::kill(service, libc::SIGKILL) }, 0);
    let network = || {
        TcpStream::connect((Ipv4Addr::LOCALHOST, 1))
            .unwrap_err()
            .raw_os_error()
            .unwrap()
    };
    // Until the kernel has closed the service's descriptors, a call waits for it.
    soon(|| network() == libc::ENOSYS);
    tell(
        "orphan",
        &format!("{} {}", network(), connect_to("listed/open")),
    );
}

fn close_kept_and_wait() {
    let kept = std::env::args().len();
    assert!(kept > 0);
    // The kept descriptor is the only pipe beyond standard output and error.
    let pipe = open_descriptors()
        .into_iter()
        .find(|(number, link)| *number > 2 && link.starts_with("pipe:"))
        .unwrap()
        .0;
    // SAFETY: the launcher left this descriptor for this program, and nothing
    // else here uses it.
    let mut pipe = unsafe { std::fs::File::from_raw_fd(pipe) };
    pipe.write_all(b"from the command").unwrap();
    drop(pipe);
    io::stdin().read_to_end(&mut Vec::new()).unwrap();
}

fn open_descriptors() -> Vec<(RawFd, String)> {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let link = std::fs::read_link(&path).ok()?;
            let number = path.file_name()?.to_str()?.parse().ok()?;
            Some((number, link.to_string_lossy().into_owned()))
        })
        .collect()
}

fn look_into_service() {
    wait_for_file("launcher");
    let launcher = std::fs::read_to_string(root("launcher")).unwrap();
    for process in [launcher.parse().unwrap(), service()] {
        look_into(process);
    }
}

fn look_into(process: libc::pid_t) {
    // `/proc` can also hide the process altogether.
    let denied = |error: io::Error| {
        let refused = [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound];
        assert!(refused.contains(&error.kind()), "{error}");
    };
    denied(std::fs::File::open(format!("/proc/{process}/mem")).unwrap_err());
    denied(std::fs::read_dir(format!("/proc/{process}/fd")).unwrap_err());
    let mut byte = 0_u8;
    let part = libc::iovec {
        iov_base: (&raw mut byte).cast(),
        iov_len: 1,
    };
    // SAFETY: `part` describes one byte of this program. All three processes
    // started as copies of one, so the same address could exist in the other.
    unsafe {
        let read = libc::process_vm_readv(process, &part, 1, &part, 1, 0);
        assert_eq!(error(read as libc::c_long), libc::EPERM);
        let attached = libc::ptrace(libc::PTRACE_ATTACH, process, 0, 0);
        assert_eq!(error(attached), libc::EPERM);
        let pidfd = libc::syscall(libc::SYS_pidfd_open, process, 0);
        assert!(pidfd >= 0);
        for number in 0..64 {
            let taken = libc::syscall(libc::SYS_pidfd_getfd, pidfd, number, 0);
            assert_eq!(error(taken), libc::EPERM);
        }
    }
}

fn flags(socket: &OwnedFd) -> (bool, bool) {
    // SAFETY: both calls only read the flags of a live descriptor.
    unsafe {
        (
            libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) & libc::O_NONBLOCK != 0,
            libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) & libc::FD_CLOEXEC != 0,
        )
    }
}

fn announced() {
    tell("command", &std::process::id().to_string());
    let told = root("other/told").to_str().unwrap().to_owned();
    let round = |round: usize| {
        let (nonblocking, closes) = (round & 1 != 0, round & 2 != 0);
        let kind = libc::SOCK_STREAM
            | if nonblocking { libc::SOCK_NONBLOCK } else { 0 }
            | if closes { libc::SOCK_CLOEXEC } else { 0 };
        let socket = socket(libc::AF_UNIX, kind);
        let address = local_address(told.as_bytes());
        assert_eq!(connect(socket.as_raw_fd(), &address), 0);
        assert_eq!(flags(&socket), (nonblocking, closes), "round {round}");
        assert_eq!(connect(socket.as_raw_fd(), &address), libc::EISCONN);
        let mut stream = UnixStream::from(socket);
        stream
            .write_all(format!("hello {round}").as_bytes())
            .unwrap();
        stream.set_nonblocking(false).unwrap();
        let mut answer = [0; 6];
        stream.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"answer");
    };
    (0..4).for_each(round);
    std::thread::scope(|scope| {
        scope.spawn(|| (4..8).for_each(round));
    });
    let packets = socket(libc::AF_UNIX, libc::SOCK_SEQPACKET);
    let address = local_address(told.as_bytes());
    assert_eq!(connect(packets.as_raw_fd(), &address), libc::EPERM);
    assert_eq!(connect_to("other/missing"), libc::ENOENT);
    assert_eq!(connect_to("other/missing/x"), libc::EPERM);
    assert_eq!(connect_to("other/none"), libc::EPERM);
    wait_for_file("release");
}

fn rename_announced() {
    let told = root("listed/told");
    assert_eq!(connect_to("listed/told"), 0);
    std::fs::hard_link(&told, root("listed/link")).unwrap();
    assert_eq!(connect_to("listed/link"), 0);
    std::fs::rename(&told, root("listed/moved")).unwrap();
    assert_eq!(connect_to("listed/told"), libc::ENOENT);
    assert_eq!(connect_to("listed/moved"), 0);
    let own = UnixListener::bind(&told).unwrap();
    own.set_nonblocking(true).unwrap();
    assert_eq!(connect_to("listed/told"), 0);
    assert_eq!(
        own.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock,
        "the service connected to the path"
    );
}

fn announced_refused() {
    let full = variable("CK_CHANNEL") == "full";
    let started = Instant::now();
    let refused = std::thread::spawn(|| connect_to("other/told"));
    if full {
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(connect_to("listed/open"), 0);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(!refused.is_finished());
    }
    assert_eq!(refused.join().unwrap(), libc::EPERM);
    let waited = started.elapsed();
    if full {
        assert!(waited >= Duration::from_secs(5), "{waited:?}");
        assert!(waited < Duration::from_secs(9), "{waited:?}");
    }
}

fn look_for_channel() {
    let channel = variable("CK_CHANNEL");
    let held = open_descriptors();
    assert!(!held.iter().any(|(_, link)| *link == channel), "{held:?}");
    tell("service", &service().to_string());
    std::thread::sleep(Duration::from_secs(60));
}
