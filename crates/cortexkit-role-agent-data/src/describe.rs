//! `agent_data.describe {}`: what this participant holds.
//!
//! The answer names the ref kinds the participant holds, so entorhinal
//! sends each ref only to the participant that declares its kind; the
//! participant's per-agent stores with their sync classes; and whether part
//! of an agent's data is a file another program owns and ships itself. A
//! read.

use std::{
    collections::{BTreeMap, HashSet},
    fmt,
};

use serde::{
    de::{value::MapAccessDeserializer, Error as _, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::Value;

/// The `describe` request: an empty object. Strict: any member is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DescribeRequest {}

impl DescribeRequest {
    pub fn new() -> Self {
        Self {}
    }
}

/// Feature name for a participant that can import and activate carried streams.
pub const CARRIED_IMPORT: &str = "carried_import";

/// The feature of a participant whose `prepare` takes `others`
/// (CONTRACT.md §7.4).
pub const PREPARE_OTHERS: &str = "prepare_others";

/// The feature of a participant whose `prepare` takes `receiver_reads`
/// (CONTRACT.md §7.4).
pub const PREPARE_RECEIVER_READS: &str = "prepare_receiver_reads";

/// The `describe` reply: `{ref_kinds, stores, external, optional?, archive?, detail?, formats?, features?}`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DescribeReply {
    /// The ref kinds this participant holds.
    pub ref_kinds: Vec<String>,
    /// Its per-agent stores.
    pub stores: Vec<Store>,
    /// True when part of an agent's data is a file another program owns
    /// and ships itself. Today only THALAMUS declares it, for the Claude
    /// Code transcripts behind its harness; a participant whose data door
    /// items can carry (the OpenCode and Pi harnesses among them) declares
    /// `false`.
    pub external: bool,
    /// True when a receiver may skip this participant if it does not run it.
    /// The move then completes with losses, and the source keeps its copy.
    /// Absent or false means required; only true is serialized.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// True when this participant accepts `release` to an archive file
    /// (CONTRACT.md §7.1). Absent means false; only true is serialized.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archive: bool,
    /// Optional and opaque: any JSON value is accepted and entorhinal
    /// passes it on without reading it, so a newer participant can add to
    /// it without breaking an older entorhinal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    /// What this participant writes and has tested it can read.
    #[serde(
        default,
        deserialize_with = "deserialize_formats",
        skip_serializing_if = "Option::is_none"
    )]
    pub formats: Option<Formats>,
    /// Feature names supported by this participant. Unknown names are kept.
    #[serde(
        default,
        deserialize_with = "deserialize_features",
        skip_serializing_if = "Option::is_none"
    )]
    pub features: Option<Vec<String>>,
}

impl DescribeReply {
    pub fn new(ref_kinds: Vec<String>, stores: Vec<Store>, external: bool) -> Self {
        Self {
            ref_kinds,
            stores,
            external,
            optional: false,
            archive: false,
            detail: None,
            formats: None,
            features: None,
        }
    }

    /// Set whether a participant missing on the receiver may be skipped.
    pub fn with_optional(mut self, optional: bool) -> Self {
        self.optional = optional;
        self
    }

    /// Set whether the participant accepts `release` to an archive file.
    pub fn with_archive(mut self, archive: bool) -> Self {
        self.archive = archive;
        self
    }

    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn with_formats(mut self, formats: Formats) -> Self {
        self.formats = Some(formats);
        self
    }

    /// List supported features, omitting the member when there are none.
    pub fn with_features(mut self, features: Vec<String>) -> Result<Self, &'static str> {
        if features.is_empty() {
            self.features = None;
        } else {
            validate_features(&features)?;
            self.features = Some(features);
        }
        Ok(self)
    }

    /// Whether this participant lists `ref_kind` in its `ref_kinds`.
    pub fn holds_kind(&self, ref_kind: &str) -> bool {
        self.ref_kinds.iter().any(|kind| kind == ref_kind)
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

fn validate_features(features: &[String]) -> Result<(), &'static str> {
    if features.is_empty() {
        return Err("omit features when listing none");
    }
    let mut seen = HashSet::with_capacity(features.len());
    for feature in features {
        if !(1..=64).contains(&feature.len())
            || !feature.as_bytes()[0].is_ascii_lowercase()
            || !feature
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err("feature names must match [a-z][a-z0-9_]{0,63}");
        }
        if !seen.insert(feature) {
            return Err("feature names must be unique");
        }
    }
    Ok(())
}

fn deserialize_features<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Vec<String>>, D::Error> {
    let features = Vec::<String>::deserialize(de)?;
    validate_features(&features).map_err(D::Error::custom)?;
    Ok(Some(features))
}

fn deserialize_formats<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Formats>, D::Error> {
    struct FormatsObject;

    impl<'de> Visitor<'de> for FormatsObject {
        type Value = Formats;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a formats object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Formats, A::Error> {
            Formats::deserialize(MapAccessDeserializer::new(map))
        }
    }

    // Require named members rather than serde's positional struct form.
    de.deserialize_map(FormatsObject).map(Some)
}

/// Participant-defined format strings. The registry compares them without
/// interpreting them (CONTRACT.md §7.1).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Formats {
    /// The current write format for each ref kind.
    pub writes: BTreeMap<String, String>,
    /// Formats the participant has tested it can read, including its current
    /// write formats.
    pub reads: Vec<String>,
}

impl Formats {
    pub fn new(writes: BTreeMap<String, String>, reads: Vec<String>) -> Self {
        Self { writes, reads }
    }
}

/// One per-agent store: `{name, sync_class}`. `sync_class` is the class the
/// CortexKit agent sync design (AGENT_SYNC in CONTRACT.md's Terms) assigns
/// the store: one of the [`sync_class`] constants. The wire carries it as a
/// plain string.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Store {
    pub name: String,
    pub sync_class: String,
}

impl Store {
    pub fn new(name: impl Into<String>, sync_class: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sync_class: sync_class.into(),
        }
    }
}

/// The closed set of `sync_class` spellings (CONTRACT.md §7.1). AGENT_SYNC
/// defines what each class means for a move.
pub mod sync_class {
    /// Class 1: owned by one agent.
    pub const AGENT: &str = "agent";
    /// Class 2: shared, with one writer.
    pub const SHARED_ONE_WRITER: &str = "shared_one_writer";
    /// Class 3: shared and merged.
    pub const SHARED_MERGED: &str = "shared_merged";
    /// Class 4: local to this Mac.
    pub const MACHINE_LOCAL: &str = "machine_local";
    /// Every class, in class order.
    pub const ALL: [&str; 4] = [AGENT, SHARED_ONE_WRITER, SHARED_MERGED, MACHINE_LOCAL];
}
