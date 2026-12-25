//! Which connections the rule lets through.

use crate::launch::{service_works, Folders, Launch, Server};
use std::net::{TcpListener, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::time::Duration;

pub const REACHED: i32 = 0;

/// Launch the step that connects to each path, and compare the answers.
pub fn answers(launch: Launch, cases: &[(String, i32)]) {
    launch
        .with("CK_CASES", &serde_json::to_string(cases).unwrap())
        .start()
        .succeed();
}

#[test]
fn a_listed_socket_answers_and_no_other_by_any_path() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    let others = ["other/closed", "listed2/closed"].map(|name| Server::at(&folders.path(name)));
    symlink(folders.path("listed/open"), folders.path("listed/to-open")).unwrap();
    symlink(folders.path("listed"), folders.path("other/to-listed")).unwrap();
    symlink(folders.path("other/closed"), folders.path("listed/out")).unwrap();
    symlink("../other", folders.path("listed/out-folder")).unwrap();
    symlink(folders.path("other/none"), folders.path("listed/dangling")).unwrap();
    std::fs::write(folders.path("listed/file"), b"").unwrap();
    let shut = folders.path("listed/shut");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, PermissionsExt::from_mode(0o000)).unwrap();

    let at = |name: &str| folders.text(name);
    let mut cases = vec![
        (at("listed/open"), REACHED),
        // The step's working folder is `listed`.
        ("open".into(), REACHED),
        ("./../listed//open".into(), REACHED),
        ("/proc/self/cwd/open".into(), REACHED),
        ("/proc/thread-self/cwd/open".into(), REACHED),
        (at("listed/to-open"), REACHED),
        (at("other/to-listed/open"), REACHED),
        (at("other/../listed/open"), REACHED),
        (at("other/closed"), libc::EPERM),
        ("../other/closed".into(), libc::EPERM),
        (at("listed/../other/closed"), libc::EPERM),
        (at("listed/out"), libc::EPERM),
        (at("listed/out-folder/closed"), libc::EPERM),
        // Only the name begins like the listed one.
        (at("listed2/closed"), libc::EPERM),
        ("../listed2/closed".into(), libc::EPERM),
        // The kernel's own answers, for a path in the list.
        (at("listed/none"), libc::ENOENT),
        ("none".into(), libc::ENOENT),
        (at("listed/none/deeper"), libc::ENOENT),
        (at("listed/open/deeper"), libc::ENOTDIR),
        (at("listed/open/"), libc::ENOTDIR),
        (at("listed/file"), libc::ECONNREFUSED),
        // Anywhere else the answer doesn't say what is there.
        (at("other/none"), libc::EPERM),
        (at("other/none/deeper"), libc::EPERM),
        (at("listed/../other/none"), libc::EPERM),
        (at("listed/dangling"), libc::EPERM),
        (at("listed/out-folder/none"), libc::EPERM),
        ("../none".into(), libc::EPERM),
    ];
    let reached = cases
        .iter()
        .filter(|(_, answer)| *answer == REACHED)
        .count();
    // SAFETY: geteuid has no preconditions and can't fail.
    if unsafe { libc::geteuid() } != 0 {
        cases.push((at("listed/shut/x"), libc::EACCES));
    }
    answers(Launch::step(&folders, "paths"), &cases);
    std::fs::set_permissions(&shut, PermissionsExt::from_mode(0o700)).unwrap();
    assert_eq!(listed.count(), reached);
    assert_eq!(others.map(Server::count), [0, 0]);
}

#[test]
fn an_entry_can_be_a_single_socket_and_an_empty_list_closes_all() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let [one, two] = ["other/one", "other/two"].map(|name| Server::at(&folders.path(name)));
    // The link in the entry is resolved at the launch, and not again.
    symlink(folders.path("other/one"), folders.path("entry")).unwrap();
    let mut launch = Launch::step(&folders, "paths");
    launch.rules.local_sockets = Some(vec![folders.path("entry")]);
    let cases = [
        (folders.text("other/one"), REACHED),
        (folders.text("entry"), REACHED),
        (folders.text("other/two"), libc::EPERM),
        (folders.text("other/one/x"), libc::ENOTDIR),
        (folders.text("other/none"), libc::EPERM),
    ];
    answers(launch, &cases);
    assert_eq!((one.count(), two.count()), (2, 0));

    let listed = Server::at(&folders.path("listed/open"));
    let mut launch = Launch::step(&folders, "paths");
    launch.rules.local_sockets = Some(vec![]);
    answers(launch, &[(folders.text("listed/open"), libc::EPERM)]);
    assert_eq!(listed.count(), 0);
}

/// The session's folder can't be replaced by another one, so this needs a machine
/// that has it, or lets the test make it.
#[test]
fn a_session_socket_cant_be_moved_into_a_listed_folder() {
    if !service_works() {
        return;
    }
    // SAFETY: geteuid has no preconditions and can't fail.
    let session = std::path::PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() }));
    let made = std::fs::create_dir(&session);
    let directory = match tempfile::tempdir_in(&session) {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("skipped: no folder of its own: {error} (made: {made:?})");
            return;
        }
    };
    let folders = Folders::new();
    let there = |name: &str| directory.path().join(name);
    std::fs::create_dir(there("listed")).unwrap();
    // Bound under a name that says nothing, so that only the rule for the session's
    // sockets can close it.
    let folder = std::fs::File::open(directory.path()).unwrap();
    let unnamed = format!("/proc/self/fd/{}/bus", folder.as_raw_fd());
    let forbidden = Server::at(unnamed.as_ref());
    let listed = Server::at(&there("listed/open"));
    let mut launch = Launch::step(&folders, "move-session-socket")
        .with("CK_SESSION", directory.path().to_str().unwrap());
    launch.rules.local_sockets = Some(vec![there("listed")]);
    launch.start().succeed();
    assert_eq!((listed.count(), forbidden.count()), (1, 0));
}

#[test]
fn an_entry_that_is_no_folder_or_socket_refuses_the_launch() {
    let folders = Folders::new();
    std::fs::write(folders.path("file"), b"").unwrap();
    for entry in [
        folders.path("missing"),
        folders.path("file"),
        folders.path("listed/../listed"),
        "listed".into(),
    ] {
        let mut launch = Launch::program(&folders, &["/bin/echo", "started"]);
        launch.rules.local_sockets = Some(vec![entry]);
        launch.start().refuse("rule_rejected");
    }
}

/// The step's threads connect while another one exchanges the socket's file, the
/// address in memory or the descriptor, as the name of the step says.
fn never_reached(step: &str) {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/one"));
    let forbidden = Server::at(&folders.path("listed2/one"));
    let also = Server::at(&folders.path("listed/swap"));
    Launch::step(&folders, step).start().succeed();
    assert_eq!(forbidden.count(), 0, "a forbidden socket was reached");
    // Otherwise nothing was tested.
    assert!(listed.count() + also.count() > 0);
}

#[test]
fn a_socket_that_is_exchanged_for_a_link_never_leads_out() {
    never_reached("exchange-file");
}

#[test]
fn an_address_that_is_exchanged_in_memory_never_leads_out() {
    never_reached("exchange-address");
}

#[test]
fn a_socket_that_is_exchanged_behind_its_number_never_leads_out() {
    never_reached("exchange-descriptor");
}

#[test]
fn abstract_sockets_are_the_commands_own_or_closed() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let name = format!("ck-local-sockets-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).unwrap();
    let foreign = Server::on(UnixListener::bind_addr(&address).unwrap());
    let scoped = cortexkit_sandbox::probe_native()
        .effective_landlock_abi
        .is_some_and(|abi| abi >= 6);
    Launch::step(&folders, "abstract")
        .with("CK_FOREIGN", &name)
        .with("CK_SCOPED", if scoped { "yes" } else { "no" })
        .start()
        .succeed();
    assert_eq!(foreign.count(), 0);
}

#[test]
fn no_datagram_socket_and_no_ring_but_connected_pairs() {
    if service_works() {
        Launch::step(&Folders::new(), "kinds").start().succeed();
    }
}

#[test]
fn what_is_no_open_socket_gets_the_kernels_own_answer() {
    if service_works() {
        Launch::step(&Folders::new(), "wrong-descriptors")
            .start()
            .succeed();
    }
}

/// A TCP listener whose queue is full, so that a further connection waits.
fn stuck() -> (TcpListener, std::net::TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    // SAFETY: this only changes the queue of a live socket.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let address = listener.local_addr().unwrap();
    let first = std::net::TcpStream::connect(address).unwrap();
    (listener, first)
}

#[test]
fn network_connections_go_on_as_usual() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let open = TcpListener::bind("127.0.0.1:0").unwrap();
    let datagrams = UdpSocket::bind("127.0.0.1:0").unwrap();
    datagrams
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = closed.local_addr().unwrap();
    drop(closed);
    let (stuck, _first) = stuck();
    let port = |address: std::net::SocketAddr| address.port().to_string();
    Launch::step(&folders, "network")
        .with("CK_OPEN", &port(open.local_addr().unwrap()))
        .with("CK_DATAGRAMS", &port(datagrams.local_addr().unwrap()))
        .with("CK_NOBODY", &port(nobody))
        .with("CK_STUCK", &port(stuck.local_addr().unwrap()))
        .start()
        .succeed();
    let mut bytes = [0; 8];
    let length = datagrams.recv(&mut bytes).unwrap();
    assert_eq!(&bytes[..length], b"datagram");
}

#[test]
fn at_most_256_connections_are_made_at_once() {
    if !service_works() {
        return;
    }
    let (stuck, _first) = stuck();
    Launch::step(&Folders::new(), "many")
        .with("CK_STUCK", &stuck.local_addr().unwrap().port().to_string())
        .start()
        .succeed();
}

/// A profile that lets the command read what this program needs, but not `/proc`.
fn without_proc(launch: &mut Launch, folders: &Folders) {
    let own = std::env::current_exe().unwrap();
    launch.profile.reads = cortexkit_sandbox::ReadPolicy::AllowList;
    launch.profile.read_allow = ["/usr", "/lib", "/lib64", "/bin", "/etc", "/dev"]
        .iter()
        .map(std::path::PathBuf::from)
        .chain([own.parent().unwrap().to_owned(), folders.root.clone()])
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    launch.profile.read_allow.sort();
    launch.profile.read_allow.dedup();
}

/// Before Linux 6.9 only `/proc` tells which process a thread belongs to.
#[test]
fn a_profile_without_proc_connects_from_every_thread_or_is_refused() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    let mut launch = Launch::step(&folders, "thread");
    without_proc(&mut launch, &folders);
    // SAFETY: the call takes two numbers and returns a new descriptor or an error.
    let threads_have_descriptors = unsafe {
        let own = libc::getpid();
        libc::syscall(libc::SYS_pidfd_open, own, libc::O_EXCL) >= 0
    };
    if threads_have_descriptors {
        launch.start().succeed();
        assert_eq!(listed.count(), 1);
    } else {
        let report = launch.start().refuse("rule_rejected");
        assert!(report.contains("local_sockets=served"), "{report}");
    }

    let (_callers, channel) = crate::announced::channel();
    let mut launch = Launch::program(&folders, &["/bin/echo", "started"]);
    without_proc(&mut launch, &folders);
    crate::announced::announce(&mut launch, channel, vec![folders.path("other/told")]);
    launch.start().refuse("rule_rejected");
}

#[test]
fn app_launch_is_reported_only_with_a_bus_in_the_list() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let _bus = Server::at(&folders.path("listed/bus"));
    let report = |list: Option<&str>| {
        let mut launch = Launch::program(&folders, &["/bin/true"])
            .with("XDG_RUNTIME_DIR", &folders.text("listed"))
            .with("DBUS_SESSION_BUS_ADDRESS", "");
        launch.rules.deny_app_launch = true;
        launch.rules.local_sockets = list.map(|name| vec![folders.path(name)]);
        let ended = launch.start().end();
        assert!(ended.status.success(), "{}", ended.report);
        assert_eq!(
            ended.report.contains("local_sockets="),
            list.is_some(),
            "{}",
            ended.report
        );
        ended.report.contains("app_launch")
    };
    assert!(report(None));
    assert!(!report(Some("other")));
    assert!(report(Some("listed")));
    assert!(report(Some("listed/bus")));
}

/// Under bubblewrap the mounts decide. Where it can't run, the launch falls back
/// to direct Landlock, and the rule must hold there as well.
#[test]
fn the_list_counts_only_without_bubblewrap() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (callers, channel) = crate::announced::channel();
    let mut launch = Launch::program(&folders, &["/bin/true"]);
    launch.profile.linux_mounts = Some(Default::default());
    launch.profile.landlock_fallback = cortexkit_sandbox::LandlockFallback::Degrade;
    crate::announced::announce(&mut launch, channel, vec![folders.path("other/told")]);
    let bubblewrap = cortexkit_sandbox::probe_native().backend
        == Ok(cortexkit_sandbox::NativeBackend::Bubblewrap);
    if bubblewrap {
        launch.rules.local_sockets = Some(vec![folders.path("missing")]);
    }
    let ended = launch.start().end();
    assert!(ended.status.success(), "{}", ended.report);
    assert_eq!(ended.report.contains("local_sockets="), !bubblewrap);
    // Nobody holds the other end of the channel any more.
    assert!(crate::announced::receive(&callers).is_none());
}
