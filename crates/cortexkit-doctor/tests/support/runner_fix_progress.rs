use std::io::Read;
use std::process::Stdio;
use std::sync::mpsc;

use super::*;

const SENTENCE: &str = "Repaired. Two chats are missing earlier messages.";

fn direct_fix(fixture: &Fixture, mode: &str, finding: &Finding) -> Command {
    let mut command = Command::new(fixture.program(mode));
    command
        .env_remove("CORTEXKIT_DOCTOR_READS")
        .env("XDG_DATA_HOME", &fixture.data)
        .stdin(Stdio::null())
        .args([
            "doctor",
            "fix",
            finding.id().as_str(),
            "--digest",
            finding.fix().plan().unwrap().digest(),
        ]);
    command
}

#[test]
fn runner_helper_fix_updates_require_independent_exact_announcements() {
    let fixture = Fixture::new();
    let options = fixture.options();
    let finding = finding(&fixture.program("probe"), &options);
    for (reads, sentence, steps) in [
        (None, false, false),
        (Some("fix-sentence/v10, fix-progress/v1"), false, false),
        (Some("fix-progress/v1"), false, true),
        (Some("fix-sentence/v1"), true, false),
        (Some("fix-sentence/v1,fix-progress/v1"), true, true),
    ] {
        let mut command = direct_fix(&fixture, "fix-updates", &finding);
        if let Some(reads) = reads {
            command.env("CORTEXKIT_DOCTOR_READS", reads);
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        let result = FixOutput::decode(&output.stdout).unwrap();
        assert_eq!(result.result(), FixResult::Fixed);
        assert_eq!(result.sentence(), sentence.then_some(SENTENCE));
        if !sentence {
            assert_eq!(
                output.stdout,
                b"{\"schema\":\"ck.doctor-fix/v1\",\"result\":\"fixed\"}\n"
            );
        }
        if steps {
            let stderr = String::from_utf8(output.stderr).unwrap();
            let mut lines = stderr.lines();
            let first: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
            assert_eq!(
                first,
                serde_json::json!({"schema":"ck.doctor-fix-progress/v1","sentence":"Reading what is left…","done":3,"of":5})
            );
            let last: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
            assert_eq!(
                last,
                serde_json::json!({"schema":"ck.doctor-fix-progress/v1","sentence":"Repair is complete."})
            );
            assert_eq!(lines.next(), None);
        } else {
            assert!(output.stderr.is_empty());
        }
    }
    let result = fix(&fixture.program("no-presence"), &finding, &options).unwrap();
    assert_eq!(result.result(), FixResult::Refused);
    assert_eq!(result.sentence(), None);
}

#[test]
fn runner_helper_fix_updates_are_delivered_while_the_helper_is_running() {
    let fixture = Fixture::new();
    let options = fixture.options().with_force_setsid(true);
    let program = fixture.program("fix-updates");
    let finding = finding(&program, &options);
    let plan = finding.fix().plan().unwrap();
    let (send, received) = mpsc::channel();
    fs::write(fixture.data.join("wait-for-progress"), []).unwrap();
    let ack = fixture.data.join("progress-seen");
    let result = runner::fix_with_progress(
        &program,
        finding.id(),
        plan.digest(),
        plan.timeout_ms(),
        Mode::Quick,
        &options,
        move |step| {
            send.send(step).unwrap();
            fs::write(&ack, []).unwrap();
        },
    )
    .unwrap();
    let step = received.try_recv().unwrap();
    assert_eq!(step.sentence(), "Reading what is left…");
    assert_eq!(step.counts(), Some((3, 5)));
    assert_eq!(result.sentence(), Some(SENTENCE));
}

#[test]
fn runner_helper_fix_progress_cannot_block_a_repair_on_unread_or_closed_stderr() {
    let fixture = Fixture::new();
    let finding = finding(&fixture.program("probe"), &fixture.options());
    for close in [false, true] {
        let mode = if close {
            "fix-updates"
        } else {
            "fix-stderr-pressure"
        };
        let mut child = direct_fix(&fixture, mode, &finding)
            .env("CORTEXKIT_DOCTOR_READS", "fix-progress/v1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if close {
            drop(child.stderr.take());
        }
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() >= Duration::from_secs(5) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("the repair blocked on stderr (closed={close})");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success());
        let mut stdout = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut stdout)
            .unwrap();
        assert_eq!(
            FixOutput::decode(&stdout).unwrap().result(),
            FixResult::Fixed
        );
    }
}

#[test]
fn runner_helper_fix_drains_chatty_stderr_without_a_listener() {
    let fixture = Fixture::new();
    let mut limits = Limits::default();
    limits.fix_allowance = Duration::from_secs(5);
    let options = fixture
        .options()
        .with_limits(limits)
        .with_force_setsid(true);
    let program = fixture.program("fix-chatty");
    let finding = finding(&program, &options);
    assert_eq!(
        fix(&program, &finding, &options).unwrap().result(),
        FixResult::Fixed
    );
}

#[test]
fn runner_helper_fix_stops_reading_when_only_a_descendant_holds_stderr() {
    let fixture = Fixture::new();
    let mut limits = Limits::default();
    limits.fix_allowance = Duration::from_secs(1);
    limits.exit_grace = Duration::from_secs(10);
    limits.term_to_kill = Duration::from_millis(100);
    let options = fixture
        .options()
        .with_limits(limits)
        .with_force_setsid(true);
    let finding = finding(&fixture.program("probe"), &options);

    let start = Instant::now();
    let result = fix(&fixture.program("fix-stderr-held"), &finding, &options).unwrap();
    assert_eq!(result.result(), FixResult::Fixed);
    assert!(
        start.elapsed() < limits.exit_grace,
        "stderr delayed a finished fix"
    );
    assert!(fixture.data.join("grandchild").exists());
    #[cfg(unix)]
    assert_reaped(&fixture.start());

    fs::remove_file(fixture.data.join("grandchild")).unwrap();
    let start = Instant::now();
    assert_eq!(
        fix(&fixture.program("fix-stderr-timeout"), &finding, &options),
        Err(RunError::TimedOut)
    );
    assert!(
        start.elapsed() < limits.exit_grace,
        "stderr delayed a timed-out fix"
    );
    assert!(fixture.data.join("grandchild").exists());
    #[cfg(unix)]
    assert_reaped(&fixture.start());
}

#[test]
fn runner_helper_fix_never_waits_for_a_progress_callback_to_finish() {
    let fixture = Fixture::new();
    let options = fixture.options().with_force_setsid(true);
    let program = fixture.program("fix-updates");
    let finding = finding(&program, &options);
    let plan = finding.fix().plan().unwrap();
    fs::write(fixture.data.join("wait-for-progress"), []).unwrap();
    let (release, blocked) = mpsc::channel();
    let (steps, received) = mpsc::channel();
    let ack = fixture.data.join("progress-seen");
    let result = runner::fix_with_progress(
        &program,
        finding.id(),
        plan.digest(),
        plan.timeout_ms(),
        Mode::Quick,
        &options,
        move |step| {
            steps.send(step).unwrap();
            fs::write(&ack, []).unwrap();
            assert!(
                blocked.recv_timeout(Duration::from_secs(12)).is_ok(),
                "runner waited for the callback"
            );
        },
    );
    // Dropping the release sender also unblocks the callback on a test failure.
    release.send(()).unwrap();
    assert_eq!(result.unwrap().result(), FixResult::Fixed);
    assert_eq!(
        received
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .counts(),
        Some((3, 5))
    );
    assert_eq!(
        received.recv_timeout(Duration::from_secs(2)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}
