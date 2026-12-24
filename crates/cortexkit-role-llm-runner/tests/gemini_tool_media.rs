//! Samples and rules for `functionResponse.parts` on `gemini-steps` tool steps
//! (CONTRACT.md §4.4, §4.7). Every test name carries `gemini` so a filtered run of
//! `gemini` exercises them all.

use cortexkit_role_llm_runner::{
    content_digest::{content_digest, sha256_hex},
    display::{
        self, projection_reasons, DisplayPart, DisplayRow, Limits, ProjectionFacts, ToolResultPart,
    },
    read::{
        descriptors::{self, Payload, Reference},
        MediaMode, ReadMessage,
    },
    serializer_profile::{top_level_part_count, GEMINI_STEPS},
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
const GIF_BASE64: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-vectors/llm-runner-v1/gemini-steps-tool-media")
}

fn raw(name: &str) -> String {
    fs::read_to_string(dir().join(name)).unwrap()
}

fn load(name: &str) -> Value {
    serde_json::from_str(&raw(name)).unwrap()
}

fn round_trip<T>(value: &Value) -> T
where
    T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug,
{
    let decoded: T = serde_json::from_value(value.clone()).unwrap();
    let encoded = serde_json::to_value(&decoded).unwrap();
    assert_eq!(&encoded, value, "re-encoding differs from the sample");
    assert_eq!(
        serde_json::from_value::<T>(encoded).unwrap(),
        decoded,
        "second decode differs"
    );
    decoded
}

fn decode_b64(text: &str) -> Vec<u8> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.decode(text).unwrap()
}

fn tool_result_of(row: &DisplayRow) -> &ToolResultPart {
    assert_eq!(row.role, "tool");
    assert_eq!(row.parts.len(), 1, "one top-level part gives one row part");
    match &row.parts[0] {
        DisplayPart::ToolResult(result) => result,
        other => panic!("expected tool_result, got {other:?}"),
    }
}

fn two_picture_bodies() -> (Value, Value, Value) {
    let inline: ReadMessage = round_trip(&load("two-pictures-inline.json"));
    let refs: ReadMessage = round_trip(&load("two-pictures-media-refs.json"));
    let shown: DisplayRow = round_trip(&load("two-pictures-display.json"));
    (
        inline.message,
        refs.message,
        serde_json::to_value(shown).unwrap(),
    )
}

#[test]
fn gemini_steps_tool_media_samples_match_both_sha256_manifests() {
    let sub_sums = fs::read_to_string(dir().join("SHA256SUMS")).unwrap();
    let mut listed = Vec::new();
    let mut sub_hashes = Vec::new();
    for line in sub_sums.lines() {
        let (digest, name) = line.split_once("  ").expect("sha256sum line");
        assert_eq!(
            sha256_hex(raw(name).as_bytes()),
            digest,
            "{name}: subdirectory SHA-256 mismatch"
        );
        listed.push(name.to_owned());
        sub_hashes.push(digest.to_owned());
    }
    assert_eq!(
        listed,
        vec![
            "README.md",
            "two-pictures-inline.json",
            "two-pictures-media-refs.json",
            "two-pictures-display.json",
            "error-with-picture.json",
            "without-parts.json",
        ]
    );

    let mut on_disk: Vec<String> = fs::read_dir(dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "SHA256SUMS")
        .collect();
    on_disk.sort();
    let mut sorted_listed = listed.clone();
    sorted_listed.sort();
    assert_eq!(on_disk, sorted_listed, "every sample on disk is pinned");

    // Parent manifest and the compiled-in FILES inventory carry the same files
    // in the same relative order, right after the pre-existing entries.
    let parent_sums = include_str!("../test-vectors/llm-runner-v1/SHA256SUMS");
    let on_disk_parent = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-vectors/llm-runner-v1/SHA256SUMS"),
    )
    .unwrap();
    assert_eq!(parent_sums, on_disk_parent, "manifest matches disk");
    let parent_lines: Vec<&str> = parent_sums.lines().collect();
    let tail: Vec<&str> = parent_lines[parent_lines.len() - listed.len()..].to_vec();
    for ((line, sub_digest), name) in tail.iter().zip(&sub_hashes).zip(&listed) {
        let expected = format!("{sub_digest}  gemini-steps-tool-media/{name}");
        assert_eq!(*line, expected, "parent SHA256SUMS tail");
    }
    for (name, contents) in [
        (
            "README.md",
            include_str!("../test-vectors/llm-runner-v1/gemini-steps-tool-media/README.md"),
        ),
        (
            "two-pictures-inline.json",
            include_str!(
                "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-inline.json"
            ),
        ),
        (
            "two-pictures-media-refs.json",
            include_str!(
                "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-media-refs.json"
            ),
        ),
        (
            "two-pictures-display.json",
            include_str!(
                "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-display.json"
            ),
        ),
        (
            "error-with-picture.json",
            include_str!(
                "../test-vectors/llm-runner-v1/gemini-steps-tool-media/error-with-picture.json"
            ),
        ),
        (
            "without-parts.json",
            include_str!(
                "../test-vectors/llm-runner-v1/gemini-steps-tool-media/without-parts.json"
            ),
        ),
    ] {
        assert_eq!(raw(name), contents, "{name} bytes on disk");
    }
}

#[test]
fn gemini_steps_tool_result_two_pictures_keep_order_and_give_same_entry_by_ref() {
    let (inline_body, refs_body, expected_row) = two_picture_bodies();
    let png_bytes = decode_b64(PNG_BASE64);
    let gif_bytes = decode_b64(GIF_BASE64);

    // Digests cover the nested media and name one top-level part only.
    let inline_read: ReadMessage =
        serde_json::from_value(load("two-pictures-inline.json")).unwrap();
    let refs_read: ReadMessage =
        serde_json::from_value(load("two-pictures-media-refs.json")).unwrap();
    assert_eq!(
        inline_body["parts"][0]["functionResponse"]["parts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        inline_read.digest.as_deref(),
        Some(content_digest(&inline_body).as_str())
    );
    assert_eq!(refs_read.digest, inline_read.digest);
    assert_eq!(refs_read.part_digests, inline_read.part_digests);
    let expected_rows = vec![descriptors::PartDigest::new(
        "part-tool-0",
        &inline_body["parts"][0],
    )];
    assert_eq!(inline_read.part_digests.as_ref(), Some(&expected_rows));
    for read in [&inline_read, &refs_read] {
        read.check_descriptor_rows(GEMINI_STEPS).unwrap();
        descriptors::validate_references(&read.message).unwrap();
    }

    // Under media_refs every element is {inlineData: <media_ref>} without `part`.
    let refs_parts = refs_body["parts"][0]["functionResponse"]["parts"]
        .as_array()
        .unwrap();
    assert_eq!(refs_parts.len(), 2);
    for element in refs_parts {
        let keys: Vec<&str> = element
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, vec!["inlineData"]);
        let reference = &element["inlineData"];
        assert_eq!(reference["type"], "media_ref");
        assert!(reference.get("part").is_none(), "nested ref has no part");
    }

    let inline_row = display::project(GEMINI_STEPS, &inline_body, None).unwrap();
    let refs_row = display::project(GEMINI_STEPS, &refs_body, None).unwrap();
    assert_eq!(serde_json::to_value(&inline_row).unwrap(), expected_row);
    assert_eq!(
        refs_row, inline_row,
        "inline bytes and refs give the same entry"
    );

    let result = tool_result_of(&inline_row);
    assert_eq!(result.content, "Two sketch previews rendered.");
    assert!(!result.is_error);
    assert!(result.unprojected.is_empty());
    assert_eq!(
        result.files.len(),
        2,
        "two pictures give two files, none dropped"
    );
    assert_eq!(result.files[0].mime.as_deref(), Some("image/png"));
    assert_eq!(result.files[1].mime.as_deref(), Some("image/gif"));

    let Some(Reference::MediaRef {
        sha256: first_sha,
        byte_size: first_size,
        part: first_part,
        ..
    }) = &result.files[0].media
    else {
        panic!("first file is a media_ref");
    };
    let Some(Reference::MediaRef {
        sha256: second_sha,
        byte_size: second_size,
        part: second_part,
        ..
    }) = &result.files[1].media
    else {
        panic!("second file is a media_ref");
    };
    assert_eq!(first_sha, &sha256_hex(&png_bytes), "PNG stays first");
    assert_eq!(second_sha, &sha256_hex(&gif_bytes), "GIF stays second");
    assert_ne!(first_sha, second_sha, "the two pictures differ");
    assert_eq!(*first_size, png_bytes.len() as u64);
    assert_eq!(*second_size, gif_bytes.len() as u64);
    assert!(first_part.is_none() && second_part.is_none());
    for file in &result.files {
        assert_eq!(file.part, "", "a nested file has no top-level part key");
        assert!(file.url.is_none());
    }

    // Nested files reuse prompt inlineData's media and mime, differing only in key.
    let prompt = json!({"kind":"prompt","role":"user","parts":[
        {"inlineData":{"mimeType":"image/png","data":PNG_BASE64}},
        {"inlineData":{"mimeType":"image/gif","data":GIF_BASE64}}
    ]});
    let prompt_row = display::project(GEMINI_STEPS, &prompt, None).unwrap();
    for (index, prompt_part) in prompt_row.parts.iter().enumerate() {
        let DisplayPart::File(prompt_file) = prompt_part else {
            panic!("prompt inlineData projects to a file");
        };
        assert_eq!(prompt_file.part, index.to_string());
        assert_eq!(prompt_file.media, result.files[index].media);
        assert_eq!(prompt_file.mime, result.files[index].mime);
    }
}

#[test]
fn gemini_steps_function_response_without_parts_row_is_unchanged() {
    let sample = load("without-parts.json");
    let read: ReadMessage = round_trip(&sample);
    let result = round_trip::<ReadMessage>(&sample);
    assert_eq!(result, read);

    let row = display::project(GEMINI_STEPS, &read.message, None).unwrap();
    let value = serde_json::to_value(&row).unwrap();
    assert_eq!(
        value,
        json!({
            "role": "tool",
            "text": "",
            "parts": [{
                "type": "tool_result",
                "part": "0",
                "tool_call_id": "call-echo-plain",
                "content": "ECHO_PLAIN_SAMPLE"
            }]
        })
    );
    let wire = serde_json::to_string(&row).unwrap();
    assert!(!wire.contains("files") && !wire.contains("unprojected"));
    let result = tool_result_of(&row);
    assert!(result.files.is_empty() && result.unprojected.is_empty());

    // Existing published rows stay byte for byte what they were.
    let published: Value = serde_json::from_str(
        &fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("test-vectors/llm-runner-v1/display-gemini-steps.json"),
        )
        .unwrap(),
    )
    .unwrap();
    for case in published["rows"].as_array().unwrap() {
        let limits = case
            .get("limits")
            .map(|l| serde_json::from_value(l.clone()).unwrap());
        let projected = display::project(GEMINI_STEPS, &case["body"], limits.as_ref()).unwrap();
        assert_eq!(
            serde_json::to_value(&projected).unwrap(),
            case["row"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn gemini_steps_function_response_error_with_picture_keeps_error_flag_and_file() {
    let read: ReadMessage = round_trip(&load("error-with-picture.json"));
    let row = display::project(GEMINI_STEPS, &read.message, None).unwrap();
    let result = tool_result_of(&row);
    assert!(result.is_error);
    assert_eq!(result.content, "Sketch preview was refused in this sample.");
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].mime.as_deref(), Some("image/png"));

    // Display limits cut content and set truncated as before, leaving files whole.
    let limits = Limits::new(64, 64, 10);
    let cut_row = display::project(GEMINI_STEPS, &read.message, Some(&limits)).unwrap();
    let cut_result = tool_result_of(&cut_row);
    assert!(cut_result.is_error && cut_result.truncated);
    assert_eq!(cut_result.content.chars().count(), 10);
    assert_eq!(cut_result.files, result.files);
}

#[test]
fn gemini_steps_function_response_unreadable_elements_land_in_unprojected() {
    let valid_ref = json!({
        "type": "media_ref",
        "kind": "image",
        "mime": "image/png",
        "byte_size": 68,
        "sha256": sha256_hex(&decode_b64(PNG_BASE64))
    });
    let body = json!({"kind":"tool","role":"user","parts":[{
        "functionResponse": {
            "id": "call-mixed",
            "name": "mcp_sample_sketch",
            "response": {"output": "partial"},
            "parts": [
                {"inlineData": {"type":"media_ref","kind":"image","mime":"image/png","byte_size":68,"sha256":valid_ref["sha256"]}},
                {"inlineData": {"mimeType": "image/png", "data": "!!!not-base64"}} ,
                {"text": "an element without inlineData"},
                {"inlineData": {"type": "media_ref", "kind": "image"}}
            ]
        }
    }]});
    let row = display::project(GEMINI_STEPS, &body, None).unwrap();
    let result = tool_result_of(&row);
    assert_eq!(result.content, "partial");
    assert_eq!(result.files.len(), 1, "the one readable picture is a file");
    assert_eq!(
        result.unprojected.len(),
        3,
        "no unreadable element is silently dropped"
    );
    for failure in &result.unprojected {
        assert_eq!(failure.kind, "inlineData");
        assert!(projection_reasons::ALL.contains(&failure.reason.as_str()));
    }
    assert_eq!(
        result.unprojected[0].reason,
        projection_reasons::DATA_NOT_BASE64
    );
    assert_eq!(
        result.unprojected[1].reason,
        projection_reasons::UNSUPPORTED_PART_KIND
    );
    assert_eq!(
        result.unprojected[2].reason,
        projection_reasons::INVALID_MEDIA_REF
    );
    let encoded = serde_json::to_value(&row).unwrap();
    assert_eq!(encoded["parts"][0]["files"].as_array().unwrap().len(), 1);
    round_trip::<DisplayRow>(&encoded);

    // A non-array `parts` container also surfaces in `unprojected`, never silently.
    let mut non_array = body.clone();
    non_array["parts"][0]["functionResponse"]["parts"] = json!("broken");
    let row = display::project(GEMINI_STEPS, &non_array, None).unwrap();
    assert_eq!(tool_result_of(&row).unprojected.len(), 1);
}

#[test]
fn gemini_steps_function_response_media_is_not_a_top_level_part_or_part_text() {
    let (inline_body, _, _) = two_picture_bodies();
    assert_eq!(top_level_part_count(GEMINI_STEPS, &inline_body), Ok(1));
    assert_eq!(
        display::stored_part_texts(GEMINI_STEPS, &inline_body).unwrap(),
        vec![None]
    );

    for stripped in [true, false] {
        assert_eq!(
            cortexkit_role_llm_runner::served_bytes::served_body(
                GEMINI_STEPS,
                &inline_body,
                stripped
            )
            .unwrap(),
            inline_body
        );
    }
    let mut without_nested = inline_body.clone();
    without_nested["parts"][0]["functionResponse"]
        .as_object_mut()
        .unwrap()
        .remove("parts");
    assert_ne!(
        content_digest(&inline_body),
        content_digest(&without_nested),
        "message digest covers nested media"
    );

    // Two top-level parts stay two, never 2 + nested pictures; a reasoning block
    // at `before: 1` goes after the tool result, not inside or between pictures.
    let mut two_top = inline_body.clone();
    two_top["parts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"text": "trailing note"}));
    assert_eq!(top_level_part_count(GEMINI_STEPS, &two_top), Ok(2));
    let blocks = vec![cortexkit_role_llm_runner::read::DisplayReasoning::new(
        "r-after",
        1,
        "placed after stored part 0",
    )];
    let row = display::project_with_facts(
        GEMINI_STEPS,
        &two_top,
        None,
        &ProjectionFacts::default().with_display_reasoning(&blocks),
    )
    .unwrap();
    let kinds: Vec<&str> = row
        .parts
        .iter()
        .map(|part| match part {
            DisplayPart::ToolResult(_) => "tool_result",
            DisplayPart::Reasoning(_) => "reasoning",
            DisplayPart::Text(_) => "text",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["tool_result", "reasoning", "text"]);
}

#[test]
fn gemini_steps_shared_descriptor_helpers_replace_nested_inline_data_without_part() {
    let (inline_body, expected_refs_body, _) = two_picture_bodies();
    let elements = inline_body["parts"][0]["functionResponse"]["parts"]
        .as_array()
        .unwrap();
    let mut payloads = Vec::new();
    for (index, element) in elements.iter().enumerate() {
        let inline = &element["inlineData"];
        let mime = inline["mimeType"].as_str().unwrap();
        let bytes = decode_b64(inline["data"].as_str().unwrap());
        payloads.push(Payload {
            pointer: format!("/parts/0/functionResponse/parts/{index}/inlineData"),
            reference: Reference::media(None, "image", mime, &bytes, None),
            required: true,
        });
    }

    let referenced = descriptors::media_refs(&inline_body, &payloads).unwrap();
    assert_eq!(referenced, expected_refs_body);
    let described = descriptors::describe(&inline_body, &payloads, 4096).unwrap();
    assert_eq!(described, expected_refs_body, "small refs fit the budget");
    descriptors::validate_references(&described).unwrap();

    // Only media pointers are replaced: response and call identity stay inline.
    assert_eq!(
        described["parts"][0]["functionResponse"]["response"],
        inline_body["parts"][0]["functionResponse"]["response"]
    );
    assert_eq!(top_level_part_count(GEMINI_STEPS, &described), Ok(1));

    assert!(MediaMode::MediaRefs.check_declared(&["media_refs"]).is_ok());
    assert_eq!(
        MediaMode::MediaRefs.check_declared(&["other"]),
        Err("media")
    );
}
