//! The `restore` member of a module's `release-manifest.json` (contract section 1).

use std::collections::BTreeMap;
use std::fmt;

use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::path_rule::check_relative_path;

pub const MAX_AFTER: usize = 32;
pub const MAX_ENTRIES: usize = 256;
pub const MAX_SECRETS: usize = 16;
pub const MAX_ASIDE: usize = 16;
pub const MAX_KEEP_SETTINGS: usize = 64;

/// How a module's data comes back when another computer of the person is gone,
/// or (in `how_joined`) when another computer is still in the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum How {
    Copy,
    Command,
    Running,
    #[default]
    Nothing,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Command => "command",
            Self::Running => "running",
            Self::Nothing => "nothing",
        }
    }
}

impl fmt::Display for How {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What `copy` exchanges: the whole data folder (the default) or named entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Replaces {
    #[default]
    Folder,
    Entries,
}

impl Replaces {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Entries => "entries",
        }
    }

    fn is_folder(&self) -> bool {
        *self == Self::Folder
    }
}

/// Which computers an entry comes back on. Today only `this_computer` exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EntryRule {
    #[default]
    #[serde(rename = "this_computer")]
    ThisComputer,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A checked `restore` member. Extra members are kept so a writer does not
/// silently drop something a later version put there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestoreMember {
    pub how: How,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how_joined: Option<How>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Replaces::is_folder")]
    pub replaces: Replaces,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub copies: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, EntryRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_settings: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for RestoreMember {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = Map::<String, Value>::deserialize(deserializer)?;
        Self::parse_map(&map, None).map_err(D::Error::custom)
    }
}

impl RestoreMember {
    /// Strictly checks the `restore` object from `release-manifest.json`.
    /// `own_module` is this module's id, needed to refuse a self-reference in `after`.
    pub fn from_value(value: &Value, own_module: &str) -> Result<Self, ManifestError> {
        let map = value.as_object().ok_or(ManifestError::NotAnObject)?;
        Self::parse_map(map, Some(own_module))
    }

    /// Like [`Self::from_value`], for a whole `release-manifest.json` value whose
    /// `"restore"` member holds the object.
    pub fn from_manifest(value: &Value, own_module: &str) -> Result<Self, ManifestError> {
        let restore = value.get("restore").ok_or(ManifestError::MissingRestore)?;
        Self::from_value(restore, own_module)
    }

    fn parse_map(
        map: &Map<String, Value>,
        own_module: Option<&str>,
    ) -> Result<Self, ManifestError> {
        let how_value = map.get("how").ok_or(ManifestError::MissingHow)?;
        let how = parse_how(how_value, "how")?;
        let how_joined = match map.get("how_joined") {
            Some(value) => Some(parse_how(value, "how_joined")?),
            None => None,
        };
        let replaces = match map.get("replaces") {
            Some(value) => {
                let text = value
                    .as_str()
                    .ok_or(ManifestError::WrongType { field: "replaces" })?;
                match text {
                    "folder" => Replaces::Folder,
                    "entries" => Replaces::Entries,
                    other => {
                        return Err(ManifestError::UnknownReplaces {
                            value: other.to_owned(),
                        })
                    }
                }
            }
            None => Replaces::Folder,
        };

        let after = string_list(map, "after")?;
        if after.len() > MAX_AFTER {
            return Err(ManifestError::TooManyAfter { count: after.len() });
        }
        if let Some(own) = own_module {
            if after.iter().any(|id| id == own) {
                return Err(ManifestError::SelfInAfter {
                    module: own.to_owned(),
                });
            }
        }

        let aside = string_list(map, "aside")?;
        if aside.len() > MAX_ASIDE {
            return Err(ManifestError::TooManyAside { count: aside.len() });
        }
        for path in &aside {
            if check_relative_path(path).is_err() {
                return Err(ManifestError::InvalidAsidePath { path: path.clone() });
            }
        }
        if !aside.is_empty() && replaces != Replaces::Entries {
            return Err(ManifestError::AsideWithoutEntriesReplace);
        }

        let secrets = string_list(map, "secrets")?;
        if secrets.len() > MAX_SECRETS {
            return Err(ManifestError::TooManySecrets {
                count: secrets.len(),
            });
        }
        for prefix in &secrets {
            if !valid_secret_prefix(prefix) {
                return Err(ManifestError::InvalidSecretPrefix {
                    prefix: prefix.clone(),
                });
            }
        }

        let keep_settings = string_list(map, "keep_settings")?;
        if keep_settings.len() > MAX_KEEP_SETTINGS {
            return Err(ManifestError::TooManyKeepSettings {
                count: keep_settings.len(),
            });
        }
        for pointer in &keep_settings {
            if !valid_json_pointer(pointer) {
                return Err(ManifestError::InvalidKeepSettingsPointer {
                    pointer: pointer.clone(),
                });
            }
        }

        let mut entries = BTreeMap::new();
        if let Some(value) = map.get("entries") {
            let object = value
                .as_object()
                .ok_or(ManifestError::WrongType { field: "entries" })?;
            if object.len() > MAX_ENTRIES {
                return Err(ManifestError::TooManyEntries {
                    count: object.len(),
                });
            }
            for (key, rule) in object {
                match rule {
                    Value::String(text) if text == "this_computer" => {
                        entries.insert(key.clone(), EntryRule::ThisComputer);
                    }
                    other => {
                        return Err(ManifestError::InvalidEntryRule {
                            key: key.clone(),
                            value: other.clone(),
                        })
                    }
                }
            }
        }

        let copies = match map.get("copies") {
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(ManifestError::WrongType { field: "copies" });
            }
            None => false,
        };

        let known = [
            "how",
            "how_joined",
            "replaces",
            "after",
            "aside",
            "copies",
            "entries",
            "secrets",
            "keep_settings",
        ];
        let mut extra = map.clone();
        for key in known {
            extra.remove(key);
        }

        Ok(Self {
            how,
            how_joined,
            after,
            replaces,
            aside,
            copies,
            entries,
            secrets,
            keep_settings,
            extra: extra.into_iter().collect(),
        })
    }

    /// Whether the module's check can rule out the whole restore, so that it's asked
    /// before anything is done for the others. It stands in `extra`, because a new field
    /// would break everyone who builds this type.
    pub fn check_first(&self) -> bool {
        self.extra.get("check_first") == Some(&Value::Bool(true))
    }

    pub fn to_value(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self)
    }
}

fn string_list(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<Vec<String>, ManifestError> {
    match map.get(field) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or(ManifestError::WrongType { field })
            })
            .collect(),
        Some(_) => Err(ManifestError::WrongType { field }),
    }
}

fn parse_how(value: &Value, field: &'static str) -> Result<How, ManifestError> {
    let text = value.as_str().ok_or(ManifestError::WrongType { field })?;
    match text {
        "copy" => Ok(How::Copy),
        "command" => Ok(How::Command),
        "running" => Ok(How::Running),
        "nothing" => Ok(How::Nothing),
        other => Err(ManifestError::UnknownHow {
            field,
            value: other.to_owned(),
        }),
    }
}

/// A prefix is 2 to 128 characters of `a-z`, `0-9`, `-`, `_` and `.`, ending in `.` or `-`.
pub fn valid_secret_prefix(prefix: &str) -> bool {
    let chars: Vec<char> = prefix.chars().collect();
    if chars.len() < 2 || chars.len() > 128 {
        return false;
    }
    if !matches!(chars[chars.len() - 1], '.' | '-') {
        return false;
    }
    chars
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

/// RFC 6901 JSON pointer: empty, or starting with `/` with only `~0` and `~1` escapes.
pub fn valid_json_pointer(pointer: &str) -> bool {
    if pointer.is_empty() {
        return true;
    }
    if !pointer.starts_with('/') {
        return false;
    }
    let mut bytes = pointer.as_bytes().iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    NotAnObject,
    MissingRestore,
    MissingHow,
    UnknownHow { field: &'static str, value: String },
    UnknownReplaces { value: String },
    WrongType { field: &'static str },
    TooManyAfter { count: usize },
    TooManyEntries { count: usize },
    TooManySecrets { count: usize },
    TooManyAside { count: usize },
    TooManyKeepSettings { count: usize },
    InvalidSecretPrefix { prefix: String },
    SelfInAfter { module: String },
    InvalidAsidePath { path: String },
    AsideWithoutEntriesReplace,
    InvalidKeepSettingsPointer { pointer: String },
    InvalidEntryRule { key: String, value: Value },
}

impl ManifestError {
    /// Stable snake_case identifier used by the test vectors.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NotAnObject => "not_an_object",
            Self::MissingRestore => "missing_restore",
            Self::MissingHow => "missing_how",
            Self::UnknownHow { field, .. } => {
                if *field == "how_joined" {
                    "unknown_how_joined"
                } else {
                    "unknown_how"
                }
            }
            Self::UnknownReplaces { .. } => "unknown_replaces",
            Self::WrongType { .. } => "wrong_type",
            Self::TooManyAfter { .. } => "too_many_after",
            Self::TooManyEntries { .. } => "too_many_entries",
            Self::TooManySecrets { .. } => "too_many_secrets",
            Self::TooManyAside { .. } => "too_many_aside",
            Self::TooManyKeepSettings { .. } => "too_many_keep_settings",
            Self::InvalidSecretPrefix { .. } => "invalid_secret_prefix",
            Self::SelfInAfter { .. } => "self_in_after",
            Self::InvalidAsidePath { .. } => "invalid_aside_path",
            Self::AsideWithoutEntriesReplace => "aside_without_entries_replace",
            Self::InvalidKeepSettingsPointer { .. } => "invalid_keep_settings_pointer",
            Self::InvalidEntryRule { .. } => "invalid_entry_rule",
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => f.write_str("the restore member is not a JSON object"),
            Self::MissingRestore => f.write_str("the manifest has no restore member"),
            Self::MissingHow => f.write_str("the restore member has no how"),
            Self::UnknownHow { field, value } => {
                write!(f, "unknown value {value:?} of {field}")
            }
            Self::UnknownReplaces { value } => write!(f, "unknown value {value:?} of replaces"),
            Self::WrongType { field } => write!(f, "{field} has the wrong JSON type"),
            Self::TooManyAfter { count } => {
                write!(f, "after lists {count} modules, at most {MAX_AFTER}")
            }
            Self::TooManyEntries { count } => {
                write!(f, "entries lists {count} entries, at most {MAX_ENTRIES}")
            }
            Self::TooManySecrets { count } => {
                write!(f, "secrets lists {count} prefixes, at most {MAX_SECRETS}")
            }
            Self::TooManyAside { count } => {
                write!(f, "aside lists {count} paths, at most {MAX_ASIDE}")
            }
            Self::TooManyKeepSettings { count } => write!(
                f,
                "keep_settings lists {count} pointers, at most {MAX_KEEP_SETTINGS}"
            ),
            Self::InvalidSecretPrefix { prefix } => write!(f, "invalid secret prefix {prefix:?}"),
            Self::SelfInAfter { module } => {
                write!(f, "module {module} stands in its own after list")
            }
            Self::InvalidAsidePath { path } => {
                write!(f, "aside path {path:?} is not a clean relative path")
            }
            Self::AsideWithoutEntriesReplace => {
                f.write_str("aside is given but replaces is not entries")
            }
            Self::InvalidKeepSettingsPointer { pointer } => {
                write!(f, "keep_settings entry {pointer:?} is not a JSON pointer")
            }
            Self::InvalidEntryRule { key, value } => {
                write!(
                    f,
                    "entries[{key:?}] has rule {value}, expected this_computer"
                )
            }
        }
    }
}

impl std::error::Error for ManifestError {}
