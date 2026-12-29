//! Deterministic builder for `test-vectors/restore-v1/` (root-level vectors).
//! Used by `tests/vectors.rs` both to write files (with `RESTORE_WRITE_VECTORS=1`)
//! and to byte-compare committed files against freshly generated ones.

use std::collections::{BTreeMap, BTreeSet};

use cortexkit_restore::answer::{read_lines, Answer, AnswerResult, CountRow, HereNow, Progress};
use cortexkit_restore::call::Call;
use cortexkit_restore::folder::{Handoff, FORMAT, MAX_DOCUMENT_BYTES, MAX_ENTRIES};
use cortexkit_restore::manifest::RestoreMember;
use cortexkit_restore::plan::{Plan, MAX_PLAN_BYTES};
use cortexkit_restore::run::{RestoreRunRequest, METHOD_RESTORE_HERE, OP_RESTORE_ACTIVE};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Canonical JSON (RFC 8785, sorted keys regardless of serde_json features) + LF.
pub fn json_file_bytes(value: &Value) -> Vec<u8> {
    let mut bytes = serde_jcs::to_vec(value).expect("canonical vector JSON");
    bytes.push(b'\n');
    bytes
}

/// Deterministic bytes of a folder-document case's `restore.json` file.
pub fn folder_case_bytes(case: &Value) -> Vec<u8> {
    if let Some(raw) = case["raw"].as_str() {
        return raw.as_bytes().to_vec();
    }
    let mut doc = case["document"].clone();
    if let Some(target) = case["padding_bytes"].as_u64() {
        let base_len = serde_json::to_vec(&doc).unwrap().len();
        let target = target as usize;
        assert!(
            target >= base_len,
            "padding target {target} below base {base_len}"
        );
        doc["pad"] = Value::String("x".repeat(target - base_len));
        let actual_len = serde_json::to_vec(&doc).unwrap().len();
        assert_eq!(actual_len, target);
    }
    serde_json::to_vec(&doc).unwrap()
}

pub fn expected_entry_folders(case: &Value) -> Vec<String> {
    case["entry_folders"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub fn answer_stdout_for_invalid_case(case: &Value) -> Vec<u8> {
    if let Some(text) = case["stdout"].as_str() {
        return text.as_bytes().to_vec();
    }
    let prefix = case["repeat_prefix"].as_str().unwrap();
    let count = case["repeat_count"].as_u64().unwrap() as usize;
    let ch = case["repeat_char"].as_str().unwrap();
    let suffix = case["repeat_suffix"].as_str().unwrap();
    format!("{prefix}{}{suffix}", ch.repeat(count)).into_bytes()
}

pub fn string_array(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).to_owned()).collect()
}

pub const EXPECTED_MANIFEST_KINDS: &[&str] = &[
    "aside_without_entries_replace",
    "invalid_aside_path",
    "invalid_entry_rule",
    "invalid_keep_settings_pointer",
    "invalid_secret_prefix",
    "missing_how",
    "not_an_object",
    "self_in_after",
    "too_many_after",
    "too_many_aside",
    "too_many_entries",
    "too_many_keep_settings",
    "too_many_secrets",
    "unknown_how",
    "unknown_how_joined",
    "unknown_replaces",
    "wrong_type",
];

pub const EXPECTED_FOLDER_DOC_KINDS: &[&str] = &[
    "document_too_large",
    "duplicate_entry_id",
    "duplicate_entry_path",
    "invalid_digest",
    "invalid_entry_path",
    "invalid_run",
    "malformed_document",
    "missing_entries",
    "missing_module",
    "other_module",
    "too_many_entries",
    "wrong_format",
];

fn to_btree(values: impl IntoIterator<Item = &'static str>) -> BTreeSet<&'static str> {
    values.into_iter().collect()
}

fn manifest_vectors() -> Value {
    let mut good = Vec::new();
    let good_cases: Vec<(&str, Value, &str)> = vec![
        ("minimal defaults", json!({"how": "command"}), "example"),
        (
            "full with how_joined aside keep_settings and unknown member",
            json!({
                "how": "command",
                "how_joined": "running",
                "after": ["example-dep"],
                "replaces": "entries",
                "aside": ["cache.tmp", "state/old"],
                "copies": true,
                "entries": {"example/local-history": "this_computer"},
                "secrets": ["example-service."],
                "keep_settings": ["/port", "/paths/keep~1key"],
                "vendor_note": {"ignored": true}
            }),
            "example",
        ),
        (
            "how nothing with how_joined copy",
            json!({"how": "nothing", "how_joined": "copy"}),
            "example",
        ),
    ];
    for (name, input, module) in good_cases {
        let parsed = RestoreMember::from_value(&input, module).unwrap();
        good.push(json!({
            "name": name,
            "module": module,
            "input": input,
            "expected": parsed.to_value().unwrap(),
        }));
    }

    let mut refusals = Vec::new();
    let mut push = |name: &str, input: Value, module: &str| {
        let err = RestoreMember::from_value(&input, module).unwrap_err();
        refusals.push(json!({
            "name": name,
            "module": module,
            "input": input,
            "error": err.kind(),
        }));
    };

    push("not an object", json!(["command"]), "example");
    push("missing how", json!({"copies": true}), "example");
    push("unknown how", json!({"how": "sync"}), "example");
    push(
        "unknown how_joined",
        json!({"how": "copy", "how_joined": "sync"}),
        "example",
    );
    push(
        "unknown replaces",
        json!({"how": "copy", "replaces": "drive"}),
        "example",
    );
    push(
        "copies wrong type",
        json!({"how": "copy", "copies": "yes"}),
        "example",
    );
    push(
        "after null wrong type",
        json!({"how": "copy", "after": null}),
        "example",
    );
    push(
        "after over 32",
        json!({"how": "copy", "after": (0..33).map(|i| format!("m{i}")).collect::<Vec<_>>() }),
        "example",
    );
    let big_entries: Map<String, Value> = (0..257)
        .map(|i| (format!("e{i}"), Value::String("this_computer".into())))
        .collect();
    push(
        "entries over 256",
        json!({"how": "copy", "entries": big_entries}),
        "example",
    );
    push(
        "secrets over 16",
        json!({"how": "copy", "secrets": (0..17).map(|i| format!("s{i}.")).collect::<Vec<_>>() }),
        "example",
    );
    push(
        "aside over 16",
        json!({"how": "copy", "replaces": "entries", "aside": (0..17).map(|i| format!("a{i}")).collect::<Vec<_>>() }),
        "example",
    );
    push(
        "keep_settings over 64",
        json!({"how": "copy", "keep_settings": (0..65).map(|i| format!("/k{i}")).collect::<Vec<_>>() }),
        "example",
    );
    push(
        "short prefix",
        json!({"how": "copy", "secrets": ["x"]}),
        "example",
    );
    push(
        "prefix without ending dot or dash",
        json!({"how": "copy", "secrets": ["ab"]}),
        "example",
    );
    push(
        "self in after",
        json!({"how": "command", "after": ["example"]}),
        "example",
    );
    push(
        "aside parent escape",
        json!({"how": "copy", "replaces": "entries", "aside": ["../outside"]}),
        "example",
    );
    push(
        "aside outside replaces entries",
        json!({"how": "copy", "replaces": "folder", "aside": ["cache.tmp"]}),
        "example",
    );
    push(
        "bad json pointer escape",
        json!({"how": "copy", "keep_settings": ["/a~9"]}),
        "example",
    );
    push(
        "entries value not this_computer",
        json!({"how": "copy", "entries": {"example/x": "everywhere"}}),
        "example",
    );

    let kinds: BTreeSet<&str> = refusals
        .iter()
        .map(|r| r["error"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, to_btree(EXPECTED_MANIFEST_KINDS.iter().copied()));

    json!({"good": good, "refusals": refusals})
}

fn base_folder_doc() -> Value {
    json!({
        "format": FORMAT,
        "module": "example",
        "run": "01JTESTACCT00000000000000N",
        "restore_run": "rr_5f0c",
        "undo": "/private/path/undo/example",
        "computer": {"name": "Study", "machine_id": "01JTESTACCT00000000000000M"},
        "made_at_ms": 1798286400000_u64,
        "this_computer": false,
        "entries": [
            {"id": "example/store", "path": "example_store", "read_at_ms": 1798286390000_u64, "to": "store.db", "to_is": "file",
             "formats": {"store.db": 14, "sessions": 3}},
            {"id": "example/files", "path": "example_files", "read_at_ms": 1798200000000_u64, "to": "files", "to_is": "folder"}
        ]
    })
}

fn folder_vectors() -> Value {
    let mut good = Vec::new();
    good.push(json!({
        "name": "full document with formats to and timestamps",
        "module": "example",
        "document": base_folder_doc(),
        "entry_folders": ["example_store", "example_files"],
    }));
    good.push(json!({
        "name": "minimal without optional members and with old format member passed over",
        "module": "example",
        "document": {
            "format": FORMAT,
            "module": "example",
            "this_computer": true,
            "unknown_member": {"kept": true},
            "entries": [
                {"id": "example/store", "path": "custom_store", "format": 14},
                {"id": "example/files", "path": "nested/files_dir"}
            ]
        },
        "entry_folders": ["custom_store", "nested/files_dir"],
    }));

    let mut refusals = Vec::new();
    let mut push_doc = |name: &str, doc: Value, extra: &Map<String, Value>| {
        let mut case = Map::new();
        case.insert("name".into(), json!(name));
        case.insert("module".into(), json!("example"));
        case.insert("document".into(), doc);
        for (k, v) in extra {
            case.insert(k.clone(), v.clone());
        }
        let case = Value::Object(case);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("restore.json"), folder_case_bytes(&case)).unwrap();
        let err = Handoff::open(dir.path(), "example").unwrap_err();
        let mut full = case.as_object().unwrap().clone();
        full.insert("error".into(), json!(err.kind()));
        full.insert("code".into(), json!(err.code()));
        refusals.push(Value::Object(full));
    };
    let none = Map::new();

    let mut doc = base_folder_doc();
    doc["format"] = json!("engram-restore/v2");
    push_doc("another format", doc, &none);

    let mut doc = base_folder_doc();
    doc.as_object_mut().unwrap().remove("format");
    push_doc("missing format", doc, &none);

    let mut doc = base_folder_doc();
    doc["module"] = json!("different-module");
    push_doc("another module", doc, &none);

    let mut doc = base_folder_doc();
    doc.as_object_mut().unwrap().remove("module");
    push_doc("missing module", doc, &none);

    let mut doc = base_folder_doc();
    doc.as_object_mut().unwrap().remove("entries");
    push_doc("no entries member", doc, &none);

    let mut doc = base_folder_doc();
    doc["entries"] = json!("not-a-list");
    push_doc("entries not an array", doc, &none);

    let mut doc = base_folder_doc();
    doc["entries"] = json!([
        {"id": "example/same", "path": "one"},
        {"id": "example/same", "path": "two"}
    ]);
    push_doc("entry id twice", doc, &none);

    let mut doc = base_folder_doc();
    doc["entries"] = json!([
        {"id": "example/one", "path": "shared"},
        {"id": "example/two", "path": "shared"}
    ]);
    push_doc("entry path twice", doc, &none);

    for (label, paths) in [
        ("paths differ only in ASCII case", ["Data", "data"]),
        (
            "path inside earlier entry path ignoring ASCII case",
            ["Parent", "parent/child"],
        ),
        ("path inside earlier entry path", ["a", "a/b"]),
        ("path inside later entry path", ["a/b", "a"]),
    ] {
        let mut doc = base_folder_doc();
        doc["entries"] = json!([
            {"id": "example/one", "path": paths[0]},
            {"id": "example/two", "path": paths[1]}
        ]);
        push_doc(label, doc, &none);
    }

    for (label, path) in [
        ("absolute posix path", "/outside"),
        ("absolute windows path", "C:/outside"),
        ("empty path", ""),
        ("dot path", "."),
        ("dotdot path", ".."),
        ("dot in part", "a/./b"),
        ("dotdot in part", "a/../b"),
        ("backslash in path", "a\\b"),
        ("drive relative in part", "C:stream"),
        ("stream name in part", "dir/file.db:stream"),
        ("empty part double slash", "a//b"),
        ("part ends in a dot", "a./b"),
        ("part ends in a space", "a /b"),
        ("control character in a part", "a\tb"),
        ("Windows reserved device CON", "a/CON"),
        ("Windows reserved device PRN", "a/PrN.db"),
        ("Windows reserved device AUX", "a/aux.txt"),
        ("Windows reserved device NUL", "a/nul"),
        ("Windows reserved serial device", "a/com9.db"),
        ("Windows reserved printer device", "a/LPT1.txt"),
    ] {
        let mut doc = base_folder_doc();
        doc["entries"] = json!([{"id": "example/x", "path": path}]);
        push_doc(label, doc, &none);
    }

    let mut doc = base_folder_doc();
    doc["entries"][0]["to"] = json!("a../b");
    push_doc("unclean destination path", doc, &none);

    // Document over 1 MiB without committing a >1 MB file: exact target size is recorded.
    let mut doc = base_folder_doc();
    doc["pad"] = json!("");
    let mut size_extra = Map::new();
    size_extra.insert("padding_bytes".into(), json!(MAX_DOCUMENT_BYTES + 1));
    push_doc("document over 1 MiB", doc, &size_extra);

    let mut doc = base_folder_doc();
    doc["entries"] = Value::Array(
        (0..=MAX_ENTRIES)
            .map(|i| json!({"id": format!("example/e{i}"), "path": format!("d{i}")}))
            .collect(),
    );
    push_doc("more than 4096 entries", doc, &none);

    let mut doc = base_folder_doc();
    doc["run"] = json!("bad run id with spaces");
    push_doc("run out of character bounds", doc, &none);

    let mut doc = base_folder_doc();
    doc["entries"][0]["digest"] = json!("not-hex");
    push_doc("digest malformed shape", doc, &none);

    refusals.push(json!({
        "name": "not JSON syntax",
        "module": "example",
        "raw": "{\"format\": \"engram-restore/v1\",",
        "error": "malformed_document",
        "code": "folder_unreadable"
    }));

    let kinds: BTreeSet<&str> = refusals
        .iter()
        .map(|r| r["error"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, to_btree(EXPECTED_FOLDER_DOC_KINDS.iter().copied()));

    json!({"good": good, "refusals": refusals})
}

fn answer_line_bytes(answer: &Answer) -> Vec<u8> {
    let mut bytes = Vec::new();
    let code = answer.write_to(&mut bytes).unwrap();
    assert_eq!(code, answer.exit_code());
    bytes
}

fn answers_vectors() -> Value {
    let mut valid = Vec::new();
    let mut add_valid = |name: &str, args: &[&str], exit_code: i32, stdout: Vec<u8>| {
        let arg_strings = string_array(args);
        let call = Call::parse(arg_strings.clone()).unwrap();
        let parsed = read_lines(&stdout[..], &call, exit_code).unwrap();
        valid.push(json!({
            "name": name,
            "args": arg_strings,
            "exit_code": exit_code,
            "stdout": String::from_utf8(stdout).unwrap(),
            "expected_progress": serde_json::to_value(&parsed.progress).unwrap(),
            "expected_answer": serde_json::to_value(&parsed.answer).unwrap(),
        }));
    };

    let mut would = Answer::new(AnswerResult::WouldPlace, "Two chats would come back.");
    would.comes_back = vec![CountRow::new("chats", 2)];
    would.here_now = vec![HereNow::counted("chats", 0)];
    would.needs_bytes = Some(4096);
    add_valid(
        "would_place with --check",
        &["/b", "--check", "--json"],
        0,
        answer_line_bytes(&would),
    );

    let task = cortexkit_causes::Cause::new("switch_on", "settings")
        .with_value("count", cortexkit_causes::Value::count(3));
    let mut placed = Answer::new(AnswerResult::Placed, "Two chats came back.")
        .with_todo(task)
        .unwrap();
    placed.comes_back = vec![CountRow::new("chats", 2)];
    placed.here_now = vec![HereNow::named(
        cortexkit_restore::What::FONSOS,
        Some(1),
        vec!["item_1".into()],
        Some(vec!["Juniper".into()]),
    )
    .unwrap()];
    placed.needs_bytes = Some(0);
    placed.undo = Some("/private/path/undo/example".into());
    let mut out = Vec::new();
    {
        let clock = || 0_u64;
        let mut progress = Progress::with_clock(&mut out, "chats", clock);
        progress.worked(1, 2_u64).unwrap();
        progress.write_answer(&placed).unwrap();
    }
    add_valid(
        "progress then placed with here_now ids and names and todo",
        &["/b", "--json"],
        0,
        out,
    );

    let undone = Answer::new(AnswerResult::Undone, "What was replaced is back.");
    add_valid(
        "undone with --undo",
        &["--undo", "/u", "--json"],
        0,
        answer_line_bytes(&undone),
    );
    let later = Answer::new(
        AnswerResult::Undone,
        "It is undone when the module starts next.",
    )
    .with_pending_start();
    add_valid(
        "undone with --undo, finished at the module's next start",
        &["--undo", "/u", "--json"],
        0,
        answer_line_bytes(&later),
    );

    let mut nothing = Answer::new(AnswerResult::Nothing, "Nothing would be deleted.");
    nothing.here_now =
        vec![HereNow::named("items", Some(0), Vec::new(), Some(Vec::new())).unwrap()];
    add_valid(
        "nothing for --here with here_now rows",
        &["--here", "--json"],
        0,
        answer_line_bytes(&nothing),
    );
    add_valid(
        "nothing for a normal take over",
        &["/b", "--json"],
        0,
        answer_line_bytes(&Answer::new(AnswerResult::Nothing, "Already in place.")),
    );

    let mut summary = Answer::new(AnswerResult::Nothing, "Existing data stays here.");
    summary.here_now = [
        "workspaces",
        "packages",
        "answers",
        "removals",
        "future_noun",
    ]
    .iter()
    .enumerate()
    .map(|(i, what)| HereNow::counted(*what, i as u64 + 1))
    .collect();
    add_valid(
        "here counts with known and newer nouns",
        &["--here", "--json"],
        0,
        answer_line_bytes(&summary),
    );

    let here_refused = Answer::refused("undelivered", "A usage record has not arrived yet.");
    add_valid(
        "refused undelivered for --here",
        &["--here", "--json"],
        1,
        answer_line_bytes(&here_refused),
    );

    let mut large = Answer::refused("plan_changed", "What would be deleted changed.");
    large.here_now = vec![large_deletion_row()];
    add_valid(
        "refused plan_changed with the first 200 of 201 ids",
        &["/b", "--run", "rr_example", "--json"],
        1,
        answer_line_bytes(&large),
    );

    for code in cortexkit_restore::answer::codes::SHARED_REFUSAL_CODES
        .iter()
        .copied()
    {
        let refusal = Answer::refused(code, "The restore was refused for a shared reason.");
        add_valid(
            &format!("refused shared code {code}"),
            &["/b", "--json"],
            1,
            answer_line_bytes(&refusal),
        );
    }
    add_valid(
        "refused no_room with both sizes",
        &["/b", "--json"],
        1,
        answer_line_bytes(&Answer::no_room("Not enough room.", Some(23), Some(3))),
    );
    let module_code = Answer::refused("example_local_rule", "A module-specific rule refused.");
    add_valid(
        "refused with a module's own code",
        &["/b", "--json"],
        1,
        answer_line_bytes(&module_code),
    );

    let raw_rows = concat!(
        r#"{"result":"refused","code":"would_delete","sentence":"Would delete items.","comes_back":[{"what":"chats","count":2},{"what":"unknown_count","count":"many"}],"here_now":[{"what":"items","count":1,"ids":["i1"]},{"what":"broken_store","count":null}]}"#,
        "\n"
    )
    .as_bytes()
    .to_vec();
    add_valid(
        "rows with unreadable counts left out",
        &["/b", "--json"],
        1,
        raw_rows,
    );

    let unreadable_row = concat!(
        r#"{"result":"refused","code":"here_unreadable","sentence":"A store here cannot be read.","here_now":[{"what":"unreadable"},{"what":"other_store","count":"n/a"}]}"#,
        "\n"
    );
    add_valid(
        "unreadable store row without count kept while unreadable count rows left out",
        &["--here", "--json"],
        1,
        unreadable_row.as_bytes().to_vec(),
    );

    let mut invalid = Vec::new();
    let mut add_invalid =
        |name: &str, args: &[&str], exit_code: i32, stdout: Value, extra: Value| {
            let mut case = json!({
                "name": name,
                "args": string_array(args),
                "exit_code": exit_code,
                "stdout": stdout,
            });
            if let Some(obj) = extra.as_object() {
                for (k, v) in obj {
                    case[k] = v.clone();
                }
            }
            let bytes = answer_stdout_for_invalid_case(&case);
            let call = Call::parse(string_array(args)).unwrap();
            let err = read_lines(&bytes[..], &call, exit_code).unwrap_err();
            case["error"] = json!(err.kind());
            invalid.push(case);
        };

    let ok_line = String::from_utf8(answer_line_bytes(&Answer::new(
        AnswerResult::Nothing,
        "Done.",
    )))
    .unwrap();
    let progress_line = "{\"progress\":{\"done\":1,\"what\":\"chats\"}}\n";
    add_invalid(
        "placed answer with a todo that names a different owner",
        &["/b", "--json"],
        0,
        json!("{\"result\":\"placed\",\"code\":\"placed\",\"sentence\":\"Data came back.\",\"todo\":[{\"code\":\"switch_on\",\"group\":\"settings\",\"module\":\"example\"}]}\n"),
        json!({}),
    );
    add_invalid(
        "progress after answer",
        &["/b", "--json"],
        0,
        json!(format!("{ok_line}{progress_line}")),
        json!({}),
    );
    add_invalid(
        "second answer after answer",
        &["/b", "--json"],
        0,
        json!(format!("{ok_line}{ok_line}")),
        json!({}),
    );
    add_invalid(
        "result placed does not fit --check",
        &["/b", "--check", "--json"],
        0,
        json!(String::from_utf8(answer_line_bytes(&Answer::new(
            AnswerResult::Placed,
            "Placed."
        )))
        .unwrap()),
        json!({}),
    );
    add_invalid(
        "result placed does not fit --here",
        &["--here", "--json"],
        0,
        json!(String::from_utf8(answer_line_bytes(&Answer::new(
            AnswerResult::Placed,
            "Placed."
        )))
        .unwrap()),
        json!({}),
    );
    add_invalid(
        "result undone does not fit undo-less call",
        &["/b", "--json"],
        0,
        json!(String::from_utf8(answer_line_bytes(&Answer::new(
            AnswerResult::Undone,
            "Undone."
        )))
        .unwrap()),
        json!({}),
    );
    add_invalid(
        "good result with exit code 1",
        &["/b", "--json"],
        1,
        json!(String::from_utf8(answer_line_bytes(&Answer::new(
            AnswerResult::Placed,
            "Placed."
        )))
        .unwrap()),
        json!({}),
    );
    add_invalid(
        "refused result with exit code 0",
        &["/b", "--json"],
        0,
        json!(
            String::from_utf8(answer_line_bytes(&Answer::refused("in_use", "Running."))).unwrap()
        ),
        json!({}),
    );
    add_invalid("exit code 3", &["/b", "--json"], 3, json!(""), json!({}));
    add_invalid(
        "exit code 2 has no answer",
        &["/b", "--json"],
        2,
        json!(ok_line.clone()),
        json!({}),
    );
    add_invalid(
        "missing answer",
        &["/b", "--json"],
        0,
        json!(progress_line),
        json!({}),
    );
    add_invalid(
        "line is not JSON",
        &["/b", "--json"],
        0,
        json!("hello\n"),
        json!({}),
    );
    add_invalid(
        "good result with wrong code",
        &["/b", "--json"],
        0,
        json!("{\"result\":\"placed\",\"code\":\"other\",\"sentence\":\"x\"}\n"),
        json!({}),
    );
    add_invalid(
        "line over 64 KiB",
        &["/b", "--json"],
        0,
        Value::Null,
        json!({
            "repeat_prefix": "{\"pad\":\"",
            "repeat_count": 65600,
            "repeat_char": "a",
            "repeat_suffix": "\"}\n"
        }),
    );

    json!({"valid": valid, "invalid": invalid})
}

fn progress_vectors() -> Value {
    type StepSpec = (u64, u64, Option<u64>);
    let cases_spec: Vec<(&str, Vec<StepSpec>, Vec<bool>)> = vec![
        (
            "first movement writes then throttled until ten seconds",
            vec![
                (0, 0, Some(10)),
                (0, 1, Some(10)),
                (2_000, 2, Some(10)),
                (9_999, 3, Some(10)),
                (10_000, 3, Some(10)),
                (50_000, 3, Some(10)),
                (60_000, 4, Some(10)),
            ],
            vec![false, true, false, false, true, false, true],
        ),
        (
            "unchanged counter never writes even after minutes",
            vec![
                (1_000, 1, None),
                (600_000, 1, None),
                (600_001, 2, None),
                (600_002, 3, None),
            ],
            vec![true, false, true, false],
        ),
        (
            "total omitted when missing",
            vec![(0, 5, None), (10_000, 6, Some(8)), (20_000, 7, None)],
            vec![true, true, true],
        ),
    ];
    let mut cases = Vec::new();
    for (name, steps, expected_emitted) in cases_spec {
        let clock_now = std::rc::Rc::new(std::cell::Cell::new(0_u64));
        let mut out = Vec::new();
        let mut emitted = Vec::new();
        {
            let c = clock_now.clone();
            let mut progress = Progress::with_clock(
                &mut out,
                cortexkit_restore::What::QUICK_SESSIONS,
                move || c.get(),
            );
            for (at_ms, done, total) in &steps {
                clock_now.set(*at_ms);
                emitted.push(progress.worked(*done, *total).unwrap());
            }
        }
        assert_eq!(emitted, expected_emitted, "{name}");
        let step_values: Vec<Value> = steps
            .iter()
            .map(|(at, done, total)| json!({"at_ms": at, "done": done, "total": total}))
            .collect();
        cases.push(json!({
            "name": name,
            "what": "quick_sessions",
            "steps": step_values,
            "expected_emitted": expected_emitted,
            "expected_stdout": String::from_utf8(out).unwrap(),
        }));
    }
    json!({"cases": cases})
}

fn large_deletion_row() -> HereNow {
    let ids = (0..201).rev().map(|i| format!("item-{i:03}")).collect();
    HereNow::from_all("items", ids, None).unwrap()
}

fn plan_vectors() -> Value {
    let plan = json!({
        "schema": "cortexkit.restore-plan/v1",
        "this_computer": false,
        "lost": {"name": "Study", "machine_id": "01JTESTACCT00000000000000M", "account_device": "d".repeat(64)},
        "here": {"machine_id": "01JTESTACCT00000000000000H"},
        "joined": false,
        "backup": {
            "account_id": "acct_example",
            "device": "dev_example_lost",
            "manifest_id": "manifest_example",
            "commit_hash": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "made_at_ms": 1798286400000_u64
        },
        "modules": [
            {
                "module": "example",
                "version": "0.2.0",
                "how": "command",
                "after": ["example-dep"],
                "replaces": "folder",
                "bytes": 5242880,
                "entries": ["example/store"],
                "comes_back": [{"what": "chats", "count": 2}],
                "lost_here": [{"what": "items", "ids": ["item_1"], "names": ["Juniper"]}, {"what": "unreadable"}]
            },
            {
                "module": "example-dep",
                "version": "0.1.3",
                "how": "running",
                "after": [],
                "replaces": "folder",
                "bytes": 1024,
                "entries": [],
                "comes_back": [],
                "lost_here": [cortexkit_restore::plan::LostHere::try_from(large_deletion_row()).unwrap()]
            }
        ],
        "secrets": {"example": ["example-service."]},
        "settings": {
            "plan_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
            "changes": 14,
            "left_out": [{"module": "example", "key": "folder", "why": "path"}]
        },
        "left_out": [
            {"module": "example-absent", "code": "not_installed"},
            {"module": "example-later", "code": "reason_added_later"}
        ],
        "space": [{"disk": "/", "needed_bytes": 10485760, "free_bytes": 209715200}]
    });
    let canonical = serde_jcs::to_vec(&plan).unwrap();
    assert!(canonical.len() < MAX_PLAN_BYTES);
    let digest = sha256_hex(&canonical);
    let parsed = Plan::from_value(plan.clone()).unwrap();
    assert_eq!(parsed.canonical_digest().unwrap(), digest);
    let mut unknown = parsed;
    unknown.modules[0].bytes = None;
    unknown.space[0].at_least = Some(true);
    unknown.space[0].needed_bytes = 1024;
    json!({
        "plan": plan,
        "plan_sha256": digest,
        "unknown_size": {
            "plan": serde_json::to_value(&unknown).unwrap(),
            "plan_sha256": unknown.canonical_digest().unwrap(),
        },
    })
}

fn run_vectors() -> Value {
    let plan_bundle = plan_vectors();
    let plan_json = plan_bundle["plan"].clone();
    let plan_sha256 = plan_bundle["plan_sha256"].clone();
    let doc_sha = "e".repeat(64);

    let request = serde_json::to_value(RestoreRunRequest::new("rr_5f0c")).unwrap();
    let mut run_cases = Vec::new();
    let mut add_run = |name: &str,
                       reply: Value,
                       decode_ok: bool,
                       running_ok: bool,
                       expected_kind: Option<&str>| {
        run_cases.push(json!({
            "name": name,
            "request": request,
            "reply": reply,
            "decode_ok": decode_ok,
            "running_ok": running_ok,
            "error_kind": expected_kind,
            "error_code": if decode_ok && running_ok { Value::Null } else { json!("run_unknown") },
        }));
    };

    let full_running = json!({
        "op": "restore.run",
        "run": "rr_5f0c",
        "state": "running",
        "confirmed_at_ms": 1798290000000_u64,
        "plan_sha256": plan_sha256,
        "plan": plan_json,
        "step": {
            "module": "example",
            "phase": "check",
            "folder": "/private/restore/example",
            "undo": "/private/undo/example",
            "document_sha256": doc_sha,
            "storage": {"data_home": "/module/data", "slot": 0}
        }
    });
    add_run(
        "running with check step and storage",
        full_running.clone(),
        true,
        true,
        None,
    );

    for phase in ["here", "prepare", "place", "start", "undo"] {
        let mut with_phase = full_running.clone();
        with_phase["step"]["phase"] = json!(phase);
        add_run(
            &format!("running with {phase} phase"),
            with_phase,
            true,
            true,
            None,
        );
    }

    for step_module in ["remove_lost", "settings"] {
        let mut non_data = full_running.clone();
        non_data["step"] = json!({
            "module": step_module,
            "phase": "place",
            "storage": {"note": "opaque"}
        });
        add_run(
            &format!("running with {step_module} step without folders"),
            non_data,
            true,
            true,
            None,
        );
    }

    let mut between = full_running.clone();
    between.as_object_mut().unwrap().remove("step");
    add_run(
        "running between two steps has no step",
        between,
        true,
        true,
        None,
    );

    for state in ["finished", "stopped", "expired"] {
        let other = json!({
            "op": "restore.run",
            "run": "rr_5f0c",
            "state": state,
            "confirmed_at_ms": 1798290000000_u64
        });
        add_run(
            &format!("{state} does not allow action"),
            other,
            true,
            false,
            Some("not_running"),
        );
    }

    let mut wrong_run = full_running.clone();
    wrong_run["run"] = json!("rr_another");
    add_run(
        "answer names another run",
        wrong_run,
        true,
        false,
        Some("run_mismatch"),
    );

    let mut tampered = full_running.clone();
    tampered["plan"]["modules"][0]["version"] = json!("9.9.9");
    add_run(
        "plan changed since plan_sha256",
        tampered,
        true,
        false,
        Some("plan_digest_mismatch"),
    );

    add_run(
        "service does not know restore.run",
        json!({"error": "unknown_op"}),
        false,
        false,
        Some("undecodable"),
    );
    add_run(
        "module not in plan",
        json!({"error": "not_in_plan"}),
        false,
        false,
        Some("undecodable"),
    );

    let active = json!([
        {
            "name": "no run active",
            "request": {"op": OP_RESTORE_ACTIVE},
            "reply": {"op": OP_RESTORE_ACTIVE},
            "expected_run": null
        },
        {
            "name": "a run is under way",
            "request": {"op": OP_RESTORE_ACTIVE},
            "reply": {"op": OP_RESTORE_ACTIVE, "run": "rr_5f0c"},
            "expected_run": "rr_5f0c"
        }
    ]);

    let mut here = json!([
        {
            "name": "rows asked before the yes",
            "method": METHOD_RESTORE_HERE,
            "request": {},
            "reply": {
                "here_now": [
                    {"what": "items", "count": 1, "ids": ["item_1"], "names": ["Juniper"]}
                ]
            },
            "is_refused": false
        },
        {
            "name": "module refuses with a shared code so there is no plan",
            "method": METHOD_RESTORE_HERE,
            "request": {},
            "reply": {
                "here_now": [],
                "refused": {"code": "here_unreadable", "values": {}}
            },
            "is_refused": true
        },
        {
            "name": "module refuses with its own code and values",
            "method": METHOD_RESTORE_HERE,
            "request": {},
            "reply": {
                "here_now": [],
                "refused": {"code": "undelivered", "values": {"count": 2}}
            },
            "is_refused": true
        }
    ]);

    // Both alternate wire forms for HereReply::read appear in vectors too.
    if let Some(here_array) = here.as_array() {
        let mut extended = here_array.clone();
        extended.push(json!({
            "name": "rows wrapped in result as a module's usual query reply",
            "method": METHOD_RESTORE_HERE,
            "request": {},
            "reply": {"result": {"here_now": [{"what": "items", "count": 1, "ids": ["item_7"], "names": ["Rowan"]}]}},
            "is_refused": false
        }));
        extended.push(json!({
            "name": "wrapped result with sibling members still read",
            "method": METHOD_RESTORE_HERE,
            "request": {},
            "reply": {
                "result": {"here_now": [], "refused": {"code": "undelivered", "values": {"count": 1}}},
                "request_id": "local-q-1"
            },
            "is_refused": true
        }));
        here = Value::Array(extended);
    }

    json!({"run": run_cases, "active": active, "here": here})
}

const README_TEXT: &str = r#"# `restore-v1` test vectors

Shared test vectors for bringing a computer's data back. All module ids,
computer names, ids and paths are made up. `SHA256SUMS` pins every other file in
this directory (including this README), listing them in byte-sorted name order
as `<sha256 hex>  <name>\n`.

Every `.json` file is RFC 8785 canonical JSON (sorted keys, minimal separators,
UTF-8 without BOM) followed by exactly one LF (`\n`), so bytes do not depend on
map-order features or checkout line endings.

Files:

- `manifest.json`: `good` cases (`input` restore member checked for `module`
  into `expected`) and `refusals` cases (`input` for `module` fails with the
  named `error`, the `ManifestError::kind()` identifier). Covers every manifest
  refusal kind (17 kinds), unknown values, limits and unknown members passed over.
- `folder-documents.json`: `good` and document-alone `refusals` of
  `restore.json` opened with `Handoff::open` for `module`. Each case supplies
  `document` (JSON) or `raw` (exact file text), plus optional `padding_bytes`
  (the exact total byte size `restore.json` must have; the harness writes its
  `pad` member to that exact length so a >1 MiB file is not committed) and
  `entry_folders` to create on disk. `refusals` carry `error`
  (`FolderError::kind()`) and shared `code` (`folder_unreadable` or
  `other_module`). Refusals needing a filesystem link or file contents (entry
  link, link in path, digest mismatch, file name rules) cannot be shown by a
  document alone and live in the crate's tests. Shared refusal codes for the
  handoff folder never include `update_required`, which the module itself
  decides from an entry's `formats` numbers.
- `answers.json`: `valid` cases (`args` after `restore` parsed by `Call::parse`,
  `exit_code`, exact `stdout` string, `expected_progress` and `expected_answer`
  after `read_lines`) covering every result and every shared refusal code, the
  `{"what": "unreadable"}` row without a count (a store here that cannot be
  read, kept rather than dropped), counted nouns including an unknown one, and
  a `todo` entry with its cause group and typed values. The `invalid` cases are
  refused by `read_lines` with `error` (`ReadError::kind()`). Count-only rows
  with unreadable counts are left out. An invalid case's `stdout` is built from `repeat_prefix`
  + `repeat_char` repeated `repeat_count` times + `repeat_suffix` when
  `repeat_prefix` is present.
- `progress.json`: `cases` with `what` and scripted clock `steps`
  (`at_ms`, `done`, `total` nullable). Each step calls `Progress::worked(done, total)`
  at clock time `at_ms`; `expected_emitted` says whether that call wrote a line
  and `expected_stdout` is the exact bytes written to the writer. Guards that
  progress is written only when the counter moved and at most every ten seconds.
- `plan.json`: a `plan` object and its `plan_sha256` (lowercase hex SHA-256 of
  `serde_jcs` / RFC 8785 canonical bytes of `plan`, which are under 256 KiB).
  The `unknown_size` case has a missing module size and a disk space lower
  bound. It has its own `plan` and `plan_sha256`.
- `run.json`: `run` cases for `restore.run` (`request`, `reply`, `decode_ok`,
  `running_ok` for `verify_running(request.run)`, `error_kind` when decode or
  verification fails, and `error_code` `run_unknown` on failures), `active`
  cases for `restore.active` (`expected_run` null or string) and `here` cases for
  the `restore.here {}` query (`request`, `reply` read by `HereReply::read` in
  either plain or `result`-wrapped form, `is_refused`).

Regenerate after a contract change on a machine that runs the workspace tests:

`RESTORE_WRITE_VECTORS=1 cargo test -p cortexkit-restore --test vectors --features test-vectors`

Without that variable the test compares committed bytes against freshly
generated bytes and plays every vector case against the crate.
"#;

pub fn build_files() -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    files.insert("README.md".to_owned(), README_TEXT.as_bytes().to_vec());
    files.insert(
        "manifest.json".to_owned(),
        json_file_bytes(&manifest_vectors()),
    );
    files.insert(
        "folder-documents.json".to_owned(),
        json_file_bytes(&folder_vectors()),
    );
    files.insert(
        "answers.json".to_owned(),
        json_file_bytes(&answers_vectors()),
    );
    files.insert(
        "progress.json".to_owned(),
        json_file_bytes(&progress_vectors()),
    );
    files.insert("plan.json".to_owned(), json_file_bytes(&plan_vectors()));
    files.insert("run.json".to_owned(), json_file_bytes(&run_vectors()));
    files
}

pub fn sha256sums_bytes(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut text = String::new();
    for (name, bytes) in files {
        assert_ne!(name, "SHA256SUMS");
        assert!(!name.contains('/'), "flat vector directory: {name}");
        text.push_str(&sha256_hex(bytes));
        text.push_str("  ");
        text.push_str(name);
        text.push('\n');
    }
    text.into_bytes()
}
