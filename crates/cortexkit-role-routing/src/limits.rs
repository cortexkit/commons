//! Resolved context and output limits on routing answers.

use serde::{Deserialize, Serialize};

/// Output cap the router supplies when the catalog has no usable output limit.
pub const PLACEHOLDER_OUTPUT_TOKENS: u64 = 32_000;

/// A catalog output limit is known only if it exists and is below any known
/// context window. Catalogs may use the full context window as a placeholder.
pub fn catalog_output_known(limit_output: Option<u64>, context: Option<u64>) -> bool {
    limit_output.is_some_and(|output| context.is_none_or(|window| output < window))
}

open_set! {
    /// Where a resolved limit came from.
    pub enum LimitFrom {
        Catalog => "catalog",
        Rule => "rule",
        Fallback => "fallback",
    }
}

open_set! {
    /// The scope of the rule that supplied a limit.
    pub enum LimitLevel {
        Alfonso => "alfonso",
        Project => "project",
        Workspace => "workspace",
        Computer => "computer",
        AllComputers => "all_computers",
    }
}

/// Provenance for one limit, for display only. Readers use the resolved number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LimitSource {
    pub from: LimitFrom,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<LimitLevel>,
    /// The matching rule's provider or provider/model key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The matching consumer prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload: Option<String>,
}

impl LimitSource {
    pub fn new(from: LimitFrom) -> Self {
        Self {
            from,
            level: None,
            key: None,
            workload: None,
        }
    }

    pub fn with_level(mut self, level: LimitLevel) -> Self {
        self.level = Some(level);
        self
    }

    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn with_workload(mut self, workload: impl Into<String>) -> Self {
        self.workload = Some(workload.into());
        self
    }
}

/// A source entry for each limit the router could resolve.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LimitSources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<LimitSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<LimitSource>,
}

impl LimitSources {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_context_tokens(mut self, source: LimitSource) -> Self {
        self.context_tokens = Some(source);
        self
    }

    pub fn with_output_tokens(mut self, source: LimitSource) -> Self {
        self.output_tokens = Some(source);
        self
    }
}

/// The token limits resolved by the router for the model and its sign-in method.
/// With no number for a limit, the reader keeps its catalog behaviour.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ResolvedLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    pub source: LimitSources,
}

impl ResolvedLimits {
    /// Start with neither limit known.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_context_tokens(mut self, tokens: u64, source: LimitSource) -> Self {
        self.context_tokens = Some(tokens);
        self.source.context_tokens = Some(source);
        self
    }

    pub fn with_output_tokens(mut self, tokens: u64, source: LimitSource) -> Self {
        self.output_tokens = Some(tokens);
        self.source.output_tokens = Some(source);
        self
    }

    /// Check that numbers and sources are paired and that a fallback output
    /// uses the pinned cap. Unknown source and level strings are allowed.
    pub fn well_formed(&self) -> bool {
        self.context_tokens.is_some() == self.source.context_tokens.is_some()
            && self.output_tokens.is_some() == self.source.output_tokens.is_some()
            && self.source.output_tokens.as_ref().is_none_or(|source| {
                source.from.as_str() != LimitFrom::Fallback.as_str()
                    || self.output_tokens == Some(PLACEHOLDER_OUTPUT_TOKENS)
            })
    }
}
