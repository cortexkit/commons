use serde::{Deserialize, Deserializer, Serialize};

use crate::{optional_nanos, present};

macro_rules! open_string_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
        #[serde(from = "String", into = "String")]
        #[non_exhaustive]
        pub enum $name {
            $($variant,)+
            Unknown(String),
        }

        impl $name {
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $wire,)+
                    Self::Unknown(value) => value,
                }
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                match value.as_str() {
                    $($wire => Self::$variant,)+
                    _ => Self::Unknown(value),
                }
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => $wire.into(),)+
                    $name::Unknown(value) => value,
                }
            }
        }
    };
}

pub(super) use open_string_enum;

open_string_enum!(MediaKind {
    Image => "image",
    Video => "video",
    Speech => "speech",
    Transcription => "transcription",
    Music => "music",
});

open_string_enum!(MediaUse {
    Alfonso => "alfonso",
    Stack => "stack",
});

open_string_enum!(
    /// What the estimate of a `budget.verdict` is for. Absent, it is for the next step.
    EstCovers {
        Run => "run",
    }
);

open_string_enum!(MediaScope {
    Alfonso => "alfonso",
    Project => "project",
    Workspace => "workspace",
    Overall => "overall",
});

open_string_enum!(Mode {
    Ask => "ask",
    Limit => "limit",
});

open_string_enum!(MediaPeriod {
    Day => "day",
    Month => "month",
    Once => "once",
});

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum Covers {
    Media,
    Kind(MediaKind),
    Unknown(String),
}

impl Covers {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Media => "media",
            Self::Kind(kind) => kind.as_str(),
            Self::Unknown(value) => value,
        }
    }
}

impl From<String> for Covers {
    fn from(value: String) -> Self {
        if value == "media" {
            return Self::Media;
        }
        match MediaKind::from(value) {
            MediaKind::Unknown(value) => Self::Unknown(value),
            kind => Self::Kind(kind),
        }
    }
}

impl From<Covers> for String {
    fn from(value: Covers) -> Self {
        match value {
            Covers::Media => "media".into(),
            Covers::Kind(kind) => kind.into(),
            Covers::Unknown(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MediaSpend {
    pub kind: MediaKind,
    #[serde(rename = "use")]
    pub media_use: MediaUse,
    pub provider: String,
    pub model: String,
    pub output: String,
    /// Sent only to an owner that lists [`crate::MEDIA_OUTPUT_FACTS_CAPABILITY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_facts: Option<Box<OutputFacts>>,
}

/// What `output` says, as numbers, so that a card can say it in the person's
/// language. They only choose words: a fact that can't be read is left out, and
/// never makes a request malformed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct OutputFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub characters: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u64>,
    /// A MIME type, such as `video/mp4`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

impl<'de> Deserialize<'de> for OutputFacts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let facts = serde_json::Value::deserialize(deserializer)?;
        let number = |name: &str| facts[name].as_u64().filter(|n| *n <= crate::MAX_NANOS);
        Ok(Self {
            count: number("count"),
            duration_ms: number("duration_ms"),
            characters: number("characters"),
            width: number("width"),
            height: number("height"),
            format: facts["format"]
                .as_str()
                .filter(|text| is_mime(text))
                .map(str::to_owned),
        })
    }
}

fn is_mime(text: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&byte))
    };
    text.len() <= 100
        && text
            .split_once('/')
            .is_some_and(|(kind, sub)| part(kind) && part(sub))
}

impl MediaSpend {
    pub fn with_output_facts(mut self, facts: OutputFacts) -> Self {
        self.output_facts = Some(Box::new(facts));
        self
    }

    pub fn new(
        kind: MediaKind,
        media_use: MediaUse,
        provider: impl Into<String>,
        model: impl Into<String>,
        output: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            media_use,
            provider: provider.into(),
            model: model.into(),
            output: output.into(),
            output_facts: None,
        }
    }
}

/// A rule shown on a card for media an agent requests (`media.use: "alfonso"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaRule {
    pub scope: MediaScope,
    /// The agent, project or workspace id. Absent for an overall rule.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<String>,
    pub covers: Covers,
    pub mode: Mode,
    /// True only when the owner asks because no media rule covers the request.
    #[serde(
        default,
        deserialize_with = "read_default",
        skip_serializing_if = "not_true"
    )]
    pub default: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub period: Option<MediaPeriod>,
    #[serde(
        default,
        with = "optional_nanos",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit_nanos: Option<u64>,
    /// Counted spend plus open reservations this period, before this request.
    #[serde(
        default,
        with = "optional_nanos",
        skip_serializing_if = "Option::is_none"
    )]
    pub spent_nanos: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub resets_at_ms: Option<u64>,
}

impl MediaRule {
    /// A rule that asks the person on every request it covers.
    pub fn new_ask(scope: MediaScope, covers: Covers) -> Self {
        Self::new(scope, covers, Mode::Ask)
    }

    /// An amount rule. Set the reset time with [`Self::with_resets_at_ms`] for a day or month.
    pub fn new_limit(
        scope: MediaScope,
        covers: Covers,
        period: MediaPeriod,
        limit_nanos: u64,
        spent_nanos: u64,
    ) -> Self {
        Self {
            period: Some(period),
            limit_nanos: Some(limit_nanos),
            spent_nanos: Some(spent_nanos),
            ..Self::new(scope, covers, Mode::Limit)
        }
    }

    fn new(scope: MediaScope, covers: Covers, mode: Mode) -> Self {
        Self {
            scope,
            id: None,
            covers,
            mode,
            default: None,
            period: None,
            limit_nanos: None,
            spent_nanos: None,
            resets_at_ms: None,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_default(mut self) -> Self {
        self.default = Some(true);
        self
    }

    pub fn with_resets_at_ms(mut self, resets_at_ms: u64) -> Self {
        self.resets_at_ms = Some(resets_at_ms);
        self
    }
}

fn read_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(deserializer).map(|value| value.then_some(true))
}

fn not_true(value: &Option<bool>) -> bool {
    *value != Some(true)
}
