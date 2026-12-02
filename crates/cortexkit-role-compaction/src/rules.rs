//! Provider rules: what the session's current model and account allow a
//! view to do. The runner declares them, because only it knows the route and
//! the account. The provider plans within them and writes every consequence
//! into the view as explicit edits. The runner checks a view with the view
//! library and refuses it by name when it breaks a rule; it never fixes a
//! view up.

use serde::{Deserialize, Serialize};

pub use crate::media::MediaLimits;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProviderRules {
    pub signed_parts: SignedParts,
    pub history_edit_cost: EditCost,
    /// Send only to providers declaring `compaction-media-limits/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaLimits>,
}

/// How parts with [`crate::part::Seal::Signed`] or
/// [`crate::part::Seal::Encrypted`] constrain edits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum SignedParts {
    /// No constraint.
    None,
    /// A signed or encrypted part stays valid only while the history before
    /// it renders as it did when the part was generated. Signed parts may be
    /// left out as an oldest run, a newest run, or both. Encrypted parts have
    /// no such allowance: leaving one out is an edit for every later bound
    /// part generated while it was present. A kept encrypted part is also
    /// invalidated by leaving out any bound part before it that it was
    /// generated with. A view must leave out any part its edits invalidate
    /// (PR2).
    Bound,
    /// An unrecognised wire value, kept verbatim; handled as CONTRACT.md
    /// W1.5 says.
    Unknown(String),
}

open_string! { SignedParts {
    None => "none",
    Bound => "bound",
} }

/// What editing history that was already sent costs on this route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum EditCost {
    /// The provider re-reads only from the first changed byte.
    Suffix,
    /// Any edit to sent history forces the whole prompt to be resent and
    /// written again (chained OpenAI requests).
    FullResend,
    /// An unrecognised wire value, kept verbatim; handled as CONTRACT.md
    /// W1.5 says.
    Unknown(String),
}

open_string! { EditCost {
    Suffix => "suffix",
    FullResend => "full_resend",
} }

open_tagged! {
/// A rule a view breaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleBreak, "rule" {
    /// A signed part the view keeps is no longer valid.
    SignedPartInvalid => "signed_part_invalid" { mid: String, part: String },
    /// The view removes the turn the request ends on (contract PR6). `index`
    /// is the zero-based position in `edits` of the edit after which nothing
    /// that must stay of that turn is left.
    FinalTurnRemoved => "final_turn_removed" { index: u64 },
}
}

impl ProviderRules {
    /// Build the value with its required fields.
    pub fn new(signed_parts: SignedParts, history_edit_cost: EditCost) -> Self {
        Self {
            signed_parts,
            history_edit_cost,
            media: None,
        }
    }

    /// Project the serving model's limits only to declaring providers.
    pub fn with_media_limits(mut self, media: Option<MediaLimits>, declared: bool) -> Self {
        self.media = media.filter(|_| declared);
        self
    }
}
