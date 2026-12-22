use std::io::{self, BufRead, BufReader, Cursor, Read, Write};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use cortexkit_role_llm_runner::harness_move::{
    CodecError, DecodedEntry, Decoder, Encoder, ErrorReason as Why, Header, OriginalSlot,
    OutputFormat, Part, Role, Seal, ToolPart,
};
use cortexkit_role_llm_runner::tool_result_limit::ResultCut;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const EXAMPLE: &[u8] = include_bytes!("fixtures/harness-move-v1.jsonl");

fn rows() -> Vec<Value> {
    EXAMPLE
        .strip_suffix(b"\n")
        .unwrap()
        .split(|&byte| byte == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

fn jsonl(rows: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, row).unwrap();
        bytes.push(b'\n');
    }
    bytes
}

fn decode(bytes: &[u8]) -> (Header, Vec<DecodedEntry>) {
    let mut decoder = Decoder::new(BufReader::with_capacity(2, Cursor::new(bytes))).unwrap();
    assert_eq!((decoder.lines_read(), decoder.entries_read()), (1, 0));
    let header = decoder.header().clone();
    let mut entries = Vec::new();
    while let Some(entry) = decoder.next_entry().unwrap() {
        entries.push(entry);
        assert_eq!(decoder.entries_read(), entries.len() as u64);
        assert_eq!(decoder.lines_read(), entries.len() as u64 + 1);
    }
    decoder.finish().unwrap();
    (header, entries)
}

fn round_trip(bytes: &[u8]) -> (Header, Vec<DecodedEntry>) {
    let (header, entries) = decode(bytes);
    let mut encoder = Encoder::new(Vec::new(), header.clone()).unwrap();
    assert_eq!((encoder.lines_written(), encoder.entries_written()), (1, 0));
    for row in &entries {
        encoder.write_entry(&row.entry).unwrap();
    }
    assert_eq!(encoder.lines_written(), entries.len() as u64 + 1);
    assert_eq!(encoder.entries_written(), entries.len() as u64);
    let encoded = encoder.finish().unwrap();
    assert_eq!((header.clone(), entries.clone()), decode(&encoded));
    (header, entries)
}

fn refusal(bytes: &[u8], line: u64, reason: Why) {
    let error = Decoder::new(bytes).and_then(Decoder::finish).unwrap_err();
    assert_reason(error, line, reason);
}

fn assert_reason(error: CodecError, line: u64, reason: Why) {
    assert_eq!((error.line, error.reason), (line, reason));
}

fn tool(entry: &DecodedEntry, index: usize) -> &ToolPart {
    let Part::Tool(tool) = &entry.entry.parts[index] else {
        panic!("expected a tool")
    };
    tool
}

fn call(slot: &OriginalSlot) -> (u64, &str) {
    let OriginalSlot::Result(call) = slot else {
        panic!("expected a result slot")
    };
    (call.source_entry, &call.part_id)
}

#[test]
fn harness_move_codec_draft_round_trip() {
    let (header, entries) = round_trip(EXAMPLE);
    assert_eq!(
        (header.through.mid.as_str(), header.through.source_entry),
        ("m5", 5)
    );
    assert_eq!(
        (header.media.count, header.media.bytes, entries.len()),
        (1, 3, 5)
    );
    assert_eq!(
        entries[0].slots,
        [
            OriginalSlot::Part(0),
            OriginalSlot::Part(1),
            OriginalSlot::Part(2)
        ]
    );
    assert!(matches!(&entries[0].entry.parts[1], Part::Text(p) if p.host_written));
    assert!(matches!(&entries[1].entry.parts[0], Part::Reasoning(p)
        if p.seal == Seal::Encrypted && p.text.is_none() && p.signature.as_ref().unwrap().data == "AQID"));
    let result = tool(&entries[1], 1);
    assert_eq!(result.cut, Some(ResultCut::new(1, 4)));
    assert_eq!(
        result.output.as_deref(),
        Some("abc\n[The runner cut this result: 1 more line (4 bytes) was left out.]")
    );
    assert_eq!(result.call_id, tool(&entries[3], 0).call_id);
    assert!(entries[2].entry.parts.is_empty());
    assert!(entries[4].entry.parts.is_empty());
    assert_eq!(entries[2].entry.role, Role::Tool);
    assert_eq!(call(&entries[2].slots[0]), (2, "p3"));
    assert_eq!(call(&entries[2].slots[1]), (2, "p2"));
    assert_eq!(call(&entries[4].slots[0]), (4, "p2"));
}

#[test]
fn harness_move_codec_reasoning_payloads_match_the_readme_after_one_decode() {
    const PACKAGE: &[u8] = include_bytes!("fixtures/harness-move-reasoning-v1/package.jsonl");
    const README: &str = include_str!("fixtures/harness-move-reasoning-v1/README.md");
    const SHA256SUMS: &str = include_str!("fixtures/harness-move-reasoning-v1/SHA256SUMS");
    assert_eq!(
        format!(
            "{:x}  README.md\n{:x}  package.jsonl\n",
            Sha256::digest(README),
            Sha256::digest(PACKAGE)
        ),
        SHA256SUMS
    );

    let (_, entries) = round_trip(PACKAGE);
    let parts: Vec<_> = entries
        .iter()
        .flat_map(|row| &row.entry.parts)
        .map(|part| {
            let Part::Reasoning(part) = part else {
                panic!("expected a reasoning part")
            };
            part
        })
        .collect();
    assert_eq!(parts.len(), 7);
    let signed: Vec<_> = parts
        .iter()
        .filter_map(|part| part.signature.as_ref().map(|signature| (*part, signature)))
        .collect();
    let expected: Vec<_> = README
        .lines()
        .filter_map(|line| {
            line.strip_prefix("| `")?
                .strip_suffix("` |")?
                .split_once("` | `")
        })
        .collect();
    let providers = [
        "anthropic",
        "anthropic",
        "google",
        "openai",
        "openai",
        "openrouter",
    ];
    assert_eq!(signed.len(), providers.len());
    assert_eq!(expected.len(), providers.len());
    for (((part, signature), (id, payload)), provider) in
        signed.into_iter().zip(expected).zip(providers)
    {
        assert_eq!(part.id, id);
        assert_eq!(signature.provider, provider, "{id}");
        let bytes = STANDARD.decode(&signature.data).unwrap();
        assert_eq!(bytes, payload.as_bytes(), "{id}");
        let (item_id, summary, encrypted_content) = match id {
            "openai-item" => (
                "rs_fixture_single",
                json!([{"type":"summary_text","text":"Compare the colors."}]),
                "fixture-encrypted-single",
            ),
            "openai-split-first" => (
                "rs_fixture_split",
                json!([{"type":"summary_text","text":"Start with red."},{"type":"summary_text","text":"Compare with blue."}]),
                "fixture-encrypted-latest",
            ),
            _ => continue,
        };
        let item: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(item["type"], "reasoning", "{id}");
        assert_eq!(item["id"], item_id, "{id}");
        assert_eq!(item["summary"], summary, "{id}");
        assert_eq!(item["encrypted_content"], encrypted_content, "{id}");
    }

    let [Part::Reasoning(first), Part::Reasoning(second)] = entries[3].entry.parts.as_slice()
    else {
        panic!("expected both parts of the OpenAI item in one entry")
    };
    assert_eq!(first.id, "openai-split-first");
    assert!(first.signature.is_some());
    assert_eq!(second.id, "openai-split-second");
    assert_eq!(second.summary.as_deref(), Some("Compare with blue."));
    assert!(second.signature.is_none());
}

#[test]
fn harness_move_codec_mixed_slots_gaps_and_empty_rows() {
    let mut input = rows();
    input[2]["parts"][1]["result_index"] = json!(2);
    input[3]["role"] = json!("user");
    input[3]["parts"] = json!([{"id":"p2","kind":"text","text":"middle"}]);
    input[4]["source_entry"] = json!(9);
    input[4]["parts"][0]
        .as_object_mut()
        .unwrap()
        .remove("result_entry");
    input[4]["parts"][0]
        .as_object_mut()
        .unwrap()
        .remove("result_index");
    input[5]["source_entry"] = json!(42);
    input[0]["through"]["source_entry"] = json!(42);
    let (_, entries) = round_trip(&jsonl(&input));
    assert_eq!(
        entries
            .iter()
            .map(|row| row.entry.source_entry)
            .collect::<Vec<_>>(),
        [1, 2, 3, 9, 42]
    );
    assert_eq!(entries[2].entry.role, Role::User);
    assert_eq!(call(&entries[2].slots[0]), (2, "p3"));
    assert_eq!(entries[2].slots[1], OriginalSlot::Part(0));
    assert_eq!(call(&entries[2].slots[2]), (2, "p2"));
    assert_eq!(entries[3].slots, [OriginalSlot::Part(0)]);
    assert!(tool(&entries[3], 0).result_slot().unwrap().is_none());
    assert!(entries[4].entry.parts.is_empty() && entries[4].slots.is_empty());
}

#[test]
fn harness_move_codec_full_content_and_distinct_media() {
    let mut input = rows();
    input[0]["summary"] = json!({"provider_shape": [true, null]});
    input[1]["at_ms"] = json!(18);
    input[1]["run"] = json!("test-run");
    input[1]["parts"][2]["name"] = json!("synthetic.txt");
    let reference = json!({"kind":"file","media_ref":"f1","mime":"text/plain","bytes":3,
        "sha256": input[1]["parts"][2]["sha256"]});
    let mut attachment = reference.clone();
    attachment["id"] = json!("a1");
    attachment["duration_ms"] = json!(0);
    let parts = input[2]["parts"].as_array_mut().unwrap();
    parts[0]["summary"] = json!("only a note");
    parts[1]["delivered"] = json!([{"sender":"example","template":"example","text":"note",
        "text_bytes":4,"send_id":"send-1","forms":["tool_result"]}]);
    for field in ["output", "output_format", "cut"] {
        parts[1].as_object_mut().unwrap().remove(field);
    }
    parts[1]["output_parts"] =
        json!([{"kind":"text","text":"Before"},reference,{"kind":"text","text":"After"}]);
    parts[2]["output"] = json!(" \"é\" ");
    parts[2]["output_format"] = json!("json");
    parts[2]["output_bytes"] = json!(6);
    parts[2]["attachments"] =
        json!([attachment,{"id":"a2","kind":"opaque","provider_kind":"example.result","size":3}]);
    parts.push(
        json!({"id":"o1","kind":"opaque","omitted":true,"provider_kind":"example.opaque","size":2}),
    );
    parts.push(
        json!({"id":"t1","kind":"tool","call_id":"hosted","name":"search","input":null,
        "provider_executed":true,"status":"denied","approval":{"approved":false,"reason":"test"}}),
    );
    let (header, entries) = round_trip(&jsonl(&input));
    assert_eq!(header.summary.as_ref(), Some(&input[0]["summary"]));
    assert_eq!((header.media.count, header.media.bytes), (1, 3));
    assert_eq!(entries[0].entry.at_ms, Some(18));
    assert_eq!(entries[0].entry.run.as_deref(), Some("test-run"));
    assert_eq!(tool(&entries[1], 1).output_parts.as_ref().unwrap().len(), 3);
    assert_eq!(tool(&entries[1], 2).output_format, Some(OutputFormat::Json));
    assert_eq!(tool(&entries[1], 2).output.as_deref(), Some(" \"é\" "));
    assert_eq!(serde_json::to_value(&entries[1].entry).unwrap(), input[2]);
}

#[test]
fn harness_move_codec_line_framing_and_header_refusals() {
    refusal(b"", 1, Why::MissingHeader);
    refusal(
        EXAMPLE.strip_suffix(b"\n").unwrap(),
        6,
        Why::InvalidLineEnding,
    );
    let mut broken = EXAMPLE.to_vec();
    broken.extend(b"\n");
    refusal(&broken, 7, Why::MalformedLine);
    let crlf = std::str::from_utf8(EXAMPLE).unwrap().replace('\n', "\r\n");
    refusal(crlf.as_bytes(), 1, Why::InvalidLineEnding);
    let mut invalid_utf8 = EXAMPLE.to_vec();
    invalid_utf8[2] = 0xff;
    refusal(&invalid_utf8, 1, Why::MalformedLine);
    for (field, value, reason) in [
        ("format", json!("unsupported"), Why::UnsupportedFormat),
        ("entries", json!(6), Why::EntryCountMismatch),
        ("entries", json!(4), Why::EntryCountMismatch),
        (
            "media",
            json!({"count":0,"bytes":3}),
            Why::MediaCountMismatch,
        ),
        (
            "media",
            json!({"count":1,"bytes":6}),
            Why::MediaBytesMismatch,
        ),
        (
            "through",
            json!({"mid":"wrong","source_entry":5}),
            Why::ThroughMismatch,
        ),
        (
            "through",
            json!({"mid":"m5","source_entry":6}),
            Why::ThroughMismatch,
        ),
        (
            "through",
            json!({"mid":"m4","source_entry":4}),
            Why::ResultBeyondThrough,
        ),
    ] {
        let mut input = rows();
        input[0][field] = value;
        let line = if reason == Why::ResultBeyondThrough {
            5
        } else {
            1
        };
        refusal(&jsonl(&input), line, reason);
    }
    let mut input = rows();
    input[0]["source"]["harness"] = json!("Invalid");
    refusal(&jsonl(&input), 1, Why::InvalidHarness);
    let mut input = rows();
    input[5]["source_entry"] = json!(7);
    refusal(&jsonl(&input), 6, Why::EntryBeyondThrough);
}

#[test]
fn harness_move_codec_source_order_and_part_identity_refusals() {
    for (index, ordinal) in [(1, 0), (3, 2), (3, 1)] {
        let mut input = rows();
        input[index]["source_entry"] = json!(ordinal);
        refusal(&jsonl(&input), index as u64 + 1, Why::EntryOrder);
    }
    let mut input = rows();
    input[2]["parts"][1]["id"] = json!("p3");
    refusal(&jsonl(&input), 3, Why::DuplicatePartId);
}

#[test]
fn harness_move_codec_invalid_slot_ownership() {
    for (field, value, reason) in [
        ("result_entry", json!(1), Why::ResultNotLater),
        ("result_entry", json!(2), Why::ResultNotLater),
        ("result_entry", json!(6), Why::ResultBeyondThrough),
        ("result_index", json!(0), Why::DuplicateResultSlot),
        ("result_index", json!(2), Why::ResultSlotOutOfRange),
        ("result_index", json!(u64::MAX), Why::ResultSlotOutOfRange),
    ] {
        let mut input = rows();
        input[2]["parts"][1][field] = value;
        let line = if reason == Why::ResultSlotOutOfRange {
            4
        } else {
            3
        };
        refusal(&jsonl(&input), line, reason);
    }
    for field in ["result_entry", "result_index"] {
        let mut input = rows();
        input[2]["parts"][1].as_object_mut().unwrap().remove(field);
        refusal(&jsonl(&input), 3, Why::IncompleteResultSlot);
    }
    let mut input = rows();
    input.remove(3);
    refusal(&jsonl(&input), 3, Why::MissingResultTarget);
    let mut input = rows();
    input.pop();
    refusal(&jsonl(&input), 5, Why::MissingResultTarget);
    let mut input = rows();
    input[4]["parts"][0]["result_index"] = json!(2);
    input[2]["parts"][1]["result_entry"] = json!(5);
    input[2]["parts"][1]["result_index"] = json!(2);
    refusal(&jsonl(&input), 5, Why::DuplicateResultSlot);
}

#[test]
fn harness_move_codec_result_representations() {
    let mut input = rows();
    let example_tool = input[2]["parts"][2].clone();
    for offending in ["output", "output_format", "output_bytes", "attachments"] {
        let mut part = example_tool.clone();
        part["output_parts"] = json!([{"kind":"text","text":"ordered"}]);
        let fields = part.as_object_mut().unwrap();
        fields.remove("output");
        fields.remove("output_format");
        fields.insert(
            offending.to_owned(),
            match offending {
                "output" => json!("text"),
                "output_format" => json!("text"),
                "output_bytes" => json!(0),
                _ => json!([]),
            },
        );
        input[2]["parts"][2] = part;
        refusal(&jsonl(&input), 3, Why::ConflictingOutput);
    }
    for omitted in ["output", "output_format"] {
        let mut part = example_tool.clone();
        part.as_object_mut().unwrap().remove(omitted);
        input[2]["parts"][2] = part;
        refusal(&jsonl(&input), 3, Why::IncompleteOutput);
    }
    for (field, value, reason) in [
        ("output_format", json!("json"), Why::InvalidJsonOutput),
        ("output_format", json!("guess"), Why::MalformedLine),
        ("output_bytes", json!(0), Why::OutputBytesMismatch),
        ("status", json!("running"), Why::RunningResult),
    ] {
        input[2]["parts"][2] = example_tool.clone();
        input[2]["parts"][2][field] = value;
        refusal(&jsonl(&input), 3, reason);
    }
    input[2]["parts"][2] = example_tool;
    input[2]["parts"][2]["output"] = json!("\"abc\"");
    let (_, entries) = round_trip(&jsonl(&input));
    assert_eq!(tool(&entries[1], 2).output_format, Some(OutputFormat::Text));
    input[2]["parts"][2]
        .as_object_mut()
        .unwrap()
        .remove("output");
    input[2]["parts"][2]
        .as_object_mut()
        .unwrap()
        .remove("output_format");
    input[2]["parts"][2]["output_bytes"] = json!(0);
    refusal(&jsonl(&input), 3, Why::IncompleteOutput);
    input[2]["parts"][2]
        .as_object_mut()
        .unwrap()
        .remove("output_bytes");
    input[2]["parts"][2]["output_parts"] = json!([{"kind":"text","text":"only"}]);
    let (_, entries) = round_trip(&jsonl(&input));
    assert_eq!(tool(&entries[1], 2).output_parts.as_ref().unwrap().len(), 1);
}

#[test]
fn harness_move_codec_media_and_signature_refusals() {
    for (field, value) in [
        ("media_ref", json!("")),
        ("mime", json!("text/")),
        ("sha256", json!("short")),
        ("sha256", json!("A".repeat(64))),
        ("bytes", json!(-1)),
    ] {
        let mut input = rows();
        input[1]["parts"][2][field] = value;
        let reason = if field == "bytes" {
            Why::MalformedLine
        } else {
            Why::InvalidMediaReference
        };
        refusal(&jsonl(&input), 2, reason);
    }
    for (field, value) in [
        ("mime", json!("text/html")),
        ("bytes", json!(4)),
        ("sha256", json!("a".repeat(64))),
    ] {
        let mut input = rows();
        let mut other = input[1]["parts"][2].clone();
        other["id"] = json!("other");
        other[field] = value;
        input[1]["parts"].as_array_mut().unwrap().push(other);
        refusal(&jsonl(&input), 2, Why::ConflictingMediaReference);
    }
    let mut input = rows();
    let mut other = input[1]["parts"][2].clone();
    other["id"] = json!("other");
    other["media_ref"] = json!("f2");
    other["bytes"] = json!(u64::MAX);
    input[1]["parts"].as_array_mut().unwrap().push(other);
    refusal(&jsonl(&input), 2, Why::MediaBytesOverflow);
    for (field, value) in [
        ("provider", ""),
        ("model", ""),
        ("data", "AQ"),
        ("data", "AR=="),
        ("data", "_w=="),
    ] {
        let mut input = rows();
        input[2]["parts"][0]["signature"][field] = json!(value);
        refusal(&jsonl(&input), 3, Why::InvalidSignature);
    }
}

#[test]
fn harness_move_codec_rejects_non_objects_unknown_and_duplicate_fields() {
    for (line, path, value) in [
        (1, "/source/model", json!(["example", "m1"])),
        (1, "/source/model/secret_synthetic", json!(true)),
        (1, "/through/extra", json!(true)),
        (1, "/media/extra", json!(true)),
        (2, "/parts/0/tag", json!(3)),
        (2, "/parts/2/transport", json!("inline")),
        (2, "/parts/2/size", json!(3)),
        (3, "/parts/0/signature/extra", json!(true)),
        (3, "/parts/1/digest", json!("ignored")),
        (3, "/parts/1/tokens", json!({"input":1,"output":2})),
        (3, "/parts/1/cut/extra", json!(true)),
        (3, "/parts/2/error", json!(true)),
        (3, "/parts/2/result_index", Value::Null),
        (3, "/parts/2/output", Value::Null),
        (
            3,
            "/parts/2/approval",
            json!({"approved":true,"extra":true}),
        ),
        (
            3,
            "/parts/2/delivered",
            json!([{"sender":"example","text":"x","text_bytes":1,"tokens":{"count":1}}]),
        ),
        (
            3,
            "/parts/2/attachments",
            json!([{"id":"a","kind":"opaque","provider_kind":"example","extra":true}]),
        ),
        (
            3,
            "/parts/2/output_parts",
            json!([{"kind":"text","text":"example","extra":true}]),
        ),
        (3, "/parts/2/output_parts", json!([["text", "example"]])),
        (
            3,
            "/parts/2/output_parts",
            json!([{"kind":"file","media_ref":"f1","mime":"text/plain","bytes":3,
            "sha256":"a".repeat(64),"data":"YWJj"}]),
        ),
        (4, "/role", json!("unknown")),
    ] {
        let mut input = rows();
        let (parent, field) = path.rsplit_once('/').unwrap();
        input[line - 1].pointer_mut(parent).unwrap()[field] = value;
        refusal(&jsonl(&input), line as u64, Why::MalformedLine);
    }
    let duplicate = std::str::from_utf8(EXAMPLE).unwrap().replacen(
        "\"kind\":\"text\",",
        "\"kind\":\"text\",\"kind\":\"text\",",
        1,
    );
    refusal(duplicate.as_bytes(), 2, Why::MalformedLine);
    let duplicate = std::str::from_utf8(EXAMPLE).unwrap().replacen(
        "\"id\":\"p1\",",
        "\"id\":\"p1\",\"id\":\"p1\",",
        1,
    );
    refusal(duplicate.as_bytes(), 2, Why::MalformedLine);
}

#[test]
fn harness_move_codec_checks_constructed_entries_and_totals_on_finish() {
    let (header, mut entries) = decode(EXAMPLE);
    let mut encoder = Encoder::new(Vec::new(), header.clone()).unwrap();
    assert_reason(encoder.finish().unwrap_err(), 1, Why::EntryCountMismatch);

    let mut header_with_wrong_totals = header.clone();
    header_with_wrong_totals.media.bytes += 1;
    encoder = Encoder::new(Vec::new(), header_with_wrong_totals).unwrap();
    for item in &entries {
        encoder.write_entry(&item.entry).unwrap();
    }
    assert_reason(encoder.finish().unwrap_err(), 1, Why::MediaBytesMismatch);

    let Part::Tool(tool) = &mut entries[1].entry.parts[1] else {
        panic!("expected a tool")
    };
    tool.result_index = None;
    let mut encoder = Encoder::new(Vec::new(), header).unwrap();
    encoder.write_entry(&entries[0].entry).unwrap();
    let error = encoder.write_entry(&entries[1].entry).unwrap_err();
    assert_reason(error, 3, Why::IncompleteResultSlot);
    assert_eq!((encoder.lines_written(), encoder.entries_written()), (2, 1));
    assert_eq!(encoder.write_entry(&entries[2].entry).unwrap_err(), error);
    assert_eq!(encoder.finish().unwrap_err(), error);
}

#[test]
fn harness_move_codec_reports_only_line_and_reason() {
    const CONTENT: &str = "secret_synthetic";
    struct Fault;
    impl Read for Fault {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other(CONTENT))
        }
    }
    impl BufRead for Fault {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            Err(io::Error::other(CONTENT))
        }
        fn consume(&mut self, _: usize) {}
    }
    impl Write for Fault {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other(CONTENT))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other(CONTENT))
        }
    }
    let (header, _) = decode(EXAMPLE);
    let write = Encoder::new(Fault, header).err().unwrap();
    assert_reason(write, 1, Why::WriteFailed);
    let read = Decoder::new(Fault).err().unwrap();
    assert_reason(read, 1, Why::ReadFailed);
    let mut input = rows();
    input[1]["role"] = json!(CONTENT);
    let bytes = jsonl(&input);
    let mut decoder = Decoder::new(bytes.as_slice()).unwrap();
    let malformed = decoder.next_entry().unwrap_err();
    assert_reason(malformed, 2, Why::MalformedLine);
    assert_eq!(decoder.next_entry().unwrap_err(), malformed);
    assert_eq!(decoder.finish().unwrap_err(), malformed);
    for error in [read, write, malformed] {
        assert!(!format!("{error} {error:?}").contains(CONTENT));
        assert!(std::error::Error::source(&error).is_none());
    }
}
