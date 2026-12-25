//! Sockets that were bound outside the list and lie in it, and those that only
//! look as if they were.

use crate::launch::{names_are_known, service_works, told, Folders, Launch, Server};
use crate::sockets::{answers, REACHED};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixDatagram, UnixListener};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

fn works() -> bool {
    service_works() && names_are_known()
}

/// These servers start after the launch, so that only the question at the
/// connection can know them.
#[test]
fn a_socket_that_was_bound_outside_the_list_stays_closed_in_it() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    let running = Launch::step(&folders, "move-into-list").start();
    told(&folders.path("ready"));
    let foreign = Server::at(&folders.path("other/server"));
    // It listens for nobody, so the kernel has it in the other one of two states.
    let _quiet = UnixDatagram::bind(folders.path("other/quiet")).unwrap();
    // Its name lay in the list, in a folder that is gone when the command connects.
    std::fs::create_dir(folders.path("listed/gone")).unwrap();
    let gone = Server::at(&folders.path("listed/gone/server"));
    std::fs::write(folders.path("go"), b"").unwrap();
    running.succeed();
    assert_eq!((foreign.count(), gone.count()), (0, 0));
    assert_eq!(listed.count(), 1);
}

/// By the time of the connection the bound name leads into the list. Only what the
/// service has remembered from before the command knows better.
#[test]
fn a_socket_stays_closed_if_its_folder_becomes_a_link_into_the_list() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    std::fs::create_dir(folders.path("other/agent")).unwrap();
    let foreign = Server::at(&folders.path("other/agent/socket"));
    let listed = Server::at(&folders.path("listed/open"));
    Launch::step(&folders, "replace-folder").start().succeed();
    assert_eq!((foreign.count(), listed.count()), (0, 1));
}

/// Without a descriptor the service can't ask the kernel. That must not count as a
/// kernel that has no answer.
#[test]
fn a_moved_socket_stays_closed_if_the_service_runs_out_of_descriptors() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    let foreign = Server::at(&folders.path("other/server"));
    let _listed = Server::at(&folders.path("listed/open"));
    Launch::step(&folders, "starve-service").start().succeed();
    assert_eq!(foreign.count(), 0);
}

#[test]
fn a_server_may_rename_its_socket_within_the_list() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    let server = Server::at(&folders.path("listed/unfinished"));
    std::fs::rename(
        folders.path("listed/unfinished"),
        folders.path("listed/ready"),
    )
    .unwrap();
    let cases = [(folders.text("listed/ready"), REACHED)];
    answers(Launch::step(&folders, "paths"), &cases);
    assert_eq!(server.count(), 1);
}

/// The command is the server here: only a program of its own can change its
/// working folder without disturbing the other tests.
#[test]
fn a_server_may_bind_a_relative_name() {
    if works() {
        Launch::step(&Folders::new(), "relative-server")
            .start()
            .succeed();
    }
}

#[test]
fn a_server_may_bind_a_name_below_proc() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    let folder = std::fs::File::open(folders.path("listed")).unwrap();
    let name = format!("/proc/self/fd/{}/socket", folder.as_raw_fd());
    let server = Server::at(name.as_ref());
    // The number means another file in the service, or none.
    drop(folder);
    let cases = [(folders.text("listed/socket"), REACHED)];
    answers(Launch::step(&folders, "paths"), &cases);
    assert_eq!(server.count(), 1);
}

#[test]
fn a_server_may_bind_through_a_link_that_leads_into_the_list() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    symlink("../listed", folders.path("other/to-listed")).unwrap();
    let server = Server::at(&folders.path("other/to-listed/socket"));
    let cases = [(folders.text("listed/socket"), REACHED)];
    answers(Launch::step(&folders, "paths"), &cases);
    assert_eq!(server.count(), 1);
}

#[test]
fn a_socket_that_is_an_entry_itself_may_have_been_bound_anywhere() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    std::fs::create_dir(folders.path("other/gone")).unwrap();
    let server = Server::at(&folders.path("other/gone/socket"));
    std::fs::rename(folders.path("other/gone/socket"), folders.path("entry")).unwrap();
    std::fs::remove_dir(folders.path("other/gone")).unwrap();
    let mut launch = Launch::step(&folders, "paths");
    launch.rules.local_sockets = Some(vec![folders.path("entry")]);
    answers(launch, &[(folders.text("entry"), REACHED)]);
    assert_eq!(server.count(), 1);
}

#[test]
fn the_commands_own_server_in_the_list_is_reached() {
    if works() {
        Launch::step(&Folders::new(), "own-server")
            .start()
            .succeed();
    }
}

#[test]
fn a_file_without_a_server_gets_the_kernels_own_answer() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    for name in ["listed/dead", "other/dead"] {
        drop(UnixListener::bind(folders.path(name)).unwrap());
    }
    std::fs::rename(folders.path("other/dead"), folders.path("listed/moved")).unwrap();
    let cases =
        ["listed/dead", "listed/moved"].map(|name| (folders.text(name), libc::ECONNREFUSED));
    answers(Launch::step(&folders, "paths"), &cases);
}

/// The kernel answers only for the service's own network namespace, so nothing is
/// known about this server.
#[test]
fn a_server_in_another_network_namespace_goes_by_where_its_socket_lies() {
    if !works() {
        return;
    }
    let folders = Folders::new();
    let mut server = Command::new(std::env::current_exe().unwrap());
    server
        .args(["--exact", "command", "--ignored", "--nocapture"])
        .env("CK_COMMAND", "serve")
        .env("CK_ROOT", folders.text(""))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    // SAFETY: the closure makes one system call, which is allowed between fork and
    // exec.
    unsafe {
        server.pre_exec(|| {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut server = match server.spawn() {
        Ok(server) => server,
        Err(error) => {
            eprintln!("skipped: this machine lets nobody make a network namespace: {error}");
            return;
        }
    };
    told(&folders.path("serving"));
    std::fs::rename(folders.path("other/server"), folders.path("listed/moved")).unwrap();
    let ended = Launch::step(&folders, "paths")
        .with(
            "CK_CASES",
            &serde_json::to_string(&[(folders.text("listed/moved"), REACHED)]).unwrap(),
        )
        .start()
        .end();
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(ended.status.success(), "{}{}", ended.output, ended.report);
}
