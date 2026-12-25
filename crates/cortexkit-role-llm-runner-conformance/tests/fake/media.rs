//! Schema adapter for descriptor reads in the reference fake. Payload paths
//! are discovered independently of their digest rows and never remove call
//! pairing or reasoning signatures.
use super::*;
use cortexkit_role_llm_runner::read::{
    descriptors::{self, PartDigest, Payload, Reference},
    MediaMode,
};
use large::content_digest;

pub fn parts(message: &Value) -> Vec<(String, Value)> {
    if let Some(parts) = message["content"].as_array() {
        return parts
            .iter()
            .enumerate()
            .map(|(i, p)| (opaque_key(i), p.clone()))
            .collect();
    }
    if message["content"].is_string() {
        return vec![(opaque_key(0), message["content"].clone())];
    }
    match message["parts"].as_array() {
        Some(parts) => parts
            .iter()
            .enumerate()
            .map(|(i, p)| (i.to_string(), p.clone()))
            .collect(),
        None => vec![("0".into(), message.clone())],
    }
}

// Fixed tokens make failures reproducible while exercising keys unrelated to
// block indices and the tool-call ids carried inside the message body.
fn opaque_key(index: usize) -> String {
    cortexkit_role_llm_runner::content_digest::sha256_hex(
        format!("fake-runner-part-slot:{index}").as_bytes(),
    )
}

pub fn payloads(message: &Value) -> Vec<Payload> {
    let mut out = Vec::new();
    if let Some(parts) = message["content"].as_array() {
        for (i, part) in parts.iter().enumerate() {
            collect(
                part,
                &format!("/content/{i}"),
                Some(opaque_key(i)),
                &mut out,
            );
        }
    } else if let Some(parts) = message["parts"].as_array() {
        for (i, part) in parts.iter().enumerate() {
            let path = format!("/parts/{i}");
            if message["kind"] == "prompt" {
                if let Some(payload) =
                    inline_data_payload(format!("{path}/inlineData"), &part["inlineData"])
                {
                    out.push(payload);
                }
            }
            if let Some(response_parts) = part["functionResponse"]["parts"].as_array() {
                for (j, element) in response_parts.iter().enumerate() {
                    if let Some(payload) = inline_data_payload(
                        format!("{path}/functionResponse/parts/{j}/inlineData"),
                        &element["inlineData"],
                    ) {
                        out.push(payload);
                    }
                }
            }
            collect(part, &path, Some(i.to_string()), &mut out);
        }
    } else {
        collect(message, "", Some("0".into()), &mut out);
    }
    out
}

/// A `inlineData` payload as a nested media ref (`part: None`): its pointer
/// names the `inlineData` value itself so replacing it yields `{inlineData:
/// <media_ref>}` and never a `part` key.
fn inline_data_payload(pointer: String, inline: &Value) -> Option<Payload> {
    let (Some(mime), Some(bytes)) = (
        inline["mimeType"].as_str(),
        inline["data"].as_str().and_then(large::from_base64),
    ) else {
        return None;
    };
    let kind = if mime.starts_with("image/") {
        "image"
    } else if mime == "application/pdf" {
        "pdf"
    } else if mime.starts_with("audio/") {
        "audio"
    } else {
        "file"
    };
    Some(Payload {
        pointer,
        reference: media_reference(None, kind, mime, &bytes),
        required: true,
    })
}

/// Payloads of a descriptor message for a runner whose own schema keeps media
/// inline: whatever `payloads` finds, plus a `media_ref` over each `file`
/// part's `data:` URL, whose decoded bytes the ref replaces.
pub fn descriptor_payloads(value: &Value, defects: &Defects) -> Vec<Payload> {
    let mut out = payloads(value);
    if defects.attachments_store_data_url {
        url_refs(value, "", &mut out);
    }
    out
}

fn url_refs(value: &Value, path: &str, out: &mut Vec<Payload>) {
    if let Some((mime, bytes)) = attachments::data_url(value["url"].as_str().unwrap_or_default()) {
        out.push(Payload {
            pointer: format!("{path}/url"),
            reference: media_reference(
                None,
                if mime.starts_with("image/") {
                    "image"
                } else {
                    "document"
                },
                &mime,
                &bytes,
            ),
            required: true,
        });
    }
    if let Some(map) = value.as_object() {
        for (name, child) in map {
            url_refs(child, &format!("{path}/{name}"), out);
        }
    } else if let Some(items) = value.as_array() {
        for (i, child) in items.iter().enumerate() {
            url_refs(child, &format!("{path}/{i}"), out);
        }
    }
}

/// The contract crate's `Reference::media` for media of unknown dimensions.
fn media_reference(part: Option<String>, kind: &str, mime: &str, bytes: &[u8]) -> Reference {
    Reference::MediaRef {
        part,
        kind: kind.into(),
        mime: mime.into(),
        byte_size: bytes.len() as u64,
        sha256: large::sha256_hex(bytes),
        width: None,
        height: None,
    }
}

/// The contract crate's `Reference::text`, remembered for a long text.
fn text_reference(part: Option<String>, text: &str) -> Reference {
    static KNOWN: large::Memo<String, Reference> = large::Memo::new();
    if text.len() < descriptors::TEXT_HEAD_MAX {
        return Reference::text(part, text);
    }
    let mut reference = KNOWN.answer(
        text.len(),
        |known| known == text,
        || text.to_owned(),
        || Reference::text(None, text),
    );
    if let Reference::TextRef { part: own, .. } = &mut reference {
        *own = part;
    }
    reference
}

fn collect(value: &Value, path: &str, key: Option<String>, out: &mut Vec<Payload>) {
    if let Some(array) = value.as_array() {
        for (i, child) in array.iter().enumerate() {
            collect(child, &format!("{path}/{i}"), None, out);
        }
        return;
    }
    let Some(map) = value.as_object() else {
        return;
    };
    let kind = value["type"].as_str().unwrap_or("");
    if kind == "media" {
        out.push(Payload {
            pointer: path.into(),
            reference: Reference::MediaRef {
                part: key,
                kind: value["kind"].as_str().unwrap().into(),
                mime: value["mime"].as_str().unwrap().into(),
                byte_size: value["bytes"].as_u64().unwrap(),
                sha256: value["sha256"].as_str().unwrap().into(),
                width: None,
                height: None,
            },
            required: true,
        });
        return;
    }
    if ["image", "document", "audio", "file"].contains(&kind) && value["source"]["type"] == "base64"
    {
        let bytes = large::from_base64(value["source"]["data"].as_str().unwrap()).unwrap();
        out.push(Payload {
            pointer: path.into(),
            reference: media_reference(
                key,
                if kind == "document" { "pdf" } else { kind },
                value["source"]["media_type"]
                    .as_str()
                    .unwrap_or("application/octet-stream"),
                &bytes,
            ),
            required: true,
        });
        return;
    }
    if kind == "text" {
        if let Some(text) = value["text"].as_str() {
            out.push(Payload {
                pointer: path.into(),
                reference: text_reference(key, text),
                required: false,
            });
            return;
        }
    }
    for (name, child) in map {
        let pointer = format!("{path}/{name}");
        if ["arguments", "input"].contains(&name.as_str())
            && ["tool_call", "tool_use"].contains(&kind)
        {
            let bytes = large::encoded(child).into_bytes();
            out.push(Payload {
                pointer,
                reference: Reference::ArgsRef {
                    part: None,
                    byte_size: bytes.len() as u64,
                    sha256: large::sha256_hex(&bytes),
                    name: value["name"].as_str().unwrap_or("tool").into(),
                },
                required: false,
            });
        } else if ["reasoning", "thinking"].contains(&kind)
            && ["text", "thinking", "data"].contains(&name.as_str())
        {
            let bytes = child
                .as_str()
                .map(|s| s.as_bytes().to_vec())
                .unwrap_or_else(|| serde_json::to_vec(child).unwrap());
            out.push(Payload {
                pointer,
                reference: Reference::ReasoningRef {
                    part: None,
                    byte_size: bytes.len() as u64,
                    sha256: large::sha256_hex(&bytes),
                },
                required: false,
            });
        } else if ["text", "content", "output", "data"].contains(&name.as_str())
            && child.is_string()
            && !(name == "data" && value["type"] != "text")
        {
            out.push(Payload {
                pointer,
                reference: text_reference(None, child.as_str().unwrap()),
                required: false,
            });
        } else {
            collect(child, &pointer, None, out);
        }
    }
}

fn part_digests(message: &Value) -> Vec<PartDigest> {
    parts(message)
        .iter()
        .map(|(key, value)| large::part_digest(key, value))
        .collect()
}

/// The contract crate's `descriptors::describe`, remembered for a large body.
fn describe(stored: &Value, payloads: &[Payload], budget: usize) -> Result<Value, String> {
    struct Asked {
        stored: Value,
        payloads: Vec<Payload>,
        budget: usize,
    }
    static KNOWN: large::Memo<Asked, Result<Value, String>> = large::Memo::new();
    if !large::is_large(stored) {
        return descriptors::describe(stored, payloads, budget);
    }
    let same_payloads = |known: &[Payload]| {
        known.len() == payloads.len()
            && known.iter().zip(payloads).all(|(a, b)| {
                a.pointer == b.pointer && a.required == b.required && a.reference == b.reference
            })
    };
    KNOWN.answer(
        large::weight(stored),
        |known| known.budget == budget && same_payloads(&known.payloads) && known.stored == *stored,
        || Asked {
            stored: stored.clone(),
            payloads: payloads.to_vec(),
            budget,
        },
        || descriptors::describe(stored, payloads, budget),
    )
}

pub fn describe_message(
    mut read: ReadMessage,
    page_budget: usize,
    defects: &Defects,
) -> Result<ReadMessage, String> {
    let inline = std::mem::take(&mut read.message);
    read.digest = Some(content_digest(&inline));
    read.part_digests = Some(part_digests(&inline));
    let envelope = serde_json::to_vec(&read).unwrap().len() - 4;
    let mut budget = descriptors::DESCRIPTOR_MESSAGE_MAX.saturating_sub(envelope);
    if defects.media == Some("page_position") && page_budget <= 1024 {
        budget = budget.saturating_sub(300_000);
    }
    let mut candidates = descriptor_payloads(&inline, defects);
    if defects.media == Some("base64") {
        candidates.retain(|p| !p.required);
    }
    if defects.media == Some("nested_base64") {
        candidates.retain(|p| !p.required || !p.pointer.contains("/content/"));
    }
    read.message = if defects.media == Some("smallest_first") {
        smallest_first(&inline, &candidates, budget)?
    } else {
        describe(&inline, &candidates, budget)?
    };
    if defects.media == Some("head_boundary") {
        corrupt_heads(&mut read.message);
    }
    if defects.media == Some("pairing") {
        drop_pairing(&mut read.message);
    }
    if defects.media == Some("hash_descriptor") {
        read.digest = Some(content_digest(&read.message));
        read.part_digests = Some(part_digests(&read.message));
    }
    if defects.media == Some("part_key") {
        read.part_digests.as_mut().unwrap()[0].part = "not-a-part".into();
    }
    if defects.media == Some("part_order") {
        let rows = read.part_digests.as_mut().unwrap();
        if rows.len() > 1 {
            rows.swap(0, 1);
        }
    }
    if defects.media == Some("missing_tag_row") {
        if let Some(parts) = inline["content"].as_array() {
            for (index, part) in parts.iter().enumerate() {
                if part["type"] == "tool_use" {
                    read.part_digests
                        .as_mut()
                        .unwrap()
                        .retain(|row| row.part != opaque_key(index));
                }
            }
        }
    }
    Ok(read)
}

pub fn media_refs_message(
    mut message: ReadMessage,
    defects: &Defects,
) -> Result<ReadMessage, String> {
    let stored = std::mem::take(&mut message.message);
    let mut payloads = descriptor_payloads(&stored, defects);
    if defects.media == Some("gemini_refs_inline_bytes") {
        payloads.retain(|payload| {
            !(payload.pointer.contains("/functionResponse/parts/")
                && payload.pointer.ends_with("/inlineData"))
        });
    }
    message.digest = Some(content_digest(&stored));
    message.part_digests = Some(part_digests(&stored));
    message.message = match defects.media {
        Some("refs_large_text") => {
            describe(&stored, &payloads, descriptors::DESCRIPTOR_MESSAGE_MAX)?
        }
        Some("refs_bytes") => stored,
        _ => descriptors::media_refs(&stored, &payloads)?,
    };
    if defects.media == Some("refs_digest") {
        fn corrupt(value: &mut Value) {
            if value["type"] == "media_ref" {
                value["sha256"] = json!("f".repeat(64));
            }
            if let Some(object) = value.as_object_mut() {
                for child in object.values_mut() {
                    corrupt(child);
                }
            } else if let Some(array) = value.as_array_mut() {
                for child in array {
                    corrupt(child);
                }
            }
        }
        corrupt(&mut message.message);
    }
    if defects.media == Some("gemini_ref_with_part") {
        if let Some(top_parts) = message.message["parts"].as_array_mut() {
            for top_part in top_parts {
                let response_parts = top_part
                    .get_mut("functionResponse")
                    .and_then(|response| response.get_mut("parts"))
                    .and_then(Value::as_array_mut);
                if let Some(response_parts) = response_parts {
                    for element in response_parts {
                        if element.get("inlineData").is_some()
                            && element["inlineData"]["type"] == "media_ref"
                        {
                            if let Some(inline) = element.get_mut("inlineData") {
                                inline["part"] = json!("0");
                            }
                        }
                    }
                }
            }
        }
    }
    flatten_tool_output(&mut message.message, defects, true);
    if defects.media == Some("refs_envelope_digest")
        && message.message["role"] == "tool"
        && message.message["content"]["metadata_media"]["type"] == "media_ref"
    {
        message.message["content"]["metadata_media"]["mime"] = json!("image/jpeg");
    }
    Ok(message)
}

#[test]
fn gemini_steps_inline_data_is_replaced_in_both_media_modes() {
    use cortexkit_role_llm_runner::{display, serializer_profile::GEMINI_STEPS, vectors};

    let vectors: Value =
        serde_json::from_str(vectors::file("display-gemini-steps.json").unwrap()).unwrap();
    let fixture = vectors["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "constructed-prompt-inline-data")
        .unwrap();
    let mut body = fixture["body"].clone();
    body["parts"][0]["thoughtSignature"] = json!("opaque");
    let mut expected = body.clone();
    expected["parts"][0]["inlineData"] = fixture["row"]["parts"][0]["media"].clone();

    let defects = Defects::default();
    let inline = ReadMessage::new(1, "inline-file", body.clone());
    let described = describe_message(inline.clone(), usize::MAX, &defects).unwrap();
    let referenced = media_refs_message(inline, &defects).unwrap();
    for read in [described, referenced] {
        assert_eq!(read.message, expected);
        assert_eq!(read.digest, Some(content_digest(&body)));
        assert_eq!(
            read.part_digests,
            Some(vec![PartDigest::new("0", &body["parts"][0])])
        );
        read.check_descriptor_rows(GEMINI_STEPS).unwrap();
        let row = display::project(GEMINI_STEPS, &read.message, None).unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), fixture["row"]);
    }
}

fn flatten_tool_output(message: &mut Value, defects: &Defects, referenced: bool) {
    if matches!(
        defects.media,
        Some(
            "refs_flattened"
                | "refs_output_changed"
                | "refs_flattened_envelope"
                | "refs_envelope_digest"
                | "tool_flattened"
                | "tool_still_flattened"
                | "tool_leaks_default"
                | "tool_bad_digest"
                | "tool_bytes_with_metadata"
                | "tool_changes_payload"
                | "tool_changes_text"
                | "tool_keeps_marker"
                | "tool_invalid_accepted"
                | "tool_non_declaring"
        )
    ) && message["role"] == "tool"
        && message["content"]["type"] == "tool_result"
    {
        message["content"]["content"] = json!(if referenced
            && defects.media == Some("refs_output_changed")
        {
            "different text without media references"
        } else {
            if defects
                .media
                .is_some_and(|defect| defect.starts_with("tool_"))
            {
                "before-media\n[media not shown: kind=image mime=image/png reason=not_requested]\nafter-media"
            } else {
                "[image/png; media omitted]"
            }
        });
    }
}

/// Deliberately violate fallback ordering while retaining the normal media
/// and over-threshold rules, so the mixed-size case must observe the choice.
fn smallest_first(inline: &Value, candidates: &[Payload], budget: usize) -> Result<Value, String> {
    let mut answer = inline.clone();
    let mut optional = Vec::new();
    for candidate in candidates {
        if candidate.required
            || candidate.reference.byte_size() > descriptors::PART_INLINE_MAX as u64
        {
            *answer.pointer_mut(&candidate.pointer).unwrap() =
                serde_json::to_value(&candidate.reference).unwrap();
        } else {
            optional.push(candidate);
        }
    }
    optional.sort_by_key(|candidate| candidate.reference.byte_size());
    for candidate in optional {
        if serde_json::to_vec(&answer).unwrap().len() <= budget {
            break;
        }
        *answer.pointer_mut(&candidate.pointer).unwrap() =
            serde_json::to_value(&candidate.reference).unwrap();
    }
    if serde_json::to_vec(&answer).unwrap().len() > budget {
        return Err("descriptor message exceeds budget".into());
    }
    Ok(answer)
}

fn corrupt_heads(value: &mut Value) {
    if value["type"] == "text_ref" {
        let head = value["head"].as_str().unwrap();
        value["head"] = json!(format!("{head}�"));
    } else if let Some(m) = value.as_object_mut() {
        for v in m.values_mut() {
            corrupt_heads(v);
        }
    } else if let Some(a) = value.as_array_mut() {
        for v in a {
            corrupt_heads(v);
        }
    }
}
fn drop_pairing(value: &mut Value) {
    if value["type"] == "tool_result" {
        value.as_object_mut().unwrap().remove("tool_use_id");
    }
    if let Some(m) = value.as_object_mut() {
        for v in m.values_mut() {
            drop_pairing(v);
        }
    } else if let Some(a) = value.as_array_mut() {
        for v in a {
            drop_pairing(v);
        }
    }
}

pub fn page_with_tool_media(
    page: ReadPage,
    mode: Option<MediaMode>,
    tool_media: bool,
    budget: usize,
    defects: &Defects,
) -> Reply {
    let originals = page.messages.clone();
    let mut page = page;
    if matches!(mode, Some(MediaMode::Descriptors | MediaMode::MediaRefs)) {
        let messages = page
            .messages
            .into_iter()
            .map(|m| {
                let ordinal = m.ordinal;
                if mode == Some(MediaMode::MediaRefs) {
                    media_refs_message(m, defects).map_err(|_| ordinal)
                } else {
                    describe_message(m, budget, defects).map_err(|_| ordinal)
                }
            })
            .collect::<Result<Vec<_>, _>>();
        page.messages = match messages {
            Ok(messages) => messages,
            Err(ordinal) => {
                return refuse(errors::REPLY_TOO_LARGE, Some(json!({"ordinal":ordinal})))
            }
        };
    }
    if !matches!(mode, Some(MediaMode::Descriptors | MediaMode::MediaRefs)) {
        attachments::page(&mut page, mode, defects);
    }
    if matches!(mode, None | Some(MediaMode::Inline)) {
        for message in &mut page.messages {
            flatten_tool_output(&mut message.message, defects, false);
            if defects.media == Some("gemini_inline_drops_parts") {
                if let Some(Value::Object(response)) =
                    message.message.pointer_mut("/parts/0/functionResponse")
                {
                    response.remove("parts");
                }
            }
        }
    }
    if tool_media && defects.media == Some("gemini_tool_media_changes_text") {
        for message in &mut page.messages {
            if let Some(output) = message
                .message
                .pointer_mut("/parts/0/functionResponse/response")
            {
                *output = json!({"output": "different text"});
            }
        }
    }
    if mode == Some(MediaMode::MediaRefs)
        && (tool_media || defects.media == Some("tool_leaks_default"))
        && defects.media != Some("tool_still_flattened")
    {
        for (message, original) in page.messages.iter_mut().zip(&originals) {
            if message.message["role"] == "tool" {
                let payloads = descriptor_payloads(&original.message, defects);
                message.message = descriptors::media_refs(&original.message, &payloads).unwrap();
                if defects.media == Some("tool_bad_digest") {
                    message.message["content"]["content"][1]["sha256"] = json!("f".repeat(64));
                }
                if defects.media == Some("tool_bytes_with_metadata") {
                    let reference = message.message["content"]["content"][1]
                        .as_object_mut()
                        .unwrap();
                    reference.remove("type");
                    reference.insert("data".into(), json!("AAAA"));
                }
                if defects.media == Some("tool_changes_payload") {
                    message.message["content"]["tool_use_id"] = json!("different-call");
                }
                if defects.media == Some("tool_changes_text") {
                    message.message["content"]["content"][0]["text"] = json!("different text");
                }
                if defects.media == Some("tool_keeps_marker") {
                    message.message["content"]["content"] = json!([
                        message.message["content"]["content"].clone(),
                        "[media not shown: kind=image reason=not_requested]"
                    ]);
                }
            }
        }
    }
    let value = serde_json::to_value(page).unwrap();
    if mode != Some(MediaMode::Descriptors)
        && large::encoded_len(&value) + 21 > cortexkit_role_llm_runner::TRANSPORT_FRAME_LIMIT
    {
        return refuse(errors::REPLY_TOO_LARGE, None);
    }
    Reply::Response(value)
}
