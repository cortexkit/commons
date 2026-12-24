//! The `session.describe` request. It is closed: an owner that ignored a
//! member it doesn't know would answer another question than the one asked.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DescribeRequest {
    pub scope: Scope,
    /// The plan to describe. Without it the answer describes the plan the
    /// owner knows to be applied, which can be behind or ahead of a call that
    /// is under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
}

impl DescribeRequest {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            plan_id: None,
        }
    }

    pub fn with_plan_id(mut self, plan_id: impl Into<String>) -> Self {
        self.plan_id = Some(plan_id.into());
        self
    }
}

/// The scope to describe, as the daemon's stamp on a scoped route names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Scope {
    #[serde(rename = "ref")]
    pub scope_ref: String,
    pub epoch: u64,
}

impl Scope {
    pub fn new(scope_ref: impl Into<String>, epoch: u64) -> Self {
        Self {
            scope_ref: scope_ref.into(),
            epoch,
        }
    }
}
