//! Structured `causes` entries shared by runners. [`crate::errors::causes`]
//! names the legacy `RunError.cause` strings instead.

use std::{borrow::Cow, fmt};

use cortexkit_causes::{
    Cause, StaticCauseDefinition, StaticCauseList, StaticValueSpec, Value, ValueType,
    MAX_SAFE_INTEGER, MAX_VALUE_TEXT_CHARS,
};

pub use catalog::{LlmRunnerCause, LIST};

/// The published `llm-runner` cause list as JSON, identical to the packaged file.
pub const CAUSES_JSON: &str = include_str!("../causes-llm-runner.json");

/// Why a required cause value cannot be represented without changing its text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CauseTextError {
    /// There is no text.
    Empty,
    /// The text has more characters than a cause permits.
    TooLong,
    /// The text contains a control character.
    ControlCharacter,
}

impl fmt::Display for CauseTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("cause value is empty"),
            Self::TooLong => write!(f, "cause value exceeds {MAX_VALUE_TEXT_CHARS} characters"),
            Self::ControlCharacter => f.write_str("cause value contains a control character"),
        }
    }
}

impl std::error::Error for CauseTextError {}

const fn check_text(text: &str) -> Result<(), CauseTextError> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err(CauseTextError::Empty);
    }
    let mut i = 0;
    let mut count = 0;
    // Count characters rather than bytes so the same check works on known ids
    // at compile time. In UTF-8 only C0, DEL and C1 encode control characters.
    while i < bytes.len() {
        let b = bytes[i];
        if b <= 0x1f || b == 0x7f || (b == 0xc2 && bytes[i + 1] <= 0x9f) {
            return Err(CauseTextError::ControlCharacter);
        }
        if b & 0xc0 != 0x80 {
            count += 1;
            if count > MAX_VALUE_TEXT_CHARS {
                return Err(CauseTextError::TooLong);
            }
        }
        i += 1;
    }
    Ok(())
}

/// A thing known by id and, optionally, by a display name.
///
/// Use only ids and names that are safe to show. The catalog says what kind
/// of thing each field identifies. Do not pass an account key or a URL.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CauseThing {
    id: Cow<'static, str>,
    name: Option<String>,
}

impl CauseThing {
    /// Use the exact id. An invalid id is rejected rather than sent as a
    /// different thing.
    pub fn new(id: impl Into<String>) -> Result<Self, CauseTextError> {
        let id = id.into();
        check_text(&id)?;
        Ok(Self {
            id: Cow::Owned(id),
            name: None,
        })
    }

    /// Use a known id, in a constant, without allocating or handling a runtime error.
    ///
    /// # Panics
    ///
    /// An invalid id fails at compile time in a constant, or panics if this is
    /// called at runtime. Use [`Self::new`] for ids from outside the program.
    pub const fn from_static(id: &'static str) -> Self {
        assert!(check_text(id).is_ok(), "invalid static cause id");
        Self {
            id: Cow::Borrowed(id),
            name: None,
        }
    }

    /// Supply a display name if it is valid; otherwise keep only the id.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.name = check_text(&name).is_ok().then_some(name);
        self
    }
}

/// The exact name of the folder the person must act on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CauseFolder(String);

impl CauseFolder {
    /// Reject text that cannot be sent exactly as given. A truncated folder
    /// could point the person to the wrong place.
    pub fn new(folder: impl Into<String>) -> Result<Self, CauseTextError> {
        let folder = folder.into();
        check_text(&folder)?;
        Ok(Self(folder))
    }
}

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($option:ident => $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[non_exhaustive]
        pub enum $name { $($option),+ }

        impl $name {
            const OPTIONS: &[&str] = &[$($text),+];

            /// The exact word this choice puts on the wire.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$option => $text),+ }
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str { self.as_str() }
        }
    };
}

choice! {
    /// Kind of content policy named by the provider.
    ContentPolicy { Security => "security", Biology => "biology", Other => "other" }
}

choice! {
    /// Kind of file known to the runner.
    FileKind { Picture => "picture", Pdf => "pdf", Sound => "sound", Video => "video", Other => "other" }
}

choice! {
    /// The provider's named limit window, not a local poll interval.
    PlanWindow { FiveHour => "five_hour", SevenDay => "seven_day", Monthly => "monthly", Other => "other" }
}

fn thing(cause: Cause, key: &str, value: &CauseThing) -> Cause {
    cause.with_value(
        key,
        match &value.name {
            Some(name) => Value::thing_named(value.id.as_ref(), name),
            None => Value::thing(value.id.as_ref()),
        },
    )
}

fn opt_thing(cause: Cause, key: &str, value: &Option<CauseThing>) -> Cause {
    match value {
        Some(value) => thing(cause, key, value),
        None => cause,
    }
}

fn put_folder(cause: Cause, key: &str, value: &CauseFolder) -> Cause {
    cause.with_value(key, Value::name(&value.0))
}

fn opt_name(cause: Cause, key: &str, value: &Option<String>) -> Cause {
    match value.as_ref().filter(|value| check_text(value).is_ok()) {
        Some(value) => cause.with_value(key, Value::name(value)),
        None => cause,
    }
}

fn opt_number(cause: Cause, key: &str, value: &Option<u64>) -> Cause {
    match value.filter(|value| *value <= MAX_SAFE_INTEGER) {
        Some(value) => cause.with_value(key, Value::Integer(value)),
        None => cause,
    }
}

fn opt_choice(cause: Cause, key: &str, value: &Option<impl AsRef<str>>) -> Cause {
    match value {
        Some(value) => cause.with_value(key, Value::choice(value.as_ref())),
        None => cause,
    }
}

macro_rules! runner_causes {
    ($( $variant:ident $( { $( $field:ident: $ty:ty => ($spec:expr, $encode:ident) ),+ $(,)? } )?
        => $code:literal, $group:literal, $about:literal; )+) => {
        /// A known reason from the shared runner catalog, with its typed facts.
        #[derive(Clone, Debug, Eq, PartialEq)]
        #[non_exhaustive]
        pub enum LlmRunnerCause {
            $( #[doc = $about] $variant $( { $( $field: $ty ),+ } )? ),+
        }

        /// The runner's published codes, also available as [`super::CAUSES_JSON`].
        pub static LIST: StaticCauseList = StaticCauseList::new("llm-runner", &[
            $( StaticCauseDefinition::new($code, $group, $about)
                $( .with_values(&[ $( $spec ),+ ]) )? ),+
        ]);

        impl LlmRunnerCause {
            /// The finished entry, owned by `llm-runner`. Invalid optional
            /// facts are omitted. The caller adds `started` only when it has
            /// evidence about what actually went out.
            pub fn cause(&self) -> Cause {
                match self {
                    $( Self::$variant $( { $( $field ),+ } )? => {
                        let cause = Cause::new($code, $group).with_module(LIST.owner);
                        $( $( let cause = $encode(cause, stringify!($field), $field); )+ )?
                        cause
                    } ),+
                }
            }
        }
    };
}

mod catalog;
#[cfg(test)]
mod tests;
