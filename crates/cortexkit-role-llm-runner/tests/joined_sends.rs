//! `live_id` and `joined_sends` on read entries and display rows (CONTRACT §4.2, §4.7).

use cortexkit_role_llm_runner::{
    attribution::{
        self,
        host_frames::{
            CLAUDE_CODE_MID_TURN as CODE, CLAUDE_CODE_MID_TURN_HEAD as HEAD,
            CLAUDE_CODE_MID_TURN_TAIL as TAIL, CLAUDE_CODE_MID_TURN_TAIL_FOLLOWED as FOLLOWED,
        },
        HostFrame,
    },
    display::{self, DisplayEntry, DisplayPart, DisplayRow, ProjectionFacts, TextPart},
    history::HistoryEntry,
    message_marks::SpeaksFor,
    read::{role, JoinedSend, ReadMessage, ReadPage},
};
use serde_json::{json, Value};

const ANTHROPIC: &str = "anthropic-messages";

fn samples() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/joined-sends.json"
    ))
    .unwrap()
}

fn cases(kind: &str) -> Vec<Value> {
    samples()[kind].as_array().unwrap().clone()
}

/// The accepted sample with two sends in one part.
fn line_break_read() -> ReadMessage {
    serde_json::from_value(cases("accepted")[0]["read"].clone()).unwrap()
}

/// The accepted sample with two framed parts after a tool result.
fn framed_read() -> ReadMessage {
    serde_json::from_value(cases("accepted")[1]["read"].clone()).unwrap()
}

fn check(read: &ReadMessage) -> Result<(), &'static str> {
    let texts = display::stored_part_texts(ANTHROPIC, &read.message).unwrap();
    read.check_joined_sends(role::USER, &texts)
}

fn row_of(profile: &str, read: &ReadMessage) -> DisplayRow {
    let mut facts = ProjectionFacts::default().with_joined_sends(&read.joined_sends);
    if !read.host_frames().is_empty() {
        facts = facts.with_host_frames(read.host_frames());
    }
    display::project_with_facts(profile, &read.message, None, &facts).unwrap()
}

#[test]
fn joined_sends_samples_decode_check_project_and_give_their_words() {
    for case in cases("accepted") {
        let name = case["name"].as_str().unwrap();
        let read: ReadMessage = serde_json::from_value(case["read"].clone()).unwrap();
        assert_eq!(json!(read), case["read"], "{name}");
        assert_eq!(check(&read), Ok(()), "{name}");

        let words: Vec<&str> = case["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|words| words.as_str().unwrap())
            .collect();
        let texts = display::stored_part_texts(ANTHROPIC, &read.message).unwrap();
        let from_read: Vec<&str> = read
            .joined_sends
            .iter()
            .map(|item| item.words(texts[item.part as usize].as_deref().unwrap()))
            .map(Option::unwrap)
            .collect();
        assert_eq!(from_read, words, "{name}");

        let row = row_of(case["profile"].as_str().unwrap(), &read);
        assert_eq!(json!(row), case["row"], "{name}");
        let decoded: DisplayRow = serde_json::from_value(case["row"].clone()).unwrap();
        assert_eq!(decoded, row, "{name}");
        assert_eq!(row.joined_send_words(None), Some(words), "{name}");
    }
}

#[test]
fn joined_sends_refused_samples_fail_where_and_why_they_say() {
    for case in cases("refused") {
        let name = case["name"].as_str().unwrap();
        let reason = case["reason"].as_str().unwrap();
        let read = serde_json::from_value::<ReadMessage>(case["read"].clone());
        let row = json!({"role":"user","text":"","joined_sends":case["read"]["joined_sends"]});
        let row = serde_json::from_value::<DisplayRow>(row);
        match case["at"].as_str().unwrap() {
            "decode" => {
                assert!(read.unwrap_err().to_string().contains(reason), "{name}");
                assert!(row.unwrap_err().to_string().contains(reason), "{name}");
            }
            "check" => {
                let read = read.unwrap();
                assert!(row.is_ok(), "{name}");
                let role = read.role.clone().unwrap();
                let texts = display::stored_part_texts(ANTHROPIC, &read.message).unwrap();
                assert_eq!(
                    read.check_joined_sends(&role, &texts),
                    Err(reason),
                    "{name}"
                );
                // A reader without the list still shows every word.
                assert!(row_of(ANTHROPIC, &read).joined_sends.is_empty(), "{name}");
            }
            other => panic!("{name}: unknown stage {other}"),
        }
    }
}

#[test]
fn joined_sends_check_names_each_broken_rule() {
    type Change = fn(&mut ReadMessage);
    let faults: [(&str, Change); 11] = [
        ("at least two items", |read| {
            read.joined_sends.truncate(1);
        }),
        ("range must not be empty", |read| {
            read.joined_sends[0].end = 0;
        }),
        ("ordered by part, then start", |read| {
            read.joined_sends.reverse();
        }),
        ("ordered by part, then start", |read| {
            read.joined_sends[0].part = 1;
        }),
        ("must not overlap", |read| {
            read.joined_sends[1].start = read.joined_sends[0].end - 1;
        }),
        ("reaches past the text", |read| {
            read.joined_sends[1].end += 1;
        }),
        ("name a stored text part", |read| {
            read.joined_sends[1].part = 1;
        }),
        ("between characters", |read| {
            // One byte into the "ü" of "Prüf".
            read.joined_sends[0].start = 3;
        }),
        ("only on a user entry", |read| {
            read.role = Some(role::ASSISTANT.into());
        }),
        ("sender must not be empty", |read| {
            read.joined_sends[0].sender = String::new();
        }),
        ("own send members must name one", |read| {
            read.send_id = Some("send-other".into());
        }),
    ];
    assert_eq!(check(&line_break_read()), Ok(()));
    for (reason, change) in faults {
        let mut read = line_break_read();
        change(&mut read);
        let error = check(&read).expect_err(reason);
        assert!(error.contains(reason), "{reason}: {error}");
    }
    let read = line_break_read();
    let texts = display::stored_part_texts(ANTHROPIC, &read.message).unwrap();
    for other in ["assistant", "tool", "system", "synthetic", "future_role"] {
        assert!(read.check_joined_sends(other, &texts).is_err(), "{other}");
    }
    // Ranges may touch: the host need not write anything between two sends.
    let mut touching = line_break_read();
    touching.joined_sends[1].start = touching.joined_sends[0].end;
    assert_eq!(check(&touching), Ok(()));
}

#[test]
fn joined_sends_entry_names_one_whole_send() {
    // Each member on its own has to come from the same item.
    type Change = fn(&mut ReadMessage);
    let changes: [Change; 5] = [
        |read| read.sender = None,
        |read| read.send_id = None,
        |read| read.client_message_id = Some("phone_tests".into()),
        |read| read.speaks_for = Some(SpeaksFor::new("agent-1")),
        |read| read.notice = true,
    ];
    for change in changes {
        let mut read = line_break_read();
        change(&mut read);
        assert!(check(&read).unwrap_err().contains("must name one"));
    }
    // The list doesn't say which send was handed over first, so the check can't
    // tell that this is the second one.
    let mut read = line_break_read();
    read.send_id = Some("send-tests".into());
    read.client_message_id = Some("phone_tests".into());
    assert_eq!(check(&read), Ok(()));
}

#[test]
fn joined_sends_a_framed_part_has_one_item_with_exactly_its_words() {
    type Change = fn(&mut ReadMessage);
    let faults: [(&str, Change); 6] = [
        ("exactly the words inside", |read| {
            read.joined_sends[0].start += 1;
        }),
        ("exactly the words inside", |read| {
            read.joined_sends[1].end += 1;
        }),
        ("exactly one item", |read| {
            // Two sends in the first frame.
            let end = read.joined_sends[0].end;
            read.joined_sends[0].end = 60;
            read.joined_sends[1] = JoinedSend::new(1, 60, end, "notes-app");
        }),
        ("exactly one item", |read| {
            // Two sends in the first frame, one in the second.
            let mut rest = read.joined_sends[0].clone();
            read.joined_sends[0].end = 60;
            rest.start = 60;
            read.joined_sends.insert(1, rest);
        }),
        ("exactly one item", |read| {
            // The second frame has none, though the list has two items.
            read.message["content"][0] = json!({"type":"text","text":"more"});
            read.joined_sends[1] = read.joined_sends[0].clone();
            read.joined_sends[0] = JoinedSend::new(0, 0, 4, "notes-app");
        }),
        ("name a stored text part", |read| {
            // Part 0 is a tool result, whose text isn't a part's own.
            read.joined_sends[0].part = 0;
        }),
    ];
    assert_eq!(check(&framed_read()), Ok(()));
    for (reason, change) in faults {
        let mut read = framed_read();
        change(&mut read);
        let error = check(&read).expect_err(reason);
        assert!(error.contains(reason), "{reason}: {error}");
    }
    // The rule counts recorded bytes, so it also holds for a frame code that
    // this version doesn't know.
    let mut read = framed_read();
    for frame in read.host_frames.as_mut().unwrap() {
        frame.code = "future_frame".into();
    }
    assert_eq!(check(&read), Ok(()));
    read.joined_sends[0].start += 1;
    assert!(check(&read).is_err());
    // The older single-frame member counts too.
    let mut read = framed_read();
    let frames = read.host_frames.take().unwrap();
    read.host_frame = Some(frames[0].clone());
    assert_eq!(check(&read), Ok(()));
    read.joined_sends[0].start += 1;
    assert!(check(&read).is_err());
}

#[test]
fn joined_sends_decoding_refuses_each_invalid_member() {
    let valid = json!({"part":0,"start":0,"end":4,"sender":"chat-app"});
    let second = json!({"part":1,"start":0,"end":4,"sender":"chat-app"});
    let decode = |first: &Value| {
        let read = json!({"ordinal":1,"mid":"m","message":{},"joined_sends":[first, second]});
        let row = json!({"role":"user","text":"","joined_sends":[first, second]});
        let read = serde_json::from_value::<ReadMessage>(read);
        let row = serde_json::from_value::<DisplayRow>(row);
        assert_eq!(read.is_ok(), row.is_ok(), "{first}");
        read
    };
    assert!(decode(&valid).is_ok());
    for (member, invalid) in [
        ("part", json!(-1)),
        ("part", json!("0")),
        ("part", json!(null)),
        ("start", json!(4)),
        ("start", json!(5)),
        ("start", json!(-1)),
        ("end", json!(0)),
        ("end", json!(null)),
        ("sender", json!(null)),
        ("sender", json!("")),
        ("send_id", json!(7)),
        ("client_message_id", json!(7)),
        ("speaks_for", json!("agent-1")),
        ("speaks_for", json!({"name":"Ada"})),
        ("speaks_for", json!({"agent_id":7})),
        ("notice", json!(null)),
        ("notice", json!("true")),
    ] {
        let mut item = valid.clone();
        item[member] = invalid;
        assert!(decode(&item).is_err(), "{item}");
    }
    for member in ["part", "start", "end", "sender"] {
        let mut item = valid.clone();
        item.as_object_mut().unwrap().remove(member);
        assert!(decode(&item).is_err(), "{member} is required");
    }
    // Later members are ignored on a read, as on its neighbours.
    let mut item = valid.clone();
    item["future"] = json!(true);
    item["notice"] = json!(false);
    let read = decode(&item).unwrap();
    assert_eq!(json!(read.joined_sends[0]), valid);

    for list in [json!([]), json!(null), json!([valid]), json!({})] {
        let read = json!({"ordinal":1,"mid":"m","message":{},"joined_sends":list});
        assert!(serde_json::from_value::<ReadMessage>(read).is_err());
    }
}

#[test]
fn joined_sends_ids_decode_like_the_entrys_own_and_are_checked_afterwards() {
    let decode = |member: &str, value: &Value| {
        let mut own = json!({"ordinal":1,"mid":"m","message":{"role":"user","content":"one two"}});
        own[member] = value.clone();
        let own = serde_json::from_value::<ReadMessage>(own.clone()).map(|_| own);
        let mut first = json!({"part":0,"start":0,"end":3,"sender":"chat-app"});
        first[member] = value.clone();
        let list = json!({"ordinal":1,"mid":"m","message":{"role":"user","content":"one two"},
            "joined_sends":[first, {"part":0,"start":4,"end":7,"sender":"chat-app"}]});
        (own.is_ok(), serde_json::from_value::<ReadMessage>(list))
    };
    for sender in ["reserved:chat-app", "Chat App", &"a".repeat(300)] {
        let (own, list) = decode("sender", &json!(sender));
        assert!(own, "{sender}");
        let mut list = list.unwrap();
        list.sender = Some(sender.into());
        assert_eq!(check(&list), Ok(()), "{sender}");
    }
    for (member, value) in [
        ("send_id", json!("")),
        ("client_message_id", json!("")),
        ("client_message_id", json!("has space")),
        ("client_message_id", json!("a".repeat(65))),
        ("speaks_for", json!({"agent_id":""})),
        ("speaks_for", json!({"agent_id":"é"})),
        ("speaks_for", json!({"agent_id":"agent-1","name":""})),
        (
            "speaks_for",
            json!({"agent_id":"agent-1","name":"a".repeat(65)}),
        ),
    ] {
        let (own, list) = decode(member, &value);
        assert!(own, "{member}: {value}");
        let reason = check(&list.unwrap()).expect_err(member);
        assert!(
            reason.starts_with(&format!("joined_sends.{member}")),
            "{reason}"
        );
    }
}

#[test]
fn joined_sends_words_need_a_whole_range_of_whole_characters() {
    let text = "aé🚀z";
    let words = |start, end| {
        JoinedSend::new(0, start, end, "chat-app")
            .words(text)
            .map(str::to_owned)
    };
    assert_eq!(words(0, 1).as_deref(), Some("a"));
    assert_eq!(words(1, 3).as_deref(), Some("é"));
    assert_eq!(words(3, 7).as_deref(), Some("🚀"));
    assert_eq!(words(0, 8).as_deref(), Some(text));
    for (start, end) in [(2, 3), (1, 2), (3, 5), (4, 7)] {
        assert_eq!(words(start, end), None, "{start}..{end} cuts a character");
    }
    for (start, end) in [(0, 0), (8, 8), (3, 1), (0, 9), (9, 12), (0, u64::MAX)] {
        assert_eq!(words(start, end), None, "{start}..{end}");
    }
}

/// One body of each pinned profile with `text` as a stored part, and that
/// part's index.
fn bodies(text: &str) -> Vec<(&'static str, Value, u32)> {
    vec![
        (ANTHROPIC, json!({"role":"user","content":text}), 0),
        (
            ANTHROPIC,
            json!({"role":"user","content":[
                {"type":"text","text":"first"},{"type":"text","text":text}]}),
            1,
        ),
        (
            "opencode-aisdk",
            json!({"info":{"role":"user"},"parts":[
                {"id":"prt_a","type":"text","text":"first"},
                {"id":"prt_b","type":"text","text":text}]}),
            1,
        ),
        ("opencode-v2", json!({"type":"user","text":text}), 0),
        (
            "opencode-v2",
            json!({"type":"user","skills":[{"text":"a skill"}],"text":text}),
            1,
        ),
        (
            "pi",
            json!({"type":"message","message":{"role":"user","content":text}}),
            0,
        ),
        (
            "gemini-steps",
            json!({"id":"s1","kind":"prompt","role":"user","parts":[{"text":"first"},{"text":text}]}),
            1,
        ),
    ]
}

#[test]
fn joined_sends_and_live_id_leave_every_profiles_row_as_it_was() {
    let text = "Grüße 🌍\nsecond one";
    let split = "Grüße 🌍".len() as u64;
    for (profile, body, part) in bodies(text) {
        let items = [
            JoinedSend::new(part, 0, split, "chat-app").with_send_id("send-1"),
            JoinedSend::new(part, split + 1, text.len() as u64, "scheduler").with_notice(true),
        ];
        let facts = ProjectionFacts::default()
            .with_live_id("live-1")
            .with_joined_sends(&items);
        let mut row = display::project_with_facts(profile, &body, None, &facts).unwrap();
        assert_eq!(
            row.joined_send_words(None),
            Some(vec!["Grüße 🌍", "second one"]),
            "{profile}"
        );
        assert_eq!(row.joined_sends, items, "{profile}");
        assert_eq!(row.live_id.as_deref(), Some("live-1"), "{profile}");
        row.joined_sends.clear();
        row.live_id = None;
        assert_eq!(row, display::project(profile, &body, None).unwrap());
    }
}

#[test]
fn joined_sends_words_come_from_the_part_with_the_served_key() {
    // Two framed parts between ones that a row leaves out, with runner keys.
    let framed = |words: &str, tail: &str| format!("{HEAD}{words}{tail}");
    let stored = [framed("erste 🗝", FOLLOWED), framed("zweite", TAIL)];
    let body = json!({"info":{"role":"user"},"parts":[
        {"type":"step-start"},
        {"type":"text","text":stored[0]},
        {"type":"text","text":"plain words"},
        {"type":"text","text":stored[1]},
    ]});
    let frames = [
        HostFrame::verified(1, CODE, &stored[0]).unwrap(),
        HostFrame::verified(3, CODE, &stored[1]).unwrap(),
    ];
    let range = |part, words: &str| JoinedSend::new(part, 52, 52 + words.len() as u64, "chat-app");
    let items = [
        range(1, "erste 🗝"),
        JoinedSend::new(2, 0, 5, "chat-app"),
        JoinedSend::new(2, 6, 11, "chat-app"),
        range(3, "zweite"),
    ];
    let keys = ["skip", "one", "two", "three"].map(str::to_owned);
    let facts = ProjectionFacts::default()
        .with_host_frames(&frames)
        .with_part_keys(&keys)
        .with_joined_sends(&items);
    let row = display::project_with_facts("opencode-aisdk", &body, None, &facts).unwrap();
    assert_eq!(row.host_frames(), frames);
    let words = ["erste 🗝", "plain", "words", "zweite"];
    // With the entry's stored keys, and with those published for the row, which
    // add the keys of each frame's head and tail.
    assert_eq!(row.joined_send_words(Some(&keys)).unwrap(), words);
    let raw = HistoryEntry::new(1, "m1", 5, body).with_part_keys(keys.to_vec());
    let shown = DisplayEntry::from_history(&raw, row);
    assert_eq!(shown.part_keys.as_ref().unwrap().len(), 8);
    let published = shown.part_keys.as_deref();
    assert_eq!(shown.row.joined_send_words(published).unwrap(), words);
}

#[test]
fn joined_sends_words_skip_a_hidden_relay_header() {
    let header = attribution::header("chat-app");
    let stored = format!("{header}hallo ü\nzweite");
    let relay = attribution::verified(0, "chat-app", &stored).unwrap();
    let start = header.len() as u64;
    let middle = start + "hallo ü".len() as u64;
    let items = |from| {
        [
            JoinedSend::new(0, from, middle, "chat-app"),
            JoinedSend::new(0, middle + 1, stored.len() as u64, "chat-app"),
        ]
    };
    let project = |items: &[JoinedSend]| {
        let facts = ProjectionFacts::default()
            .with_attribution(&relay)
            .with_joined_sends(items);
        let body = json!({"role":"user","content":stored});
        display::project_with_facts(ANTHROPIC, &body, None, &facts).unwrap()
    };
    let row = project(&items(start));
    assert_eq!(row.text, "hallo ü\nzweite");
    assert_eq!(row.joined_send_words(None).unwrap(), ["hallo ü", "zweite"]);
    // The header is never a send's own words, and the row doesn't show it.
    assert_eq!(project(&items(0)).joined_send_words(None), None);
}

#[test]
fn joined_sends_words_are_all_there_or_none() {
    let row = row_of(ANTHROPIC, &framed_read());
    assert!(row.joined_send_words(None).is_some());
    assert_eq!(
        DisplayRow::new("user", row.parts.clone()).joined_send_words(None),
        None,
        "a row without a list"
    );
    let mut lost_edge = row.clone();
    lost_edge.parts.remove(1);
    assert_eq!(lost_edge.joined_send_words(None), None);
    let mut lost_words = row.clone();
    lost_words.parts[5] = DisplayPart::Text(TextPart::new("2", ""));
    assert_eq!(lost_words.joined_send_words(None), None);
    let mut short = row_of(ANTHROPIC, &line_break_read());
    let DisplayPart::Text(text) = &mut short.parts[0] else {
        panic!("a text part")
    };
    text.text.truncate(10);
    assert_eq!(short.joined_send_words(None), None);
}

#[test]
fn projection_refuses_malformed_facts_and_leaves_out_a_list_that_does_not_fit() {
    let read = line_break_read();
    let one = &read.joined_sends[..1];
    let facts = ProjectionFacts::default().with_joined_sends(one);
    assert!(facts.check().unwrap_err().contains("at least two"));
    assert!(display::project_with_facts(ANTHROPIC, &read.message, None, &facts).is_err());
    let facts = ProjectionFacts::default().with_live_id("live 1");
    assert!(facts.check().unwrap_err().contains("live_id"));
    assert!(display::project_with_facts(ANTHROPIC, &read.message, None, &facts).is_err());

    let plain = display::project(ANTHROPIC, &read.message, None).unwrap();
    let mut past = read.clone();
    past.joined_sends[1].end += 1;
    assert_eq!(row_of(ANTHROPIC, &past), plain);
    let empty = ProjectionFacts::default().with_joined_sends(&[]);
    assert_eq!(
        display::project_with_facts(ANTHROPIC, &read.message, None, &empty).unwrap(),
        plain
    );
}

#[test]
fn live_id_follows_the_live_form_on_entries_and_rows() {
    let read = |id: Value| {
        serde_json::from_value::<ReadMessage>(
            json!({"ordinal":1,"mid":"m","message":{},"live_id":id}),
        )
    };
    let row = |id: Value| {
        serde_json::from_value::<DisplayRow>(json!({"role":"assistant","text":"","live_id":id}))
    };
    for valid in ["!", "live-1", &"~".repeat(128)] {
        assert_eq!(read(json!(valid)).unwrap().live_id.as_deref(), Some(valid));
        assert_eq!(row(json!(valid)).unwrap().live_id.as_deref(), Some(valid));
    }
    for invalid in ["", "live 1", "live-é", "live\n", &"x".repeat(129)] {
        for error in [
            read(json!(invalid)).unwrap_err(),
            row(json!(invalid)).unwrap_err(),
        ] {
            assert!(error.to_string().contains("live_id"), "{invalid:?}");
        }
    }
    assert!(read(json!(7)).is_err());
    // An explicit null decodes as absent, like the other optional members.
    assert_eq!(read(Value::Null).unwrap().live_id, None);
}

#[test]
fn live_id_sample_changes_nothing_else_on_the_page() {
    let file: Value = serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/read-display-facts.json"
    ))
    .unwrap();
    let mut page: ReadPage = serde_json::from_value(file["live_id_page"].clone()).unwrap();
    assert_eq!(json!(page), file["live_id_page"]);
    assert_eq!(
        page.messages[0].live_id.take().as_deref(),
        Some("live-7f3a")
    );
    let plain: ReadPage = serde_json::from_value(file["assistant_page"].clone()).unwrap();
    assert_eq!(
        serde_json::to_vec(&page).unwrap(),
        serde_json::to_vec(&plain).unwrap()
    );
}

#[test]
fn both_facts_are_absent_by_default_and_from_raw_history() {
    let plain = ReadMessage::new(1, "m1", json!({"role":"user","content":"one two"}));
    let row = display::project(ANTHROPIC, &plain.message, None).unwrap();
    for wire in [json!(plain), json!(row)] {
        assert!(wire.get("live_id").is_none());
        assert!(wire.get("joined_sends").is_none());
    }
    let read = plain
        .with_written_at(5)
        .with_live_id("live-1")
        .with_joined_sends(vec![
            JoinedSend::new(0, 0, 3, "chat-app").with_client_message_id("phone_1"),
            JoinedSend::new(0, 4, 7, "chat-app")
                .with_speaks_for(SpeaksFor::new("agent-1").with_name("Ada")),
        ]);
    let built = json!(read);
    assert_eq!(
        serde_json::from_value::<ReadMessage>(built).unwrap(),
        read,
        "setters give what decoding accepts"
    );
    // Raw history has no display-facts flag, and both need it.
    let history = json!(HistoryEntry::from_read(read).unwrap());
    assert!(history.get("live_id").is_none());
    assert!(history.get("joined_sends").is_none());
}
