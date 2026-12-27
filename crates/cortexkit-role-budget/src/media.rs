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
}

impl MediaSpend {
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
