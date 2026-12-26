//! Atomic validation of the independent `media-provider/v1` catalog slot.

use std::collections::BTreeSet;

use cortexkit_role_media::describe::{Engine, Kind};
use serde::{ser::SerializeStruct, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// One entry of a slot's `preferred` list: an engine of the same module, on this
/// computer, that comes before every engine that isn't listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PreferredEngine {
    pub kind: Kind,
    pub provider: String,
    pub model: String,
}

impl PreferredEngine {
    pub fn new(kind: Kind, provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            kind,
            provider: provider.into(),
            model: model.into(),
        }
    }

    /// Whether this entry names `engine`. Compare only with engines of the same slot:
    /// another module's engine of the same name isn't the listed one.
    pub fn names(&self, engine: &Engine) -> bool {
        self.kind == engine.kind && self.provider == engine.provider && self.model == engine.model
    }
}

/// Why an entry of `preferred`, or the whole list, doesn't count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IgnoredReason {
    /// Not a list, or an entry without the three strings.
    Malformed,
    /// The slot doesn't declare this engine.
    NotDeclared,
    /// The slot declares this engine without `local: true`.
    NotLocal,
    /// An earlier entry names the same engine and keeps its place.
    Repeated,
}

impl IgnoredReason {
    /// A stable word for logs and health.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::NotDeclared => "not_declared",
            Self::NotLocal => "not_local",
            Self::Repeated => "repeated",
        }
    }

    /// Whether this can happen without a mistake. After a model was removed, `preferred`
    /// may name it for a moment longer than `engines` does. A router shows such an entry as
    /// a note on its health, and never calls itself unhealthy for it.
    pub fn is_expected(self) -> bool {
        matches!(self, Self::NotDeclared | Self::Repeated)
    }
}

/// A part of `preferred` that was left out. The engines and the other entries still count.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IgnoredPreferred {
    /// `preferred` for the whole list, or `preferred[<i>]` for one entry.
    pub field: String,
    pub reason: IgnoredReason,
}

impl std::fmt::Display for IgnoredPreferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ignored at {}", self.reason.as_str(), self.field)
    }
}

/// A media declaration is returned only after every engine has passed.
/// The caller must separately require the catalog's nonce verification.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct EngineDeclarations {
    pub engines: Vec<Engine>,
    /// The usable entries of the slot's `preferred` list, best first. Each names an engine
    /// of `engines` with `local: true`, once. Only a router that declares
    /// `select_media_preferred` ranks by it.
    pub preferred: Vec<PreferredEngine>,
    /// What was left out of `preferred`, for the router's health. Never on the wire.
    pub ignored_preferred: Vec<IgnoredPreferred>,
    preferred_present: bool,
}

impl PartialEq for EngineDeclarations {
    fn eq(&self, other: &Self) -> bool {
        self.engines == other.engines
            && self.preferred == other.preferred
            && self.ignored_preferred == other.ignored_preferred
            && self.takes_words_locally() == other.takes_words_locally()
    }
}

impl EngineDeclarations {
    pub fn new(engines: Vec<Engine>) -> Self {
        Self {
            engines,
            preferred: Vec::new(),
            ignored_preferred: Vec::new(),
            preferred_present: false,
        }
    }

    /// For a provider that writes its slot: engines of its own list, best first. An empty
    /// list still writes the member and says the provider can drop words for a local engine.
    pub fn with_preferred(mut self, preferred: Vec<PreferredEngine>) -> Self {
        self.preferred = preferred;
        self.preferred_present = true;
        self
    }

    /// Whether the slot has `preferred`, even if empty or with no usable entries. The
    /// member declares that the module takes the words and drops them for a local engine
    /// without `bias_limit`. Use this rather than testing whether `preferred` is nonempty.
    pub fn takes_words_locally(&self) -> bool {
        self.preferred_present || !self.preferred.is_empty()
    }
}

impl Serialize for EngineDeclarations {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let present = self.takes_words_locally();
        let mut slot =
            serializer.serialize_struct("EngineDeclarations", 1 + usize::from(present))?;
        slot.serialize_field("engines", &self.engines)?;
        if present {
            slot.serialize_field("preferred", &self.preferred)?;
        }
        slot.end()
    }
}

impl<'de> Deserialize<'de> for EngineDeclarations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        fn present_list<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Vec<PreferredEngine>>, D::Error> {
            // Only a missing member defaults to None. A present null still isn't a list.
            Vec::deserialize(deserializer).map(Some)
        }

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename = "EngineDeclarations")]
        struct Slot {
            engines: Vec<Engine>,
            #[serde(default, deserialize_with = "present_list")]
            preferred: Option<Vec<PreferredEngine>>,
        }

        let Slot { engines, preferred } = Slot::deserialize(deserializer)?;
        let slot = Self::new(engines);
        Ok(match preferred {
            Some(preferred) => slot.with_preferred(preferred),
            None => slot,
        })
    }
}

/// A health diagnostic, not a partially applicable declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EngineDeclarationError {
    pub code: String,
    pub field: String,
}

impl EngineDeclarationError {
    pub fn new(code: impl Into<String>, field: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            field: field.into(),
        }
    }
}

impl std::fmt::Display for EngineDeclarationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}", self.code, self.field)
    }
}

impl std::error::Error for EngineDeclarationError {}

/// Read engines from the media contract's `media-provider/v1` catalog slot.
///
/// The slot belongs to the media contract. Routing reads `engines`, which is
/// required, and `preferred`. The media provider may carry other members, including
/// describe's group facts; those members are ignored. One malformed engine
/// still rejects the whole slot. A mistake in `preferred` never does: it only costs the
/// entry its place, and [`EngineDeclarations::ignored_preferred`] names it.
pub fn parse_engine_declarations(
    value: &Value,
) -> Result<EngineDeclarations, EngineDeclarationError> {
    let object = value
        .as_object()
        .ok_or_else(|| EngineDeclarationError::new("invalid_params", "$"))?;
    let engines = object
        .get("engines")
        .ok_or_else(|| EngineDeclarationError::new("invalid_params", "engines"))?;
    let mut declarations = EngineDeclarations::new(parse_engines(engines, "engines", false)?);
    if let Some(preferred) = object.get("preferred") {
        declarations.preferred_present = true;
        read_preferred(preferred, &mut declarations);
    }
    Ok(declarations)
}

fn read_preferred(value: &Value, declarations: &mut EngineDeclarations) {
    let Some(entries) = value.as_array() else {
        declarations.ignored_preferred.push(IgnoredPreferred {
            field: "preferred".into(),
            reason: IgnoredReason::Malformed,
        });
        return;
    };
    for (index, value) in entries.iter().enumerate() {
        // Unknown members are allowed here, unlike in an engine, so that an entry can gain
        // one later without losing its place on routers that don't know it yet.
        let entry: Option<PreferredEngine> = value
            .is_object()
            .then(|| serde_json::from_value(value.clone()).ok())
            .flatten();
        let reason = match entry {
            None => IgnoredReason::Malformed,
            Some(entry) => match declarations.engines.iter().find(|e| entry.names(e)) {
                None => IgnoredReason::NotDeclared,
                Some(engine) if !engine.local => IgnoredReason::NotLocal,
                Some(_) if declarations.preferred.contains(&entry) => IgnoredReason::Repeated,
                Some(_) => {
                    declarations.preferred.push(entry);
                    continue;
                }
            },
        };
        declarations.ignored_preferred.push(IgnoredPreferred {
            field: format!("preferred[{index}]"),
            reason,
        });
    }
}

pub(crate) fn parse_engines(
    value: &Value,
    path: &str,
    caller_local: bool,
) -> Result<Vec<Engine>, EngineDeclarationError> {
    let values = value
        .as_array()
        .ok_or_else(|| EngineDeclarationError::new("invalid_params", path))?;
    let mut engines = Vec::with_capacity(values.len());
    let mut keys = BTreeSet::new();
    for (index, value) in values.iter().enumerate() {
        let path = format!("{path}[{index}]");
        let error =
            |code: &str, field: &str| EngineDeclarationError::new(code, format!("{path}.{field}"));
        let object = value
            .as_object()
            .ok_or_else(|| EngineDeclarationError::new("invalid_params", &path))?;
        const STRINGS: &[&str] = &["kind", "provider", "model", "latency_class"];
        const LISTS: &[&str] = &[
            "formats",
            "reference_formats",
            "languages",
            "voices",
            "sizes",
            "resolutions",
            "aspect_ratios",
            "qualities",
        ];
        if let Some(key) = object.keys().find(|key| {
            !STRINGS.contains(&key.as_str())
                && !LISTS.contains(&key.as_str())
                && ![
                    "local",
                    "max_input_bytes",
                    "max_duration_ms",
                    "bias_limit",
                    "audio",
                ]
                .contains(&key.as_str())
        }) {
            return Err(error("unknown_member", key));
        }
        for field in STRINGS {
            if !object.get(*field).is_some_and(Value::is_string) {
                return Err(error("invalid_params", field));
            }
        }
        for field in ["provider", "model"] {
            if object[field]
                .as_str()
                .is_some_and(|v| v.chars().count() > 256)
            {
                return Err(error("fact_too_long", field));
            }
        }
        if !object.get("local").is_some_and(Value::is_boolean)
            || (caller_local && object["local"] != true)
        {
            return Err(error("invalid_params", "local"));
        }
        if object.get("audio").is_some_and(|audio| !audio.is_boolean()) {
            return Err(error("invalid_params", "audio"));
        }
        for field in LISTS {
            match object.get(*field) {
                None if *field != "formats" => continue,
                Some(Value::Null) if *field != "formats" => continue,
                Some(Value::Array(list)) => {
                    for (i, entry) in list.iter().enumerate() {
                        let item_path = format!("{field}[{i}]");
                        let aspect_ratio = *field == "aspect_ratios";
                        let text = entry.as_str().ok_or_else(|| {
                            let code = if aspect_ratio {
                                "aspect_ratios_invalid"
                            } else {
                                "invalid_params"
                            };
                            error(code, &item_path)
                        })?;
                        if text.chars().count() > 256 {
                            return Err(error("fact_too_long", &item_path));
                        }
                        if aspect_ratio && !aspect_ratio_is_valid(text) {
                            return Err(error("aspect_ratios_invalid", &item_path));
                        }
                    }
                    if *field == "formats" && list.is_empty() {
                        return Err(error("formats_empty", field));
                    }
                }
                _ => return Err(error("invalid_params", field)),
            }
        }
        for field in ["max_input_bytes", "max_duration_ms"] {
            if object
                .get(field)
                .is_some_and(|value| !value.is_null() && value.as_u64().is_none())
            {
                return Err(error("invalid_params", field));
            }
        }
        if let Some(limit) = object.get("bias_limit") {
            let limit = limit
                .as_object()
                .ok_or_else(|| error("bias_limit_invalid", "bias_limit"))?;
            if let Some(key) = limit
                .keys()
                .find(|key| !["unit", "max"].contains(&key.as_str()))
            {
                return Err(error("unknown_member", &format!("bias_limit.{key}")));
            }
            if !limit.get("unit").is_some_and(Value::is_string) {
                return Err(error("invalid_params", "bias_limit.unit"));
            }
            if !limit
                .get("max")
                .and_then(Value::as_u64)
                .is_some_and(|max| max >= 1)
            {
                return Err(error("bias_limit_invalid", "bias_limit.max"));
            }
        }
        let engine: Engine = serde_json::from_value(value.clone())
            .map_err(|_| EngineDeclarationError::new("invalid_params", &path))?;
        if engine.local && engine.kind == Kind::Realtime {
            return Err(error("local_realtime_engine", "local"));
        }
        if !keys.insert((
            engine.kind.clone(),
            engine.provider.clone(),
            engine.model.clone(),
        )) {
            return Err(error("duplicate_engine", "model"));
        }
        engines.push(engine);
    }
    Ok(engines)
}

fn aspect_ratio_is_valid(value: &str) -> bool {
    fn positive_integer(part: &str) -> bool {
        part.bytes().all(|digit| digit.is_ascii_digit()) && part.bytes().any(|digit| digit != b'0')
    }
    value
        .split_once(':')
        .is_some_and(|(width, height)| positive_integer(width) && positive_integer(height))
}
