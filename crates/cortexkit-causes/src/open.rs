//! Open sets on the wire: strings that this crate gives names to, while any
//! other string is kept unchanged.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! open_string {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Wraps any string without checking it against the known values.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            /// The string as it stands on the wire.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Whether the string is one of the values this crate names.
            pub fn known(&self) -> bool {
                Self::KNOWN.contains(&self.as_str())
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

open_string!(
    /// The kind of trouble a cause describes.
    ///
    /// The set is open: a reader keeps a group it does not know and treats it
    /// as [`Group::OTHER`] when choosing a general sentence.
    Group
);

impl Group {
    /// A sign-in or a key that is missing, ended or was refused.
    pub const SIGN_IN: &str = "sign_in";
    /// Saved keys that cannot be read before the person unlocks them.
    pub const VAULT_LOCKED: &str = "vault_locked";
    /// Something the person has not allowed, or took back.
    pub const PERMISSION: &str = "permission";
    /// A setting that is wrong, unknown or waits for an approval.
    pub const SETTINGS: &str = "settings";
    /// An amount that is used up: quota, spending, size, number.
    pub const LIMIT: &str = "limit";
    /// No way to another computer, module or service.
    pub const CONNECTION: &str = "connection";
    /// An outside service that failed or refused.
    pub const PROVIDER: &str = "provider";
    /// Something that ends by itself soon.
    pub const WAIT: &str = "wait";
    /// A part that is too old, or an update that did not finish.
    pub const UPDATE: &str = "update";
    /// Storage that is full or cannot be read or written.
    pub const DISK: &str = "disk";
    /// What was typed or chosen cannot be used.
    pub const INPUT: &str = "input";
    /// Something that is gone or never was there.
    pub const NOT_FOUND: &str = "not_found";
    /// A fault of ours that the person cannot solve.
    pub const DEFECT: &str = "defect";
    /// None of the other groups.
    pub const OTHER: &str = "other";

    /// Every group this version names, in the order of the contract table.
    pub const KNOWN: &[&str] = &[
        Self::SIGN_IN,
        Self::VAULT_LOCKED,
        Self::PERMISSION,
        Self::SETTINGS,
        Self::LIMIT,
        Self::CONNECTION,
        Self::PROVIDER,
        Self::WAIT,
        Self::UPDATE,
        Self::DISK,
        Self::INPUT,
        Self::NOT_FOUND,
        Self::DEFECT,
        Self::OTHER,
    ];

    /// The group a reader acts on: the group itself when known, else `other`.
    ///
    /// The entry's own `group` keeps the original string; only what a reader
    /// reports is mapped.
    pub fn for_reader(&self) -> &str {
        if self.known() {
            self.as_str()
        } else {
            Self::OTHER
        }
    }
}

open_string!(
    /// Whether work that costs money or changes something began.
    ///
    /// Absent on a `Cause` means that nobody knows more than the code says.
    Started
);

impl Started {
    /// It is proved that nothing began, on any computer.
    pub const NO: &str = "no";
    /// The work may have begun.
    pub const UNKNOWN: &str = "unknown";
    /// The work began, without saying how far it came.
    pub const YES: &str = "yes";

    /// Every `started` value of this contract version.
    pub const KNOWN: &[&str] = &[Self::NO, Self::UNKNOWN, Self::YES];

    /// Whether "Try again" is harmless on its own with this value.
    ///
    /// True only for `no`. A code's own words can still say that repeating
    /// changes nothing; that decision belongs to the words, not to `started`.
    pub fn try_again_is_harmless(&self) -> bool {
        self.as_str() == Self::NO
    }
}

open_string!(
    /// What a `thing` value is, written as `of` in a cause list.
    ///
    /// The set is open: a reader that does not know `of` shows the value like
    /// a `name`.
    ThingOf
);

impl ThingOf {
    /// A person's long-lived assistant identity (`"fonso"` on the wire).
    pub const FONSO: &str = "fonso";
    /// A computer.
    pub const COMPUTER: &str = "computer";
    /// A project.
    pub const PROJECT: &str = "project";
    /// An outside provider.
    pub const PROVIDER: &str = "provider";
    /// A program.
    pub const PROGRAM: &str = "program";
    /// A module.
    pub const MODULE: &str = "module";
    /// A model.
    pub const MODEL: &str = "model";
    /// A plugin, identified by its package name.
    pub const PLUGIN: &str = "plugin";

    /// Every `of` kind this version names, in the order of the contract.
    pub const KNOWN: &[&str] = &[
        Self::FONSO,
        Self::COMPUTER,
        Self::PROJECT,
        Self::PROVIDER,
        Self::PROGRAM,
        Self::MODULE,
        Self::MODEL,
        Self::PLUGIN,
    ];
}

open_string!(
    /// How the parts of a joined text go together.
    /// An unknown join keeps its spelling so a reader can fall back to English.
    Join
);

impl Join {
    pub const SENTENCES: &str = "sentences";
    pub const PARAGRAPHS: &str = "paragraphs";
    pub const DOTS: &str = "dots";
    pub const COMMAS: &str = "commas";
    pub const SEMICOLONS: &str = "semicolons";
    pub const LINES: &str = "lines";

    /// Every join this version names.
    pub const KNOWN: &[&str] = &[
        Self::SENTENCES,
        Self::PARAGRAPHS,
        Self::DOTS,
        Self::COMMAS,
        Self::SEMICOLONS,
        Self::LINES,
    ];
}

open_string!(
    /// Where a phrase is used, which can change how it is translated.
    As
);

impl As {
    pub const TITLE: &str = "title";
    pub const LABEL: &str = "label";
    pub const BUTTON: &str = "button";
    pub const SENTENCE: &str = "sentence";
    /// The right side of a fact.
    pub const VALUE: &str = "value";
    pub const SYSTEM_REASON: &str = "system_reason";

    /// Every use this version names.
    pub const KNOWN: &[&str] = &[
        Self::TITLE,
        Self::LABEL,
        Self::BUTTON,
        Self::SENTENCE,
        Self::VALUE,
        Self::SYSTEM_REASON,
    ];

    /// The use a reader acts on, without changing the original string.
    pub fn for_reader(&self) -> &str {
        if self.known() {
            self.as_str()
        } else {
            Self::SENTENCE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_known_and_for_reader() {
        assert_eq!(Group::KNOWN.len(), 14);
        for name in Group::KNOWN {
            let group = Group::from(*name);
            assert!(group.known(), "{name}");
            assert_eq!(group.for_reader(), *name);
            assert_eq!(group.as_str(), *name);
        }
        let unknown = Group::from("quota_window_soon");
        assert!(!unknown.known());
        assert_eq!(unknown.as_str(), "quota_window_soon");
        assert_eq!(unknown.for_reader(), "other");
        // Round-trip keeps the unknown group, not `other`.
        let json = serde_json::to_string(&unknown).expect("serialize");
        assert_eq!(json, "\"quota_window_soon\"");
        let back: Group = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, unknown);
    }

    #[test]
    fn started_known_and_retry() {
        assert_eq!(Started::KNOWN, &["no", "unknown", "yes"]);
        for text in Started::KNOWN {
            assert!(Started::from(*text).known());
        }
        assert!(Started::from("no").try_again_is_harmless());
        assert!(!Started::from("unknown").try_again_is_harmless());
        assert!(!Started::from("yes").try_again_is_harmless());
        let later = Started::from("maybe");
        assert!(!later.known());
        assert!(!later.try_again_is_harmless());
        assert_eq!(later.as_str(), "maybe");
    }

    #[test]
    fn thing_of_known() {
        assert_eq!(ThingOf::KNOWN.len(), 8);
        for kind in ThingOf::KNOWN {
            assert!(ThingOf::from(*kind).known());
        }
        assert_eq!(ThingOf::PLUGIN, "plugin");
        assert!(ThingOf::from("plugin").known());
        let later = ThingOf::from("workspace");
        assert!(!later.known());
        assert_eq!(later.as_str(), "workspace");
    }
}
