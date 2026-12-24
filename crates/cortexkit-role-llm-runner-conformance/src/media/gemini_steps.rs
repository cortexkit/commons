//! `functionResponse.parts` rules for `gemini-steps` tool media (CONTRACT.md §4.4).
use cortexkit_role_llm_runner::{
    read::{descriptors::Reference, MediaMode},
    serializer_profile::GEMINI_STEPS,
};
use serde_json::Value;

/// Check `functionResponse.parts` on a served `gemini-steps` body in `mode`.
///
/// `parts` is optional on `functionResponse`. Where present it must be a
/// non-empty array of `{inlineData: ...}` elements (nothing else), served only
/// by a runner declaring `tool_media_refs`. In descriptors and `media_refs`
/// reads each element's `inlineData` is a `media_ref` with no `part` member,
/// because nested media refs never carry a part key of their own.
pub(crate) fn check_function_response_parts(
    profile: Option<&str>,
    tool_media_refs_declared: bool,
    mode: MediaMode,
    body: &Value,
) -> Result<(), String> {
    if profile != Some(GEMINI_STEPS) {
        return Ok(());
    }
    let Some(top_parts) = body.get("parts").and_then(Value::as_array) else {
        return Ok(());
    };
    for part in top_parts {
        let Some(function_response) = part.get("functionResponse") else {
            continue;
        };
        let Some(parts) = function_response.get("parts") else {
            continue;
        };
        if !tool_media_refs_declared {
            return Err(
                "gemini-steps functionResponse.parts is served by a runner that does not declare tool_media_refs"
                    .into(),
            );
        }
        let Some(elements) = parts.as_array().filter(|elements| !elements.is_empty()) else {
            return Err("gemini-steps functionResponse.parts must be a non-empty array".into());
        };
        for element in elements {
            let Some(map) = element.as_object() else {
                return Err(
                    "gemini-steps functionResponse.parts holds only inlineData parts (element is not an object)"
                        .into(),
                );
            };
            let Some(inline) = map.get("inlineData") else {
                return Err(
                    "gemini-steps functionResponse.parts holds only inlineData parts (element has no inlineData)"
                        .into(),
                );
            };
            if map.len() != 1 {
                return Err(
                    "gemini-steps functionResponse.parts holds only inlineData parts (element carries other members)"
                        .into(),
                );
            }
            if matches!(mode, MediaMode::Descriptors | MediaMode::MediaRefs) {
                if inline.get("part").is_some() {
                    return Err(
                        "gemini-steps functionResponse.parts media_ref must not carry part".into(),
                    );
                }
                if !matches!(
                    serde_json::from_value::<Reference>(inline.clone()),
                    Ok(Reference::MediaRef { part: None, .. })
                ) {
                    return Err(
                        "gemini-steps functionResponse.parts inlineData must be a media_ref in descriptors and media_refs reads"
                            .into(),
                    );
                }
            }
        }
    }
    Ok(())
}

/// The `inlineData` values of every `functionResponse.parts` entry, in stored
/// order: `<media_ref>` objects in ref modes, media payloads in inline modes.
pub(crate) fn function_response_inline_data(body: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(top_parts) = body.get("parts").and_then(Value::as_array) {
        for part in top_parts {
            if let Some(elements) = part["functionResponse"]["parts"].as_array() {
                for element in elements {
                    out.push(element["inlineData"].clone());
                }
            }
        }
    }
    out
}

/// Element counts of each present `functionResponse.parts` array in stored
/// order, so callers can tell a missing member from an empty or reordered one.
pub(crate) fn response_parts_lengths(body: &Value) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some(top_parts) = body.get("parts").and_then(Value::as_array) {
        for part in top_parts {
            if let Some(elements) = part["functionResponse"]["parts"].as_array() {
                out.push(elements.len());
            } else if part
                .get("functionResponse")
                .and_then(|response| response.get("parts"))
                .is_some()
            {
                out.push(usize::MAX);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn media_ref() -> Value {
        json!({
            "type": "media_ref",
            "kind": "image",
            "mime": "image/png",
            "byte_size": 3,
            "sha256": "a".repeat(64)
        })
    }

    fn body_with(parts: Value) -> Value {
        json!({"kind": "tool", "parts": [{"functionResponse": {
            "id": "call-1", "name": "sketch", "response": {"output": "done"},
            "parts": parts
        }}]})
    }

    #[test]
    fn gemini_function_response_parts_without_member_is_always_accepted() {
        let plain = json!({"kind": "tool", "parts": [{"functionResponse": {
            "id": "call-1", "name": "sketch", "response": {"output": "done"}
        }}]});
        for mode in [
            MediaMode::Inline,
            MediaMode::Descriptors,
            MediaMode::Blocks,
            MediaMode::MediaRefs,
        ] {
            for declared in [true, false] {
                assert_eq!(
                    check_function_response_parts(Some(GEMINI_STEPS), declared, mode, &plain),
                    Ok(())
                );
            }
        }
    }

    #[test]
    fn gemini_function_response_parts_accepts_only_inline_data_and_declaration() {
        let inline = body_with(json!([{"inlineData": {"mimeType": "image/png", "data": "AQID"}}]));
        assert_eq!(
            check_function_response_parts(Some(GEMINI_STEPS), true, MediaMode::Inline, &inline),
            Ok(())
        );
        assert_eq!(
            check_function_response_parts(Some(GEMINI_STEPS), true, MediaMode::Blocks, &inline),
            Ok(())
        );

        let refs = body_with(json!([{"inlineData": media_ref()}, {"inlineData": media_ref()}]));
        assert_eq!(
            check_function_response_parts(Some(GEMINI_STEPS), true, MediaMode::MediaRefs, &refs),
            Ok(())
        );
        assert_eq!(
            check_function_response_parts(Some(GEMINI_STEPS), true, MediaMode::Descriptors, &refs),
            Ok(())
        );
        assert_eq!(function_response_inline_data(&refs).len(), 2);
        assert_eq!(response_parts_lengths(&refs), vec![2]);

        // Another profile's bodies are outside this check.
        assert_eq!(
            check_function_response_parts(
                Some("anthropic-messages"),
                false,
                MediaMode::MediaRefs,
                &body_with(json!([])),
            ),
            Ok(())
        );
    }

    #[test]
    fn gemini_function_response_parts_rejects_each_rule_break_by_reason() {
        // Never empty, and an array.
        for bad in [json!([]), json!("inline"), json!(null)] {
            let error = check_function_response_parts(
                Some(GEMINI_STEPS),
                true,
                MediaMode::Inline,
                &body_with(bad),
            )
            .unwrap_err();
            assert!(error.contains("non-empty array"), "{error}");
        }

        // Declaration gate applies in every mode, even when inline looks right.
        let inline = body_with(json!([{"inlineData": {"mimeType": "image/png", "data": "AQID"}}]));
        for mode in [
            MediaMode::Inline,
            MediaMode::Descriptors,
            MediaMode::Blocks,
            MediaMode::MediaRefs,
        ] {
            let error = check_function_response_parts(Some(GEMINI_STEPS), false, mode, &inline)
                .unwrap_err();
            assert!(error.contains("tool_media_refs"), "{mode:?}: {error}");
        }

        // Only inlineData elements: bare refs, text parts, nulls and extra members fail.
        for bad_element in [
            media_ref(),
            json!({"text": "no inlineData here"}),
            Value::Null,
            json!({}),
            json!({"inlineData": media_ref(), "part": "0"}),
        ] {
            for mode in [MediaMode::Inline, MediaMode::MediaRefs] {
                let error = check_function_response_parts(
                    Some(GEMINI_STEPS),
                    true,
                    mode,
                    &body_with(json!([bad_element])),
                )
                .unwrap_err();
                assert!(error.contains("only inlineData"), "{bad_element}: {error}");
            }
        }

        // Ref modes require a media_ref without part, never inline bytes or part:null.
        for bad_inline in [
            json!({"mimeType": "image/png", "data": "AQID"}),
            {
                let mut reference = media_ref();
                reference["part"] = json!("0");
                reference
            },
            {
                let mut reference = media_ref();
                reference["part"] = Value::Null;
                reference
            },
            json!({"type": "text_ref", "byte_size": 1, "sha256": "a".repeat(64), "char_count": 1, "head": "x"}),
            json!({"type": "media_ref", "kind": "image"}),
        ] {
            for mode in [MediaMode::MediaRefs, MediaMode::Descriptors] {
                let error = check_function_response_parts(
                    Some(GEMINI_STEPS),
                    true,
                    mode,
                    &body_with(json!([{"inlineData": bad_inline}])),
                )
                .unwrap_err();
                assert!(
                    error.contains("media_ref") || error.contains("part"),
                    "{bad_inline}: {error}"
                );
            }
        }
        assert_eq!(response_parts_lengths(&body_with(json!([]))), vec![0]);
        let mut absent = body_with(json!([]));
        absent["parts"][0]["functionResponse"]
            .as_object_mut()
            .unwrap()
            .remove("parts");
        assert!(response_parts_lengths(&absent).is_empty());
        assert_eq!(
            response_parts_lengths(&body_with(json!("broken"))),
            vec![usize::MAX]
        );
        assert_eq!(function_response_inline_data(&json!({})).len(), 0);
    }
}
