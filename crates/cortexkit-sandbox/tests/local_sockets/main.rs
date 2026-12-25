//! Real launches with the rule `local_sockets`. This program is itself the
//! command: the test `command` carries out the step that its environment names.
#![cfg(target_os = "linux")]

mod announced;
mod command;
mod handed;
mod launch;
mod moved;
mod processes;
mod sockets;

/// Not a test of its own: the other tests start it in the sandbox.
#[test]
#[ignore = "the command that the other tests launch"]
fn command() {
    if let Some(step) = std::env::var_os("CK_COMMAND") {
        command::run(step.to_str().unwrap());
        std::process::exit(0);
    }
}
