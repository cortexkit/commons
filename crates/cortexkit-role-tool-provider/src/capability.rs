//! Shared display information for the capability tags defined by this role.

use serde::{Deserialize, Serialize};

/// A defined capability tag and its provider-independent display text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CapabilityInfo {
    pub tag: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub kind: CapabilityKind,
}

/// Whether a capability groups tools or describes a property of a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CapabilityKind {
    Activity,
    Trait,
}

use CapabilityKind::{Activity, Trait};

const fn entry(
    tag: &'static str,
    title: &'static str,
    summary: &'static str,
    kind: CapabilityKind,
) -> CapabilityInfo {
    CapabilityInfo {
        tag,
        title,
        summary,
        kind,
    }
}

/// Display information in the order of the capability table in the contract.
pub const CAPABILITY_INFO: &[CapabilityInfo] = &[
    entry(
        "shell.exec/v1",
        "Shell commands",
        "Runs a command in the project and returns its output and exit status.",
        Activity,
    ),
    entry(
        "code.read/v1",
        "Code reading",
        "Reads file contents, whole or by line range.",
        Activity,
    ),
    entry(
        "code.edit/v1",
        "Code editing",
        "Changes files in the project.",
        Activity,
    ),
    entry(
        "code.search/v1",
        "Code search",
        "Finds code in the project by text, pattern or meaning.",
        Activity,
    ),
    entry(
        "code.files/v1",
        "File finding",
        "Lists or finds files by path pattern.",
        Activity,
    ),
    entry(
        "code.outline/v1",
        "Code outline",
        "Shows the structure of a file or folder: symbols and headings.",
        Activity,
    ),
    entry(
        "code.callgraph/v1",
        "Call graph",
        "Answers who calls what, and what a change affects.",
        Activity,
    ),
    entry(
        "code.diagnostics/v1",
        "Code diagnostics",
        "Returns compiler and linter errors and warnings.",
        Activity,
    ),
    entry(
        "browser.use/v1",
        "Browser Use",
        "Drives a web browser: opens pages, reads them and acts on them.",
        Activity,
    ),
    entry(
        "computer.use/v1",
        "Computer Use",
        "Drives desktop apps: reads what they show and acts on them.",
        Activity,
    ),
    entry(
        "ability.use/v1",
        "Abilities",
        "Runs the abilities you turned on for this Alfonso.",
        Activity,
    ),
    entry(
        "git.history/v1",
        "Git history",
        "Reads commits, past file versions and diffs without changing the repository.",
        Activity,
    ),
    entry(
        "web.search/v1",
        "Web search",
        "Searches the web and returns results.",
        Activity,
    ),
    entry(
        "github.read/v1",
        "GitHub reading",
        "Reads GitHub issues, pull requests and repository data.",
        Activity,
    ),
    entry(
        "code.search.public/v1",
        "Public code search",
        "Searches code on public code hosts outside the project.",
        Activity,
    ),
    entry(
        "mail.read/v1",
        "Assigned mail",
        "Reads the mail that you assigned to this Alfonso.",
        Activity,
    ),
    entry(
        "tool.view/v1",
        "App view",
        "Has a view the apps can draw for its calls.",
        Trait,
    ),
    entry(
        "llm.classify/v1",
        "Model classification",
        "Classifies one item with a model.",
        Activity,
    ),
    entry(
        "llm.extract/v1",
        "Model extraction",
        "Extracts typed fields from one item with a model.",
        Activity,
    ),
    entry(
        "llm.complete/v1",
        "Model completion",
        "Returns one model answer to a prompt, without tools.",
        Activity,
    ),
    entry(
        "call.yield/v1",
        "Hand back waiting calls",
        "Can hand back a call that is still waiting without cancelling its work.",
        Trait,
    ),
    entry(
        "output.read/v1",
        "Saved outputs",
        "Opens the whole text of an answer that was too long for the chat.",
        Trait,
    ),
];

/// Looks up a defined tag; namespaced and unknown tags have no shared entry.
pub fn info(tag: &str) -> Option<&'static CapabilityInfo> {
    CAPABILITY_INFO.iter().find(|entry| entry.tag == tag)
}

/// Returns the tool's activity groups in the order the tool lists them.
/// Namespaced tags are groups only when no defined activity tag is present.
/// An empty result means the tool belongs under "Other tools".
pub fn groups<'a>(tool_tags: &[&'a str]) -> Vec<&'a str> {
    let activities: Vec<_> = tool_tags
        .iter()
        .copied()
        .filter(|tag| info(tag).is_some_and(|entry| entry.kind == Activity))
        .collect();
    if activities.is_empty() {
        tool_tags
            .iter()
            .copied()
            .filter(|tag| tag.contains(':'))
            .collect()
    } else {
        activities
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFINED_CAPABILITY_TAGS;

    #[test]
    fn capability_info_covers_defined_tags_in_order() {
        let tags: Vec<_> = CAPABILITY_INFO.iter().map(|entry| entry.tag).collect();
        assert_eq!(tags, DEFINED_CAPABILITY_TAGS);
        for entry in CAPABILITY_INFO {
            assert!((1..=40).contains(&entry.title.chars().count()), "{entry:?}");
            assert!(entry.summary.chars().count() <= 120, "{entry:?}");
            assert!(entry.summary.ends_with('.'), "{entry:?}");
            assert_eq!(info(entry.tag), Some(entry));
        }
        assert_eq!(info("example:custom/v1"), None);
    }

    #[test]
    fn capability_groups_favor_defined_activities_in_tool_order() {
        assert_eq!(
            groups(&["example:read/v1", "code.read/v1"]),
            ["code.read/v1"]
        );
        assert_eq!(
            groups(&["example:one/v1", "tool.view/v1", "example:two/v1"]),
            ["example:one/v1", "example:two/v1"]
        );
        assert!(groups(&["tool.view/v1", "call.yield/v1", "output.read/v1"]).is_empty());
        assert!(groups(&[]).is_empty());
        assert_eq!(
            groups(&["code.read/v1", "code.edit/v1"]),
            ["code.read/v1", "code.edit/v1"]
        );
    }
}
