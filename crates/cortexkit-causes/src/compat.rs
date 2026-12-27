//! Compatibility between two releases of a program's cause list.

use crate::{CauseList, ThingOf, ValueSpec, ValueType};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A way in which `new` breaks what `old` promised to readers and to the
/// shared library of sentences and translations.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// The two lists belong to different owners; nothing else is compared.
    OwnerChanged { old: String, new: String },
    /// A code that stood in `old` (sent or already retired) is gone from `new`.
    RemovedCode { code: String },
    /// A code that was `retired` in `old` is sent again in `new`.
    UnretiredCode { code: String },
    /// An existing code's group changed.
    ChangedGroup {
        code: String,
        old: String,
        new: String,
    },
    /// An existing phrase's `as` changed.
    ChangedAs {
        code: String,
        old: String,
        new: String,
    },
    /// A value (required or optional) was removed from an existing code.
    RemovedValue { code: String, value: String },
    ChangedValueType {
        code: String,
        value: String,
        old: ValueType,
        new: ValueType,
    },
    /// `of` of a `thing` value changed.
    ChangedThingOf {
        code: String,
        value: String,
        old: Option<String>,
        new: Option<String>,
    },
    /// `optional` of a value changed in either direction.
    ChangedOptional {
        code: String,
        value: String,
        old: bool,
        new: bool,
    },
    /// A new value was added to an existing code without being `optional`.
    AddedRequiredValue { code: String, value: String },
    /// Words were added to or removed from a `choice` or `choices` value's options.
    ChangedChoiceOptions {
        code: String,
        value: String,
        old: Option<Vec<String>>,
        new: Option<Vec<String>>,
    },
}

impl Problem {
    /// Stable short name for the problem kind, used by the vectors.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::OwnerChanged { .. } => "owner_changed",
            Self::RemovedCode { .. } => "removed_code",
            Self::UnretiredCode { .. } => "unretired_code",
            Self::ChangedGroup { .. } => "changed_group",
            Self::ChangedAs { .. } => "changed_as",
            Self::RemovedValue { .. } => "removed_value",
            Self::ChangedValueType { .. } => "changed_value_type",
            Self::ChangedThingOf { .. } => "changed_thing_of",
            Self::ChangedOptional { .. } => "changed_optional",
            Self::AddedRequiredValue { .. } => "added_required_value",
            Self::ChangedChoiceOptions { .. } => "changed_choice_options",
        }
    }

    /// The code this problem is about, if any.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::OwnerChanged { .. } => None,
            Self::RemovedCode { code }
            | Self::UnretiredCode { code }
            | Self::ChangedGroup { code, .. }
            | Self::ChangedAs { code, .. }
            | Self::RemovedValue { code, .. }
            | Self::ChangedValueType { code, .. }
            | Self::ChangedThingOf { code, .. }
            | Self::ChangedOptional { code, .. }
            | Self::AddedRequiredValue { code, .. }
            | Self::ChangedChoiceOptions { code, .. } => Some(code.as_str()),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnerChanged { old, new } => {
                write!(f, "owner changed from {old:?} to {new:?}")
            }
            Self::RemovedCode { code } => write!(f, "code {code:?} was removed"),
            Self::UnretiredCode { code } => write!(f, "retired code {code:?} is sent again"),
            Self::ChangedGroup { code, old, new } => {
                write!(f, "group of {code:?} changed from {old:?} to {new:?}")
            }
            Self::ChangedAs { code, old, new } => {
                write!(f, "\"as\" of {code:?} changed from {old:?} to {new:?}")
            }
            Self::RemovedValue { code, value } => {
                write!(f, "value {value:?} of {code:?} was removed")
            }
            Self::ChangedValueType {
                code,
                value,
                old,
                new,
            } => write!(f, "type of {code:?}.{value} changed from {old} to {new}"),
            Self::ChangedThingOf {
                code,
                value,
                old,
                new,
            } => write!(
                f,
                "\"of\" of {code:?}.{value} changed from {old:?} to {new:?}"
            ),
            Self::ChangedOptional {
                code,
                value,
                old,
                new,
            } => write!(
                f,
                "optional of {code:?}.{value} changed from {old} to {new}"
            ),
            Self::AddedRequiredValue { code, value } => write!(
                f,
                "new value {value:?} on {code:?} is required; added values must be optional"
            ),
            Self::ChangedChoiceOptions { code, value, .. } => {
                write!(f, "options of value {code:?}.{value} changed")
            }
        }
    }
}

impl std::error::Error for Problem {}

/// Checks what `CONTRACT.md` allows between two releases of one program's
/// list:
///
/// Allowed: adding codes, adding **optional** values to an existing code,
/// marking an active code `retired: true` (it stays in the list), and editing
/// `about` wording.
///
/// Refused: removing a code (including moving it between causes and phrases),
/// sending a retired code again, changing a cause's group or a phrase's `as`,
/// removing or changing a value (its type,
/// `of` on a `thing`, `optional` flag, or `options` on a `choice` or `choices`),
/// adding a required value to an existing code, or changing `owner`.
///
/// The returned problems are deterministic and sorted by code.
pub fn compatible(old: &CauseList, new: &CauseList) -> Vec<Problem> {
    if old.owner != new.owner {
        return vec![Problem::OwnerChanged {
            old: old.owner.clone(),
            new: new.owner.clone(),
        }];
    }

    let old_by_code = index_by_code(&old.causes, |def| &def.code);
    let new_by_code = index_by_code(&new.causes, |def| &def.code);
    let mut problems = Vec::new();

    for (code, old_def) in old_by_code {
        let Some(new_def) = new_by_code.get(code).copied() else {
            problems.push(Problem::RemovedCode {
                code: code.to_owned(),
            });
            continue;
        };
        compare_retirement(code, old_def.retired, new_def.retired, &mut problems);
        if old_def.group.as_str() != new_def.group.as_str() {
            problems.push(Problem::ChangedGroup {
                code: code.to_owned(),
                old: old_def.group.as_str().to_owned(),
                new: new_def.group.as_str().to_owned(),
            });
        }
        compare_values(code, &old_def.values, &new_def.values, &mut problems);
    }

    // Compare each kind separately: moving a code does not keep its old meaning.
    let old_by_code = index_by_code(&old.phrases, |def| &def.code);
    let new_by_code = index_by_code(&new.phrases, |def| &def.code);
    for (code, old_def) in old_by_code {
        let Some(new_def) = new_by_code.get(code).copied() else {
            problems.push(Problem::RemovedCode {
                code: code.to_owned(),
            });
            continue;
        };
        compare_retirement(code, old_def.retired, new_def.retired, &mut problems);
        if old_def.r#as != new_def.r#as {
            problems.push(Problem::ChangedAs {
                code: code.to_owned(),
                old: old_def.r#as.as_str().to_owned(),
                new: new_def.r#as.as_str().to_owned(),
            });
        }
        compare_values(code, &old_def.values, &new_def.values, &mut problems);
    }
    problems.sort_by(|a, b| a.code().cmp(&b.code()));
    problems
}

fn compare_retirement(code: &str, old: bool, new: bool, problems: &mut Vec<Problem>) {
    if old && !new {
        problems.push(Problem::UnretiredCode {
            code: code.to_owned(),
        });
    }
}

fn compare_values(code: &str, old: &[ValueSpec], new: &[ValueSpec], problems: &mut Vec<Problem>) {
    let old_values = index_values(old);
    let new_values = index_values(new);
    for (value_name, old_spec) in &old_values {
        let Some(new_spec) = new_values.get(value_name).copied() else {
            problems.push(Problem::RemovedValue {
                code: code.to_owned(),
                value: (*value_name).to_owned(),
            });
            continue;
        };
        if old_spec.value_type != new_spec.value_type {
            problems.push(Problem::ChangedValueType {
                code: code.to_owned(),
                value: (*value_name).to_owned(),
                old: old_spec.value_type,
                new: new_spec.value_type,
            });
        }
        if old_spec.value_type == ValueType::Thing && new_spec.value_type == ValueType::Thing {
            let old_of = old_spec.of.as_ref().map(ThingOf::as_str);
            let new_of = new_spec.of.as_ref().map(ThingOf::as_str);
            if old_of != new_of {
                problems.push(Problem::ChangedThingOf {
                    code: code.to_owned(),
                    value: (*value_name).to_owned(),
                    old: old_of.map(str::to_owned),
                    new: new_of.map(str::to_owned),
                });
            }
        }
        if matches!(old_spec.value_type, ValueType::Choice | ValueType::Choices)
            && new_spec.value_type == old_spec.value_type
            && option_set(old_spec) != option_set(new_spec)
        {
            problems.push(Problem::ChangedChoiceOptions {
                code: code.to_owned(),
                value: (*value_name).to_owned(),
                old: old_spec.options.clone(),
                new: new_spec.options.clone(),
            });
        }
        if old_spec.optional != new_spec.optional {
            problems.push(Problem::ChangedOptional {
                code: code.to_owned(),
                value: (*value_name).to_owned(),
                old: old_spec.optional,
                new: new_spec.optional,
            });
        }
    }
    for (value_name, new_spec) in &new_values {
        if !old_values.contains_key(value_name) && !new_spec.optional {
            problems.push(Problem::AddedRequiredValue {
                code: code.to_owned(),
                value: (*value_name).to_owned(),
            });
        }
    }
}

fn index_by_code<T>(defs: &[T], code: impl Fn(&T) -> &str) -> BTreeMap<&str, &T> {
    let mut map = BTreeMap::new();
    for def in defs {
        map.entry(code(def)).or_insert(def);
    }
    map
}

fn index_values(specs: &[ValueSpec]) -> BTreeMap<&str, &ValueSpec> {
    let mut map = BTreeMap::new();
    for spec in specs {
        map.entry(spec.name.as_str()).or_insert(spec);
    }
    map
}

fn option_set(spec: &ValueSpec) -> BTreeSet<&str> {
    match &spec.options {
        Some(options) => options.iter().map(String::as_str).collect(),
        None => BTreeSet::new(),
    }
}
