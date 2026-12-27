use std::fmt;

use serde::{Deserialize, Serialize};

/// What a restore row counts, or what a progress counter is working on.
/// Readers retain new words so forwarding a row never rewrites its kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct What(String);

impl What {
    pub const CHATS: &str = "chats";
    pub const QUICK_SESSIONS: &str = "quick_sessions";
    pub const FONSOS: &str = "fonsos";
    pub const PROFILES: &str = "profiles";
    pub const PROJECTS: &str = "projects";
    pub const WORKSPACES: &str = "workspaces";
    pub const PACKAGES: &str = "packages";
    pub const AUTOMATIONS: &str = "automations";
    pub const CONNECTIONS: &str = "connections";
    pub const PERMISSIONS: &str = "permissions";
    pub const ANSWERS: &str = "answers";
    pub const REMOVALS: &str = "removals";
    pub const DEVICES: &str = "devices";
    pub const CREDENTIALS: &str = "credentials";
    pub const SIGN_INS: &str = "sign_ins";
    pub const MEMORIES: &str = "memories";
    pub const NOTES: &str = "notes";
    pub const RECORDS: &str = "records";
    pub const SETTINGS: &str = "settings";
    pub const FILES: &str = "files";
    pub const UNREADABLE: &str = "unreadable";

    pub const KNOWN: &[&str] = &[
        Self::CHATS,
        Self::QUICK_SESSIONS,
        Self::FONSOS,
        Self::PROFILES,
        Self::PROJECTS,
        Self::WORKSPACES,
        Self::PACKAGES,
        Self::AUTOMATIONS,
        Self::CONNECTIONS,
        Self::PERMISSIONS,
        Self::ANSWERS,
        Self::REMOVALS,
        Self::DEVICES,
        Self::CREDENTIALS,
        Self::SIGN_INS,
        Self::MEMORIES,
        Self::NOTES,
        Self::RECORDS,
        Self::SETTINGS,
        Self::FILES,
        Self::UNREADABLE,
    ];

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Noun key for display, not for serializing the row or matching deletions.
    /// Apps say "other data" for the fallback key `other_data`.
    pub fn for_reader(&self) -> &str {
        if Self::KNOWN.contains(&self.as_str()) {
            self.as_str()
        } else {
            "other_data"
        }
    }
}

impl From<&str> for What {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for What {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
