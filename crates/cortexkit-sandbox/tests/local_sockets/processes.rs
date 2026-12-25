//! The launcher, the service and the command as processes.

use crate::launch::{exists, runs, service_works, soon, told, Folders, Launch, Server};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::Stdio;

fn number(text: &str) -> libc::pid_t {
    text.trim().parse().unwrap()
}

#[test]
fn a_program_whose_parent_has_ended_still_connects() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    Launch::step(&folders, "leave-orphan-and-wait")
        .start()
        .succeed();
    assert_eq!(listed.count(), 1);
}

#[test]
fn what_the_command_leaves_behind_connects_and_the_service_ends_after_it() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    let mut running = Launch::step(&folders, "leave-orphan").start_after(|command| {
        // The one left behind holds what it inherits.
        command.stdout(Stdio::null()).stderr(Stdio::null());
    });
    assert!(running.child.wait().unwrap().success());
    let service = number(&told(&folders.path("service")));
    assert!(exists(service));
    std::fs::write(folders.path("release"), b"").unwrap();
    assert_eq!(told(&folders.path("orphan")), "0");
    soon("the end of the service", || !exists(service));
    assert_eq!(listed.count(), 1);
}

#[test]
fn the_launcher_ends_as_the_command_does() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let run = |script: &str| {
        Launch::program(&folders, &["/bin/sh", "-c", script])
            .start()
            .end()
    };
    for code in [0, 7, 78] {
        let ended = run(&format!("exit {code}"));
        assert_eq!(ended.status.code(), Some(code), "{}", ended.report);
        assert_eq!(ended.reason, "");
    }
    for signal in [libc::SIGTERM, libc::SIGKILL, libc::SIGINT] {
        let ended = run(&format!("kill -{signal} $$"));
        assert_eq!(ended.status.signal(), Some(signal), "{}", ended.report);
        assert_eq!(ended.reason, "");
    }
    let ended = Launch::program(&folders, &["/nonexistent/program"])
        .start()
        .end();
    assert_eq!(ended.status.code(), Some(78), "{}", ended.report);
    assert_eq!(ended.reason, "target_exec_failed\n");
}

/// The status must also arrive if the launcher's caller doesn't want to know
/// about its own children, which the launcher inherits.
#[test]
fn an_ignored_child_signal_doesnt_lose_the_status_and_stays_ignored() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let running = Launch::step(&folders, "ignored-signal").start_after(|command| {
        // SAFETY: `signal` is allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGCHLD, libc::SIG_IGN);
                Ok(())
            });
        }
    });
    let ended = running.end();
    assert_eq!(ended.status.code(), Some(7), "{}", ended.report);
}

fn signal_group(signal: libc::c_int, script: &str) -> (std::process::ExitStatus, String) {
    let folders = Folders::new();
    let mut running =
        Launch::program(&folders, &["/bin/sh", "-c", script]).start_after(|command| {
            command.process_group(0);
        });
    let mut output = BufReader::new(running.child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    // SAFETY: the group was made for this launch, whose first process still
    // exists because nobody has waited for it.
    assert_eq!(
        unsafe { libc::kill(-(running.child.id() as i32), signal) },
        0
    );
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    (running.child.wait().unwrap(), rest)
}

#[test]
fn a_signal_to_the_group_is_the_commands_to_handle() {
    if !service_works() {
        return;
    }
    let waiting = "echo ready; for i in $(seq 200); do sleep 0.05; done";
    for signal in ["INT", "QUIT"] {
        let number = if signal == "INT" {
            libc::SIGINT
        } else {
            libc::SIGQUIT
        };
        let script = format!("trap 'echo handled; exit 7' {signal}; {waiting}");
        let (status, rest) = signal_group(number, &script);
        assert_eq!((status.code(), rest.as_str()), (Some(7), "handled\n"));
        let (status, rest) = signal_group(number, "echo ready; exec sleep 10");
        assert_eq!((status.signal(), rest.as_str()), (Some(number), ""));
    }
    // This one ends the launcher. The command must still get to clean up.
    let script = format!("trap 'sleep 0.3; echo handled; exit 7' TERM; {waiting}");
    assert_eq!(signal_group(libc::SIGTERM, &script).1, "handled\n");
}

#[test]
fn the_callers_pipes_end_while_the_command_still_runs() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (mut kept, tell) = io::pipe().unwrap();
    let mut launch = Launch::step(&folders, "close-kept-and-wait");
    launch.kept = Some(tell.into());
    let mut running = launch.start_after(|command| {
        command.stdin(Stdio::piped());
    });
    // Each read returns only once nobody holds the other end any more.
    let mut message = String::new();
    kept.read_to_string(&mut message).unwrap();
    assert_eq!(message, "from the command");
    let mut reason = String::new();
    running.failure.read_to_string(&mut reason).unwrap();
    assert_eq!(reason, "");
    assert!(running.child.try_wait().unwrap().is_none());
    drop(running.child.stdin.take());
    running.succeed();
}

#[test]
fn the_command_cant_look_into_the_service_or_the_launcher() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (_callers, channel) = crate::announced::channel();
    let mut launch = Launch::step(&folders, "look-into-service");
    crate::announced::announce(&mut launch, channel, vec![folders.path("other/told")]);
    let running = launch.start();
    write_whole(&folders, "launcher", &running.child.id().to_string());
    running.succeed();
}

/// Linux gives a program only one service of this kind. The launch must say so
/// instead of starting the program without the rule.
#[test]
fn a_launch_with_the_rule_inside_another_one_is_refused() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let inner = Launch::program(&folders, &[]);
    let envelope = serde_json::to_string(&inner.rules.with_profile(&inner.profile)).unwrap();
    std::fs::write(folders.path("envelope"), envelope).unwrap();
    let launcher = env!("CARGO_BIN_EXE_ck-sandbox-launch");
    let script = format!(
        "{launcher} --profile-fd 5 -- /bin/echo started 5<{}; echo ended $?",
        folders.text("envelope")
    );
    let ended = Launch::program(&folders, &["/bin/sh", "-c", &script])
        .start()
        .succeed();
    assert_eq!(ended.output, "ended 78\n", "{}", ended.report);
    assert!(ended.report.contains("rule_rejected"), "{}", ended.report);
}

fn write_whole(folders: &Folders, name: &str, text: &str) {
    let unfinished = folders.path("unfinished");
    std::fs::write(&unfinished, text).unwrap();
    std::fs::rename(unfinished, folders.path(name)).unwrap();
}

#[test]
fn no_connection_after_the_command_has_ended_the_service() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let listed = Server::at(&folders.path("listed/open"));
    let mut running = Launch::step(&folders, "end-service").start_after(|command| {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    });
    let status = running.child.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    // The command doesn't outlive the service, but its other programs do.
    let command = number(&told(&folders.path("command")));
    soon("the end of the command", || !runs(command));
    let answers = told(&folders.path("orphan"));
    assert_eq!(answers, format!("{0} {0}", libc::ENOSYS));
    assert_eq!(listed.count(), 0);
}
