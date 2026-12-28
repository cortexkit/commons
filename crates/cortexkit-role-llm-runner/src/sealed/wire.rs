use serde::{Deserialize, Deserializer, Serialize};

use super::{Formats, PartRef, SealedPart, SealedThrough};
use crate::harness_move::{package_object, Model};

/// Row shapes are open strings in answers. Absent means the runner's own rows.
pub mod row_shapes {
    /// The common stored message shape served on a page of closed rows.
    pub const BROCA: &str = "broca";
}

/// The `sealed` member of an import or package header. All
/// reference fields are required; unknown fields could hide a part's identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SealedParts {
    pub parts: Vec<SealedPart>,
}

impl SealedParts {
    pub fn new(parts: Vec<SealedPart>) -> Self {
        Self { parts }
    }
}

impl<'de> Deserialize<'de> for SealedParts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            parts: Vec<StrictPart>,
        }
        let fields: Fields = package_object(d)?;
        Ok(Self::new(
            fields.parts.into_iter().map(|part| part.0).collect(),
        ))
    }
}

struct StrictPart(SealedPart);

impl<'de> Deserialize<'de> for StrictPart {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            store: String,
            locator: String,
            incarnation: String,
            position: String,
            first: u64,
            tag_before: u64,
            #[serde(deserialize_with = "strict_through")]
            through: SealedThrough,
        }
        let fields: Fields = package_object(d)?;
        Ok(Self(SealedPart::new(
            PartRef::new(fields.store, fields.locator, fields.incarnation),
            fields.position,
            fields.first,
            fields.tag_before,
            fields.through,
        )))
    }
}

fn strict_through<'de, D: Deserializer<'de>>(d: D) -> Result<SealedThrough, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        ordinal: u64,
        mid: String,
        tag_checkpoint: u64,
    }
    let fields: Fields = package_object(d)?;
    Ok(SealedThrough::new(
        fields.ordinal,
        fields.mid,
        fields.tag_checkpoint,
    ))
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FreezeRequest {
    pub move_id: String,
    pub request_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<FreezeSealedRequest>,
}

impl FreezeRequest {
    pub fn new(move_id: impl Into<String>, request_key: impl Into<String>) -> Self {
        Self {
            move_id: move_id.into(),
            request_key: request_key.into(),
            sealed: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FreezeSealedRequest {
    pub to: FreezeDestination,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_limit: Option<u64>,
}

impl FreezeSealedRequest {
    pub fn new(to: FreezeDestination, input_limit: Option<u64>) -> Self {
        Self { to, input_limit }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FreezeDestination {
    pub harness: String,
    pub model: Model,
}

impl FreezeDestination {
    pub fn new(harness: impl Into<String>, model: Model) -> Self {
        Self {
            harness: harness.into(),
            model,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FreezeAnswer {
    pub idle: bool,
    pub queued: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<FreezeThrough>,
    /// Present only on an idle freeze that prepared sealed references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<FreezeSealedAnswer>,
    /// While present, the session is still running and accepting sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealing: Option<SealingProgress>,
}

impl FreezeAnswer {
    pub fn new(idle: bool, queued: u64) -> Self {
        Self {
            idle,
            queued,
            paused: None,
            through: None,
            sealed: None,
            sealing: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FreezeThrough {
    pub mid: String,
    pub source_entry: u64,
}

impl FreezeThrough {
    pub fn new(mid: impl Into<String>, source_entry: u64) -> Self {
        Self {
            mid: mid.into(),
            source_entry,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FreezeSealedAnswer {
    pub parts: Vec<SealedPart>,
    pub fits: bool,
    /// The measured input tokens of the last real request under the view that
    /// applies. Absent when the source doesn't know it, never an estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The format names a reader of the frozen session needs, in the form of
    /// `sealed_formats` on `session.head` and checked with
    /// [`super::check_formats`]. They may be more than the head named, because
    /// a runner can be updated in between, so the coordinator compares again
    /// before the export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formats: Option<Formats>,
}

impl FreezeSealedAnswer {
    pub fn new(parts: Vec<SealedPart>, fits: bool) -> Self {
        Self {
            parts,
            fits,
            size: None,
            formats: None,
        }
    }

    pub fn with_size(mut self, input_tokens: u64) -> Self {
        self.size = Some(input_tokens);
        self
    }

    pub fn with_formats(mut self, formats: Formats) -> Self {
        self.formats = Some(formats);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealingProgress {
    pub done: u64,
    pub total: u64,
}

impl SealingProgress {
    pub fn new(done: u64, total: u64) -> Self {
        Self { done, total }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ExportRequest {
    pub move_id: String,
    pub through_mid: String,
    pub reader: String,
    pub request_key: String,
    #[serde(
        default,
        deserialize_with = "export_sealed",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub sealed: bool,
}

fn export_sealed<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if bool::deserialize(d)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("sealed must be true when present"))
    }
}

impl ExportRequest {
    pub fn new(move_id: String, through_mid: String, reader: String, request_key: String) -> Self {
        Self {
            move_id,
            through_mid,
            reader,
            request_key,
            sealed: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ExportAnswer {
    pub package_id: String,
    pub format: String,
    pub bytes: u64,
    pub sha256: String,
    pub entries: u64,
    pub media: ExportMedia,
}

impl ExportAnswer {
    pub fn new(
        package_id: String,
        bytes: u64,
        sha256: String,
        entries: u64,
        media: ExportMedia,
    ) -> Self {
        Self {
            package_id,
            format: crate::harness_move::FORMAT.into(),
            bytes,
            sha256,
            entries,
            media,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ExportMedia {
    pub count: u64,
    pub bytes: u64,
}

impl ExportMedia {
    pub fn new(count: u64, bytes: u64) -> Self {
        Self { count, bytes }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ImportRequest {
    pub package: ImportPackage,
    pub move_id: String,
    pub to: String,
    pub model: Model,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    pub request_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<SealedParts>,
}

impl ImportRequest {
    pub fn new(
        package: ImportPackage,
        move_id: String,
        to: String,
        model: Model,
        request_key: String,
    ) -> Self {
        Self {
            package,
            move_id,
            to,
            model,
            session_name: None,
            request_key,
            sealed: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ImportPackage {
    pub runner_module: String,
    pub package_id: String,
    pub bytes: u64,
    pub sha256: String,
}

impl ImportPackage {
    pub fn new(runner_module: String, package_id: String, bytes: u64, sha256: String) -> Self {
        Self {
            runner_module,
            package_id,
            bytes,
            sha256,
        }
    }
}

/// The answer of `harness_move.import`. It has a move list exactly when the
/// package's header has `compaction` (CONTRACT §9.31, `sealed_history.compaction`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ImportReply {
    pub session_id_new: String,
    pub session_ref_new: String,
    /// Points to the bytes the compaction provider reads, not an inline list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<ImportList>,
}

impl ImportReply {
    pub fn new(
        session_id_new: impl Into<String>,
        session_ref_new: impl Into<String>,
        list: Option<ImportList>,
    ) -> Self {
        Self {
            session_id_new: session_id_new.into(),
            session_ref_new: session_ref_new.into(),
            list,
        }
    }
}

/// The answer of `harness_move.import` for a chat with a compaction provider.
/// Read an answer as [`ImportReply`], which also knows a chat without one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ImportAnswer {
    pub session_id_new: String,
    pub session_ref_new: String,
    /// Points to the bytes the compaction provider reads, not an inline list.
    pub list: ImportList,
}

impl ImportAnswer {
    pub fn new(session_id_new: String, session_ref_new: String, list: ImportList) -> Self {
        Self {
            session_id_new,
            session_ref_new,
            list,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ImportList {
    pub id: String,
    pub messages: u64,
    pub bytes: u64,
    pub sha256: String,
}

impl ImportList {
    pub fn new(id: String, messages: u64, bytes: u64, sha256: String) -> Self {
        Self {
            id,
            messages,
            bytes,
            sha256,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct LeaveRequest {
    pub move_id: String,
    pub request_key: String,
}

impl LeaveRequest {
    pub fn new(move_id: impl Into<String>, request_key: impl Into<String>) -> Self {
        Self {
            move_id: move_id.into(),
            request_key: request_key.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct LeaveAnswer {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReleasePartRequest {
    pub part: PartRef,
    pub request_key: String,
}

impl ReleasePartRequest {
    pub fn new(part: PartRef, request_key: impl Into<String>) -> Self {
        Self {
            part,
            request_key: request_key.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReleasePartAnswer {
    pub released: bool,
}

impl ReleasePartAnswer {
    pub fn new(released: bool) -> Self {
        Self { released }
    }
}
