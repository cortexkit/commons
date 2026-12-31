//! Earlier parts of a chat that can't be joined with it (CONTRACT §9.44).

use serde::{Deserialize, Serialize};

/// The most decoded bytes that one `session.kept_part_read` serves.
pub const MAX_READ_BYTES: u64 = 131_072;

/// The values of [`KeptPart::code`]. Readers accept others.
pub mod codes {
    /// Another computer that may have deleted the chat couldn't be asked.
    pub const DELETION_UNKNOWN: &str = "deletion_unknown";
    /// The backup doesn't know yet which chat the part belongs to.
    pub const NOT_BOUND: &str = "not_bound";
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KeptPartsRequest {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct KeptPartsReply {
    /// Oldest first.
    pub parts: Vec<KeptPart>,
}

impl KeptPartsReply {
    pub fn new(parts: Vec<KeptPart>) -> Self {
        Self { parts }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct KeptPart {
    /// An opaque name.
    pub part: String,
    /// What the part takes on the disk, not the size of its document.
    pub bytes: u64,
    pub kept_since_ms: u64,
    pub readable: bool,
    /// Why it can't be read now: one of [`codes`], or a value from a later version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl KeptPart {
    pub fn readable(part: impl Into<String>, bytes: u64, kept_since_ms: u64) -> Self {
        Self {
            part: part.into(),
            bytes,
            kept_since_ms,
            readable: true,
            code: None,
        }
    }

    pub fn unreadable(
        part: impl Into<String>,
        bytes: u64,
        kept_since_ms: u64,
        code: impl Into<String>,
    ) -> Self {
        Self {
            readable: false,
            code: Some(code.into()),
            ..Self::readable(part, bytes, kept_since_ms)
        }
    }
}

/// The request of `session.kept_part_file` and `session.kept_part_drop`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct KeptPartRequest {
    pub part: String,
}

impl KeptPartRequest {
    pub fn new(part: impl Into<String>) -> Self {
        Self { part: part.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum KeptPartFileReply {
    Preparing {
        retry_after_ms: u64,
    },
    Ready {
        size: u64,
        /// The document's SHA-256, in lowercase hex.
        sha256: String,
        /// A proposed file name without a folder. It comes from another
        /// program, so an app checks it before it uses it as a name.
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct KeptPartReadRequest {
    pub part: String,
    pub sha256: String,
    pub offset: u64,
    pub length: u64,
}

impl KeptPartReadRequest {
    pub fn new(
        part: impl Into<String>,
        sha256: impl Into<String>,
        offset: u64,
        length: u64,
    ) -> Self {
        Self {
            part: part.into(),
            sha256: sha256.into(),
            offset,
            length,
        }
    }

    /// The field that `invalid_params` names for a document of `size` bytes.
    pub fn check(&self, size: u64) -> Result<(), &'static str> {
        if self.length > MAX_READ_BYTES {
            return Err("length");
        }
        if self.offset > size {
            return Err("offset");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct KeptPartReadReply {
    /// Base64; empty at the document's end.
    pub data: String,
    /// The whole document's size in bytes.
    pub size: u64,
}

impl KeptPartReadReply {
    pub fn new(data: impl Into<String>, size: u64) -> Self {
        Self {
            data: data.into(),
            size,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct KeptPartDropReply {
    /// `false` when the part was gone already.
    pub dropped: bool,
}

impl KeptPartDropReply {
    pub fn new(dropped: bool) -> Self {
        Self { dropped }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{errors, read::HeadMeta, vectors};

    #[test]
    fn kept_parts_samples_decode_and_round_trip() {
        let sample = vectors::load("kept-parts.json");
        let head: HeadMeta = vectors::round_trip("head", &sample["head"]);
        assert_eq!(head.kept_parts, Some(2));
        assert_eq!(head.with_kept_parts(0).kept_parts, None);

        let _: KeptPartsRequest = vectors::round_trip("list", &sample["list"]["request"]);
        let list: KeptPartsReply = vectors::round_trip("list", &sample["list"]["answer"]);
        let [first, second] = &list.parts[..] else {
            panic!("two parts")
        };
        assert_eq!(
            *first,
            KeptPart::readable(&first.part, first.bytes, first.kept_since_ms)
        );
        assert!(first.kept_since_ms < second.kept_since_ms);
        assert_eq!(second.code.as_deref(), Some(codes::DELETION_UNKNOWN));
        assert!(!second.readable);

        let file: KeptPartRequest = vectors::round_trip("file", &sample["file"]["request"]);
        assert_eq!(file.part, first.part);
        let preparing: KeptPartFileReply =
            vectors::round_trip("preparing", &sample["file"]["preparing"]);
        assert!(matches!(preparing, KeptPartFileReply::Preparing { .. }));
        let ready: KeptPartFileReply = vectors::round_trip("ready", &sample["file"]["ready"]);
        let KeptPartFileReply::Ready { size, sha256, .. } = ready else {
            panic!("ready")
        };
        let read: KeptPartReadRequest = vectors::round_trip("read", &sample["read"]["request"]);
        assert_eq!(read.sha256, sha256);
        assert_eq!(read.check(size), Ok(()));
        let answer: KeptPartReadReply = vectors::round_trip("read", &sample["read"]["answer"]);
        assert_eq!(answer.size, size);

        let _: KeptPartRequest = vectors::round_trip("drop", &sample["drop"]["request"]);
        let dropped: KeptPartDropReply = vectors::round_trip("drop", &sample["drop"]["answer"]);
        assert!(dropped.dropped);
        for refusal in vectors::cases(&sample, "refusals") {
            let code = refusal["code"].as_str().unwrap();
            assert!(errors::CODES.contains(&code), "{code}");
            assert_eq!(
                errors::is_retryable(code),
                refusal["detail"].get("retry_after_ms").is_some(),
                "{code}"
            );
        }
    }

    #[test]
    fn a_kept_part_read_names_the_field_that_is_wrong() {
        let read = |offset, length| KeptPartReadRequest::new("p", "00", offset, length).check(10);
        assert_eq!(read(10, MAX_READ_BYTES), Ok(()));
        assert_eq!(read(0, MAX_READ_BYTES + 1), Err("length"));
        assert_eq!(read(11, 1), Err("offset"));
    }

    #[test]
    fn kept_part_requests_refuse_what_they_do_not_know() {
        for text in [
            r#"{"part":"p","session":"another"}"#,
            r#"{"part":null}"#,
            "{}",
        ] {
            assert!(
                serde_json::from_str::<KeptPartRequest>(text).is_err(),
                "{text}"
            );
        }
        assert!(serde_json::from_str::<KeptPartsRequest>(r#"{"all":true}"#).is_err());
    }
}
