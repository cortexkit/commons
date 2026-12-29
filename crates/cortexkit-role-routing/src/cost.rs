//! Cost restrictions on routing decisions (CONTRACT §5.7).

use serde::{Deserialize, Serialize};

use crate::{capabilities::COST_NOTHING_EXTRA, errors::Refusal, members::Members};

/// A cost restriction understood by this version. Serving parsers refuse
/// unfamiliar request values instead of dropping the restriction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Cost {
    NothingExtra,
}

impl Cost {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NothingExtra => "nothing_extra",
        }
    }
}

pub(crate) fn parse<C: AsRef<str>>(
    members: &Members<'_>,
    capabilities: &[C],
) -> Result<Option<Cost>, Refusal> {
    if members
        .object
        .get("cost")
        .is_some_and(|value| !value.is_null())
        && !capabilities
            .iter()
            .any(|cap| cap.as_ref() == COST_NOTHING_EXTRA)
    {
        return Err(members.refuse("cost", "cost_nothing_extra is not declared"));
    }
    members.optional("cost")
}

/// An answer confirms the restriction exactly when it echoes the request.
/// An answer with an absent or unfamiliar echo is not evidence that the route
/// is restricted. An inherited restriction is checked against the earlier
/// request and decision, not against an echo on a later answer.
pub fn check_echo(requested: Option<Cost>, echoed: Option<&str>) -> bool {
    requested.map(Cost::as_str) == echoed
}
