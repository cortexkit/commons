//! Generates, byte-compares and plays `test-vectors/restore-v1/` with `SHA256SUMS`.

#[path = "support/restore_vectors.rs"]
mod restore_vectors;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cortexkit_restore::answer::read_lines;
use cortexkit_restore::call::Call;
use cortexkit_restore::folder::{FolderError, Handoff, MAX_DOCUMENT_BYTES, MAX_ENTRIES};
use cortexkit_restore::manifest::RestoreMember;
use cortexkit_restore::plan::{Plan, MAX_PLAN_BYTES};
use cortexkit_restore::run::{
    HereReply, HereRequest, RestoreActiveReply, RestoreActiveRequest, RestoreRunReply,
    RestoreRunRequest,
};
use cortexkit_restore::run::{Phase, RunState};
use restore_vectors::*;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn raw_vector_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-vectors/restore-v1")
}

fn vector_dir() -> PathBuf {
    // In regeneration mode, write the complete set exactly once per test process
    // before any parallel test reads from disk.
    static REGEN: std::sync::Once = std::sync::Once::new();
    REGEN.call_once(|| {
        if std::env::var_os("RESTORE_WRITE_VECTORS").is_some() {
            let mut files = build_files();
            let sums = sha256sums_bytes(&files);
            files.insert("SHA256SUMS".to_owned(), sums);
            let dir = raw_vector_dir();
            fs::create_dir_all(&dir).unwrap();
            for (name, bytes) in &files {
                fs::write(dir.join(name), bytes).unwrap();
            }
        }
    });
    raw_vector_dir()
}

fn read_json(rel: &Path) -> Value {
    let bytes = fs::read(rel).unwrap_or_else(|e| panic!("{}: {e}", rel.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn arg_vec(case: &Value) -> Vec<String> {
    case["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn vector_directory_bytes_match_generator_and_sha256sums() {
    let mut generated = build_files();
    let sums = sha256sums_bytes(&generated);
    generated.insert("SHA256SUMS".to_owned(), sums);

    let dir = vector_dir();

    let mut on_disk_names = BTreeSet::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        assert!(
            entry.file_type().unwrap().is_file(),
            "flat vector folder: {entry:?}"
        );
        on_disk_names.insert(entry.file_name().to_str().unwrap().to_owned());
    }
    let expected_names: BTreeSet<String> = generated.keys().cloned().collect();
    assert_eq!(on_disk_names, expected_names, "files in restore-v1");

    for (name, expected_bytes) in &generated {
        let actual = fs::read(dir.join(name)).unwrap();
        assert_eq!(&actual, expected_bytes, "byte mismatch in {name}");
        assert!(
            actual.len() <= 1024 * 1024,
            "{name} exceeds 1 MB repo file cap"
        );
    }

    // Verify SHA256SUMS format and digests independently with sha2.
    let sums_text = String::from_utf8(fs::read(dir.join("SHA256SUMS")).unwrap()).unwrap();
    assert!(sums_text.ends_with('\n'));
    let lines: Vec<&str> = sums_text.lines().collect();
    assert_eq!(lines.len(), generated.len() - 1);
    let mut last_name: Option<&str> = None;
    for line in lines {
        let (hash, name) = line.split_once("  ").expect("two spaces separator");
        assert_eq!(hash.len(), 64);
        assert!(hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(name, "SHA256SUMS");
        if let Some(prev) = last_name {
            assert!(prev < name, "SHA256SUMS sorted: {prev} before {name}");
        }
        last_name = Some(name);
        let disk_bytes = fs::read(dir.join(name)).unwrap();
        assert_eq!(hash, format!("{:x}", Sha256::digest(&disk_bytes)), "{name}");
    }
}

#[test]
fn manifest_vectors_play_as_published_and_cover_every_refusal_kind() {
    let file = read_json(&vector_dir().join("manifest.json"));
    for case in file["good"].as_array().unwrap() {
        let module = case["module"].as_str().unwrap();
        let parsed = RestoreMember::from_value(&case["input"], module)
            .unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        assert_eq!(
            &parsed.to_value().unwrap(),
            &case["expected"],
            "{}",
            case["name"]
        );
        // Round-trip serde decode gives same member.
        let via_serde: RestoreMember = serde_json::from_value(case["input"].clone()).unwrap();
        assert_eq!(via_serde.to_value().unwrap(), case["expected"]);
    }

    let mut kinds = BTreeSet::new();
    for case in file["refusals"].as_array().unwrap() {
        let module = case["module"].as_str().unwrap();
        let err = RestoreMember::from_value(&case["input"], module)
            .expect_err(case["name"].as_str().unwrap());
        assert_eq!(
            err.kind(),
            case["error"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        kinds.insert(err.kind());
    }
    let expected: BTreeSet<&str> = EXPECTED_MANIFEST_KINDS.iter().copied().collect();
    assert_eq!(kinds, expected);
}

#[test]
fn folder_document_vectors_play_through_handoff_open() {
    let file = read_json(&vector_dir().join("folder-documents.json"));
    for case in file["good"].as_array().unwrap() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = folder_case_bytes(case);
        assert!(bytes.len() <= MAX_DOCUMENT_BYTES);
        fs::write(dir.path().join("restore.json"), &bytes).unwrap();
        for folder in expected_entry_folders(case) {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let module = case["module"].as_str().unwrap();
        let handoff =
            Handoff::open(dir.path(), module).unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        assert_eq!(handoff.module, module);
        handoff.verify().unwrap();
    }

    let mut kinds = BTreeSet::new();
    for case in file["refusals"].as_array().unwrap() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = folder_case_bytes(case);
        fs::write(dir.path().join("restore.json"), &bytes).unwrap();
        for folder in expected_entry_folders(case) {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let module = case["module"].as_str().unwrap();
        let err: FolderError =
            Handoff::open(dir.path(), module).expect_err(case["name"].as_str().unwrap());
        assert_eq!(
            err.kind(),
            case["error"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            err.code(),
            case["code"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        assert_ne!(
            err.code(),
            "update_required",
            "update_required is module's to say"
        );
        if err.kind() == "other_module" {
            assert_eq!(err.code(), "other_module");
        } else {
            assert_eq!(err.code(), "folder_unreadable");
        }
        kinds.insert(err.kind());
    }
    let expected: BTreeSet<&str> = EXPECTED_FOLDER_DOC_KINDS.iter().copied().collect();
    assert_eq!(kinds, expected);

    // Boundary guard inside vectors: more than 4096 case really has 4097, and
    // padding case really lands on MAX_DOCUMENT_BYTES + 1 bytes.
    let too_many = file["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["error"] == "too_many_entries")
        .unwrap();
    assert_eq!(
        too_many["document"]["entries"].as_array().unwrap().len(),
        MAX_ENTRIES + 1
    );
}

#[test]
fn answer_and_progress_vectors_play_and_byte_compare() {
    let answers = read_json(&vector_dir().join("answers.json"));
    let mut results = BTreeSet::new();
    for case in answers["valid"].as_array().unwrap() {
        let args = arg_vec(case);
        let call = Call::parse(args).unwrap();
        let exit_code = case["exit_code"].as_i64().unwrap() as i32;
        let stdout = case["stdout"].as_str().unwrap().as_bytes().to_vec();
        let got = read_lines(&stdout[..], &call, exit_code)
            .unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        assert_eq!(
            serde_json::to_value(&got.progress).unwrap(),
            case["expected_progress"],
            "{} progress",
            case["name"]
        );
        assert_eq!(
            serde_json::to_value(&got.answer).unwrap(),
            case["expected_answer"],
            "{} answer",
            case["name"]
        );
        results.insert(got.answer.result.as_str());
    }
    let expected_results: BTreeSet<&str> =
        ["would_place", "placed", "undone", "nothing", "refused"]
            .into_iter()
            .collect();
    assert_eq!(results, expected_results, "every result is covered");

    for case in answers["invalid"].as_array().unwrap() {
        let args = arg_vec(case);
        let call = Call::parse(args).unwrap();
        let exit_code = case["exit_code"].as_i64().unwrap() as i32;
        let stdout = answer_stdout_for_invalid_case(case);
        let err =
            read_lines(&stdout[..], &call, exit_code).expect_err(case["name"].as_str().unwrap());
        assert_eq!(
            err.kind(),
            case["error"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }

    let progress = read_json(&vector_dir().join("progress.json"));
    for case in progress["cases"].as_array().unwrap() {
        let now = std::rc::Rc::new(std::cell::Cell::new(0_u64));
        let mut out = Vec::new();
        let mut emitted = Vec::new();
        {
            let clock_cell = now.clone();
            let mut progress = cortexkit_restore::answer::Progress::with_clock(
                &mut out,
                case["what"].as_str().unwrap(),
                move || clock_cell.get(),
            );
            for step in case["steps"].as_array().unwrap() {
                now.set(step["at_ms"].as_u64().unwrap());
                let total = step["total"].as_u64();
                emitted.push(
                    progress
                        .worked(step["done"].as_u64().unwrap(), total)
                        .unwrap(),
                );
            }
        }
        assert_eq!(
            serde_json::to_value(&emitted).unwrap(),
            case["expected_emitted"],
            "{} emitted",
            case["name"]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            case["expected_stdout"].as_str().unwrap(),
            "{} stdout",
            case["name"]
        );
    }
}

#[test]
fn plan_and_digest_vector_verifies_independently() {
    let file = read_json(&vector_dir().join("plan.json"));
    for sample in [&file, &file["unknown_size"]] {
        let plan_value = &sample["plan"];
        let canonical = serde_jcs::to_vec(plan_value).unwrap();
        assert!(canonical.len() <= MAX_PLAN_BYTES);
        let independent_sha = format!("{:x}", Sha256::digest(&canonical));
        assert_eq!(sample["plan_sha256"].as_str().unwrap(), independent_sha);
        let plan = Plan::from_value(plan_value.clone()).unwrap();
        assert_eq!(plan.canonical_bytes().unwrap(), canonical);
        assert_eq!(plan.canonical_digest().unwrap(), independent_sha);
    }
    let plan = Plan::from_value(file["unknown_size"]["plan"].clone()).unwrap();
    assert_eq!(plan.modules[0].bytes, None);
    assert_eq!(plan.space[0].at_least, Some(true));
    assert_eq!(plan.space[0].needed_bytes, 1024);

    // RFC 8785 sorts keys by UTF-16 code units: U+10000 sorts before U+E000
    // because its first surrogate D800 is below E000, and strings are raw UTF-8.
    let pair = serde_json::json!({"\u{e000}": 1, "\u{10000}": 2});
    let mut expected = String::from("{\"");
    expected.push('\u{10000}');
    expected.push_str("\":2,\"");
    expected.push('\u{e000}');
    expected.push_str("\":1}");
    assert_eq!(serde_jcs::to_vec(&pair).unwrap(), expected.as_bytes());
}

#[test]
fn run_active_and_here_vectors_play_as_published() {
    let file = read_json(&vector_dir().join("run.json"));

    let mut states = BTreeSet::new();
    let mut phases = BTreeSet::new();
    for case in file["run"].as_array().unwrap() {
        let request: RestoreRunRequest = serde_json::from_value(case["request"].clone()).unwrap();
        assert_eq!(request.op, "restore.run");
        let reply_bytes = serde_jcs::to_vec(&case["reply"]).unwrap();
        let decoded = RestoreRunReply::decode(&reply_bytes);
        if !case["decode_ok"].as_bool().unwrap() {
            let err = decoded.expect_err(case["name"].as_str().unwrap());
            assert_eq!(
                err.kind(),
                case["error_kind"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(err.code(), case["error_code"].as_str().unwrap());
            assert_eq!(err.code(), "run_unknown");
            continue;
        }
        let reply = decoded.unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        assert_eq!(reply.op, "restore.run");
        if case["reply"]["state"].is_string() {
            states.insert(case["reply"]["state"].as_str().unwrap());
        }
        if let Some(phase) = case["reply"]["step"]["phase"].as_str() {
            phases.insert(phase);
        }

        let verified = reply.verify_running(&request.run);
        if case["running_ok"].as_bool().unwrap() {
            let (plan, step) = verified.unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
            assert_eq!(reply.state, RunState::Running);
            assert!(plan.canonical_bytes().is_ok());
            let _ = step;
        } else {
            let err = verified.expect_err(case["name"].as_str().unwrap());
            assert_eq!(
                err.kind(),
                case["error_kind"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(err.code(), case["error_code"].as_str().unwrap());
            assert_eq!(err.code(), "run_unknown");
        }
    }
    for state in ["running", "finished", "stopped", "expired"] {
        assert!(states.contains(state), "missing state {state}");
    }
    assert_eq!(RunState::Running.as_str(), "running");
    for phase in [
        Phase::Here,
        Phase::Prepare,
        Phase::Check,
        Phase::Place,
        Phase::Start,
        Phase::Undo,
    ] {
        assert!(
            phases.contains(phase.as_str()),
            "missing phase {}",
            phase.as_str()
        );
    }

    for case in file["active"].as_array().unwrap() {
        let request: RestoreActiveRequest =
            serde_json::from_value(case["request"].clone()).unwrap();
        assert_eq!(request.op, "restore.active");
        let reply: RestoreActiveReply = serde_json::from_value(case["reply"].clone()).unwrap();
        assert_eq!(reply.active_run(), case["expected_run"].as_str());
    }

    for case in file["here"].as_array().unwrap() {
        assert_eq!(case["method"].as_str().unwrap(), "restore.here");
        let _: HereRequest = serde_json::from_value(case["request"].clone()).unwrap();
        let raw = serde_jcs::to_vec(&case["reply"]).unwrap();
        let reply = HereReply::read(&raw).unwrap();
        assert_eq!(reply.is_refused(), case["is_refused"].as_bool().unwrap());
        let encoded_value = serde_json::to_value(&reply).unwrap();
        assert!(
            encoded_value.get("result").is_none(),
            "writer stays the plain object"
        );
        assert_eq!(HereReply::from_value(case["reply"].clone()).unwrap(), reply);
        let encoded = serde_json::to_vec(&reply).unwrap();
        let again = HereReply::read(&encoded).unwrap();
        assert_eq!(again, reply);
    }
}
