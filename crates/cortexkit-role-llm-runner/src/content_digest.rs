//! The content identity used by transcript reads, compaction notices and
//! entry checksums, independent of the read's media representation.

use sha2::{Digest, Sha256};

/// Lowercase hexadecimal SHA-256 over supplied bytes. Payload refs pass
/// decoded payload bytes; content_digest passes RFC 8785-encoded JSON.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// SHA-256 over the full inline value's RFC 8785 (JCS) encoding. Message and
/// part identities never hash the descriptor replacing a payload on a read.
/// Given a plan as the runner received it, this is the plan's identity
/// (CONTRACT §10.1).
pub fn content_digest(value: &serde_json::Value) -> String {
    let canonical = serde_jcs::to_vec(value).expect("a JSON value always has a JCS encoding");
    sha256_hex(&canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// The digest was computed outside this crate, from the canonical bytes
    /// written out below.
    #[test]
    fn a_plans_identity_is_the_sha256_of_its_canonical_bytes() {
        const CANONICAL: &str = r#"{"composition_digest":"c1","step_transform_items":[{"params":{"a":null,"ü":"é"},"provider":"b"},{"provider":"a"}],"unknown_member":{"later":true},"z":1}"#;
        const IDENTITY: &str = "d136286f73ee37612f5c67aed60f17c6a73c5348acc445de97ad70ae64dcc242";
        let received = r#"{ "z": 1, "unknown_member": {"later": true},
            "step_transform_items": [
                {"provider": "b", "params": {"\u00fc": "\u00e9", "a": null}},
                {"provider": "a"}],
            "composition_digest": "c1" }"#;
        let plan: Value = serde_json::from_str(received).unwrap();
        assert_eq!(sha256_hex(CANONICAL.as_bytes()), IDENTITY);
        assert_eq!(content_digest(&plan), IDENTITY);

        let mut without_unknown = plan.clone();
        without_unknown
            .as_object_mut()
            .unwrap()
            .remove("unknown_member");
        let mut without_null = plan.clone();
        without_null["step_transform_items"][0]["params"] = json!({"ü": "é"});
        let mut reordered_items = plan.clone();
        reordered_items["step_transform_items"]
            .as_array_mut()
            .unwrap()
            .reverse();
        for other in [without_unknown, without_null, reordered_items] {
            assert_ne!(content_digest(&other), IDENTITY, "{other}");
        }
    }
}
