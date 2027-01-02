use cortexkit_role_llm_runner as runner;
use runner::describe::{check_describe, DescribeProblem};
use runner::display::{
    DisplayEntry, DisplayPage, DisplayPart, DisplayRow, RunnerEntry, TextPart, ToolCallPart,
    ToolResultPart,
};
use runner::history::{HistoryPage, HistoryRequest};
use runner::outline::*;
use runner::read::{HeadMeta, JoinedSend, ReadMessage, ReadPage, ReadRequest, ToolTime};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

fn vectors() -> Value {
    serde_json::from_str(runner::vectors::file("session-outline.json").unwrap()).unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(value: &Value) -> T {
    let typed = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), *value);
    typed
}

#[test]
fn outline_and_sealed_first_advertise_their_dependencies_and_ops() {
    use runner::{capabilities as caps, ops};
    let groups = [
        caps::TRANSCRIPT_READS,
        caps::HOST_HISTORY,
        caps::HISTORY_DISPLAY,
        caps::READ_DISPLAY_FACTS,
        caps::SEALED_HISTORY,
        caps::SESSION_OUTLINE,
        caps::SEALED_FIRST,
    ];
    let mut ops = runner::REQUIRED_OPS.to_vec();
    for group in groups {
        ops.extend_from_slice(caps::group_ops(group).unwrap());
    }
    ops.sort_unstable();
    ops.dedup();
    let answer = json!({
        "majors": [{"version": runner::PROVIDES, "ops": ops, "stability": "alpha"}],
        "implementation_version": "test", "capabilities": groups,
        "session_capabilities_from": "baseline",
        "max_bytes": {"default": 4194304, "maximum": 16777216},
        "sealed_history": {"store": "orchard", "reads": ["orchard"]}
    });
    let checked = check_describe(&answer).unwrap();
    assert!(checked.declares("session_outline"));
    assert!(checked.declares("sealed_first"));
    assert_eq!(ops::SESSION_OUTLINE, "session.outline");
    for (prerequisite, problem) in [
        (
            caps::HISTORY_DISPLAY,
            "session_outline_without_history_display",
        ),
        (
            caps::READ_DISPLAY_FACTS,
            "session_outline_without_read_display_facts",
        ),
        (caps::SEALED_HISTORY, "sealed_first_without_sealed_history"),
    ] {
        let mut bad = answer.clone();
        bad["capabilities"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v != prerequisite);
        if prerequisite == caps::SEALED_HISTORY {
            bad.as_object_mut().unwrap().remove("sealed_history");
        }
        assert!(check_describe(&bad)
            .unwrap_err()
            .contains(&DescribeProblem::Undecodable(problem.to_owned())));
    }
    for (capability, op) in [
        (caps::SESSION_OUTLINE, "session.outline"),
        (caps::SESSION_OUTLINE, "session.read"),
        (caps::SEALED_FIRST, "session.read"),
        (caps::SEALED_FIRST, "session.history"),
        (caps::SEALED_FIRST, "session.head"),
    ] {
        let mut bad = answer.clone();
        bad["majors"][0]["ops"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v != op);
        assert!(check_describe(&bad)
            .unwrap_err()
            .contains(&DescribeProblem::GroupIncomplete { capability, op }));
    }
}

#[test]
fn outline_views_use_the_same_facts_in_either_direction() {
    let file = vectors();
    let chat = file["chat"].as_array().unwrap();
    let displays: Vec<Option<DisplayEntry>> = chat
        .iter()
        .map(|row| {
            row.get("display")
                .map(|entry| serde_json::from_value(entry.clone()).unwrap())
        })
        .collect();
    let facts: Vec<_> = chat
        .iter()
        .zip(&displays)
        .enumerate()
        .map(|(index, (row, entry))| {
            let Some(entry) = entry else {
                return Fact::Unlisted(row["unlisted"].as_u64().unwrap());
            };
            let mut raw = row["raw"].clone();
            raw["mid"] = json!(entry.mid);
            raw["ordinal"] = json!(entry.ordinal);
            raw["message"] = json!({"role": entry.row.role, "content": []});
            let raw: ReadMessage = serde_json::from_value(raw).unwrap();
            message(entry, (&raw).into(), |call| {
                // This chat stores the other end of the call only in the next message.
                displays
                    .get(index + 1)?
                    .as_ref()?
                    .row
                    .parts
                    .iter()
                    .find_map(|part| match part {
                        DisplayPart::ToolResult(result)
                            if result.tool_call_id == call.tool_call_id =>
                        {
                            Some(if result.is_error {
                                CallEnd::Failed
                            } else {
                                CallEnd::Answered
                            })
                        }
                        _ => None,
                    })
            })
            .into()
        })
        .collect();
    let bounds = Some(Covered::new(1, 8));
    for view in file["views"].as_array().unwrap() {
        let request: OutlineRequest = round_trip(&view["request"]);
        let expected: OutlinePage = round_trip(&view["reply"]);
        let got = if request.from_ordinal.is_some() {
            page(facts.iter().cloned(), &request, bounds, 8, 3, "orchard").unwrap()
        } else {
            page(
                facts.iter().rev().cloned(),
                &request,
                bounds,
                8,
                3,
                "orchard",
            )
            .unwrap()
        };
        assert_eq!(got, expected, "{}", view["name"]);
        got.check(&request).unwrap();
    }
}

#[test]
fn outline_requests_refuse_bad_fields_and_bound_patterns_and_limits() {
    for case in vectors()["outline_refusals"].as_array().unwrap() {
        let parsed = serde_json::from_value::<OutlineRequest>(case["request"].clone());
        let refusal = &case["refusal"];
        if refusal["code"] == "unknown_ordinal" {
            // Existence belongs to the runner: the wire shape is valid.
            assert_eq!(parsed.unwrap().before_ordinal, Some(9));
            continue;
        }
        let field = refusal["detail"]["field"].as_str().unwrap();
        match parsed {
            Ok(request) => assert_eq!(request.check(), Err(field), "{}", case["name"]),
            Err(error) => assert!(error.to_string().contains(field), "{error}"),
        }
    }
    for (value, field) in [
        (json!({"from_ordinal": null}), "from_ordinal"),
        (json!({"before_ordinal": "9"}), "before_ordinal"),
        (json!({"limit": -1}), "limit"),
        (json!({"stretches": "true"}), "stretches"),
        (json!({"select": {"any": [{"any": []}]}}), "select"),
        (json!({"select": {"any": [{"sender": "module"}]}}), "select"),
        (json!({"select": {"any": [{"notices": "none"}]}}), "select"),
        (json!({"select": {"any": [{"text": null}]}}), "select"),
        (
            json!({"select": {"any": [{"reply_methods": [{"say": null}]}]}}),
            "select",
        ),
    ] {
        assert!(serde_json::from_value::<OutlineRequest>(value)
            .unwrap_err()
            .to_string()
            .contains(field));
    }
    let pattern: Pattern = round_trip(&json!({"text": true}));
    assert_eq!(Select::new(vec![pattern.clone(); 16]).check(), Ok(()));
    assert_eq!(Select::new(vec![pattern; 17]).check(), Err("select"));
    assert_eq!(OutlineRequest::newest().with_limit(1).check(), Ok(()));
    assert_eq!(OutlineRequest::newest().with_limit(1_000).check(), Ok(()));
}

#[test]
fn read_ordinal_lists_are_no_old_mode_and_validate_exact_seeks() {
    for case in vectors()["read_refusals"].as_array().unwrap() {
        let request: ReadRequest = round_trip(&case["request"]);
        assert_eq!(request.mode(), Err("ordinals"));
        if case["refusal"]["code"] == "unknown_ordinal" {
            assert_eq!(request.ordinals(), Ok(Some(&[7, 8][..])));
        } else {
            assert_eq!(request.ordinals(), Err("ordinals"), "{}", case["name"]);
        }
    }
    for (member, value) in [("view", json!("raw")), ("limit", json!(1))] {
        let mut wire = json!({"ordinals": [2]});
        wire[member] = value;
        let request: ReadRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(request.ordinals(), Err("ordinals"), "{member}");
    }
    let all: Vec<_> = (1..=200).collect();
    // Everything that isn't a position goes with the list.
    let request = ReadRequest::exactly(all.clone())
        .with_history_version(3)
        .with_max_bytes(5)
        .with_sealed_first(true);
    assert_eq!(request.ordinals(), Ok(Some(all.as_slice())));
    assert_eq!(
        request.check_ordinals(&["transcript_reads"]),
        Err("ordinals")
    );
    assert_eq!(request.check_ordinals(&["session_outline"]), Ok(()));
    assert_eq!(
        ReadRequest::exactly((1..=201).collect()).ordinals(),
        Err("ordinals")
    );
    assert!(
        serde_json::from_value::<ReadRequest>(json!({"ordinals": null}))
            .unwrap_err()
            .to_string()
            .contains("ordinals")
    );
    assert_eq!(ReadRequest::tail().ordinals(), Ok(None));
    assert_eq!(ReadRequest::tail().check_ordinals::<&str>(&[]), Ok(()));
    assert!(serde_json::from_value::<HistoryRequest>(json!({"ordinals": [2]})).is_err());
}

#[test]
fn sealed_first_pages_and_exact_history_omit_absent_members_and_keep_zero() {
    let file = vectors();
    let case = &file["sealed_first"];
    let request: ReadRequest = round_trip(&case["read_request"]);
    assert_eq!(
        request.check_sealed_first(&["sealed_history"]),
        Err("sealed_first")
    );
    assert_eq!(request.check_sealed_first(&["sealed_first"]), Ok(()));
    assert!(request.allows_closed_rows());
    assert!(ReadRequest::tail()
        .with_sealed_first(true)
        .allows_closed_rows());
    assert!(!ReadRequest::tail().allows_closed_rows());
    let history: HistoryRequest = round_trip(&case["history_request"]);
    assert!(history.allows_closed_rows());
    assert!(!history.include_sealed);
    assert_eq!(
        history.check_sealed_first(&["sealed_history"]),
        Err("sealed_first")
    );
    assert_eq!(history.check_sealed_first(&["sealed_first"]), Ok(()));
    assert!(!HistoryRequest::newest().allows_closed_rows());
    let head: HeadMeta = round_trip(&case["head"]);
    assert_eq!(head.sealed_through, Some(4));
    assert_eq!(head.first_ordinal, Some(6));
    assert_eq!(
        round_trip::<ReadPage>(&case["raw_read"]).sealed_through,
        Some(0)
    );
    assert_eq!(
        round_trip::<HistoryPage>(&case["raw_history"]).sealed_through,
        Some(0)
    );
    let display: DisplayPage = round_trip(&case["display_history"]);
    let fallback: DisplayPage = round_trip(&case["fallback_history"]);
    assert_eq!(display.messages, fallback.messages);
    assert_eq!(display.history_version, fallback.history_version);
    assert_eq!(
        (display.sealed_through, fallback.sealed_through),
        (Some(4), Some(0))
    );
    let exact: ReadRequest = round_trip(&case["exact_request"]);
    assert_eq!(exact.ordinals(), Ok(Some(&[1, 4][..])));
    let page: ReadPage = round_trip(&case["exact_read"]);
    assert_eq!((page.next_ordinal, page.next_from_ordinal), (Some(4), None));
    assert_eq!(page.messages.len(), 1);
    assert_eq!(
        serde_json::to_value(ReadPage::new(3, "orchard", Vec::new()).with_next_ordinal(4)).unwrap()
            ["next_ordinal"],
        json!(4)
    );
    let raw = HistoryPage::new(3, "orchard", Vec::new()).with_sealed_through(4);
    let projected =
        DisplayPage::from_history(&raw, |_| Ok::<_, ()>(DisplayRow::new("user", Vec::new())))
            .unwrap();
    assert_eq!(projected.sealed_through, Some(4));
    assert_eq!(
        serde_json::to_string(&DisplayPage::new(3, "orchard", Vec::new())).unwrap(),
        r#"{"messages":[],"incarnation":"orchard","history_version":3}"#
    );
}

#[test]
fn outline_counts_the_sends_of_a_joined_message() {
    let read = |joined: Vec<JoinedSend>| {
        let parts = vec![DisplayPart::Text(TextPart::new("0", "wake\nhello"))];
        let row = DisplayRow::new("user", parts).with_joined_sends(joined);
        message(
            &DisplayEntry::new(3, "three", 50, row),
            MessageFacts::new(),
            |_| None,
        )
    };
    let both = vec![
        JoinedSend::new(0, 0, 4, "scheduler"),
        JoinedSend::new(0, 5, 10, "chat-app"),
    ];
    let counted = read(both);
    assert_eq!(counted.joined, Some(2));
    assert_eq!(serde_json::to_value(&counted).unwrap()["joined"], 2);
    let single = serde_json::to_value(read(vec![])).unwrap();
    assert!(single.get("joined").is_none());
}

#[test]
fn outline_calls_a_user_message_with_only_results_a_tool_message() {
    let result: DisplayPart = serde_json::from_value(json!({
        "type": "tool_result", "part": "0", "tool_call_id": "c1", "content": "ok"
    }))
    .unwrap();
    let words = DisplayPart::Text(TextPart::new("1", "Go on"));
    for (role, parts, expected) in [
        ("user", vec![result.clone()], "tool"),
        ("user", vec![result.clone(), result.clone()], "tool"),
        ("user", vec![result.clone(), words.clone()], "user"),
        ("user", vec![words], "user"),
        ("user", vec![], "user"),
        ("assistant", vec![result], "assistant"),
    ] {
        let entry = DisplayEntry::new(1, "one", 50, DisplayRow::new(role, parts));
        let listed = message(&entry, MessageFacts::new(), |_| None);
        assert_eq!(listed.role, expected, "{:?}", entry.row);
        assert_eq!(entry.row.role, role);
    }
}

#[test]
fn outline_projects_only_recorded_facts_including_late_times_and_call_ends() {
    let text = |id, text| DisplayPart::Text(TextPart::new(id, text));
    let call = |id, name| DisplayPart::ToolCall(ToolCallPart::new(id, id, name, &json!({}), None));
    let row = DisplayRow::new(
        "assistant",
        vec![
            call("0", "zeta"),
            call("1", "native"),
            call("2", "zeta"),
            DisplayPart::ToolResult(ToolResultPart::new(
                "3",
                "2",
                true,
                "synthetic",
                vec![],
                None,
            )),
            text("4", " §17§ É"),
            text("5", "CHO. \n"),
        ],
    )
    .with_turn_end_word(runner::turn_end_stamp::TurnEndStamp::Word("écho".into()))
    .with_runner_entry(RunnerEntry::new("fixture_mark").unwrap());
    let mut entry = DisplayEntry::new(3, "three", 50, row);
    let mut cancelled = ToolTime::new("2");
    cancelled.unanswered = Some("future_reason".into());
    let mut renamed = ToolTime::new("1");
    renamed.name = Some("alpha".into());
    renamed.outcome = Some("error".into());
    let times = [cancelled, renamed];
    let mut raw = MessageFacts::new();
    raw.tool_times = &times;
    let mut projected = message(&entry, raw, |_| None);
    assert!(projected.closing_only);
    assert!(projected.run_mark.is_none());
    assert!(!projected.is_final);
    assert_eq!(projected.at, Some(50));
    assert_eq!(projected.done_at, None);
    assert_eq!(
        projected.runner_entry.as_ref().unwrap().code,
        "fixture_mark"
    );
    assert_eq!(projected.text_bytes, 16);
    assert_eq!(
        projected
            .calls
            .iter()
            .map(|call| (call.name.as_str(), call.count, call.failed, call.unanswered))
            .collect::<Vec<_>>(),
        [("zeta", 2, 0, 1), ("alpha", 1, 1, 0)]
    );
    raw.created_at = Some(40);
    raw.completed_at = Some(42);
    projected.at = Some(40);
    projected.done_at = Some(42);
    projected.calls[0].failed = 1;
    assert_eq!(
        message(&entry, raw, |call| (call.tool_call_id == "0")
            .then_some(CallEnd::Failed)),
        projected
    );
    entry.row.parts.push(call("6", "after"));
    entry.row.parts.push(text("7", "   "));
    assert!(!message(&entry, raw, |_| None).closing_only);
    entry.row.parts.truncate(6);
    entry.row.turn_end_word = Some(runner::turn_end_stamp::TurnEndStamp::NoWord);
    assert!(!message(&entry, raw, |_| None).closing_only);
    entry.row.turn_end_word = None;
    assert!(!serde_json::to_value(message(&entry, raw, |_| None))
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("closing_only"));
    assert_eq!(mark("abc"), "ba7816bf8f01cfea");
}

#[test]
fn closing_line_uses_case_number_and_one_period_but_never_other_words() {
    use runner::turn_end_word::is_closing_line;
    for line in ["sent", "SENT.", " \t§17§ sent.  ", "§9§Sent\r\n"] {
        assert!(is_closing_line(line, "sent"), "{line:?}");
    }
    for line in [
        "",
        "I sent it.",
        "sent..",
        "§-4§ sent",
        "§§ sent",
        "sent\n sent",
        "§1§\nsent",
        "§3sent",
    ] {
        assert!(!is_closing_line(line, "sent"), "{line:?}");
    }
    assert!(is_closing_line("ÉCHO.", "écho"));
    assert!(!is_closing_line("", ""));
}

#[test]
fn outline_select_combines_members_and_matches_absence_without_guessing() {
    let select: Select = round_trip(&json!({"any": [
        {"roles": ["assistant", "user"], "sender": "any", "notice": false, "files": false,
         "text": false, "reply_methods": ["none"], "calls": ["ring", "bell"], "notices": "any"},
        {"sender": "none", "roles": ["tool"]}
    ]}));
    let mut row = Message::new(1, "one", "assistant", 4);
    row.sender = Some("wind-bell".into());
    row.closing_only = true;
    row.calls.push(CallCount::new("bell", 1));
    row.notices
        .push(NoticeMark::new("cloud-beam", mark("wind"), 4));
    assert!(select.fits(&row));
    let changed: [fn(&mut Message); 8] = [
        |r: &mut Message| r.role = "system".into(),
        |r| r.sender = None,
        |r| r.notice = true,
        |r| r.files = 1,
        |r| r.closing_only = false,
        |r| r.reply_method = Some(runner::reply_method::ReplyMethod::Text),
        |r| r.calls.clear(),
        |r| r.notices.clear(),
    ];
    for edit in changed {
        let mut bad = row.clone();
        edit(&mut bad);
        assert!(!select.fits(&bad));
    }
    row.role = "tool".into();
    row.sender = None;
    assert!(select.fits(&row));
}

#[test]
fn outline_page_stops_without_reading_a_fact_past_limit_or_budget() {
    let request = OutlineRequest::from_ordinal(2).with_limit(1);
    let listed = Fact::from(Message::new(3, "three", "user", 1));
    let bounds = Some(Covered::new(1, 4));
    let input = || {
        [Fact::Unlisted(2), listed.clone()]
            .into_iter()
            .chain(std::iter::from_fn(|| {
                panic!("read past the stopping point")
            }))
    };
    let got = page(input(), &request, bounds, 9, 3, "tree").unwrap();
    assert_eq!(got.covered, Some(Covered::new(2, 3)));
    assert!(got.older && got.newer);
    assert_eq!(got.entries.len(), 1);
    got.check(&request).unwrap();

    let request = OutlineRequest::from_ordinal(2);
    for budget in [0, 1, 2] {
        let got = page(input(), &request, bounds, budget, 3, "tree").unwrap();
        assert_eq!(
            got.covered,
            Some(Covered::new(2, if budget == 2 { 3 } else { 2 }))
        );
        assert!(got.older && got.newer);
        assert_eq!(got.entries.len(), usize::from(budget == 2));
        got.check(&request).unwrap();
    }
    let input =
        (1..=201).map(|ordinal| Message::new(ordinal, ordinal.to_string(), "user", 0).into());
    let got = page(
        input,
        &OutlineRequest::from_ordinal(1),
        Some(Covered::new(1, 201)),
        201,
        0,
        "tree",
    )
    .unwrap();
    assert_eq!(got.entries.len(), 200);
    assert!(got.newer);

    for bounds in [None, Some(Covered::new(1, 4))] {
        let request = OutlineRequest::before_ordinal(1);
        let got = page([], &request, bounds, 2, 3, "tree").unwrap();
        assert_eq!(got, OutlinePage::new(3, "tree"));
        got.check(&request).unwrap();
    }
}

#[test]
fn outline_page_checker_rejects_bad_intervals_limits_and_stretches() {
    let request = OutlineRequest::from_ordinal(1)
        .with_limit(1)
        .with_stretches(true)
        .with_select(round_trip(&json!({"any": [{"roles": ["user"]}]})));
    let sample = json!({
        "entries": [{"type": "stretch", "from": {"ordinal": 1, "mid": "first"},
                     "through": {"ordinal": 1, "mid": "first"}, "messages": 1},
                    {"type": "message", "ordinal": 3, "mid": "third", "role": "user", "text_bytes": 3}],
        "covered": {"from": 1, "through": 4}, "older": false, "newer": true,
        "history_version": 0, "incarnation": "tree"
    });
    let correct: OutlinePage = round_trip(&sample);
    correct.check(&request).unwrap();
    type PageEdit = fn(&mut Value);
    let edits: [(&str, PageEdit); 11] = [
        ("covered", |v| v["covered"] = Value::Null),
        ("covered", |v| v["covered"]["from"] = json!(2)),
        ("covered", |v| v["covered"]["through"] = json!(0)),
        ("older", |v| v["older"] = json!(true)),
        ("entries", |v| v["entries"][1]["ordinal"] = json!(5)),
        ("entries", |v| {
            v["entries"].as_array_mut().unwrap().reverse()
        }),
        ("select", |v| v["entries"][1]["role"] = json!("assistant")),
        ("stretches", |v| v["entries"][0]["messages"] = json!(0)),
        ("stretches", |v| v["entries"][0]["other_calls"] = json!(1)),
        (
            "stretches",
            |v| v["entries"][1] = json!({"type":"stretch", "from":{"ordinal":3,"mid":"third"},"through":{"ordinal":3,"mid":"third"},"messages":1}),
        ),
        ("limit", |v| {
            v["entries"].as_array_mut().unwrap().push(
                json!({"type":"message","ordinal":4,"mid":"fourth","role":"user","text_bytes":0}),
            )
        }),
    ];
    for (field, edit) in edits {
        let mut bad = sample.clone();
        edit(&mut bad);
        let bad: OutlinePage = serde_json::from_value(bad).unwrap();
        assert_eq!(bad.check(&request), Err(field));
    }
    assert_eq!(
        correct.check(&request.clone().with_stretches(false)),
        Err("stretches")
    );
    let backward = OutlineRequest::before_ordinal(5).with_stretches(true);
    correct.check(&backward).unwrap();
    let mut wrong_flag = correct;
    wrong_flag.newer = false;
    assert_eq!(wrong_flag.check(&backward), Err("newer"));
    let mut future = sample;
    future["extra"] = json!(7);
    future["covered"]["extra"] = json!(7);
    future["entries"][0]["extra"] = json!(7);
    future["entries"][1]["extra"] = json!(7);
    future["entries"]
        .as_array_mut()
        .unwrap()
        .insert(1, json!({"type":"future","future_data":[1,2]}));
    let future: OutlinePage = serde_json::from_value(future).unwrap();
    assert!(matches!(future.entries[1], Entry::Unknown));
    future.check(&request).unwrap();
}

fn join_entries(entries: impl IntoIterator<Item = Entry>) -> Vec<Entry> {
    let mut joined = Vec::new();
    let mut prior: Option<Stretch> = None;
    for entry in entries {
        match entry {
            Entry::Stretch(stretch) => {
                prior = Some(match prior.take() {
                    Some(older) => older.join(stretch),
                    None => stretch,
                });
            }
            entry => {
                joined.extend(prior.take().map(Entry::Stretch));
                joined.push(entry);
            }
        }
    }
    joined.extend(prior.map(Entry::Stretch));
    joined
}

fn next_random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn outline_stretches_count_thoughts_and_what_arrived() {
    let text = |id, text| TextPart::new(id, text);
    let thinking = DisplayRow::new(
        "assistant",
        vec![
            DisplayPart::Reasoning(text("0", "First the hedge.")),
            // A provider that keeps its reasoning to itself leaves these.
            DisplayPart::Reasoning(text("1", "")),
            DisplayPart::Reasoning(text("2", " \n")),
            DisplayPart::Reasoning(text("3", "Then the gate.")),
            DisplayPart::Text(text("4", "Done.")),
        ],
    );
    let entry = DisplayEntry::new(1, "one", 10, thinking);
    let mut first = message(&entry, MessageFacts::new(), |_| None);
    assert_eq!(first.thoughts, 2);
    first.notices = vec![runner::outline::NoticeMark::new("sample", "00", 5)];

    let mut from_module = Message::new(2, "two", "user", 4);
    from_module.sender = Some("sample".into());
    let mut notice = Message::new(3, "three", "user", 4);
    notice.notice = true;
    // Without a mark nobody knows who wrote it, so it isn't counted.
    let unmarked = Message::new(4, "four", "user", 4);
    let mut answer = Message::new(5, "five", "assistant", 4);
    answer.sender = Some("sample".into());

    let whole = [first, from_module, notice, unmarked, answer]
        .into_iter()
        .map(runner::outline::Stretch::from_message)
        .reduce(runner::outline::Stretch::join)
        .unwrap();
    assert_eq!((whole.thoughts, whole.arrivals), (2, 2));

    let quiet = runner::outline::Stretch::from_message(Message::new(6, "six", "assistant", 1));
    let quiet = serde_json::to_value(quiet).unwrap();
    assert!(quiet.get("thoughts").is_none() && quiet.get("arrivals").is_none());
}

#[test]
fn outline_random_forward_and_backward_pages_join_to_the_whole_chat() {
    let last = 4_109;
    let bounds = Some(Covered::new(1, last));
    let select: Select = round_trip(&json!({"any": [{"roles": ["user"]}]}));
    let mut random = 0x1234_5678_9abc_def0;
    let facts: Vec<_> = (1..=last)
        .map(|ordinal| {
            if ordinal.is_multiple_of(7) {
                return Fact::Unlisted(ordinal);
            }
            let role = if ordinal.is_multiple_of(239) {
                "user"
            } else {
                "assistant"
            };
            let mut row = Message::new(ordinal, format!("m{ordinal}"), role, 1);
            let r = next_random(&mut random);
            row.at = r.is_multiple_of(2).then_some(r % 10_000);
            row.done_at = r.is_multiple_of(3).then_some(r % 5_000);
            row.thoughts = r % 3;
            row.notice = r.is_multiple_of(5);
            for i in 0..3 {
                let mut call =
                    CallCount::new(format!("tool-{:03}", next_random(&mut random) % 147), 2);
                call.failed = (r >> i) & 1;
                call.unanswered = (r >> (i + 3)) & 1;
                row.calls.push(call);
            }
            row.into()
        })
        .collect();
    let whole_request = OutlineRequest::from_ordinal(1)
        .with_select(select.clone())
        .with_stretches(true);
    let whole = page(
        facts.iter().cloned(),
        &whole_request,
        bounds,
        facts.len(),
        7,
        "grove",
    )
    .unwrap();
    assert_eq!(whole.covered, bounds);
    assert!(!whole.older && !whole.newer);
    assert!(whole
        .entries
        .iter()
        .any(|entry| matches!(entry, Entry::Stretch(s) if s.other_calls > 0)));
    assert!(whole
        .entries
        .iter()
        .any(|entry| matches!(entry, Entry::Message(_))));
    whole.check(&whole_request).unwrap();
    for backward in [false, true] {
        let mut position = if backward { last } else { 1 };
        let mut pages = Vec::new();
        loop {
            let request = if !backward {
                OutlineRequest::from_ordinal(position)
            } else if pages.is_empty() {
                OutlineRequest::newest()
            } else {
                OutlineRequest::before_ordinal(position + 1)
            }
            .with_select(select.clone())
            .with_stretches(true)
            .with_limit(1 + next_random(&mut random) % 3);
            let budget = 1 + (next_random(&mut random) % 500) as usize;
            let got = if backward {
                page(
                    facts[..position as usize].iter().rev().cloned(),
                    &request,
                    bounds,
                    budget,
                    7,
                    "grove",
                )
            } else {
                page(
                    facts[(position - 1) as usize..].iter().cloned(),
                    &request,
                    bounds,
                    budget,
                    7,
                    "grove",
                )
            }
            .unwrap();
            got.check(&request).unwrap();
            // Join wire pages, not an accumulator that still holds discarded names.
            let got: OutlinePage =
                serde_json::from_slice(&serde_json::to_vec(&got).unwrap()).unwrap();
            let covered = got.covered.unwrap();
            assert_eq!(
                if backward {
                    covered.through
                } else {
                    covered.from
                },
                position
            );
            assert_eq!(got.older, covered.from != 1);
            assert_eq!(got.newer, covered.through != last);
            assert!(covered.through - covered.from < budget as u64);
            let more = if backward { got.older } else { got.newer };
            pages.push(got.entries);
            if !more {
                break;
            }
            position = if backward {
                covered.from - 1
            } else {
                covered.through + 1
            };
        }
        assert!(pages.len() > 5);
        if backward {
            pages.reverse();
        }
        assert_eq!(
            join_entries(pages.into_iter().flatten()),
            whole.entries,
            "backward: {backward}"
        );
    }
}

#[test]
fn outline_stretch_joins_over_unlisted_positions_and_keeps_only_smallest_names() {
    let mut left = Message::new(1, "one", "assistant", 0);
    let mut right = Message::new(3, "three", "assistant", 0);
    left.at = Some(30);
    left.done_at = Some(60);
    right.at = Some(25);
    right.done_at = Some(40);
    left.calls = (1..=65)
        .rev()
        .map(|n| CallCount::new(format!("{n:02}"), 2))
        .collect();
    let mut repeated = CallCount::new("01", 3);
    repeated.failed = 1;
    repeated.unanswered = 2;
    right.calls = vec![CallCount::new("00", 1), repeated, CallCount::new("65", 4)];
    let select: Select = round_trip(&json!({"any": [{"roles": ["user"]}]}));
    let request = OutlineRequest::from_ordinal(1)
        .with_select(select)
        .with_stretches(true);
    let got = page(
        [left.into(), Fact::Unlisted(2), right.into()],
        &request,
        Some(Covered::new(1, 3)),
        3,
        0,
        "tree",
    )
    .unwrap();
    got.check(&request).unwrap();
    let [Entry::Stretch(stretch)] = got.entries.as_slice() else {
        panic!("expected one stretch")
    };
    assert_eq!(
        (
            stretch.from.ordinal,
            stretch.through.ordinal,
            stretch.messages
        ),
        (1, 3, 2)
    );
    assert_eq!((stretch.at, stretch.done_at), (Some(25), Some(60)));
    assert_eq!(stretch.calls.len(), 64);
    assert_eq!(stretch.calls[0], CallCount::new("00", 1));
    assert_eq!(
        (
            stretch.calls[1].count,
            stretch.calls[1].failed,
            stretch.calls[1].unanswered
        ),
        (5, 1, 2)
    );
    assert_eq!(stretch.calls[63], CallCount::new("63", 2));
    assert_eq!(stretch.other_calls, 8);
}
