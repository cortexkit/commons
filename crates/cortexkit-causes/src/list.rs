//! The list of causes and phrases a program publishes (`cortexkit.causes/v1`).

use crate::grammar::{
    is_valid_about, is_valid_code, is_valid_group, is_valid_module, is_valid_option,
    is_valid_thing_of, is_valid_value_name,
};
use crate::text::check_phrase_value;
use crate::{As, Cause, Group, Phrase, Text, ThingOf, Value, ValueType, MAX_VALUES, SCHEMA};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

fn is_false(flag: &bool) -> bool {
    !*flag
}

/// One value's definition in a [`CauseList`].
///
/// Build with [`ValueSpec::new`], [`ValueSpec::thing`], [`ValueSpec::choice`]
/// or [`ValueSpec::choices`] and chain `.optional()` when the value is not
/// always there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ValueSpec {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// What a `thing` is (`"of"` in the list). Only on `thing` values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<ThingOf>,
    /// The words a `choice` or `choices` value can take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    /// Absent or false means the value is there whenever the cause is sent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
}

impl ValueSpec {
    pub fn new(name: impl Into<String>, value_type: ValueType) -> Self {
        Self {
            name: name.into(),
            value_type,
            of: None,
            options: None,
            optional: false,
        }
    }

    /// A `thing` value definition with its `of` kind (open set).
    pub fn thing(name: impl Into<String>, of: impl Into<ThingOf>) -> Self {
        Self::new(name, ValueType::Thing).with_of(of)
    }

    /// A `choice` value definition with its allowed words.
    pub fn choice<I, S>(name: impl Into<String>, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(name, ValueType::Choice).with_options(options)
    }

    /// A `choices` value definition with its allowed words.
    pub fn choices<I, S>(name: impl Into<String>, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(name, ValueType::Choices).with_options(options)
    }

    pub fn with_of(mut self, of: impl Into<ThingOf>) -> Self {
        self.of = Some(of.into());
        self
    }

    pub fn with_options<I, S>(mut self, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.options = Some(options.into_iter().map(Into::into).collect());
        self
    }

    /// Marks this value optional: the sentence has to be right without it.
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

/// One cause's definition in a [`CauseList`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CauseDefinition {
    pub code: String,
    pub group: Group,
    /// One English line for whoever writes and translates the words: when it
    /// happens and what the person can do about it, if anything.
    pub about: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueSpec>,
    /// True when the code is no longer sent but stays in the list.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retired: bool,
}

impl CauseDefinition {
    pub fn new(code: impl Into<String>, group: impl Into<Group>, about: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            group: group.into(),
            about: about.into(),
            values: Vec::new(),
            retired: false,
        }
    }

    pub fn with_value(mut self, value: ValueSpec) -> Self {
        self.values.push(value);
        self
    }

    pub fn with_values<I>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = ValueSpec>,
    {
        self.values.extend(values);
        self
    }

    pub fn with_retired(mut self, retired: bool) -> Self {
        self.retired = retired;
        self
    }

    /// Marks this code retired: it stays in the list and is no longer sent.
    pub fn retired(mut self) -> Self {
        self.retired = true;
        self
    }
}

/// One phrase's definition in a [`CauseList`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PhraseDefinition {
    pub code: String,
    pub r#as: As,
    /// One English line for whoever writes and translates the words.
    pub about: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueSpec>,
    /// True when the code is no longer sent but stays in the list.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retired: bool,
}

impl PhraseDefinition {
    pub fn new(code: impl Into<String>, r#as: impl Into<As>, about: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            r#as: r#as.into(),
            about: about.into(),
            values: Vec::new(),
            retired: false,
        }
    }

    pub fn with_value(mut self, value: ValueSpec) -> Self {
        self.values.push(value);
        self
    }

    pub fn with_values<I: IntoIterator<Item = ValueSpec>>(mut self, values: I) -> Self {
        self.values.extend(values);
        self
    }

    pub fn with_retired(mut self, retired: bool) -> Self {
        self.retired = retired;
        self
    }

    /// Marks this code retired: it stays in the list and is no longer sent.
    pub fn retired(self) -> Self {
        self.with_retired(true)
    }

    fn check(&self) -> Result<(), ListError> {
        check_code(&self.code)?;
        if !is_valid_group(self.r#as.as_str()) {
            return Err(ListError::InvalidAs {
                code: self.code.clone(),
                r#as: self.r#as.as_str().to_owned(),
            });
        }
        check_definition(&self.code, &self.about, &self.values)
    }
}

/// A program's published list of causes and phrases, schema `cortexkit.causes/v1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CauseList {
    pub schema: String,
    /// The module or program id; the value of `module` on its causes.
    pub owner: String,
    pub causes: Vec<CauseDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phrases: Vec<PhraseDefinition>,
}

impl CauseList {
    pub fn new(owner: impl Into<String>) -> Self {
        Self {
            schema: SCHEMA.to_owned(),
            owner: owner.into(),
            causes: Vec::new(),
            phrases: Vec::new(),
        }
    }

    pub fn with_cause(mut self, cause: CauseDefinition) -> Self {
        self.causes.push(cause);
        self
    }

    pub fn with_causes<I>(mut self, causes: I) -> Self
    where
        I: IntoIterator<Item = CauseDefinition>,
    {
        self.causes.extend(causes);
        self
    }

    pub fn with_phrase(mut self, phrase: PhraseDefinition) -> Self {
        self.phrases.push(phrase);
        self
    }

    pub fn with_phrases<I: IntoIterator<Item = PhraseDefinition>>(mut self, phrases: I) -> Self {
        self.phrases.extend(phrases);
        self
    }

    /// The release-package file name for this list: `causes-<owner>.json`.
    pub fn file_name(&self) -> String {
        format!("causes-{}.json", self.owner)
    }

    /// Canonical list JSON: entries sorted by code, value definitions sorted
    /// by name, two-space indentation and one trailing newline.
    ///
    /// The same `CauseList` always produces the same bytes, whatever order
    /// the builder was called in. A program prints these exact bytes on
    /// `--causes` and ships them as `causes-<owner>.json`.
    pub fn to_json(&self) -> String {
        let mut sorted = self.clone();
        sorted.causes.sort_by(|a, b| a.code.cmp(&b.code));
        for entry in &mut sorted.causes {
            entry.values.sort_by(|a, b| a.name.cmp(&b.name));
        }
        sorted.phrases.sort_by(|a, b| a.code.cmp(&b.code));
        for entry in &mut sorted.phrases {
            entry.values.sort_by(|a, b| a.name.cmp(&b.name));
        }
        match serde_json::to_string_pretty(&sorted) {
            Ok(mut text) => {
                text.push('\n');
                text
            }
            Err(_) => String::new(),
        }
    }

    /// Parses a published list and checks it, including that the file's
    /// `causes` and `phrases` arrays each stand sorted by code.
    pub fn parse(bytes: impl AsRef<[u8]>) -> Result<Self, ListError> {
        let list: Self = serde_json::from_slice(bytes.as_ref())
            .map_err(|error| ListError::InvalidJson(error.to_string()))?;
        list.check()?;
        check_sorted(list.causes.iter().map(|def| def.code.as_str()))?;
        check_sorted(list.phrases.iter().map(|def| def.code.as_str()))?;
        Ok(list)
    }

    /// Checks schema, owner, code, group and `as` grammars, one-line `about`,
    /// unique codes, unique and valid value names, and `of` / `options`
    /// matching each value's type.
    ///
    /// Order of entries in memory is free (because [`CauseList::to_json`]
    /// sorts). Codes are unique across both kinds of entry; sorted order in a
    /// file is required by [`CauseList::parse`].
    pub fn check(&self) -> Result<(), ListError> {
        if self.schema != SCHEMA {
            return Err(ListError::SchemaMismatch {
                found: self.schema.clone(),
            });
        }
        if !is_valid_module(&self.owner) {
            return Err(ListError::InvalidOwner {
                owner: self.owner.clone(),
            });
        }
        let mut codes = BTreeSet::new();
        for entry in &self.causes {
            if !codes.insert(entry.code.as_str()) {
                return Err(ListError::DuplicateCode {
                    code: entry.code.clone(),
                });
            }
            entry.check()?;
        }
        for entry in &self.phrases {
            if !codes.insert(entry.code.as_str()) {
                return Err(ListError::DuplicateCode {
                    code: entry.code.clone(),
                });
            }
            entry.check()?;
        }
        Ok(())
    }

    /// Whether this list says `cause` is sent as it stands: code present and
    /// not retired, matching `group` and (when set) `module` equal to `owner`,
    /// every required value present, no undeclared values, every value's
    /// wire form matching its declared type, and every `choice` or `choices`
    /// word in `options`.
    pub fn allows(&self, cause: &Cause) -> Result<(), AllowError> {
        let code = cause.code.as_str();
        let Some(def) = self.causes.iter().find(|entry| entry.code == code) else {
            return Err(AllowError::UnknownCode {
                code: cause.code.clone(),
            });
        };
        if def.retired {
            return Err(AllowError::RetiredCode {
                code: cause.code.clone(),
            });
        }
        if cause.group.as_str() != def.group.as_str() {
            return Err(AllowError::GroupMismatch {
                code: cause.code.clone(),
                expected: def.group.as_str().to_owned(),
                found: cause.group.as_str().to_owned(),
            });
        }
        self.check_module(code, cause.module.as_deref())?;
        allows_values(code, &cause.values, &def.values, Value::content_error)
    }

    /// Checks that this list declares the phrase and accepts all of its values.
    /// An explicit module must match the list's owner.
    pub fn allows_phrase(&self, phrase: &Phrase) -> Result<(), AllowError> {
        let code = phrase.code.as_str();
        let Some(def) = self.phrases.iter().find(|entry| entry.code == code) else {
            return Err(AllowError::UnknownCode {
                code: code.to_owned(),
            });
        };
        if def.retired {
            return Err(AllowError::RetiredCode {
                code: code.to_owned(),
            });
        }
        self.check_module(code, phrase.module.as_deref())?;
        allows_values(code, &phrase.values, &def.values, check_phrase_value)
    }

    /// Checks all phrases owned by this list, returning the number of phrases
    /// skipped because they name another module. Use [`Text::check`] to check
    /// the structure of the text itself.
    pub fn allows_text(&self, text: &Text) -> Result<usize, AllowError> {
        let mut skipped = 0;
        for phrase in text.phrases() {
            if phrase
                .module
                .as_deref()
                .is_none_or(|module| module == self.owner)
            {
                self.allows_phrase(phrase)?;
            } else {
                skipped += 1;
            }
        }
        Ok(skipped)
    }

    fn check_module(&self, code: &str, module: Option<&str>) -> Result<(), AllowError> {
        if let Some(module) = module {
            if module != self.owner {
                return Err(AllowError::ModuleMismatch {
                    code: code.to_owned(),
                    expected: self.owner.clone(),
                    found: module.to_owned(),
                });
            }
        }
        Ok(())
    }
}

fn allows_values(
    code: &str,
    values: &BTreeMap<String, Value>,
    specs: &[ValueSpec],
    check_value: fn(&Value) -> Result<(), &'static str>,
) -> Result<(), AllowError> {
    if values.len() > MAX_VALUES {
        return Err(AllowError::TooManyValues {
            code: code.to_owned(),
            count: values.len(),
        });
    }
    for spec in specs {
        if !spec.optional && !values.contains_key(spec.name.as_str()) {
            return Err(AllowError::MissingValue {
                code: code.to_owned(),
                value: spec.name.clone(),
            });
        }
    }
    for (name, value) in values {
        let Some(spec) = specs.iter().find(|spec| spec.name == *name) else {
            return Err(AllowError::UndeclaredValue {
                code: code.to_owned(),
                value: name.clone(),
            });
        };
        if !value.has_type(spec.value_type) {
            return Err(AllowError::ValueTypeMismatch {
                code: code.to_owned(),
                value: name.clone(),
                expected: spec.value_type,
            });
        }
        if let Err(reason) = check_value(value) {
            return Err(AllowError::InvalidValue {
                code: code.to_owned(),
                value: name.clone(),
                reason,
            });
        }
        if matches!(spec.value_type, ValueType::Choice | ValueType::Choices) {
            let options = spec.options.as_deref().unwrap_or(&[]);
            if let Some(found) = value.choice_not_in_options(options) {
                return Err(AllowError::ChoiceNotInOptions {
                    code: code.to_owned(),
                    value: name.clone(),
                    found: found.to_owned(),
                });
            }
        }
    }
    Ok(())
}

impl CauseDefinition {
    fn check(&self) -> Result<(), ListError> {
        check_code(&self.code)?;
        if !is_valid_group(self.group.as_str()) {
            return Err(ListError::InvalidGroup {
                code: self.code.clone(),
                group: self.group.as_str().to_owned(),
            });
        }
        check_definition(&self.code, &self.about, &self.values)
    }
}

fn check_sorted<'a>(codes: impl Iterator<Item = &'a str>) -> Result<(), ListError> {
    let mut previous = "";
    for code in codes {
        if previous > code {
            return Err(ListError::CodesNotSorted {
                earlier: previous.to_owned(),
                later: code.to_owned(),
            });
        }
        previous = code;
    }
    Ok(())
}

fn check_code(code: &str) -> Result<(), ListError> {
    if !is_valid_code(code) {
        return Err(ListError::InvalidCode {
            code: code.to_owned(),
        });
    }
    Ok(())
}

fn check_definition(code: &str, about: &str, values: &[ValueSpec]) -> Result<(), ListError> {
    if !is_valid_about(about) {
        return Err(ListError::InvalidAbout {
            code: code.to_owned(),
            about: about.to_owned(),
        });
    }
    if values.len() > MAX_VALUES {
        return Err(ListError::TooManyValues {
            code: code.to_owned(),
            count: values.len(),
        });
    }
    let mut names = BTreeSet::new();
    for spec in values {
        if !is_valid_value_name(&spec.name) {
            return Err(ListError::InvalidValueName {
                code: code.to_owned(),
                name: spec.name.clone(),
            });
        }
        if !names.insert(spec.name.as_str()) {
            return Err(ListError::DuplicateValueName {
                code: code.to_owned(),
                name: spec.name.clone(),
            });
        }
        match spec.value_type {
            ValueType::Thing => {
                let Some(of) = &spec.of else {
                    return Err(ListError::MissingThingOf {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                };
                if !is_valid_thing_of(of.as_str()) {
                    return Err(ListError::InvalidThingOf {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                        of: of.as_str().to_owned(),
                    });
                }
                if spec.options.is_some() {
                    return Err(ListError::OptionsNotAllowed {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                }
            }
            ValueType::Choice | ValueType::Choices => {
                if spec.of.is_some() {
                    return Err(ListError::OfNotAllowed {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                }
                let Some(options) = &spec.options else {
                    return Err(ListError::MissingChoiceOptions {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                };
                if options.is_empty() {
                    return Err(ListError::MissingChoiceOptions {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                }
                let mut seen = BTreeSet::new();
                for option in options {
                    if !is_valid_option(option) {
                        return Err(ListError::InvalidChoiceOption {
                            code: code.to_owned(),
                            value: spec.name.clone(),
                            option: option.clone(),
                        });
                    }
                    if !seen.insert(option.as_str()) {
                        return Err(ListError::DuplicateChoiceOption {
                            code: code.to_owned(),
                            value: spec.name.clone(),
                            option: option.clone(),
                        });
                    }
                }
            }
            _ => {
                if spec.of.is_some() {
                    return Err(ListError::OfNotAllowed {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                }
                if spec.options.is_some() {
                    return Err(ListError::OptionsNotAllowed {
                        code: code.to_owned(),
                        value: spec.name.clone(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Why a [`CauseList`] fails `check()` or `parse()`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListError {
    InvalidJson(String),
    SchemaMismatch {
        found: String,
    },
    InvalidOwner {
        owner: String,
    },
    CodesNotSorted {
        earlier: String,
        later: String,
    },
    DuplicateCode {
        code: String,
    },
    InvalidCode {
        code: String,
    },
    InvalidGroup {
        code: String,
        group: String,
    },
    InvalidAs {
        code: String,
        r#as: String,
    },
    InvalidAbout {
        code: String,
        about: String,
    },
    TooManyValues {
        code: String,
        count: usize,
    },
    InvalidValueName {
        code: String,
        name: String,
    },
    DuplicateValueName {
        code: String,
        name: String,
    },
    MissingThingOf {
        code: String,
        value: String,
    },
    InvalidThingOf {
        code: String,
        value: String,
        of: String,
    },
    OfNotAllowed {
        code: String,
        value: String,
    },
    /// A `choice` or `choices` definition has no options or an empty list.
    MissingChoiceOptions {
        code: String,
        value: String,
    },
    InvalidChoiceOption {
        code: String,
        value: String,
        option: String,
    },
    DuplicateChoiceOption {
        code: String,
        value: String,
        option: String,
    },
    OptionsNotAllowed {
        code: String,
        value: String,
    },
}

impl ListError {
    /// A stable short name for the rule that failed, used by the vectors.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidJson(_) => "invalid_json",
            Self::SchemaMismatch { .. } => "schema_mismatch",
            Self::InvalidOwner { .. } => "invalid_owner",
            Self::CodesNotSorted { .. } => "codes_not_sorted",
            Self::DuplicateCode { .. } => "duplicate_code",
            Self::InvalidCode { .. } => "invalid_code",
            Self::InvalidGroup { .. } => "invalid_group",
            Self::InvalidAs { .. } => "invalid_as",
            Self::InvalidAbout { .. } => "invalid_about",
            Self::TooManyValues { .. } => "too_many_values",
            Self::InvalidValueName { .. } => "invalid_value_name",
            Self::DuplicateValueName { .. } => "duplicate_value_name",
            Self::MissingThingOf { .. } => "missing_thing_of",
            Self::InvalidThingOf { .. } => "invalid_thing_of",
            Self::OfNotAllowed { .. } => "of_not_allowed",
            Self::MissingChoiceOptions { .. } => "missing_choice_options",
            Self::InvalidChoiceOption { .. } => "invalid_choice_option",
            Self::DuplicateChoiceOption { .. } => "duplicate_choice_option",
            Self::OptionsNotAllowed { .. } => "options_not_allowed",
        }
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid list JSON: {msg}"),
            Self::SchemaMismatch { found } => {
                write!(f, "list schema is {found:?}, expected {SCHEMA}")
            }
            Self::InvalidOwner { owner } => {
                write!(f, "invalid list owner {owner:?}: expected module grammar")
            }
            Self::CodesNotSorted { earlier, later } => write!(
                f,
                "entries in a list file must be sorted by code: {earlier:?} stands before {later:?}"
            ),
            Self::DuplicateCode { code } => write!(f, "code {code:?} stands more than once"),
            Self::InvalidCode { code } => write!(f, "invalid code {code:?} in list"),
            Self::InvalidGroup { code, group } => {
                write!(f, "invalid group {group:?} on {code:?}")
            }
            Self::InvalidAs { code, r#as } => write!(f, "invalid \"as\" {:?} on {code:?}", r#as),
            Self::InvalidAbout { code, about } => write!(
                f,
                "about of {code:?} must be one non-blank line without control characters: {about:?}"
            ),
            Self::TooManyValues { code, count } => write!(
                f,
                "{code:?} declares {count} values; at most {MAX_VALUES} are allowed"
            ),
            Self::InvalidValueName { code, name } => {
                write!(f, "invalid value name {name:?} on {code:?}")
            }
            Self::DuplicateValueName { code, name } => {
                write!(f, "value name {name:?} declared twice on {code:?}")
            }
            Self::MissingThingOf { code, value } => {
                write!(f, "thing value {value:?} on {code:?} needs an \"of\"")
            }
            Self::InvalidThingOf { code, value, of } => {
                write!(f, "invalid \"of\" {of:?} on {code:?}.{value}")
            }
            Self::OfNotAllowed { code, value } => {
                write!(f, "\"of\" stands only on thing values: {code:?}.{value}")
            }
            Self::MissingChoiceOptions { code, value } => write!(
                f,
                "value {value:?} on {code:?} needs a non-empty \"options\" list"
            ),
            Self::InvalidChoiceOption {
                code,
                value,
                option,
            } => write!(f, "invalid option {option:?} on {code:?}.{value}"),
            Self::DuplicateChoiceOption {
                code,
                value,
                option,
            } => write!(f, "duplicate option {option:?} on {code:?}.{value}"),
            Self::OptionsNotAllowed { code, value } => {
                write!(
                    f,
                    "\"options\" stands only on choice or choices values: {code:?}.{value}"
                )
            }
        }
    }
}

impl std::error::Error for ListError {}

/// Why a list refuses a cause or phrase.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AllowError {
    UnknownCode {
        code: String,
    },
    RetiredCode {
        code: String,
    },
    GroupMismatch {
        code: String,
        expected: String,
        found: String,
    },
    ModuleMismatch {
        code: String,
        expected: String,
        found: String,
    },
    MissingValue {
        code: String,
        value: String,
    },
    UndeclaredValue {
        code: String,
        value: String,
    },
    TooManyValues {
        code: String,
        count: usize,
    },
    ValueTypeMismatch {
        code: String,
        value: String,
        expected: ValueType,
    },
    /// A word in a `choice` or `choices` value is not a declared option.
    ChoiceNotInOptions {
        code: String,
        value: String,
        found: String,
    },
    InvalidValue {
        code: String,
        value: String,
        reason: &'static str,
    },
}

impl fmt::Display for AllowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCode { code } => write!(f, "code {code:?} is not in this list"),
            Self::RetiredCode { code } => {
                write!(f, "code {code:?} is retired and is no longer sent")
            }
            Self::GroupMismatch {
                code,
                expected,
                found,
            } => write!(f, "{code:?} has group {found:?}, list says {expected:?}"),
            Self::ModuleMismatch {
                code,
                expected,
                found,
            } => write!(
                f,
                "{code:?} has module {found:?}, list owner is {expected:?}"
            ),
            Self::MissingValue { code, value } => {
                write!(f, "{code:?} is missing required value {value:?}")
            }
            Self::UndeclaredValue { code, value } => {
                write!(
                    f,
                    "{code:?} carries value {value:?} that its list entry does not declare"
                )
            }
            Self::TooManyValues { code, count } => write!(
                f,
                "{code:?} carries {count} values; at most {MAX_VALUES} are allowed"
            ),
            Self::ValueTypeMismatch {
                code,
                value,
                expected,
            } => write!(
                f,
                "value {value:?} on {code:?} has another wire form than {expected}"
            ),
            Self::ChoiceNotInOptions { code, value, found } => write!(
                f,
                "value {value:?} on {code:?} uses {found:?}, not one of its options"
            ),
            Self::InvalidValue {
                code,
                value,
                reason,
            } => write!(f, "invalid value {value:?} on {code:?}: {reason}"),
        }
    }
}

impl std::error::Error for AllowError {}

/// `const`-friendly value definition: holds only `&'static` strings and
/// slices, with `const fn` builders. Convert to a runtime [`CauseList`] with
/// [`StaticCauseList::to_list`] or `CauseList::from`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticValueSpec {
    pub name: &'static str,
    pub value_type: ValueType,
    pub of: Option<&'static str>,
    pub options: Option<&'static [&'static str]>,
    pub optional: bool,
}

impl StaticValueSpec {
    pub const fn new(name: &'static str, value_type: ValueType) -> Self {
        Self {
            name,
            value_type,
            of: None,
            options: None,
            optional: false,
        }
    }

    pub const fn thing(name: &'static str, of: &'static str) -> Self {
        Self {
            name,
            value_type: ValueType::Thing,
            of: Some(of),
            options: None,
            optional: false,
        }
    }

    pub const fn choice(name: &'static str, options: &'static [&'static str]) -> Self {
        Self {
            name,
            value_type: ValueType::Choice,
            of: None,
            options: Some(options),
            optional: false,
        }
    }

    pub const fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

impl From<&StaticValueSpec> for ValueSpec {
    fn from(spec: &StaticValueSpec) -> Self {
        Self {
            name: spec.name.to_owned(),
            value_type: spec.value_type,
            of: spec.of.map(ThingOf::from),
            options: spec
                .options
                .map(|options| options.iter().map(|s| (*s).to_owned()).collect()),
            optional: spec.optional,
        }
    }
}

/// `const`-friendly cause definition; see [`StaticCauseList`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticCauseDefinition {
    pub code: &'static str,
    pub group: &'static str,
    pub about: &'static str,
    pub values: &'static [StaticValueSpec],
    pub retired: bool,
}

impl StaticCauseDefinition {
    pub const fn new(code: &'static str, group: &'static str, about: &'static str) -> Self {
        Self {
            code,
            group,
            about,
            values: &[],
            retired: false,
        }
    }

    pub const fn with_values(mut self, values: &'static [StaticValueSpec]) -> Self {
        self.values = values;
        self
    }

    pub const fn retired(mut self) -> Self {
        self.retired = true;
        self
    }
}

impl From<&StaticCauseDefinition> for CauseDefinition {
    fn from(def: &StaticCauseDefinition) -> Self {
        Self {
            code: def.code.to_owned(),
            group: Group::from(def.group),
            about: def.about.to_owned(),
            values: def.values.iter().map(ValueSpec::from).collect(),
            retired: def.retired,
        }
    }
}

/// `const`-friendly phrase definition; see [`StaticCauseList::to_list_with_phrases`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StaticPhraseDefinition {
    pub code: &'static str,
    pub r#as: &'static str,
    pub about: &'static str,
    pub values: &'static [StaticValueSpec],
    pub retired: bool,
}

impl StaticPhraseDefinition {
    pub const fn new(code: &'static str, r#as: &'static str, about: &'static str) -> Self {
        Self {
            code,
            r#as,
            about,
            values: &[],
            retired: false,
        }
    }

    pub const fn with_values(mut self, values: &'static [StaticValueSpec]) -> Self {
        self.values = values;
        self
    }

    pub const fn retired(mut self) -> Self {
        self.retired = true;
        self
    }
}

impl From<&StaticPhraseDefinition> for PhraseDefinition {
    fn from(def: &StaticPhraseDefinition) -> Self {
        Self {
            code: def.code.to_owned(),
            r#as: As::from(def.r#as),
            about: def.about.to_owned(),
            values: def.values.iter().map(ValueSpec::from).collect(),
            retired: def.retired,
        }
    }
}

/// A cause list that can stand in a `const`:
///
/// ```
/// use cortexkit_causes::{StaticCauseDefinition, StaticCauseList, StaticValueSpec};
/// const LIST: StaticCauseList = StaticCauseList::new("quota-reader", &[
///     StaticCauseDefinition::new("limit_reached", "limit", "The plan limit is used up. Wait for reset.")
///         .with_values(&[StaticValueSpec::thing("provider", "provider")]),
/// ]);
/// let owned = LIST.to_list();
/// assert!(owned.check().is_ok());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticCauseList {
    pub owner: &'static str,
    pub causes: &'static [StaticCauseDefinition],
}

impl StaticCauseList {
    pub const fn new(owner: &'static str, causes: &'static [StaticCauseDefinition]) -> Self {
        Self { owner, causes }
    }

    pub fn to_list(&self) -> CauseList {
        CauseList::from(self)
    }

    /// Builds the owned list, including a separate slice of phrase definitions.
    pub fn to_list_with_phrases(&self, phrases: &[StaticPhraseDefinition]) -> CauseList {
        self.to_list()
            .with_phrases(phrases.iter().map(PhraseDefinition::from))
    }
}

impl From<&StaticCauseList> for CauseList {
    fn from(list: &StaticCauseList) -> Self {
        Self {
            schema: SCHEMA.to_owned(),
            owner: list.owner.to_owned(),
            causes: list.causes.iter().map(CauseDefinition::from).collect(),
            phrases: Vec::new(),
        }
    }
}

impl From<StaticCauseList> for CauseList {
    fn from(list: StaticCauseList) -> Self {
        Self::from(&list)
    }
}
