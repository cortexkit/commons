//! Pure work on large JSON bodies, done once per test process.
//!
//! Nearly every test runs all cases, and several cases script the same
//! megabytes of text or image data each time. Hashing and encoding them again
//! in an unoptimised build is most of what those runs would cost. Each table
//! here maps a whole input, compared by equality, to the answer the plain
//! function gives for it, so a caller cannot tell a remembered answer from a
//! new one.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use cortexkit_role_llm_runner::{
    content_digest::{content_digest as compute_digest, sha256_hex as compute_sha256},
    read::descriptors::PartDigest,
};

/// Inputs with less text than this are cheaper to work on than to look up.
const LARGE: usize = 16 * 1024;

/// Text one table keeps before it forgets its oldest entries.
const KEPT: usize = 64 * 1024 * 1024;

struct Entry<K, V> {
    weight: usize,
    key: K,
    answer: V,
}

/// Remembered answers, oldest first.
pub struct Memo<K, V>(Mutex<Vec<Arc<Entry<K, V>>>>);

impl<K, V: Clone> Memo<K, V> {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// The answer kept for the key that `same` accepts among those of this
    /// `weight`, or else `compute`'s, which is then kept under `key`.
    pub fn answer(
        &self,
        weight: usize,
        same: impl Fn(&K) -> bool,
        key: impl FnOnce() -> K,
        compute: impl FnOnce() -> V,
    ) -> V {
        // Compare outside the lock: tests on other threads use the table too.
        let candidates: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.weight == weight)
            .cloned()
            .collect();
        if let Some(entry) = candidates.iter().find(|entry| same(&entry.key)) {
            return entry.answer.clone();
        }
        let answer = compute();
        let mut entries = self.0.lock().unwrap();
        entries.push(Arc::new(Entry {
            weight,
            key: key(),
            answer: answer.clone(),
        }));
        let mut kept: usize = entries.iter().map(|entry| entry.weight).sum();
        while kept > KEPT {
            kept -= entries.remove(0).weight;
        }
        answer
    }
}

/// The bytes of text in `value`.
pub fn weight(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(weight).sum(),
        Value::Object(map) => map.iter().map(|(key, item)| key.len() + weight(item)).sum(),
        _ => 0,
    }
}

pub fn is_large(value: &Value) -> bool {
    weight(value) >= LARGE
}

/// The contract crate's `content_digest`.
pub fn content_digest(value: &Value) -> String {
    static KNOWN: Memo<Value, String> = Memo::new();
    let weight = weight(value);
    if weight < LARGE {
        return compute_digest(value);
    }
    KNOWN.answer(
        weight,
        |known| known == value,
        || value.clone(),
        || compute_digest(value),
    )
}

/// The contract crate's `sha256_hex`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    static KNOWN: Memo<Vec<u8>, String> = Memo::new();
    if bytes.len() < LARGE {
        return compute_sha256(bytes);
    }
    KNOWN.answer(
        bytes.len(),
        |known| known == bytes,
        || bytes.to_vec(),
        || compute_sha256(bytes),
    )
}

/// `bytes` as standard Base64.
pub fn base64(bytes: &[u8]) -> String {
    static KNOWN: Memo<Vec<u8>, String> = Memo::new();
    if bytes.len() < LARGE {
        return STANDARD.encode(bytes);
    }
    KNOWN.answer(
        bytes.len(),
        |known| known == bytes,
        || bytes.to_vec(),
        || STANDARD.encode(bytes),
    )
}

/// The bytes the standard Base64 `text` stands for, or `None` if it is not.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    static KNOWN: Memo<String, Option<Vec<u8>>> = Memo::new();
    if text.len() < LARGE {
        return STANDARD.decode(text).ok();
    }
    KNOWN.answer(
        text.len(),
        |known| known == text,
        || text.to_owned(),
        || STANDARD.decode(text).ok(),
    )
}

/// The contract crate's `PartDigest::new`.
pub fn part_digest(part: &str, value: &Value) -> PartDigest {
    PartDigest {
        part: part.to_owned(),
        digest: content_digest(value),
    }
}

/// `text` as a JSON string.
fn quoted(text: &str) -> Arc<str> {
    static KNOWN: Memo<String, Arc<str>> = Memo::new();
    KNOWN.answer(
        text.len(),
        |known| known == text,
        || text.to_owned(),
        || serde_json::to_string(text).unwrap().into(),
    )
}

fn write_encoded(value: &Value, out: &mut String) {
    match value {
        Value::String(text) if text.len() >= LARGE => out.push_str(&quoted(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_encoded(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap());
                out.push(':');
                write_encoded(item, out);
            }
            out.push('}');
        }
        small => out.push_str(&serde_json::to_string(small).unwrap()),
    }
}

/// `value.to_string()`.
pub fn encoded(value: &Value) -> String {
    if !is_large(value) {
        return serde_json::to_string(value).unwrap();
    }
    let mut out = String::new();
    write_encoded(value, &mut out);
    out
}

/// `value.to_string().len()`.
pub fn encoded_len(value: &Value) -> usize {
    match value {
        value if !is_large(value) => serde_json::to_string(value).unwrap().len(),
        Value::String(text) => quoted(text).len(),
        Value::Array(items) => {
            1 + items
                .iter()
                .map(|item| encoded_len(item) + 1)
                .sum::<usize>()
        }
        Value::Object(map) => {
            1 + map
                .iter()
                .map(|(key, item)| {
                    serde_json::to_string(key).unwrap().len() + 1 + encoded_len(item) + 1
                })
                .sum::<usize>()
        }
        _ => unreachable!("a large value holds text"),
    }
}

#[test]
fn large_bodies_get_the_same_answers_as_the_plain_functions() {
    let long = "a\"\\\n§🦀".repeat(LARGE);
    let bodies = [
        json!(null),
        json!({}),
        json!({"text": "short \"text\"", "n": [1, -2.5, true, null, [], {}]}),
        json!(long),
        json!([long, "after", [long]]),
        json!({"a \"key\"": long, "empty": [], "nested": {"b": [1, {"c": long}], "d": null}}),
    ];
    // The second round is answered from the tables.
    for body in bodies.iter().chain(&bodies) {
        assert_eq!(encoded(body), body.to_string());
        assert_eq!(encoded_len(body), body.to_string().len());
        assert_eq!(content_digest(body), compute_digest(body));
        assert_eq!(part_digest("k", body), PartDigest::new("k", body));
        let bytes = body.to_string().into_bytes();
        assert_eq!(sha256_hex(&bytes), compute_sha256(&bytes));
        let text = STANDARD.encode(&bytes);
        assert_eq!(base64(&bytes), text);
        assert_eq!(from_base64(&text), Some(bytes));
        assert_eq!(from_base64(&format!("{text}!")), None);
    }
    // The same amount of text in another place is another input.
    let moved =
        json!({"a \"key\"": long, "empty": [], "nested": {"d": [1, {"c": long}], "b": null}});
    assert_eq!(content_digest(&moved), compute_digest(&moved));
}
