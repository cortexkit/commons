use super::*;
use crate::{
    drive::Mint,
    fork_fake::{Defects, FakeSubject},
    report::CASES,
    subject::Capability,
};
use cortexkit_role_harness::CrashDriver;

const GROUPS: &str = "role_describe_groups_complete";

async fn outcome(name: &str, fault: Option<&'static str>) -> Result<Ending, String> {
    let mut subject = FakeSubject::new(Defects {
        call_input_receipt: fault,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::CallInputReceipt);
    let root = tempfile::tempdir().unwrap();
    let mut driver = CrashDriver::new(&subject);
    let handle = driver.spawn(&root.path().join("main")).await.unwrap();
    let declared = subject.capabilities();
    let spec = CASES.iter().find(|spec| spec.name == name).expect(name);
    assert!(spec.requires.iter().all(|cap| declared.contains(cap)));
    Case {
        subject: &subject,
        handle: &handle,
        declared: &declared,
        mint: &Mint::default(),
    }
    .run(spec.name)
    .await
    .map_err(|reason| format!("{}: {reason}", spec.name))
}

#[tokio::test]
async fn call_input_receipt_faithful_runner_passes_each_case() {
    for case in [GROUPS, UNKNOWN, INVALID, OWNER_ONLY] {
        let result = outcome(case, None).await;
        assert!(
            matches!(result, Ok(Ending::Passed)),
            "{case}: {}",
            result.err().unwrap_or_default()
        );
    }
}

#[tokio::test]
async fn call_input_receipt_incorrect_runners_fail_each_named_check() {
    for (name, fault, message) in [
        (UNKNOWN, "guess_seen", "expected Unknown"),
        (UNKNOWN, "unrecognized_state", "future"),
        (INVALID, "accept_malformed", "extra field was answered"),
        (OWNER_ONLY, "allow_non_owner", "not refused"),
        (
            GROUPS,
            "omit_op",
            "does not list session.call_input_receipt",
        ),
    ] {
        let reason = outcome(name, Some(fault))
            .await
            .err()
            .unwrap_or_else(|| panic!("{name} accepted {fault}"));
        assert!(
            reason.contains(name) && reason.contains(message),
            "{reason}"
        );
    }
}
