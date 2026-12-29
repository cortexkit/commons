//! With a real pipe whose reader goes away: this test program starts itself as the command.

use cortexkit_cli_output::{errln, is_closed, out, outln, write_all};
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::process::{Command, Stdio};

const ROLE: &str = "CORTEXKIT_CLI_OUTPUT_TEST_ROLE";
const READY: &str = "ready to print";

/// Not a test of its own: the command in the other tests. It prints its first line while it's
/// being read, and goes on when the reader is gone.
#[test]
fn command() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    outln!("{READY}");
    std::io::stdin().read_exact(&mut [0]).unwrap();
    match role.as_str() {
        "report" => {
            assert!(!is_closed());
            outln!("a line for {}", "nobody");
            out!("another one");
            outln!();
            assert!(is_closed());
            errln!("went on to its end");
        }
        "required" => {
            let error = write_all(b"{}\n").unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);
            assert!(!is_closed(), "only a report says that its reader is gone");
            errln!("the result did not arrive");
        }
        other => panic!("{other}"),
    }
    // The test harness prints with `println!` after this and would panic itself.
    std::process::exit(7);
}

fn run_without_reader(role: &str) -> String {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["command", "--exact", "--nocapture"])
        .env(ROLE, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while !lines.next().unwrap().unwrap().contains(READY) {}
    drop(lines);
    child.stdin.take().unwrap().write_all(b"g").unwrap();
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(7), "{said}");
    said
}

#[test]
fn a_report_ends_quietly_with_its_own_exit_code() {
    assert_eq!(run_without_reader("report").trim(), "went on to its end");
}

#[test]
fn a_result_that_must_arrive_says_that_it_did_not() {
    assert_eq!(
        run_without_reader("required").trim(),
        "the result did not arrive"
    );
}
