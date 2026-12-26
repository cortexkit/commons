//! Payload references for bounded reads. Runners identify payload locations
//! in their own schema; the shared code replaces only those bytes, leaving
//! call identities, error flags, signatures and provider metadata intact.

use crate::content_digest::{content_digest, is_sha256_hex, sha256_hex};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const PART_INLINE_MAX: usize = 262_144;
pub const TEXT_HEAD_MAX: usize = 4_096;
/// Maximum encoded ReadMessage in descriptors mode: 3 MiB, leaving 1 MiB
/// of the daemon frame for the page envelope and transport header.
pub const DESCRIPTOR_MESSAGE_MAX: usize = 3_145_728;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaMode {
    #[default]
    Inline,
    Descriptors,
    /// Opt in to stored media blocks; default reads render text markers.
    Blocks,
    /// Inline semantics, except byte-backed media becomes `media_ref`.
    /// Send only to a runner declaring `media_refs`.
    MediaRefs,
}

impl MediaMode {
    /// Refuse an opt-in mode without its declaration, naming the request field.
    pub fn check_declared<S: AsRef<str>>(self, groups: &[S]) -> Result<(), &'static str> {
        let required = match self {
            Self::MediaRefs => crate::capabilities::MEDIA_REFS,
            Self::Blocks => crate::capabilities::ATTACHMENTS,
            _ => return Ok(()),
        };
        if groups.iter().any(|group| group.as_ref() == required) {
            Ok(())
        } else {
            Err("media")
        }
    }
}

pub(crate) fn deserialize_media<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<MediaMode>, D::Error> {
    MediaMode::deserialize(d).map(Some).map_err(|error| {
        serde::de::Error::custom(format!(
            "media must be inline, descriptors, blocks or media_refs: {error}"
        ))
    })
}

fn digest<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if !is_sha256_hex(&value) {
        return Err(serde::de::Error::custom("expected lowercase SHA-256"));
    }
    Ok(value)
}

pub(crate) fn deserialize_digest<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    digest(d).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PartDigest {
    pub part: String,
    #[serde(deserialize_with = "digest")]
    pub digest: String,
}

impl PartDigest {
    pub fn new(part: impl Into<String>, inline: &Value) -> Self {
        Self {
            part: part.into(),
            digest: content_digest(inline),
        }
    }
}

/// Strict reference wire shapes. `part` is present only when the ref itself
/// replaces a top-level part; nested payload refs have no independent key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Reference {
    MediaRef {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<String>,
        kind: String,
        mime: String,
        byte_size: u64,
        #[serde(deserialize_with = "digest")]
        sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u64>,
    },
    TextRef {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<String>,
        byte_size: u64,
        #[serde(deserialize_with = "digest")]
        sha256: String,
        char_count: u64,
        head: String,
    },
    ArgsRef {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<String>,
        byte_size: u64,
        #[serde(deserialize_with = "digest")]
        sha256: String,
        name: String,
    },
    ReasoningRef {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<String>,
        byte_size: u64,
        #[serde(deserialize_with = "digest")]
        sha256: String,
    },
}

impl Reference {
    pub fn text(part: Option<String>, text: &str) -> Self {
        let mut end = text.len().min(TEXT_HEAD_MAX);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        Self::TextRef {
            part,
            byte_size: text.len() as u64,
            sha256: sha256_hex(text.as_bytes()),
            char_count: text.chars().count() as u64,
            head: text[..end].into(),
        }
    }

    pub fn media(
        part: Option<String>,
        kind: impl Into<String>,
        mime: impl Into<String>,
        bytes: &[u8],
        dimensions: Option<(u64, u64)>,
    ) -> Self {
        Self::MediaRef {
            part,
            kind: kind.into(),
            mime: mime.into(),
            byte_size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            width: dimensions.map(|d| d.0),
            height: dimensions.map(|d| d.1),
        }
    }

    pub fn arguments(part: Option<String>, name: impl Into<String>, bytes: &[u8]) -> Self {
        Self::ArgsRef {
            part,
            byte_size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            name: name.into(),
        }
    }

    pub fn reasoning(part: Option<String>, bytes: &[u8]) -> Self {
        Self::ReasoningRef {
            part,
            byte_size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        }
    }

    pub fn byte_size(&self) -> u64 {
        match self {
            Self::MediaRef { byte_size, .. }
            | Self::TextRef { byte_size, .. }
            | Self::ArgsRef { byte_size, .. }
            | Self::ReasoningRef { byte_size, .. } => *byte_size,
        }
    }
}

/// Validate refs wherever the runner embeds them, without interpreting its
/// opaque surrounding schema. Non-ref objects remain forward-compatible.
pub fn validate_references(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            if map
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|s| s.ends_with("_ref"))
            {
                let reference: Reference =
                    serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                if let Reference::TextRef {
                    head,
                    byte_size,
                    char_count,
                    ..
                } = &reference
                {
                    if head.len() > TEXT_HEAD_MAX
                        || head.len() as u64 > *byte_size
                        || head.chars().count() as u64 > *char_count
                    {
                        return Err("invalid text_ref head".into());
                    }
                }
            } else {
                for child in map.values() {
                    validate_references(child)?;
                }
            }
        }
        Value::Array(array) => {
            for child in array {
                validate_references(child)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn deserialize_content<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    let value = Value::deserialize(d)?;
    validate_references(&value).map_err(serde::de::Error::custom)?;
    Ok(value)
}

/// One payload location supplied by the runner's schema adapter. A JSON
/// pointer targets only the payload, or the whole block for a media block.
/// `required` is true for media with bytes: those are always described.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Payload {
    pub pointer: String,
    pub reference: Reference,
    pub required: bool,
}

/// Always replace media and payloads larger than PART_INLINE_MAX. If needed,
/// replace smaller payloads largest first (stable ties preserve part order).
/// `budget` is DESCRIPTOR_MESSAGE_MAX minus this message's envelope size,
/// never a page cap: the same message must always give the same refs.
pub fn describe(inline: &Value, payloads: &[Payload], budget: usize) -> Result<Value, String> {
    let mut answer = inline.clone();
    let mut optional = Vec::new();
    for (index, payload) in payloads.iter().enumerate() {
        if payload.required || payload.reference.byte_size() > PART_INLINE_MAX as u64 {
            replace(&mut answer, payload)?;
        } else {
            optional.push(index);
        }
    }
    let mut size = encoded_len(&answer);
    optional.sort_by_key(|i| std::cmp::Reverse(payloads[*i].reference.byte_size()));
    for index in optional {
        if size <= budget {
            break;
        }
        // Compact JSON embeds each value unchanged, so only the replaced
        // value's encoded length changes.
        let replaced = replace(&mut answer, &payloads[index])?;
        size = size - encoded_len(&replaced) + encoded_len(&payloads[index].reference);
    }
    debug_assert_eq!(size, encoded_len(&answer));
    if size > budget {
        return Err("non-payload structure exceeds descriptor message budget".into());
    }
    Ok(answer)
}

/// Replace only byte-backed media, leaving all other payloads untouched.
/// Adapters supply the same payload locations and references as for
/// [`describe`]. There is no descriptor budget or size-based fallback; the
/// caller applies inline paging and transport limits to the returned value.
pub fn media_refs(inline: &Value, payloads: &[Payload]) -> Result<Value, String> {
    let mut answer = inline.clone();
    for payload in payloads {
        if matches!(payload.reference, Reference::MediaRef { .. }) {
            replace(&mut answer, payload)?;
        }
    }
    Ok(answer)
}

/// Put the payload's reference in its place and return what stood there.
fn replace(answer: &mut Value, payload: &Payload) -> Result<Value, String> {
    let target = answer
        .pointer_mut(&payload.pointer)
        .ok_or_else(|| format!("unknown payload pointer {}", payload.pointer))?;
    let replacement = serde_json::to_value(&payload.reference).expect("serializes");
    Ok(std::mem::replace(target, replacement))
}

/// The length of `value` as compact JSON.
fn encoded_len(value: &impl Serialize) -> usize {
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, value).expect("JSON");
    count.0
}

/// Counts the bytes written to it and keeps none.
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl super::ReadMessage {
    /// Provider-side descriptor validation without deriving opaque part keys.
    /// `profile` is the runner's serializer profile. Count the message's parts,
    /// validate digests and unique keys, and require one row per stored part,
    /// in order. `part_digests` itself publishes the runner's opaque keys;
    /// readers never derive a key from a native part id or array index. Runners also use
    /// [`Self::check_descriptors`] with their independently known part keys.
    pub fn check_descriptor_rows(&self, profile: &str) -> Result<(), String> {
        self.check_descriptor_digests()?;
        let rows = self.part_digests.as_ref().expect("checked above");
        let mut keys = std::collections::BTreeSet::new();
        for row in rows {
            if !keys.insert(&row.part) {
                return Err(format!("duplicate part_digests key: {}", row.part));
            }
        }
        let count = crate::serializer_profile::top_level_part_count(profile, &self.message)?;
        if rows.len() != count {
            return Err(format!(
                "part_digests row count {} does not match top-level part count {count}",
                rows.len()
            ));
        }
        Ok(())
    }

    /// Runner-side check against the adapter's independently known top-level
    /// part keys, in message order. Keys are runner-defined, not a profile
    /// convention, and must not be copied from the digest rows being checked.
    /// Providers use [`Self::check_descriptor_rows`] instead.
    pub fn check_descriptors(&self, keys: &[String]) -> Result<(), String> {
        self.check_descriptor_digests()?;
        let rows = self.part_digests.as_ref().expect("checked above");
        if rows.iter().map(|p| &p.part).ne(keys.iter())
            || keys.iter().collect::<std::collections::BTreeSet<_>>().len() != keys.len()
        {
            return Err("part_digests keys do not match message parts in order".into());
        }
        Ok(())
    }

    fn check_descriptor_digests(&self) -> Result<(), String> {
        validate_references(&self.message)?;
        if self.digest.as_deref().is_none_or(|d| !is_sha256_hex(d)) {
            return Err("descriptors read missing message digest".into());
        }
        let rows = self
            .part_digests
            .as_ref()
            .ok_or("descriptors read missing part_digests")?;
        for row in rows {
            if !is_sha256_hex(&row.digest) {
                return Err(format!("invalid part_digests digest for key: {}", row.part));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use crate::{read::ReadMessage, serializer_profile::ANTHROPIC_MESSAGES};
    use serde_json::json;

    fn message() -> ReadMessage {
        let body = json!({"role":"assistant","content":[
            {"type":"text","text":"before"},
            {"type":"tool_use","id":"call-1","name":"echo","input":{}},
            {"type":"text","text":"after"}
        ]});
        let mut read = ReadMessage::new(1, "m0", body.clone());
        read.digest = Some(content_digest(&body));
        read.part_digests = Some(vec![
            PartDigest::new("token-z", &body["content"][0]),
            PartDigest::new("token-q", &body["content"][1]),
            PartDigest::new("token-a", &body["content"][2]),
        ]);
        read
    }

    #[test]
    fn descriptor_rows_accept_opaque_keys_and_tool_call() {
        let read = message();
        assert_eq!(read.check_descriptor_rows(ANTHROPIC_MESSAGES), Ok(()));
    }

    #[test]
    fn descriptor_rows_reject_omitted_tool_call_row() {
        let mut read = message();
        read.part_digests.as_mut().unwrap().remove(1);
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "part_digests row count 2 does not match top-level part count 3"
        );
    }

    #[test]
    fn descriptor_rows_accept_empty_part_containers() {
        let body = json!({"role":"assistant","content":[]});
        let mut read = ReadMessage::new(0, "empty", body.clone());
        read.digest = Some(content_digest(&body));
        read.part_digests = Some(vec![]);
        assert_eq!(read.check_descriptor_rows(ANTHROPIC_MESSAGES), Ok(()));
    }

    #[test]
    fn descriptor_rows_count_opencode_parts_without_using_part_ids() {
        let body = json!({"info":{"role":"assistant"},"parts":[
            {"id":"native-id","type":"tool","state":{"attachments":[{},{}]}},
            {"id":"bookkeeping-id","type":"step-start"}
        ]});
        let mut read = ReadMessage::new(1, "m0", body.clone());
        read.digest = Some(content_digest(&body));
        read.part_digests = Some(vec![
            PartDigest::new("opaque-tool", &body["parts"][0]),
            PartDigest::new("opaque-step", &body["parts"][1]),
        ]);
        assert_eq!(
            read.check_descriptor_rows(crate::serializer_profile::OPENCODE_AISDK),
            Ok(())
        );
    }

    #[test]
    fn descriptor_rows_require_message_digest() {
        let mut read = message();
        read.digest = None;
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "descriptors read missing message digest"
        );
    }

    #[test]
    fn descriptor_rows_reject_malformed_message_digest() {
        for digest in [
            "a".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(65),
        ] {
            let mut read = message();
            read.digest = Some(digest);
            assert_eq!(
                read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
                "descriptors read missing message digest"
            );
        }
    }

    #[test]
    fn descriptor_rows_require_part_digests() {
        let mut read = message();
        read.part_digests = None;
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "descriptors read missing part_digests"
        );
    }

    #[test]
    fn descriptor_rows_reject_malformed_part_digest() {
        for digest in [
            "a".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(65),
        ] {
            let mut read = message();
            read.part_digests.as_mut().unwrap()[1].digest = digest;
            assert_eq!(
                read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
                "invalid part_digests digest for key: token-q"
            );
        }
    }

    #[test]
    fn descriptor_rows_reject_duplicate_key() {
        let mut read = message();
        read.part_digests.as_mut().unwrap()[1].part = "token-z".into();
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "duplicate part_digests key: token-z"
        );
    }

    #[test]
    fn descriptor_rows_reject_missing_row() {
        let mut read = message();
        read.part_digests.as_mut().unwrap().remove(1);
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "part_digests row count 2 does not match top-level part count 3"
        );
    }

    #[test]
    fn descriptor_rows_reject_extra_row() {
        let mut read = message();
        read.part_digests
            .as_mut()
            .unwrap()
            .push(PartDigest::new("extra", &json!(null)));
        assert_eq!(
            read.check_descriptor_rows(ANTHROPIC_MESSAGES).unwrap_err(),
            "part_digests row count 4 does not match top-level part count 3"
        );
    }

    #[test]
    fn descriptor_rows_refuse_unknown_profile_by_name() {
        assert_eq!(
            message()
                .check_descriptor_rows("future-profile")
                .unwrap_err(),
            "unknown serializer profile: future-profile"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn anthropic_descriptor_vectors_preserve_structure_and_inline_identity() {
        let file = crate::vectors::load("read-descriptors.json");
        for row in crate::vectors::cases(&file, "cases") {
            let name = row["name"].as_str().unwrap();
            let mut inline = row["inline"].clone();
            for expand in row["expand"].as_array().unwrap() {
                let text = format!(
                    "{}{}{}",
                    expand["before"].as_str().unwrap(),
                    expand["unit"]
                        .as_str()
                        .unwrap()
                        .repeat(expand["count"].as_u64().unwrap() as usize),
                    expand["after"].as_str().unwrap()
                );
                *inline
                    .pointer_mut(expand["pointer"].as_str().unwrap())
                    .unwrap() = json!(text);
            }
            let payloads: Vec<Payload> = serde_json::from_value(row["payloads"].clone()).unwrap();
            let described = describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap();
            assert_eq!(described, row["expected"], "{name}");
            validate_references(&described).expect(name);
            assert_eq!(content_digest(&inline), row["digest"], "{name}");
            let parts = inline["content"].as_array().unwrap();
            for (index, part) in parts.iter().enumerate() {
                assert_eq!(
                    content_digest(part),
                    row["part_digests"][index],
                    "{name}: part {index}"
                );
            }
            let mut read = super::super::ReadMessage::new(0, "m0", described);
            read.digest = Some(content_digest(&inline));
            read.part_digests = Some(
                parts
                    .iter()
                    .enumerate()
                    .map(|(i, p)| PartDigest::new(i.to_string(), p))
                    .collect(),
            );
            let keys = (0..parts.len()).map(|i| i.to_string()).collect::<Vec<_>>();
            let decoded: super::super::ReadMessage =
                serde_json::from_value(serde_json::to_value(&read).unwrap()).expect(name);
            decoded.check_descriptors(&keys).expect(name);
        }
    }

    #[test]
    fn fallback_describes_eight_equal_payloads_in_part_order_and_is_stable() {
        let file = crate::vectors::load("read-descriptors.json");
        let vector = &file["fallback"];
        assert_eq!(vector["parts"], 20);
        assert_eq!(vector["bytes_per_part"], 250 * 1024);
        let inline =
            json!({"content": vec![json!({"type":"text","text":"x".repeat(250 * 1024)});20]});
        let payloads: Vec<_> = (0..20)
            .map(|i| Payload {
                pointer: format!("/content/{i}"),
                reference: Reference::text(Some(i.to_string()), &"x".repeat(250 * 1024)),
                required: false,
            })
            .collect();
        let first = describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap();
        assert_eq!(
            first,
            describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap()
        );
        for (i, part) in first["content"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                part["type"],
                if vector["described_parts"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(i))
                {
                    "text_ref"
                } else {
                    "text"
                },
                "part {i}"
            );
        }
    }

    #[test]
    fn mixed_size_fallback_is_largest_first_and_breaks_ties_by_part_order() {
        let file = crate::vectors::load("read-descriptors.json");
        let vector = &file["mixed_fallback"];
        let texts: Vec<_> = vector["byte_sizes"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, size)| {
                let prefix = format!("{}{:02}:", vector["prefix"].as_str().unwrap(), i);
                format!(
                    "{prefix}{}",
                    "x".repeat(size.as_u64().unwrap() as usize - prefix.len())
                )
            })
            .collect();
        let inline = json!({"content":texts.iter().map(|text| json!({"type":"text","text":text})).collect::<Vec<_>>()});
        let payloads: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| Payload {
                pointer: format!("/content/{i}"),
                reference: Reference::text(Some(i.to_string()), text),
                required: false,
            })
            .collect();
        let described = describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap();
        let selected: Vec<_> = described["content"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter_map(|(i, part)| (part["type"] == "text_ref").then_some(i))
            .collect();
        assert_eq!(
            json!(selected),
            vector["described_parts"],
            "largest-first fallback must describe exactly the recorded part set"
        );
        assert_eq!(
            described["content"][5]["type"], "text",
            "the later tied part stays inline"
        );
    }

    #[test]
    fn replacement_sizes_account_for_json_escaping_and_utf8_exactly() {
        let text = "\"\\\n🦀".repeat(12_000);
        let inline =
            json!({"content":[{"type":"text","text":text},{"type":"text","text":"still inline"}]});
        let payload = Payload {
            pointer: "/content/0".into(),
            reference: Reference::text(Some("0".into()), &text),
            required: false,
        };
        let mut expected = inline.clone();
        expected["content"][0] = serde_json::to_value(&payload.reference).unwrap();
        let budget = serde_json::to_vec(&expected).unwrap().len();
        assert!(serde_json::to_vec(&inline).unwrap().len() > budget);
        assert_eq!(describe(&inline, &[payload], budget).unwrap(), expected);
    }

    #[test]
    fn an_optional_payload_is_described_only_past_the_exact_budget() {
        let text = "é\"\n".repeat(100);
        let inline = json!({"content":[
            {"type":"image","data":"AQID"},
            {"type":"text","text":text}
        ]});
        let payloads = [
            Payload {
                pointer: "/content/0".into(),
                reference: Reference::media(None, "image", "image/png", &[1, 2, 3], None),
                required: true,
            },
            Payload {
                pointer: "/content/1".into(),
                reference: Reference::text(None, &text),
                required: false,
            },
        ];
        let mut media_only = inline.clone();
        media_only["content"][0] = serde_json::to_value(&payloads[0].reference).unwrap();
        let size = serde_json::to_vec(&media_only).unwrap().len();
        assert_eq!(describe(&inline, &payloads, size).unwrap(), media_only);
        // One byte less, and the text is described too. A reference repeats a
        // short text whole, so that can't bring the message under the budget.
        assert_eq!(
            describe(&inline, &payloads, size - 1).unwrap_err(),
            "non-payload structure exceeds descriptor message budget"
        );
    }

    #[test]
    fn non_payload_structure_over_the_budget_is_the_only_residual_refusal() {
        let inline = json!({"metadata":"x".repeat(DESCRIPTOR_MESSAGE_MAX)});
        assert_eq!(
            describe(&inline, &[], DESCRIPTOR_MESSAGE_MAX).unwrap_err(),
            "non-payload structure exceeds descriptor message budget"
        );
    }

    #[test]
    fn reference_decoding_is_strict_and_digest_keys_must_match_the_parts() {
        let valid = serde_json::to_value(Reference::text(Some("p0".into()), "hello")).unwrap();
        for (key, value) in [
            ("sha256", json!("bad")),
            ("extra", json!(true)),
            ("byte_size", json!(-1)),
            ("char_count", json!("five")),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert!(serde_json::from_value::<Reference>(bad).is_err(), "{key}");
        }
        let mut read = super::super::ReadMessage::new(0, "m", json!({"content":[valid]}));
        read.digest = Some("0".repeat(64));
        read.part_digests = Some(vec![PartDigest {
            part: "not-p0".into(),
            digest: "0".repeat(64),
        }]);
        assert!(read
            .check_descriptors(&["p0".into()])
            .unwrap_err()
            .contains("keys"));
        for media in [json!("bogus"), json!(null), json!(3)] {
            let value = json!({"media":media});
            assert!(serde_json::from_value::<super::super::ReadRequest>(value)
                .unwrap_err()
                .to_string()
                .contains("media"));
        }
    }
}
#[test]
fn media_refs_preserves_large_non_media_and_matches_descriptor_media() {
    let text = "z".repeat(PART_INLINE_MAX + 1);
    let inline = serde_json::json!({"content":[
        {"type":"image","data":"AQID"},
        {"type":"text","text":text},
        {"type":"tool_use","input":text},
        {"type":"thinking","thinking":text}
    ]});
    let payloads = vec![
        Payload {
            pointer: "/content/0".into(),
            reference: Reference::media(None, "image", "image/png", &[1, 2, 3], Some((1, 1))),
            required: true,
        },
        Payload {
            pointer: "/content/1/text".into(),
            reference: Reference::text(None, &text),
            required: false,
        },
        Payload {
            pointer: "/content/2/input".into(),
            reference: Reference::arguments(None, "tool", text.as_bytes()),
            required: false,
        },
        Payload {
            pointer: "/content/3/thinking".into(),
            reference: Reference::reasoning(None, text.as_bytes()),
            required: false,
        },
    ];
    let refs = media_refs(&inline, &payloads).unwrap();
    let descriptors = describe(&inline, &payloads, DESCRIPTOR_MESSAGE_MAX).unwrap();
    assert_eq!(refs["content"][0], descriptors["content"][0]);
    assert_eq!(refs["content"][0]["type"], "media_ref");
    for index in 1..4 {
        assert_eq!(refs["content"][index], inline["content"][index]);
    }
    let read = crate::read::ReadRequest::tail().with_media(MediaMode::MediaRefs);
    assert_eq!(read.check_media::<&str>(&[]), Err("media"));
    assert_eq!(read.check_media(&[crate::capabilities::MEDIA_REFS]), Ok(()));
    let history = crate::history::HistoryRequest::newest().with_media(MediaMode::MediaRefs);
    assert_eq!(history.check_media::<&str>(&[]), Err("media"));
    let wire = serde_json::to_value(history).unwrap();
    assert_eq!(wire["media"], "media_refs");
    assert!(serde_json::from_value::<crate::history::HistoryRequest>(wire).is_ok());
}
