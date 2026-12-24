//! `facts` on package entries (CONTRACT §9.29.6, `harness_move.entry_facts`).

use std::collections::BTreeSet;

use cortexkit_role_llm_runner::harness_move::{Decoder, Encoder, Entry, EntryFacts, Header};
use cortexkit_role_llm_runner::read::{HostPart, JoinedSend, ReadMessage, ToolTime};
use cortexkit_role_llm_runner::vectors::harness_move_facts::{DIR, FILES, SHA256SUMS};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn sample(name: &str) -> &'static str {
    let file = FILES.iter().find(|(file, _)| *file == name);
    file.unwrap_or_else(|| panic!("missing sample {name}")).1
}

fn package() -> (Header, Vec<Entry>) {
    let mut decoder = Decoder::new(sample("package.jsonl").as_bytes()).unwrap();
    let header = decoder.header().clone();
    let mut entries = Vec::new();
    while let Some(row) = decoder.next_entry().unwrap() {
        entries.push(row.entry);
    }
    decoder.finish().unwrap();
    (header, entries)
}

/// The row that `session.read` would serve with these facts beside a message.
fn read_row(facts: &EntryFacts) -> Value {
    let mut row = serde_json::to_value(facts).unwrap();
    row["ordinal"] = json!(7);
    row["mid"] = json!("msg-7");
    row["message"] = json!({"own": "schema"});
    row["role"] = json!("user");
    row
}

#[test]
fn sample_checksums() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-vectors")
        .join(DIR);
    let mut names: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "SHA256SUMS")
        .collect();
    names.sort();
    let listed: Vec<_> = FILES.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, listed);
    let computed: String = FILES
        .iter()
        .map(|(name, contents)| format!("{:x}  {name}\n", Sha256::digest(contents)))
        .collect();
    assert_eq!(computed, SHA256SUMS);
}

#[test]
fn package_with_every_fact_round_trips() {
    let (header, entries) = package();
    let mut encoder = Encoder::new(Vec::new(), header).unwrap();
    for entry in &entries {
        encoder.write_entry(entry).unwrap();
    }
    let written = encoder.finish().unwrap();
    let lines = |bytes: &str| -> Vec<Value> {
        bytes
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    assert_eq!(
        lines(std::str::from_utf8(&written).unwrap()),
        lines(sample("package.jsonl"))
    );

    let mut carried = BTreeSet::new();
    for facts in entries.iter().filter_map(|entry| entry.facts.as_ref()) {
        let members = serde_json::to_value(facts).unwrap();
        carried.extend(members.as_object().unwrap().keys().cloned());
    }
    let all = [
        "run",
        "written_at",
        "delivered_as",
        "rich_ui",
        "reply_method",
        "client_message_id",
        "sender",
        "send_id",
        "speaks_for",
        "notice",
        "keep",
        "created_at",
        "completed_at",
        "attribution",
        "host_frame",
        "host_frames",
        "model_fallback",
        "reply_model",
        "live_id",
        "runner_entry",
        "tool_calls",
        "reasoning_summaries",
        "notices",
        "tool_times",
        "host_parts",
        "part_orders",
        "joined_sends",
        "changed_by",
        "file_names",
    ];
    assert_eq!(carried, all.map(String::from).into());
    let unlisted = entries.last().unwrap();
    assert!(unlisted.facts.is_none());
    assert!(serde_json::to_value(unlisted)
        .unwrap()
        .get("facts")
        .is_none());
}

#[test]
fn facts_move_from_one_read_row_to_another() {
    let (_, entries) = package();
    for facts in entries.into_iter().filter_map(|entry| entry.facts) {
        let source = read_row(&facts);
        let row: ReadMessage = serde_json::from_value(source.clone()).unwrap();
        assert_eq!(EntryFacts::from_read(row).as_ref(), Some(&facts));

        // The destination's row keeps its own message, number, id, digests,
        // part keys and originals, and loses a fact that the package lacks.
        let mut own = json!({
            "ordinal": 3, "mid": "own-3", "message": {"another": "schema"}, "role": "user",
            "digest": "2b".repeat(32),
            "part_digests": [{"part": "own", "digest": "2b".repeat(32)}],
            "part_keys": ["own"],
            "originals": [{"field": "text", "value": "before", "provider": "hook"}],
        });
        let mut stale: ReadMessage = serde_json::from_value(own.clone()).unwrap();
        stale.tool_times = vec![ToolTime::new("stale")];
        stale.sender = Some("stale".into());
        stale.notice = true;
        let moved = serde_json::to_value(facts.clone().apply_to(stale)).unwrap();
        let members = serde_json::to_value(&facts).unwrap();
        own.as_object_mut()
            .unwrap()
            .extend(members.as_object().unwrap().clone());
        assert_eq!(moved, own);
    }

    // Digests, part keys, originals and display_reasoning alone aren't facts.
    let mut bare = ReadMessage::new(1, "msg-1", json!({})).with_role("user");
    bare.part_keys = Some(vec!["0".into()]);
    bare.originals = Some(Vec::new());
    bare.display_reasoning = vec![cortexkit_role_llm_runner::read::DisplayReasoning::new(
        "left_out:0",
        0,
        "An invented thought.",
    )];
    assert_eq!(EntryFacts::from_read(bare), None);
}

#[test]
fn refusal_samples() {
    let file: Value = serde_json::from_str(sample("refusals.json")).unwrap();
    for case in file["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let entries = case["entries"].as_array().unwrap();
        let last = entries.last().unwrap();
        let mut header = file["header"].clone();
        header["entries"] = json!(entries.len());
        header["through"] =
            json!({"mid": last["source_mid"], "source_entry": last["source_entry"]});
        let build = |entries: &[Value]| -> String {
            let rows = std::iter::once(&header).chain(entries);
            rows.map(|row| format!("{row}\n")).collect()
        };
        let error = Decoder::new(build(entries).as_bytes())
            .and_then(Decoder::finish)
            .expect_err(name);
        assert_eq!(json!(error.line), case["line"], "{name}");
        assert_eq!(error.reason.as_str(), case["reason"], "{name}");

        // Nothing but the facts is wrong with a case.
        let mut without = entries.clone();
        for entry in &mut without {
            entry.as_object_mut().unwrap().remove("facts");
        }
        let without = Decoder::new(build(&without).as_bytes()).and_then(Decoder::finish);
        assert_eq!(without, Ok(()), "{name}");
    }
}

#[test]
fn a_repeated_member_is_refused_at_any_depth() {
    for facts in [
        r#"{"sender":"a","sender":"b"}"#,
        r#"{"run":{"run_id":"a","run_id":"b","episode":"e","final":true}}"#,
        r#"{"tool_times":[{"tool_call_id":"a","tool_call_id":"b"}]}"#,
        r#"{"reply_model":{"provider":"sample-provider","provider":"other","model":"sample-model"}}"#,
    ] {
        let error = serde_json::from_str::<EntryFacts>(facts).unwrap_err();
        assert!(error.to_string().contains("repeats"), "{error}");
    }
}

#[test]
fn reply_model_package_facts_round_trip_and_refuse_null_or_extra_members() {
    use cortexkit_role_llm_runner::read::ReplyModel;

    let fact = ReplyModel::new("sample-provider", "sample-model").unwrap();
    let mut facts = EntryFacts::default();
    facts.reply_model = Some(fact.clone());
    let wire = serde_json::to_value(&facts).unwrap();
    assert_eq!(
        wire,
        json!({"reply_model": {"provider": "sample-provider", "model": "sample-model"}})
    );
    assert_eq!(serde_json::from_value::<EntryFacts>(wire).unwrap(), facts);
    assert!(EntryFacts::from_read(
        facts
            .clone()
            .apply_to(ReadMessage::new(1, "m", json!({})))
            .with_role("assistant")
    )
    .is_some());

    // A package refuses null where reply_model or its members would be
    // omitted, and any extra member inside reply_model, because EntryFacts
    // compares what it decoded with what it writes.
    for invalid in [
        json!({"reply_model": null}),
        json!({"reply_model": {"provider": null, "model": "sample-model"}}),
        json!({"reply_model": {"provider": "sample-provider", "model": null}}),
        json!({"reply_model": {"provider": "sample-provider"}}),
        json!({"reply_model": {"model": "sample-model"}}),
        json!({"reply_model": {"provider": "sample-provider", "model": "sample-model", "extra": 1}}),
        json!({"reply_model": {"provider": "sample-provider", "model": "sample-model", "extra": null}}),
    ] {
        assert!(
            serde_json::from_value::<EntryFacts>(invalid.clone()).is_err(),
            "{invalid}"
        );
        let entry = json!({
            "source_entry": 1, "source_mid": "msg-1", "role": "assistant",
            "parts": [{"kind": "text", "id": "a", "text": "One."}],
            "facts": invalid.clone()
        });
        let file: Value = serde_json::from_str(sample("refusals.json")).unwrap();
        let text = format!("{}\n{entry}\n", file["header"]);
        let error = Decoder::new(text.as_bytes())
            .and_then(Decoder::finish)
            .expect_err("package must refuse invalid reply_model");
        assert_eq!(
            (error.line, error.reason.as_str()),
            (2, "malformed_line"),
            "{invalid}"
        );
    }
}

#[test]
fn reply_model_in_package_is_assistant_only_and_checked_on_encode() {
    use cortexkit_role_llm_runner::read::ReplyModel;

    let fact = ReplyModel::new("sample-provider", "sample-model").unwrap();
    for (role, ok) in [
        ("assistant", true),
        ("user", false),
        ("tool", false),
        ("system", false),
    ] {
        let entry = json!({
            "source_entry": 1, "source_mid": "msg-1", "role": role,
            "parts": [{"kind": "text", "id": "a", "text": "One."}],
            "facts": {"reply_model": {"provider": "sample-provider", "model": "sample-model"}}
        });
        let file: Value = serde_json::from_str(sample("refusals.json")).unwrap();
        let mut header = file["header"].clone();
        header["through"] = json!({"mid": "msg-1", "source_entry": 1});
        let text = format!("{header}\n{entry}\n");
        if ok {
            Decoder::new(text.as_bytes())
                .and_then(Decoder::finish)
                .unwrap();
        } else {
            let error = Decoder::new(text.as_bytes())
                .and_then(Decoder::finish)
                .unwrap_err();
            assert_eq!(
                (error.line, error.reason.as_str()),
                (2, "invalid_facts"),
                "{role}"
            );
        }
    }

    // The encoder also refuses a reply_model mutated in memory to an invalid value.
    let (header, entries) = package();
    let entry = entries
        .iter()
        .find(|entry| entry.role == cortexkit_role_llm_runner::harness_move::Role::Assistant)
        .unwrap();
    let mut refused_entry = entry.clone();
    let facts = refused_entry.facts.get_or_insert_with(EntryFacts::default);
    let mut bad = fact;
    bad.provider = "Not A Provider".into();
    facts.reply_model = Some(bad);
    let mut encoder = Encoder::new(Vec::new(), header).unwrap();
    let error = encoder.write_entry(&refused_entry).unwrap_err();
    assert_eq!((error.line, error.reason.as_str()), (2, "invalid_facts"));
}

#[test]
fn a_decoder_fills_a_required_default() {
    // `indeterminate` has a default in the read reply, so leaving it out loses nothing.
    let facts: EntryFacts =
        serde_json::from_value(json!({"tool_calls": [{"tool_call_id": "call-1"}]})).unwrap();
    assert!(!facts.tool_calls[0].indeterminate);
}

#[test]
fn an_encoder_refuses_facts_that_no_reader_accepts() {
    let (header, entries) = package();
    let refused = |change: fn(&mut EntryFacts)| {
        let mut entry = entries[0].clone();
        change(entry.facts.as_mut().unwrap());
        let mut encoder = Encoder::new(Vec::new(), header.clone()).unwrap();
        let error = encoder.write_entry(&entry).unwrap_err();
        assert_eq!((error.line, error.reason.as_str()), (2, "invalid_facts"));
    };
    refused(|facts| *facts = EntryFacts::default());
    refused(|facts| facts.host_parts = vec![HostPart::new("nowhere")]);
    refused(|facts| facts.live_id = Some("live 1".into()));
    refused(|facts| facts.changed_by = vec!["hide-phones".into(), "hide-phones".into()]);
    refused(|facts| facts.joined_sends = vec![JoinedSend::new(0, 0, 4, "chat-gateway")]);
    refused(|facts| {
        facts.tool_times = vec![ToolTime::new("call-1").with_call_carrier("Not A Module")];
    });
}

#[test]
fn importers_get_what_they_may_leave_out() {
    // Contract rule `harness_move.import_leaves_out`: the destination decides
    // about these parts, so the package check has to let them through.
    let file: Value = serde_json::from_str(sample("refusals.json")).unwrap();
    let signature = json!({"provider": "p", "model": "m", "data": ""});
    let tool = |status: &str| {
        json!({"kind": "tool", "id": status, "call_id": "c", "name": "n", "input": {},
            "status": status, "approval": {"approved": false}})
    };
    let mut answered = tool("completed");
    answered["attachments"] = json!([{"kind": "opaque", "id": "a", "provider_kind": "odd"}]);
    let mut unsigned_opaque = tool("error");
    unsigned_opaque["attachments"] = json!([{"kind": "opaque", "id": "a", "provider_kind": "odd", "size": 0,
            "signature": signature}]);
    let parts = [
        json!({"kind": "opaque", "id": "o", "provider_kind": "odd"}),
        json!({"kind": "opaque", "id": "s", "provider_kind": "", "omitted": true,
            "signature": signature}),
        json!({"kind": "reasoning", "id": "bare"}),
        json!({"kind": "reasoning", "id": "empty", "text": "", "summary": "",
            "signature": signature}),
        json!({"kind": "reasoning", "id": "sealed", "seal": "encrypted"}),
        tool("denied"),
        tool("running"),
        answered,
        unsigned_opaque,
    ];
    let entry = json!({"source_entry": 1, "source_mid": "msg-1", "role": "assistant",
        "parts": parts});
    let package = format!("{}\n{entry}\n", file["header"]);
    let mut decoder = Decoder::new(package.as_bytes()).unwrap();
    let row = decoder.next_entry().unwrap().unwrap();
    assert_eq!(row.entry.parts.len(), parts.len());
    decoder.finish().unwrap();
}
