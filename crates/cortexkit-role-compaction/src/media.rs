//! Serving-model media limits and the fixed note used in place of a media item.

use serde::{de::Error, Deserialize, Deserializer, Serialize};

use crate::Digest;

pub use cortexkit_role_llm_runner::errors::MediaLimit;

/// Request-wide limits a provider can address by removing older media.
/// Each absent member is unknown, not unlimited.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<MediaCount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "sorted_long_edges")]
    pub long_edge_above: Option<Vec<MediaLongEdge>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub request_bytes: Option<u64>,
}

/// The most media items a request may hold, across its whole history.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaCount {
    #[serde(deserialize_with = "crate::integer::required")]
    pub max: u64,
    /// Strictly sorted by wire name. If absent, count both images and documents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "sorted_kinds")]
    pub kinds: Option<Vec<MediaKind>>,
}

/// The media kinds that can contribute to the item count, in wire-name order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaKind {
    Document,
    Image,
}

/// When the request contains more than `above` images and documents combined,
/// no image may have a side longer than `px`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaLongEdge {
    #[serde(deserialize_with = "crate::integer::required")]
    pub above: u64,
    #[serde(deserialize_with = "crate::integer::required")]
    pub px: u64,
}

/// A broken request-wide media limit on a `media_over_limit` ride.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaOver {
    pub limit: MediaLimit,
    /// The stated limit, or the limit as reported in the model provider's refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub value: Option<u64>,
    /// What the request holds, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::integer::optional")]
    pub actual: Option<u64>,
}

impl MediaLimits {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_count(mut self, count: MediaCount) -> Self {
        self.count = Some(count);
        self
    }

    pub fn with_long_edge_above(mut self, limits: Vec<MediaLongEdge>) -> Self {
        self.long_edge_above = Some(limits);
        self
    }

    pub fn with_request_bytes(mut self, bytes: u64) -> Self {
        self.request_bytes = Some(bytes);
        self
    }
}

impl MediaCount {
    pub fn new(max: u64, kinds: Option<Vec<MediaKind>>) -> Self {
        Self { max, kinds }
    }
}

impl MediaLongEdge {
    pub fn new(above: u64, px: u64) -> Self {
        Self { above, px }
    }
}

impl MediaOver {
    pub fn new(limit: MediaLimit, value: Option<u64>, actual: Option<u64>) -> Self {
        Self {
            limit,
            value,
            actual,
        }
    }
}

fn sorted_kinds<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<MediaKind>>, D::Error> {
    let kinds = Option::<Vec<MediaKind>>::deserialize(deserializer)?;
    if kinds
        .as_ref()
        .is_some_and(|kinds| !kinds.is_sorted_by(|a, b| a < b))
    {
        return Err(D::Error::custom("kinds must be sorted without repeats"));
    }
    Ok(kinds)
}

fn sorted_long_edges<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<MediaLongEdge>>, D::Error> {
    let limits = Option::<Vec<MediaLongEdge>>::deserialize(deserializer)?;
    if limits
        .as_ref()
        .is_some_and(|limits| !limits.is_sorted_by(|a, b| a.above < b.above))
    {
        return Err(D::Error::custom(
            "long_edge_above must ascend by above without repeats",
        ));
    }
    Ok(limits)
}

/// Stable reason words in the note that replaces a media item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaNoteReason {
    RequestCap,
    TooLarge,
    Modality,
    Carrier,
    Mime,
    Aged,
    Undecodable,
    StoreFailed,
    Provenance,
    NotRequested,
}

impl MediaNoteReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RequestCap => "request_cap",
            Self::TooLarge => "too_large",
            Self::Modality => "modality",
            Self::Carrier => "carrier",
            Self::Mime => "mime",
            Self::Aged => "aged",
            Self::Undecodable => "undecodable",
            Self::StoreFailed => "store_failed",
            Self::Provenance => "provenance",
            Self::NotRequested => "not_requested",
        }
    }
}

/// Render the fixed text that replaces a media item, with no trailing newline.
/// `size` and `sha256` describe the file's own bytes, not its encoding in the request.
pub fn render_media_note(
    mime: &str,
    size: u64,
    sha256: &[u8; 32],
    reason: MediaNoteReason,
) -> String {
    let kind = mime
        .split_once('/')
        .and_then(|(top, _)| {
            ["image", "audio", "video"]
                .into_iter()
                .find(|kind| top.eq_ignore_ascii_case(kind))
        })
        .unwrap_or("document");
    Digest::from_bytes(*sha256).with_str(|hex| {
        format!(
            "[media not shown: kind={kind} mime={mime} bytes={size} sha256={} reason={}]",
            &hex[..12],
            reason.as_str()
        )
    })
}
