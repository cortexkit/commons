use serde::{Deserialize, Serialize};

/// The words that `sealed_history_unavailable` and [`SealBlocked`] share
/// (`sealed_history.reasons`, CONTRACT §9.31.3). A reader takes one that it
/// doesn't know for "can't change now" and promises nothing about when.
pub mod unavailable_reasons {
    /// The last sealed message holds a call whose answer came after the border.
    pub const CALLS_UNANSWERED: &str = "calls_unanswered";
    /// A summary applies, but no message can stay before its cut.
    pub const CUT_NOT_SEALED: &str = "cut_not_sealed";
    /// The chat's parts are counted by an older agreement with its provider.
    pub const ENROLLMENT_NOT_SEALED: &str = "enrollment_not_sealed";
    /// The last sealed message is from before messages had ids.
    pub const NO_MESSAGE_IDS: &str = "no_message_ids";
    /// The chat's parts don't follow each other without a gap.
    pub const INCOMPLETE: &str = "incomplete";
    /// A message holds something that this version of the runner can't seal.
    pub const UNSUPPORTED: &str = "unsupported";
    /// The sealed files don't hold what the chat holds and can't be made anew.
    pub const DAMAGED: &str = "damaged";
    /// The vault gives no key for the sealed files.
    pub const KEY_UNAVAILABLE: &str = "key_unavailable";
    /// The chat or its sealed files can't be read or written right now.
    pub const IO: &str = "io";
    /// The disk has too little room for the sealed files.
    pub const NOT_ENOUGH_SPACE: &str = "not_enough_space";

    /// Causes that stay until something happens to the chat or the runner.
    pub const LASTING: &[&str] = &[
        CALLS_UNANSWERED,
        CUT_NOT_SEALED,
        ENROLLMENT_NOT_SEALED,
        NO_MESSAGE_IDS,
        INCOMPLETE,
        UNSUPPORTED,
        DAMAGED,
    ];
    /// Causes that may be gone a minute later. [`super::SealBlocked`] never
    /// carries one.
    pub const PASSING: &[&str] = &[KEY_UNAVAILABLE, IO, NOT_ENOUGH_SPACE];
}

/// `seal_blocked` on `session.head`: a move of this chat would be refused as
/// `sealed_history_unavailable` now, for a cause that doesn't pass with time
/// (`sealed_history.blocked`, CONTRACT §9.31.3).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealBlocked {
    /// The word of the refusal, one of [`unavailable_reasons::LASTING`] or a
    /// newer one.
    pub reason: String,
    /// The runner's own English sentence on the cause, for details and
    /// support. It may name a message's number, never the chat's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SealBlocked {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            message: None,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}
