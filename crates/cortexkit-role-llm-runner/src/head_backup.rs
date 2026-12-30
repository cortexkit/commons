//! A chat whose new messages aren't backed up from this computer (CONTRACT §9.43).

use serde::{Deserialize, Serialize};

/// The values of [`HeadBackup::state`]. Readers accept others.
pub mod states {
    /// Another computer has the chat's backup.
    pub const ELSEWHERE: &str = "elsewhere";
    /// The backup was refused, and only a person or an update changes that.
    pub const STOPPED: &str = "stopped";
    /// It's tried again without anybody's help, but nothing got through for 15 minutes.
    pub const BEHIND: &str = "behind";
}

/// Why the chat's new messages aren't being backed up from this computer.
///
/// Open for reading, like the rest of the head. Producers send only the members below.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeadBackup {
    /// One of [`states`], or a value from a later version.
    pub state: String,
    /// Since when nothing has been backed up for this reason, in Unix-epoch milliseconds.
    pub since_ms: u64,
    /// The reasons in the shared form of `cortexkit-causes`. Kept as sent, so that
    /// a list nobody can read never costs the head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<serde_json::Value>,
}

impl HeadBackup {
    pub fn new(state: impl Into<String>, since_ms: u64) -> Self {
        Self {
            state: state.into(),
            since_ms,
            causes: None,
        }
    }

    pub fn with_causes(mut self, causes: serde_json::Value) -> Self {
        self.causes = Some(causes);
        self
    }

    /// Validate what a runner sends, not whether it's true.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.state.is_empty() {
            return Err("backup.state must not be empty");
        }
        if self.since_ms == 0 {
            return Err("backup.since_ms must be a time");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{read::HeadMeta, vectors};

    #[test]
    fn head_backup_vectors_decode_and_round_trip() {
        let file = vectors::load("head-backup.json");
        let answers = vectors::cases(&file, "answers");
        let states = [
            None,
            Some(states::ELSEWHERE),
            Some(states::STOPPED),
            Some(states::BEHIND),
        ];
        assert_eq!(answers.len(), states.len());
        for (case, state) in answers.iter().zip(states) {
            let name = case["name"].as_str().unwrap();
            let head: HeadMeta = vectors::round_trip(name, &case["answer"]);
            let backup = head.backup.as_ref();
            assert_eq!(backup.map(|backup| backup.state.as_str()), state, "{name}");
            assert!(backup.is_none_or(|backup| backup.check().is_ok()), "{name}");
        }
        let mut later = answers[1]["answer"].clone();
        later["backup"]["state"] = "a_later_state".into();
        later["backup"]["later"] = true.into();
        let head: HeadMeta = serde_json::from_value(later).unwrap();
        assert_eq!(head.backup.unwrap().state, "a_later_state");
    }

    #[test]
    fn head_backup_vectors_refuse_invalid_fields() {
        let file = vectors::load("head-backup.json");
        for case in vectors::cases(&file, "refusals") {
            let backup = serde_json::from_value::<HeadBackup>(case["backup"].clone());
            assert!(
                !backup.is_ok_and(|backup| backup.check().is_ok()),
                "{}",
                case["name"]
            );
        }
    }
}
