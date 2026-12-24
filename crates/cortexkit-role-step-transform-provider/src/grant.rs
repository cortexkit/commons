//! The user tier's grants to `replace` on `pre_user` and `post_tool`.
//!
//! Replacing what a person wrote, or what a tool answered, is a permission
//! only the user tier gives, per provider and hook, as `{module, hook,
//! tools?}` ([`UserGrant`]). Neither project configuration nor a provider can
//! grant it, and no provider has it by default. A grant also decides when the
//! provider is asked ([`crate::subscription::hook_order`]).
//!
//! The grant travels in the plan, in one dedicated top-level field,
//! [`USER_GRANTS_FIELD`], which the plan composer fills only from the user
//! tier, and is frozen with the plan at admission. Nothing else carries it:
//! a grant-shaped value in any other plan field (an item's params, a
//! subscription, a misspelled field) is ordinary data and grants nothing,
//! so ordinary plan data can never manufacture user permission.
//! [`plan_user_grants`] reads the one field and nothing else.

use cortexkit_role_llm_runner::capabilities;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{errors::runner_codes, subscription::Hook};

/// The plan field that carries the user tier's grants, and the only one.
pub const USER_GRANTS_FIELD: &str = "user_grants";

/// One user-tier grant: `module` may `replace` on `hook`. Build it with
/// [`Self::pre_user`] or [`Self::post_tool`]. A decoded grant is valid only
/// after [`Self::check`], which [`plan_user_grants`] runs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct UserGrant {
    /// The provider module granted the permission.
    pub module: String,
    /// `pre_user` or `post_tool`.
    pub hook: Hook,
    /// The tools whose results it may replace: required on `post_tool`, where
    /// an empty list allows none, and absent on `pre_user`. An explicit null
    /// doesn't decode, because it isn't the same as an absent member.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_tools"
    )]
    pub tools: Option<Vec<String>>,
}

fn present_tools<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::deserialize(deserializer).map(Some)
}

/// Why a grant is invalid. The runner refuses the plan at admission with
/// `invalid_params {field: "plan.user_grants"}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GrantProblem {
    /// The hook is neither `pre_user` nor `post_tool`: no other hook has a
    /// permission that a user can give.
    HookNotGrantable,
    /// `tools` on `pre_user`, which acts on a message and not on a tool.
    ToolsOnPreUser,
    /// `post_tool` without `tools`. Every tool is granted by naming each one,
    /// never by leaving the list out.
    MissingTools,
}

impl GrantProblem {
    pub fn name(self) -> &'static str {
        match self {
            Self::HookNotGrantable => "hook_not_grantable",
            Self::ToolsOnPreUser => "tools_on_pre_user",
            Self::MissingTools => "missing_tools",
        }
    }
}

impl std::fmt::Display for GrantProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::error::Error for GrantProblem {}

impl UserGrant {
    /// `module` may replace the text of the user's messages.
    pub fn pre_user(module: impl Into<String>) -> Self {
        Self {
            module: module.into(),
            hook: Hook::PreUser,
            tools: None,
        }
    }

    /// `module` may replace the results of `tools`. An empty list allows none.
    pub fn post_tool(module: impl Into<String>, tools: Vec<String>) -> Self {
        Self {
            module: module.into(),
            hook: Hook::PostTool,
            tools: Some(tools),
        }
    }

    /// Check that the hook can be granted and that `tools` is there exactly
    /// on `post_tool`.
    pub fn check(&self) -> Result<(), GrantProblem> {
        match (&self.hook, &self.tools) {
            (Hook::PreUser, None) | (Hook::PostTool, Some(_)) => Ok(()),
            (Hook::PreUser, Some(_)) => Err(GrantProblem::ToolsOnPreUser),
            (Hook::PostTool, None) => Err(GrantProblem::MissingTools),
            _ => Err(GrantProblem::HookNotGrantable),
        }
    }

    /// Whether this grant lets `module` replace the text of a user message.
    /// An invalid grant allows nothing.
    pub fn allows_pre_user_replace(&self, module: &str) -> bool {
        self.hook == Hook::PreUser && self.module == module && self.check().is_ok()
    }

    /// Whether this grant lets `module` replace the result of `tool`.
    pub fn allows_post_tool_replace(&self, module: &str, tool: &str) -> bool {
        self.hook == Hook::PostTool
            && self.module == module
            && self
                .tools
                .iter()
                .flatten()
                .any(|granted| granted.as_str() == tool)
    }
}

/// Whether one of `grants` lets `module` replace on `hook`, for `tool` on
/// `post_tool`. `false` on every other hook, and on `post_tool` without a tool.
pub fn is_granted(grants: &[UserGrant], module: &str, hook: &Hook, tool: Option<&str>) -> bool {
    grants.iter().any(|grant| match hook {
        Hook::PreUser => grant.allows_pre_user_replace(module),
        Hook::PostTool => tool.is_some_and(|tool| grant.allows_post_tool_replace(module, tool)),
        _ => false,
    })
}

/// The grants of a plan: the array at [`USER_GRANTS_FIELD`], or none when
/// the field is absent. No other field is read, so a grant placed anywhere
/// else is ignored. A present but malformed field, or one with an invalid
/// grant ([`UserGrant::check`]), is an error, which the runner refuses at
/// admission as `invalid_params {field: "plan.user_grants"}`
/// ([`runner_codes::PLAN_USER_GRANTS`]).
pub fn plan_user_grants(plan: &Map<String, Value>) -> Result<Vec<UserGrant>, serde_json::Error> {
    let Some(grants) = plan.get(USER_GRANTS_FIELD) else {
        return Ok(Vec::new());
    };
    let grants: Vec<UserGrant> = serde_json::from_value(grants.clone())?;
    for (index, grant) in grants.iter().enumerate() {
        grant
            .check()
            .map_err(|problem| serde_json::Error::custom(format!("grant {index}: {problem}")))?;
    }
    Ok(grants)
}

/// Whether a runner that declares the capability groups `runner_groups` takes
/// these grants. One without `pre_user_replace` refuses a plan with a grant on
/// `pre_user`, because it wouldn't keep the rules that go with it (llm-runner
/// §11.2). The error is the `field` of the `invalid_params` refusal.
pub fn check_runner_takes_grants<S: AsRef<str>>(
    grants: &[UserGrant],
    runner_groups: &[S],
) -> Result<(), &'static str> {
    let takes_pre_user = runner_groups
        .iter()
        .any(|group| group.as_ref() == capabilities::PRE_USER_REPLACE);
    if !takes_pre_user && grants.iter().any(|grant| grant.hook == Hook::PreUser) {
        return Err(runner_codes::PLAN_USER_GRANTS);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectors;

    #[test]
    fn grant_vectors_read_only_the_dedicated_field() {
        let file = vectors::load("grants.json");
        for case in vectors::cases(&file, "plans") {
            let name = case["name"].as_str().unwrap();
            let plan = case["plan"].as_object().unwrap();
            let grants = plan_user_grants(plan).unwrap_or_else(|e| panic!("{name}: {e}"));
            if let Some(field) = plan.get(USER_GRANTS_FIELD) {
                vectors::round_trip::<Vec<UserGrant>>(name, field);
            }
            for check in case["checks"].as_array().unwrap() {
                let module = check["module"].as_str().unwrap();
                let hook = check
                    .get("hook")
                    .map_or(Hook::PostTool, |hook| Hook::parse(hook.as_str().unwrap()));
                let tool = check.get("tool").and_then(Value::as_str);
                assert_eq!(
                    is_granted(&grants, module, &hook, tool),
                    check["allowed"].as_bool().unwrap(),
                    "{name}: {module} on {hook:?} {tool:?}"
                );
            }
        }
    }

    #[test]
    fn a_malformed_or_invalid_grant_refuses_the_plan() {
        let file = vectors::load("grants.json");
        for case in vectors::cases(&file, "malformed") {
            let name = case["name"].as_str().unwrap();
            let error = plan_user_grants(case["plan"].as_object().unwrap())
                .expect_err(name)
                .to_string();
            if let Some(problem) = case.get("problem") {
                let problem = problem.as_str().unwrap();
                assert!(error.contains(problem), "{name}: {error}");
            }
        }
    }

    #[test]
    fn only_a_runner_with_the_group_takes_a_grant_on_pre_user() {
        let message = [UserGrant::pre_user("acme-hide")];
        let result = [UserGrant::post_tool("acme-hide", vec!["read".into()])];
        let without = [capabilities::HOOK_PLAN_ID];
        let with = [capabilities::HOOK_PLAN_ID, capabilities::PRE_USER_REPLACE];
        assert_eq!(
            check_runner_takes_grants(&message, &without),
            Err("plan.user_grants")
        );
        assert_eq!(check_runner_takes_grants(&message, &with), Ok(()));
        assert_eq!(check_runner_takes_grants(&result, &without), Ok(()));
    }
}
