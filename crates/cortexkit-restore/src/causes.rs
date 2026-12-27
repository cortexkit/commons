//! Translatable shared refusals. The outer restore answer keeps its own code.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use cortexkit_causes::{AllowError, Cause, CauseList, ListError, Value};

/// Packaged translations input for the shared restore codes.
pub const CAUSE_LIST_JSON: &str = include_str!("../causes-cortexkit-restore.json");

static CAUSE_LIST: LazyLock<Result<CauseList, ListError>> =
    LazyLock::new(|| CauseList::parse(CAUSE_LIST_JSON));

/// Makes a shared refusal readable as a cause owned by this crate. A module's
/// own codes must be resolved using that module's list instead.
pub fn refusal_cause(
    code: &str,
    values: BTreeMap<String, Value>,
) -> Result<Cause, RefusalCauseError> {
    let list = CAUSE_LIST
        .as_ref()
        .map_err(|error| RefusalCauseError::List(error.clone()))?;
    let definition = list
        .causes
        .iter()
        .find(|definition| definition.code == code)
        .ok_or_else(|| {
            RefusalCauseError::Cause(AllowError::UnknownCode {
                code: code.to_owned(),
            })
        })?;
    let mut cause = Cause::new(code, definition.group.clone()).with_module(list.owner.clone());
    cause.values = values;
    list.allows(&cause).map_err(RefusalCauseError::Cause)?;
    Ok(cause)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefusalCauseError {
    List(ListError),
    Cause(AllowError),
}

impl fmt::Display for RefusalCauseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List(error) => error.fmt(f),
            Self::Cause(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RefusalCauseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::List(error) => Some(error),
            Self::Cause(error) => Some(error),
        }
    }
}
