use std::sync::{Arc, Mutex};

use cortexkit_causes::{Cause, Causes, Group};
use cortexkit_restore::answer::{
    codes, read_lines, valid_code, Answer, AnswerError, AnswerResult, Clock, CountRow, HereNow,
    Progress, WaitsFor, MAX_LINE_BYTES,
};
use cortexkit_restore::call::Call;
use serde_json::json;

fn check_call() -> Call {
    Call::parse(["/b", "--check", "--json"]).unwrap()
}

fn take_call() -> Call {
    Call::parse(["/b", "--json"]).unwrap()
}

fn undo_call() -> Call {
    Call::parse(["--undo", "/u", "--json"]).unwrap()
}

fn here_call() -> Call {
    Call::parse(["--here", "--json"]).unwrap()
}

#[derive(Clone, Default)]
struct FakeClock {
    now: Arc<Mutex<u64>>,
}

impl FakeClock {
    fn set(&self, ms: u64) {
        *self.now.lock().unwrap() = ms;
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        *self.now.lock().unwrap()
    }
}

#[test]
fn answers_for_every_result_write_and_read_with_their_exit_code() {
    // would_place, only with --check
    let mut would = Answer::new(AnswerResult::WouldPlace, "Two chats would come back.");
    would.comes_back = vec![CountRow::new("chats", 2)];
    would.here_now = vec![HereNow::counted("chats", 0)];
    would.needs_bytes = Some(4096);
    let mut buf = Vec::new();
    let code = would.write_to(&mut buf).unwrap();
    assert_eq!(code, 0);
    assert_eq!(would.exit_code(), 0);
    let read = read_lines(&buf[..], &check_call(), 0).unwrap();
    assert_eq!(read.answer, would);
    assert!(read.progress.is_empty());

    // placed (contract example fields and extra members)
    let example_line = concat!(
        r#"{"result":"placed","code":"placed","sentence":"Two chats came back.","comes_back":[{"what":"chats","count":2}],"here_now":[{"what":"items","count":1,"ids":["item_1"],"names":["Juniper"]}],"needs_bytes":0,"undo":"/private/path/undo/example","todo":[{"code":"switch_on","group":"settings","values":{"count":3}}],"module_extra":{"kept":true}}"#,
        "\n"
    );
    let read = read_lines(example_line.as_bytes(), &take_call(), 0).unwrap();
    assert_eq!(read.answer.result, AnswerResult::Placed);
    assert_eq!(read.answer.code, "placed");
    assert_eq!(read.answer.exit_code(), 0);
    assert_eq!(
        read.answer.here_now[0].names.as_ref().unwrap(),
        &vec!["Juniper".to_owned()]
    );
    assert_eq!(read.answer.todo[0].code, "switch_on");
    assert_eq!(read.answer.extra["module_extra"], json!({"kept": true}));
    let mut rewritten = Vec::new();
    read.answer.write_to(&mut rewritten).unwrap();
    assert_eq!(
        String::from_utf8(rewritten).unwrap(),
        format!("{}\n", example_line.trim_end_matches('\n')),
        "round trip keeps every member and order"
    );

    // undone, only with --undo
    let undone = Answer::new(
        AnswerResult::Undone,
        "What was set aside is in place again.",
    );
    let mut buf = Vec::new();
    assert_eq!(undone.write_to(&mut buf).unwrap(), 0);
    assert_eq!(
        read_lines(&buf[..], &undo_call(), 0).unwrap().answer.result,
        AnswerResult::Undone
    );
    assert!(!undone.pending_start());

    // The same, finished at the module's next start. A reader keeps the member.
    let later = undone.with_pending_start();
    let mut buf = Vec::new();
    assert_eq!(later.write_to(&mut buf).unwrap(), 0);
    assert!(String::from_utf8_lossy(&buf).contains(r#""pending_start":true"#));
    let read = read_lines(&buf[..], &undo_call(), 0).unwrap().answer;
    assert_eq!(read, later);
    assert!(read.pending_start());

    // nothing (with --check, take over, --undo and --here)
    let nothing = Answer::new(AnswerResult::Nothing, "There is nothing to bring back.");
    let mut buf = Vec::new();
    assert_eq!(nothing.write_to(&mut buf).unwrap(), 0);
    for call in [check_call(), take_call(), undo_call(), here_call()] {
        assert_eq!(read_lines(&buf[..], &call, 0).unwrap().answer, nothing);
    }

    // --here answers nothing WITH here_now
    let mut here_nothing = Answer::new(AnswerResult::Nothing, "One item would be removed.");
    here_nothing.here_now = vec![HereNow::named(
        "items",
        Some(1),
        vec!["item_1".into()],
        Some(vec!["Juniper".into()]),
    )
    .unwrap()];
    let mut buf = Vec::new();
    here_nothing.write_to(&mut buf).unwrap();
    let got = read_lines(&buf[..], &here_call(), 0).unwrap().answer;
    assert_eq!(got.here_now, here_nothing.here_now);

    // refused with every shared code and with a module's own code
    assert!(codes::SHARED_REFUSAL_CODES.len() >= 11);
    for code in codes::SHARED_REFUSAL_CODES.iter().copied() {
        assert!(valid_code(code));
        let refusal = Answer::refused(code, "The restore cannot go ahead.");
        let mut buf = Vec::new();
        assert_eq!(refusal.write_to(&mut buf).unwrap(), 1);
        for call in [check_call(), take_call(), undo_call(), here_call()] {
            let got = read_lines(&buf[..], &call, 1).unwrap().answer;
            assert_eq!(got.code, code);
            assert_eq!(got.result, AnswerResult::Refused);
        }
    }
    let own = Answer::refused("example_needs_key", "The module's own key is needed.");
    let mut buf = Vec::new();
    own.write_to(&mut buf).unwrap();
    assert_eq!(read_lines(&buf[..], &check_call(), 1).unwrap().answer, own);
}

#[test]
fn first_owner_reference_lines_read_cleanly() {
    // Independent examples matching the contract's five result shapes.
    let check_line = r#"{"result":"would_place","code":"would_place","sentence":"Two chats would come back.","comes_back":[{"what":"chats","count":2}],"here_now":[{"what":"chats","count":0}],"needs_bytes":4096}"#;
    assert_eq!(
        read_lines(format!("{check_line}\n").as_bytes(), &check_call(), 0)
            .unwrap()
            .answer
            .result,
        AnswerResult::WouldPlace
    );
    let stream = concat!(
        r#"{"progress":{"done":1,"total":2,"what":"chats"}}"#,
        "\n",
        r#"{"result":"placed","code":"placed","sentence":"Two chats came back.","comes_back":[{"what":"chats","count":2}],"here_now":[{"what":"chats","count":0}],"needs_bytes":0,"undo":"/example/private/undo"}"#,
        "\n"
    );
    let got = read_lines(stream.as_bytes(), &take_call(), 0).unwrap();
    assert_eq!(got.progress.len(), 1);
    assert_eq!(got.progress[0].done, 1);
    assert_eq!(got.answer.result, AnswerResult::Placed);

    let nothing = r#"{"result":"nothing","code":"nothing","sentence":"There are no chats to bring back.","comes_back":[],"here_now":[],"needs_bytes":0}"#;
    assert!(read_lines(format!("{nothing}\n").as_bytes(), &take_call(), 0).is_ok());
    let refused =
        r#"{"result":"refused","code":"update_required","sentence":"Update CortexKit first."}"#;
    assert!(read_lines(format!("{refused}\n").as_bytes(), &check_call(), 1).is_ok());
}

#[test]
fn writer_and_reader_enforce_code_rules_and_row_limits() {
    // Four good results must have their own result name as code.
    let mut wrong = Answer::new(AnswerResult::Placed, "Placed.");
    wrong.code = "placed_custom".to_owned();
    let mut buf = Vec::new();
    assert!(matches!(
        wrong.write_to(&mut buf).unwrap_err(),
        AnswerError::CodeMismatch { .. }
    ));
    assert!(buf.is_empty(), "writer refused before writing anything");
    let raw = format!("{}\n", serde_json::to_string(&wrong).unwrap());
    assert!(matches!(
        read_lines(raw.as_bytes(), &take_call(), 0).unwrap_err(),
        cortexkit_restore::answer::ReadError::InvalidAnswer { .. }
    ));

    for bad_code in ["", "1abc", "Abc", "has-dash", "a b", "é"] {
        let bad = Answer::refused(bad_code, "Refused.");
        let mut buf = Vec::new();
        assert!(matches!(
            bad.write_to(&mut buf).unwrap_err(),
            AnswerError::InvalidCode { .. }
        ));
    }
    assert!(!valid_code(&"a".repeat(65)));
    assert!(valid_code(&format!("a{}", "b_1".repeat(21))));

    let mut answer = Answer::new(AnswerResult::Nothing, "Items differ.");
    let mut row = HereNow::named("items", Some(2), vec!["a".into(), "b".into()], None).unwrap();
    row.names = Some(vec!["only-one".into()]);
    answer.here_now = vec![row];
    assert!(matches!(
        answer.validate(),
        Err(AnswerError::NamesLengthMismatch { .. })
    ));
}

#[test]
fn named_rows_keep_all_200_or_show_the_first_200_and_hash_all_201() {
    use cortexkit_restore::answer::MAX_NAMED;
    use sha2::{Digest, Sha256};

    let ids = (0..=200)
        .rev()
        .map(|i| format!("id-{i:03}"))
        .collect::<Vec<_>>();
    let names = (0..=200)
        .rev()
        .map(|i| format!("Name {i}"))
        .collect::<Vec<_>>();
    assert_eq!(MAX_NAMED, 200);
    let small = HereNow::from_all("items", ids[..200].to_vec(), None).unwrap();
    assert_eq!(small.count, Some(200));
    assert_eq!(small.ids.as_deref(), Some(&ids[..200]));
    assert_eq!(small.ids_sha256, None);
    assert!(matches!(
        HereNow::named("items", Some(201), ids.clone(), None),
        Err(AnswerError::TooManyIds { count: 201, .. })
    ));
    let large = HereNow::from_all("items", ids.clone(), Some(names.clone())).unwrap();
    assert_eq!(large.count, Some(201));
    assert_eq!(large.ids.as_deref(), Some(&ids[..200]));
    assert_eq!(large.names.as_deref(), Some(&names[..200]));
    let expected_stream: String = (0..=200).map(|i| format!("id-{i:03}\n")).collect();
    assert_eq!(
        large.ids_sha256,
        Some(format!("{:x}", Sha256::digest(expected_stream)))
    );
    let mut answer = Answer::new(AnswerResult::Nothing, "Items are listed.");
    answer.here_now = vec![small, large];
    let mut bytes = Vec::new();
    assert_eq!(answer.write_to(&mut bytes).unwrap(), 0);
    assert_eq!(
        read_lines(&bytes[..], &here_call(), 0)
            .unwrap()
            .answer
            .here_now,
        answer.here_now
    );
}

#[test]
fn invalid_here_now_rows_are_refused_in_both_protocol_directions() {
    let digest = "0".repeat(64);
    let rows = [
        (
            json!({"what":"items","count":2,"ids":["a"]}),
            "count_exceeds_ids_without_digest",
        ),
        (
            json!({"what":"items","count":0,"ids":["a"]}),
            "ids_count_mismatch",
        ),
        (json!({"what":"items","ids":["a"]}), "row_without_count"),
        (
            json!({"what":"items","count":201,"ids":["a"],"ids_sha256":digest}),
            "invalid_ids_digest",
        ),
        (
            json!({"what":"items","count":1,"ids":["a"],"ids_sha256":digest}),
            "invalid_ids_digest",
        ),
        (
            json!({"what":"items","count":201,"ids_sha256":digest}),
            "invalid_ids_digest",
        ),
        (
            json!({"what":"unreadable","count":1}),
            "invalid_unreadable_row",
        ),
        (json!({"what":"items","count":1,"ids":[""]}), "invalid_id"),
        (
            json!({"what":"items","count":1,"ids":["a\nb"]}),
            "invalid_id",
        ),
        (
            json!({"what":"items","count":1,"ids":["é".repeat(101)]}),
            "invalid_id",
        ),
        (
            json!({"what":"items","count":2,"ids":["a", "a"]}),
            "duplicate_id",
        ),
    ];
    for (row, kind) in rows {
        let body = json!({"result":"nothing","code":"nothing","sentence":"Items differ.","here_now":[row]});
        let answer: Answer = serde_json::from_value(body.clone()).unwrap();
        let mut bytes = Vec::new();
        assert_eq!(
            answer.write_to(&mut bytes).unwrap_err().kind(),
            kind,
            "{row}"
        );
        assert!(bytes.is_empty());
        assert!(
            matches!(
                read_lines(format!("{body}\n").as_bytes(), &here_call(), 0),
                Err(cortexkit_restore::answer::ReadError::InvalidAnswer { .. })
            ),
            "{row}"
        );
    }
}

#[test]
fn full_lists_validate_ids_even_beyond_the_visible_prefix() {
    let ids: Vec<_> = (0..200).map(|i| format!("item-{i}")).collect();
    for (tail, kind) in [("a\u{85}b", "invalid_id"), ("item-0", "duplicate_id")] {
        let mut full = ids.clone();
        full.push(tail.into());
        assert_eq!(
            HereNow::from_all("items", full, None).unwrap_err().kind(),
            kind
        );
    }
    assert!(HereNow::from_all("items", vec!["é".repeat(100)], None).is_ok());
}

#[test]
fn todo_uses_module_owned_causes_and_keeps_unknown_codes_for_group_fallback() {
    use cortexkit_causes::{Cause, Value};

    let task = Cause::new("switch_on", "settings").with_value("count", Value::count(3));
    let mut bytes = Vec::new();
    let response = Answer::new(AnswerResult::Placed, "Data came back.")
        .with_todo(task.clone())
        .unwrap();
    assert_eq!(response.write_to(&mut bytes).unwrap(), 0);
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        json["todo"],
        json!([{"code":"switch_on","group":"settings","values":{"count":3}}])
    );
    let answer = read_lines(&bytes[..], &take_call(), 0).unwrap().answer;
    assert_eq!(answer.todo, vec![task]);

    let raw = br#"{"result":"nothing","code":"nothing","sentence":"Some tasks remain.","todo":[{"code":"new_step","group":"settings","values":{"count":2}}]}"#;
    let answer = read_lines(&raw[..], &take_call(), 0).unwrap().answer;
    assert_eq!(answer.todo[0].code, "new_step");
    assert_eq!(answer.todo[0].group_for_reader(), "settings");
    assert_eq!(answer.todo[0].values["count"], Value::count(2));
}

#[test]
fn malformed_todo_is_refused_when_meaningful_and_ignored_otherwise() {
    use cortexkit_causes::Cause;

    for row in [
        json!({"code":"switch_on"}),
        json!({"code":"Invalid","group":"settings"}),
        json!({"code":"switch_on","group":"settings","module":"example"}),
        json!({"code":"switch_on","group":"settings","module":null}),
        json!({"code":"switch_on","group":"settings","started":"no"}),
        json!({"code":"switch_on","group":"settings","started":null}),
        json!({"code":"switch_on","group":"settings","values":true}),
        json!({"code":"switch_on","group":"settings","values":{"count":-1}}),
    ] {
        let line =
            json!({"result":"placed","code":"placed","sentence":"Data came back.","todo":[row]});
        assert!(
            matches!(
                read_lines(line.to_string().as_bytes(), &take_call(), 0),
                Err(cortexkit_restore::answer::ReadError::InvalidAnswer { .. })
            ),
            "{row}"
        );
    }
    let task = Cause::new("switch_on", "settings");
    let bad = task.clone().with_started("no");
    assert!(matches!(
        Answer::new(AnswerResult::Placed, "Data came back.").with_todo(bad),
        Err(AnswerError::InvalidTodo { .. })
    ));
    for (answer, call) in [
        (Answer::refused("in_use", "Still in use."), take_call()),
        (
            Answer::new(AnswerResult::WouldPlace, "Data would come back."),
            check_call(),
        ),
        (
            Answer::new(AnswerResult::Undone, "Back in place."),
            undo_call(),
        ),
    ] {
        assert!(matches!(
            answer.clone().with_todo(task.clone()),
            Err(AnswerError::TodoForResult { .. })
        ));
        let mut line = serde_json::to_value(&answer).unwrap();
        line["todo"] = json!([{"unknown":true}]);
        assert!(
            read_lines(line.to_string().as_bytes(), &call, answer.exit_code())
                .unwrap()
                .answer
                .todo
                .is_empty()
        );
    }
}

#[test]
fn what_words_stay_open_in_rows_progress_and_display() {
    use cortexkit_restore::What;

    let known = [
        "chats",
        "quick_sessions",
        "fonsos",
        "profiles",
        "projects",
        "workspaces",
        "packages",
        "automations",
        "connections",
        "permissions",
        "answers",
        "removals",
        "devices",
        "credentials",
        "sign_ins",
        "memories",
        "notes",
        "records",
        "settings",
        "files",
        "unreadable",
    ];
    assert_eq!(What::KNOWN, known);
    for word in known {
        assert_eq!(What::from(word).for_reader(), word);
    }

    let raw = b"{\"progress\":{\"what\":\"quick_sessions\",\"done\":1}}\n{\"progress\":{\"what\":\"future_noun\",\"done\":2}}\n{\"result\":\"nothing\",\"code\":\"nothing\",\"sentence\":\"Data stays.\",\"here_now\":[{\"what\":\"future_noun\",\"count\":7}]}\n";
    let output = read_lines(&raw[..], &here_call(), 0).unwrap();
    assert_eq!(output.progress[0].what.for_reader(), "quick_sessions");
    assert_eq!(output.progress[1].what.for_reader(), "other_data");
    let row = &output.answer.here_now[0];
    assert_eq!(row.what.for_reader(), "other_data");
    assert_eq!(row.count, Some(7));
    assert_eq!(serde_json::to_value(row).unwrap()["what"], "future_noun");
    assert_eq!(
        serde_json::to_value(&output.progress[1]).unwrap()["what"],
        "future_noun"
    );
}

#[test]
fn progress_rule_only_when_counter_moved_and_at_most_every_ten_seconds() {
    let clock = FakeClock::default();
    let mut out = Vec::new();
    {
        let mut progress = Progress::with_clock(&mut out, "chats", clock.clone());

        // Counter at 0 has not moved: nothing written even as clock advances.
        assert!(!progress.worked(0, 5).unwrap());
        clock.set(1_000_000);
        assert!(!progress.worked(0, 5).unwrap());
        assert!(progress.writer().is_empty(), "never written by a timer");

        // First movement writes immediately at t=1_000_000.
        assert!(progress.worked(1, 5).unwrap());
        assert_eq!(
            String::from_utf8(progress.writer().to_vec()).unwrap(),
            "{\"progress\":{\"done\":1,\"total\":5,\"what\":\"chats\"}}\n"
        );

        // Counter moved at 9,999 ms after last write: throttled.
        clock.set(1_009_999);
        assert!(!progress.worked(2, 5).unwrap());
        // Exactly 10 seconds after last WRITTEN line (1_010_000): writes.
        clock.set(1_010_000);
        assert!(progress.worked(2, 5).unwrap());

        // Throttle window runs from the last line actually written.
        clock.set(1_019_999);
        assert!(!progress.worked(3, 5).unwrap());
        clock.set(1_020_000);
        assert!(progress.worked(3, 5).unwrap());

        // Counter unchanged 60s later (and total-only change): nothing written.
        clock.set(1_080_000);
        assert!(!progress.worked(3, 5).unwrap());
        assert!(!progress.worked(3, 10).unwrap());
    }

    let expected = concat!(
        "{\"progress\":{\"done\":1,\"total\":5,\"what\":\"chats\"}}\n",
        "{\"progress\":{\"done\":2,\"total\":5,\"what\":\"chats\"}}\n",
        "{\"progress\":{\"done\":3,\"total\":5,\"what\":\"chats\"}}\n"
    );
    assert_eq!(String::from_utf8(out).unwrap(), expected);
}

#[test]
fn progress_writer_refuses_more_lines_after_the_final_answer() {
    let mut progress = Progress::with_clock(Vec::new(), "items", || 0);
    let answer = Answer::new(AnswerResult::Nothing, "Nothing was changed.");
    assert_eq!(progress.write_answer(&answer).unwrap(), 0);
    assert_eq!(
        progress.worked(1, None),
        Err(AnswerError::AnswerAlreadyWritten)
    );
    assert_eq!(
        progress.write_answer(&answer),
        Err(AnswerError::AnswerAlreadyWritten)
    );
    let output = progress.into_writer();
    assert_eq!(output.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(
        read_lines(&output[..], &take_call(), 0).unwrap().answer,
        answer
    );
}

#[test]
fn progress_total_may_be_missing_and_answer_follows_progress() {
    let clock = FakeClock::default();
    let mut out = Vec::new();
    let answer = {
        let mut progress = Progress::with_clock(&mut out, "items", clock.clone());
        assert!(progress.worked(1, None).unwrap());
        clock.set(10_000);
        assert!(progress.worked(2, 4).unwrap());
        let mut answer = Answer::new(AnswerResult::Placed, "Items came back.");
        answer.comes_back = vec![CountRow::new("items", 2)];
        progress.write_answer(&answer).unwrap();
        answer
    };
    let text = String::from_utf8(out.clone()).unwrap();
    assert_eq!(
        text,
        concat!(
            "{\"progress\":{\"done\":1,\"what\":\"items\"}}\n",
            "{\"progress\":{\"done\":2,\"total\":4,\"what\":\"items\"}}\n",
            "{\"result\":\"placed\",\"code\":\"placed\",\"sentence\":\"Items came back.\",\"comes_back\":[{\"what\":\"items\",\"count\":2}]}\n"
        )
    );
    let got = read_lines(&out[..], &take_call(), 0).unwrap();
    assert_eq!(got.progress.len(), 2);
    assert_eq!(got.progress[0].total, None);
    assert_eq!(got.progress[1].total, Some(4));
    assert_eq!(got.answer, answer);
}

#[test]
fn progress_that_moved_during_throttle_window_is_written_once_window_opens() {
    // Caller only calls worked when work happens. Done moves 1 -> 2 during the
    // window; at t=10s caller does work so done is still 2: since last WRITTEN
    // line done was 1, work went on since the last line and this line is written.
    let clock = FakeClock::default();
    let mut out = Vec::new();
    let mut progress = Progress::with_clock(&mut out, "chats", clock.clone());
    assert!(progress.worked(1, None).unwrap());
    clock.set(2_000);
    assert!(!progress.worked(2, None).unwrap());
    clock.set(10_000);
    assert!(progress.worked(2, None).unwrap());
}

#[test]
fn answer_and_progress_writers_refuse_lines_over_64_kib_and_allow_exact_boundary() {
    let base = Answer::new(AnswerResult::Nothing, "");
    let empty_len = serde_json::to_vec(&Answer {
        sentence: String::new(),
        ..base
    })
    .unwrap()
    .len();
    let exact_sentence = "x".repeat(MAX_LINE_BYTES - empty_len);
    let exact = Answer::new(AnswerResult::Nothing, exact_sentence);
    assert_eq!(serde_json::to_vec(&exact).unwrap().len(), MAX_LINE_BYTES);
    let mut buf = Vec::new();
    exact.write_to(&mut buf).unwrap();
    assert_eq!(buf.len(), MAX_LINE_BYTES + 1);
    assert!(read_lines(&buf[..], &check_call(), 0).is_ok());

    let over = Answer::new(
        AnswerResult::Nothing,
        "x".repeat(MAX_LINE_BYTES - empty_len + 1),
    );
    let mut refused_buf = Vec::new();
    assert!(matches!(
        over.write_to(&mut refused_buf),
        Err(AnswerError::LineTooLong { .. })
    ));
    assert!(refused_buf.is_empty());

    let mut progress_buf = Vec::new();
    let mut progress = Progress::with_clock(
        &mut progress_buf,
        "x".repeat(MAX_LINE_BYTES),
        FakeClock::default(),
    );
    assert!(matches!(
        progress.worked(1, 2),
        Err(AnswerError::LineTooLong { .. })
    ));
    assert!(progress_buf.is_empty());
}

#[test]
fn reader_refuses_lines_over_64_kib_even_at_eof_or_before_parse() {
    let base_json = serde_json::to_vec(&Answer::new(AnswerResult::Nothing, ""))
        .unwrap()
        .len();
    let exact_json = "x".repeat(MAX_LINE_BYTES - base_json);
    let exact_answer = Answer::new(AnswerResult::Nothing, exact_json);
    let bytes = serde_json::to_vec(&exact_answer).unwrap();
    assert_eq!(bytes.len(), MAX_LINE_BYTES);
    assert!(read_lines(&bytes[..], &check_call(), 0).is_ok());

    // Exactly MAX_LINE_BYTES + 1 bytes of JSON content plus LF is refused.
    let over_answer = Answer::new(
        AnswerResult::Nothing,
        "x".repeat(MAX_LINE_BYTES - base_json + 1),
    );
    let over_line = serde_json::to_vec(&over_answer).unwrap();
    assert_eq!(over_line.len(), MAX_LINE_BYTES + 1);
    // Valid JSON without trailing newline at EOF is refused by size alone.
    assert!(matches!(
        read_lines(&over_line[..], &check_call(), 0),
        Err(cortexkit_restore::answer::ReadError::LineTooLong { line: 1 })
    ));

    // Oversized first line followed by a valid answer still refused on line 1.
    let mut stream = over_line.clone();
    stream.push(b'\n');
    stream.extend(serde_json::to_vec(&Answer::new(AnswerResult::Nothing, "ok")).unwrap());
    stream.push(b'\n');
    assert!(matches!(
        read_lines(&stream[..], &check_call(), 0),
        Err(cortexkit_restore::answer::ReadError::LineTooLong { line: 1 })
    ));
}

#[test]
fn reader_refuses_an_answer_that_is_not_last() {
    let answer = serde_json::to_string(&Answer::new(AnswerResult::Nothing, "Done.")).unwrap();
    for tail in [
        "{\"progress\":{\"done\":2,\"what\":\"chats\"}}",
        &answer,
        "not json at all",
        "",
    ] {
        let stream = format!("{answer}\n{tail}\n");
        assert!(
            matches!(
                read_lines(stream.as_bytes(), &check_call(), 0),
                Err(cortexkit_restore::answer::ReadError::AnswerNotLast { line: 2 })
            ),
            "tail {tail:?}"
        );
    }
    // Two answers back to back: second answer is not allowed either.
    let stream = format!("{answer}\n{answer}");
    assert!(matches!(
        read_lines(stream.as_bytes(), &check_call(), 0),
        Err(cortexkit_restore::answer::ReadError::AnswerNotLast { .. })
    ));
}

#[test]
fn reader_refuses_a_result_that_does_not_fit_the_call() {
    let cases = [
        (AnswerResult::Placed, check_call()),
        (AnswerResult::Undone, check_call()),
        (AnswerResult::WouldPlace, take_call()),
        (AnswerResult::Undone, take_call()),
        (AnswerResult::Placed, undo_call()),
        (AnswerResult::WouldPlace, undo_call()),
        (AnswerResult::Placed, here_call()),
        (AnswerResult::WouldPlace, here_call()),
        (AnswerResult::Undone, here_call()),
    ];
    for (result, call) in cases {
        let answer = Answer::new(result, "Answered.");
        let mut line = serde_json::to_vec(&answer).unwrap();
        line.push(b'\n');
        let exit = result.exit_code();
        assert!(
            matches!(
                read_lines(&line[..], &call, exit),
                Err(cortexkit_restore::answer::ReadError::ResultNotForCall { result: r }) if r == result
            ),
            "{result} for {call:?}"
        );
    }
}

#[test]
fn reader_refuses_a_result_that_does_not_fit_the_exit_code() {
    let placed = serde_json::to_vec(&Answer::new(AnswerResult::Placed, "Placed.")).unwrap();
    let refused = serde_json::to_vec(&Answer::refused("no_room", "No room.")).unwrap();

    assert!(matches!(
        read_lines(&placed[..], &take_call(), 1),
        Err(cortexkit_restore::answer::ReadError::ResultNotForExit {
            result: AnswerResult::Placed,
            exit_code: 1
        })
    ));
    assert!(matches!(
        read_lines(&refused[..], &take_call(), 0),
        Err(cortexkit_restore::answer::ReadError::ResultNotForExit {
            result: AnswerResult::Refused,
            exit_code: 0
        })
    ));
    for code in [2, 3, -1, 137] {
        assert!(matches!(
            read_lines(&placed[..], &take_call(), code),
            Err(cortexkit_restore::answer::ReadError::UnexpectedExitCode { exit_code }) if exit_code == code
        ));
        assert!(matches!(
            read_lines(&[][..], &take_call(), code),
            Err(cortexkit_restore::answer::ReadError::UnexpectedExitCode { exit_code }) if exit_code == code
        ));
    }

    // No answer at all on exit 0 or 1 is refused.
    assert_eq!(
        read_lines(&[][..], &take_call(), 0).unwrap_err().kind(),
        "missing_answer"
    );
    assert_eq!(
        read_lines(
            &b"{\"progress\":{\"done\":1,\"what\":\"chats\"}}\n"[..],
            &take_call(),
            0
        )
        .unwrap_err()
        .kind(),
        "missing_answer"
    );
}

#[test]
fn reader_leaves_out_count_only_rows_with_unreadable_counts_and_keeps_valid_ones() {
    let stream = r#"{"result":"refused","code":"would_delete","sentence":"Would delete items.","comes_back":[{"what":"chats","count":2},{"what":"no_count"},{"what":"text_count","count":"seven"},{"what":"neg","count":-3},{"what":"null_count","count":null}],"here_now":[{"what":"items","count":2,"ids":["i1","i2"],"names":["N1","N2"]},{"what":"bad_here","count":"many"},{"what":"count_only","count":9},{"what":"unreadable"}]}"#;
    let mut bytes = stream.as_bytes().to_vec();
    bytes.push(b'\n');
    let got = read_lines(&bytes[..], &take_call(), 1).unwrap();
    assert_eq!(got.answer.comes_back.len(), 1);
    assert_eq!(got.answer.comes_back[0].what.as_str(), "chats");
    assert_eq!(got.answer.comes_back[0].count, 2);
    assert_eq!(got.answer.here_now.len(), 3);
    assert_eq!(got.answer.here_now[0].ids.as_ref().unwrap().len(), 2);
    assert_eq!(got.answer.here_now[1].what.as_str(), "count_only");
    assert_eq!(got.answer.here_now[1].names, None);
    // The section 4 `{"what": "unreadable"}` row has no count by design and stays.
    assert!(got.answer.here_now[2].is_unreadable_store());
}

#[test]
fn unreadable_store_row_writes_and_reads_without_a_count_and_needs_no_plan_id() {
    let mut answer = Answer::refused("in_use", "A store here cannot be read.");
    answer.here_now = vec![HereNow::unreadable_store(), HereNow::counted("chats", 3)];
    let mut bytes = Vec::new();
    answer.write_to(&mut bytes).unwrap();
    let got = read_lines(&bytes[..], &check_call(), 1).unwrap();
    assert!(got.answer.here_now[0].is_unreadable_store());
    assert_eq!(got.answer.here_now[0].count, None);

    // A normal row without a count is refused on write.
    let mut bad = answer.clone();
    bad.here_now.push(HereNow {
        what: "notes".into(),
        count: None,
        ..HereNow::default()
    });
    assert!(matches!(
        bad.validate(),
        Err(AnswerError::RowWithoutCount { .. })
    ));
}

#[test]
fn reader_refuses_malformed_lines_and_keeps_unknown_answer_members() {
    for (raw, expected_kind) in [
        ("not json\n", "not_json"),
        ("[1,2]\n", "line_shape"),
        ("{\"other\":1}\n", "line_shape"),
        (
            "{\"progress\":{\"done\":1},\"result\":\"nothing\"}\n",
            "line_shape",
        ),
        (
            "{\"progress\":{\"done\":true,\"what\":\"chats\"}}\n",
            "invalid_progress",
        ),
        (
            "{\"progress\":{\"done\":1,\"what\":\"\"}}\n",
            "invalid_progress",
        ),
        (
            "{\"result\":\"placed\",\"code\":\"wrong_code\",\"sentence\":\"x\"}\n",
            "invalid_answer",
        ),
        (
            "{\"result\":\"placed\",\"code\":\"placed\",\"sentence\":\"\"}\n",
            "invalid_answer",
        ),
        (
            "{\"result\":\"bogus\",\"code\":\"bogus\",\"sentence\":\"x\"}\n",
            "invalid_answer",
        ),
    ] {
        assert_eq!(
            read_lines(raw.as_bytes(), &take_call(), 0)
                .unwrap_err()
                .kind(),
            expected_kind,
            "{raw}"
        );
    }

    // ids and names length mismatch and names without ids are refused by reader.
    for row in [
        json!({"what":"items","count":2,"ids":["a","b"],"names":["one"]}),
        json!({"what":"items","count":2,"names":["one","two"]}),
    ] {
        let mut answer =
            json!({"result":"nothing","code":"nothing","sentence":"x","here_now":[row]});
        let text = format!("{}\n", serde_json::to_string(&answer).unwrap());
        assert_eq!(
            read_lines(text.as_bytes(), &check_call(), 0)
                .unwrap_err()
                .kind(),
            "invalid_answer"
        );
        answer["result"] = json!("refused");
        answer["code"] = json!("no_room");
        let text = format!("{}\n", answer);
        assert!(read_lines(text.as_bytes(), &check_call(), 1).is_err());
    }

    // Unknown members pass on answers.
    let unknown = "{\"result\":\"nothing\",\"code\":\"nothing\",\"sentence\":\"Fine.\",\"future\":{\"a\":1}}\n";
    let got = read_lines(unknown.as_bytes(), &check_call(), 0).unwrap();
    assert_eq!(got.answer.extra["future"], json!({"a": 1}));
}

#[test]
fn clock_trait_accepts_plain_closures() {
    let ticks = Arc::new(Mutex::new(0_u64));
    let writer = Vec::new();
    let mut progress = Progress::with_clock(writer, "items", {
        let ticks = Arc::clone(&ticks);
        move || *ticks.lock().unwrap()
    });
    assert!(progress.worked(1, Some(3)).unwrap());
    assert!(!progress.worked(2, Some(3)).unwrap());
    *ticks.lock().unwrap() = 10_000;
    assert!(progress.worked(2, Some(3)).unwrap());
}

#[test]
fn a_row_says_what_the_backup_cannot_give_back() {
    let mut answer = Answer::new(AnswerResult::WouldPlace, "38 of 41 items can come back.");
    answer.comes_back = vec![
        CountRow::new("credentials", 38).with_not_readable(3),
        CountRow::new("chats", 2).with_not_readable(0),
    ];
    let mut out = Vec::new();
    answer.write_to(&mut out).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        written["comes_back"],
        json!([
            {"what": "credentials", "count": 38, "not_readable": 3},
            {"what": "chats", "count": 2}
        ])
    );
    let read = read_lines(&out[..], &check_call(), 0).unwrap().answer;
    assert_eq!(read.comes_back[0].not_readable(), 3);
    assert_eq!(read.comes_back[1].not_readable(), 0);
}

#[test]
fn undelivered_says_who_still_waits() {
    let values = |waits_for| {
        let answer = Answer::undelivered("Not handed over yet.", waits_for);
        assert_eq!(answer.code, "undelivered");
        let values = serde_json::to_value(&answer).unwrap()["values"].take();
        // The same values make a cause of the shared list.
        let rows = serde_json::from_value(values.clone()).unwrap_or_default();
        cortexkit_restore::causes::refusal_cause("undelivered", rows).unwrap();
        values
    };
    assert_eq!(values(None), json!(null));
    assert_eq!(
        values(Some(WaitsFor::Module {
            id: "example".into()
        })),
        json!({"module": {"id": "example"}})
    );
    let computer = |name| WaitsFor::Computer {
        id: "box_1".into(),
        name,
    };
    assert_eq!(
        values(Some(computer(None))),
        json!({"to_computer": {"id": "box_1"}})
    );
    assert_eq!(
        values(Some(computer(Some("Studio".into())))),
        json!({"to_computer": {"id": "box_1", "name": "Studio"}})
    );
}

#[test]
fn no_room_says_its_sizes_in_values() {
    let line = |answer: &Answer| serde_json::to_value(answer).unwrap();
    assert_eq!(
        line(&Answer::no_room("No room.", Some(23), Some(3))),
        json!({"result": "refused", "code": "no_room", "sentence": "No room.",
               "values": {"needs_bytes": 23, "free_bytes": 3}})
    );
    // A size that nobody could measure is missing, never zero.
    assert_eq!(
        line(&Answer::no_room("No room.", Some(23), None))["values"],
        json!({"needs_bytes": 23})
    );
    assert!(line(&Answer::no_room("No room.", None, None))
        .get("values")
        .is_none());
    // The answer survives a read, with its values.
    let bytes = serde_json::to_vec(&Answer::no_room("No room.", Some(23), Some(3))).unwrap();
    let read: Answer = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(read.extra["values"]["free_bytes"], json!(3));
}

#[test]
fn a_refusal_of_the_modules_own_says_what_it_means() {
    let cause = Cause::new("needs_recovery_key", Group::VAULT_LOCKED);
    let answer = Answer::refused("needs_recovery_key", "The recovery key is missing.")
        .with_causes(&Causes::new(vec![cause]).unwrap());
    let line = serde_json::to_value(&answer).unwrap();
    assert_eq!(
        line,
        json!({"result": "refused", "code": "needs_recovery_key", "sentence": "The recovery key is missing.",
               "causes": [{"code": "needs_recovery_key", "group": "vault_locked"}]})
    );
    let read: Answer = serde_json::from_value(line).unwrap();
    assert_eq!(read, answer);
}

#[test]
fn a_path_that_means_another_place_elsewhere_is_refused() {
    use cortexkit_restore::check_relative_path;
    assert_eq!(check_relative_path("files/a b/ü.db"), Ok(()));
    for path in ["", "/a", "a//b", "a/../b", "a\\b", "C:x", "a /b", "aux.txt"] {
        assert!(check_relative_path(path).is_err(), "{path:?}");
    }
}
