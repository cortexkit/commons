use cortexkit_exec_remote_types::{
    RefusalReason, RunRequest, IGNORED_FILES_MAX_BYTES, IGNORED_FILES_MAX_COUNT,
    NAMED_IGNORED_FILES_CAPABILITY,
};
use serde_json::json;

#[test]
fn named_ignored_files_request_round_trips_and_is_omitted_when_empty() {
    assert_eq!(NAMED_IGNORED_FILES_CAPABILITY, "named_ignored_files");
    assert_eq!(IGNORED_FILES_MAX_COUNT, 64);
    assert_eq!(IGNORED_FILES_MAX_BYTES, 16_777_216);

    let old_wire = json!({
        "workspace_key": "example", "repository_root": "/repo", "cwd": "/repo/subdir",
        "command": "true", "env": {}, "siblings": []
    });
    let legacy = RunRequest::new("example", "/repo", "/repo/subdir", "true");
    assert!(legacy.ignored_files.is_empty());
    assert_eq!(serde_json::to_value(&legacy).unwrap(), old_wire);
    assert_eq!(
        serde_json::from_value::<RunRequest>(old_wire.clone()).unwrap(),
        legacy
    );
    let mut empty_wire = old_wire.clone();
    empty_wire["ignored_files"] = json!([]);
    let empty = serde_json::from_value::<RunRequest>(empty_wire).unwrap();
    assert_eq!(serde_json::to_value(empty).unwrap(), old_wire);

    let requested = legacy.with_ignored_files(vec!["local/config.toml".into()]);
    let mut named_wire = old_wire;
    named_wire["ignored_files"] = json!(["local/config.toml"]);
    assert_eq!(serde_json::to_value(&requested).unwrap(), named_wire);
    assert_eq!(
        serde_json::from_value::<RunRequest>(named_wire).unwrap(),
        requested
    );
}

#[test]
fn named_ignored_files_refusal_reasons_round_trip() {
    for (tag, reason) in [
        (
            "named_ignored_files_disabled",
            RefusalReason::NamedIgnoredFilesDisabled,
        ),
        (
            "named_ignored_file_rejected",
            RefusalReason::NamedIgnoredFileRejected,
        ),
    ] {
        assert_eq!(
            serde_json::from_value::<RefusalReason>(json!(tag)).unwrap(),
            reason
        );
        assert_eq!(serde_json::to_value(reason).unwrap(), json!(tag));
    }
}
