//! The `session.describe` answer.
//!
//! No type here has a member for free-form JSON, and none may get one: an
//! owner that fills these types can't pass on prompts, persona text, `params`
//! or credentials by accident, and a reader that decodes them drops what an
//! owner sent beyond them.
//!
//! Every member is always on the wire, `null` where the owner doesn't know. A
//! member added later must decode from its absence as `null`, because older
//! owners don't send it.

use serde::{Deserialize, Deserializer, Serialize};

/// Values of [`Role::kind`] this version defines. The member is an open
/// string: keep a kind you don't know, and choose no rule from it.
pub mod role_kind {
    /// The agent's own session.
    pub const HEAD: &str = "head";
    /// A session that works on a task for an agent.
    pub const WORKER: &str = "worker";
}

/// Null is an answer, absence is a broken owner: an `Option` read with this
/// accepts `null` and refuses a missing member.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// What a live session is, for display and for choosing a rule. Never proof
/// of who is calling.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionDescription {
    /// The plan this answer describes: the one asked for, or without one in
    /// the request the plan the owner knows to be applied.
    #[serde(deserialize_with = "present")]
    pub plan_id: Option<String>,
    #[serde(deserialize_with = "present")]
    pub role: Option<Role>,
    /// The agent itself, or the one a worker works for. Attribution only,
    /// never authority.
    #[serde(deserialize_with = "present")]
    pub agent: Option<Agent>,
    #[serde(deserialize_with = "present")]
    pub project: Option<Project>,
    #[serde(deserialize_with = "present")]
    pub session: Option<Session>,
    /// Set when the scope is a code program's run. All other members then
    /// describe the session that started the program.
    #[serde(deserialize_with = "present")]
    pub program: Option<Program>,
    /// The plan's step-transform items in plan order. `null` means the owner
    /// doesn't know them; a plan without any gives an empty list.
    #[serde(deserialize_with = "present")]
    pub step_transforms: Option<Vec<StepTransform>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Role {
    /// See [`role_kind`].
    #[serde(deserialize_with = "present")]
    pub kind: Option<String>,
    /// The kind of work. A built-in role and a package that replaces it have
    /// the same contract.
    #[serde(deserialize_with = "present")]
    pub contract: Option<String>,
    /// Who does the work: the package that fills the role, `null` also for a
    /// built-in role.
    #[serde(deserialize_with = "present")]
    pub package: Option<String>,
    /// The version of `package`, apart from its name, so that a rule about a
    /// package holds over its updates. `null` whenever `package` is.
    #[serde(deserialize_with = "present")]
    pub package_version: Option<String>,
    /// True when none of the plan's tools runs commands or changes files.
    #[serde(deserialize_with = "present")]
    pub read_only: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Agent {
    #[serde(deserialize_with = "present")]
    pub agent_id: Option<String>,
    /// For display. May change while the scope lives.
    #[serde(deserialize_with = "present")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Project {
    #[serde(deserialize_with = "present")]
    pub project_id: Option<String>,
    /// For display. May change while the scope lives.
    #[serde(deserialize_with = "present")]
    pub name: Option<String>,
}

/// Where the session runs, with the owner's names for the runner, the harness
/// and the session. A runner may bind its routes to other modules with names of
/// its own, so these are for display and for asking the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Session {
    #[serde(deserialize_with = "present")]
    pub runner: Option<String>,
    #[serde(deserialize_with = "present")]
    pub harness: Option<String>,
    #[serde(deserialize_with = "present")]
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Program {
    pub run_id: String,
}

/// One step-transform item of the plan, without its preset and params: those
/// are between the plan and that provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StepTransform {
    /// The provider's module id.
    pub provider: String,
    /// In plan order.
    pub subscriptions: Vec<Subscription>,
}

/// One subscription as the plan has it. `hook`, `phase` and `on_unavailable`
/// are open strings, spelled as `step-transform-provider/v2` spells them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Subscription {
    pub hook: String,
    /// `null` on a hook without phases.
    #[serde(deserialize_with = "present")]
    pub phase: Option<String>,
    /// `null` when the subscription names no tools: on a tool hook it then
    /// covers every tool.
    #[serde(deserialize_with = "present")]
    pub tools: Option<Vec<String>>,
    pub on_unavailable: String,
}

impl SessionDescription {
    /// A description in which nothing is known yet.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_plan_id(mut self, plan_id: impl Into<String>) -> Self {
        self.plan_id = Some(plan_id.into());
        self
    }

    pub fn with_role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    pub fn with_agent(mut self, agent: Agent) -> Self {
        self.agent = Some(agent);
        self
    }

    pub fn with_project(mut self, project: Project) -> Self {
        self.project = Some(project);
        self
    }

    pub fn with_session(mut self, session: Session) -> Self {
        self.session = Some(session);
        self
    }

    pub fn with_program(mut self, program: Program) -> Self {
        self.program = Some(program);
        self
    }

    pub fn with_step_transforms(mut self, step_transforms: Vec<StepTransform>) -> Self {
        self.step_transforms = Some(step_transforms);
        self
    }

    /// Whether two answers are equal apart from the names of agent and
    /// project. Two answers for one scope ref, epoch and plan id always are,
    /// so an owner can check itself with it.
    pub fn same_apart_from_names(&self, other: &Self) -> bool {
        fn without_names(description: &SessionDescription) -> SessionDescription {
            let mut description = description.clone();
            if let Some(agent) = &mut description.agent {
                agent.name = None;
            }
            if let Some(project) = &mut description.project {
                project.name = None;
            }
            description
        }
        without_names(self) == without_names(other)
    }
}

impl Role {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    pub fn with_contract(mut self, contract: impl Into<String>) -> Self {
        self.contract = Some(contract.into());
        self
    }

    pub fn with_package(mut self, package: impl Into<String>, version: impl Into<String>) -> Self {
        self.package = Some(package.into());
        self.package_version = Some(version.into());
        self
    }

    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = Some(read_only);
        self
    }
}

impl Agent {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_agent_id(mut self, agent_id: impl Into<String>) -> Self {
        self.agent_id = Some(agent_id.into());
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl Project {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_project_id(mut self, project_id: impl Into<String>) -> Self {
        self.project_id = Some(project_id.into());
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_runner(mut self, runner: impl Into<String>) -> Self {
        self.runner = Some(runner.into());
        self
    }

    pub fn with_harness(mut self, harness: impl Into<String>) -> Self {
        self.harness = Some(harness.into());
        self
    }

    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }
}

impl Program {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
        }
    }
}

impl StepTransform {
    pub fn new(provider: impl Into<String>, subscriptions: Vec<Subscription>) -> Self {
        Self {
            provider: provider.into(),
            subscriptions,
        }
    }
}

impl Subscription {
    pub fn new(hook: impl Into<String>, on_unavailable: impl Into<String>) -> Self {
        Self {
            hook: hook.into(),
            phase: None,
            tools: None,
            on_unavailable: on_unavailable.into(),
        }
    }

    pub fn with_phase(mut self, phase: impl Into<String>) -> Self {
        self.phase = Some(phase.into());
        self
    }

    pub fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = Some(tools);
        self
    }
}
