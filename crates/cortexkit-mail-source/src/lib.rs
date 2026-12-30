//! Pure matching for individual messages and assigned addresses.

#![forbid(unsafe_code)]

mod address;
mod history;
mod rule;
mod subject;
mod wire;

#[cfg(feature = "test-vectors")]
pub mod vectors;

pub use address::{Address, AddressError};
pub use history::{HistoryError, Precision, ReceiptError, Received, RuleEntry, RuleHistory};
pub use rule::{Rule, RuleError};
pub use subject::{SubjectError, SubjectFilter};

/// A parsed From header. Missing, malformed and ambiguous headers are unusable.
#[derive(Clone, Copy, Debug)]
pub enum Sender<'a> {
    One(&'a Address),
    Unusable,
}

/// Parsed facts about one message, never facts pooled across a conversation.
#[derive(Clone, Copy)]
pub struct Message<'a> {
    /// Valid bare addresses parsed from To and Cc, not Bcc.
    pub recipients: &'a [Address],
    pub from: Sender<'a>,
    /// Decoded and unfolded Subject, or `None` if missing or unusable.
    pub subject: Option<&'a str>,
    /// Trusted provider receipt time, if known.
    pub received: Option<Received>,
}

/// Check the recipient and every configured filter, without checking receipt time.
pub fn matches(rule: &Rule, recipient: &Address, message: Message<'_>) -> bool {
    message.recipients.contains(recipient)
        && rule.from().is_none_or(|from| match message.from {
            Sender::One(address) => from.contains(address),
            Sender::Unusable => false,
        })
        && rule
            .subject_contains()
            .is_none_or(|filter| filter.matches(message.subject))
}
