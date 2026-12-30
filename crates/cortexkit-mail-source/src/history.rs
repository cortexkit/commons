use std::fmt;

use serde::{de, Deserialize, Deserializer, Serialize};

use crate::{matches, wire::Object, Address, Message, Rule};

const MAX_ENTRIES: usize = 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Precision {
    Millisecond,
    Second,
}

impl Precision {
    fn tick(self, milliseconds: i64) -> i64 {
        match self {
            Self::Millisecond => milliseconds,
            Self::Second => milliseconds.div_euclid(1_000),
        }
    }
}

/// Inclusive bounds on the possible receipt time at the provider's precision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Received {
    earliest_ms: i64,
    latest_ms: i64,
    precision: Precision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReceiptError {
    ReversedRange,
}

impl ReceiptError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::ReversedRange => "reversed_receipt_range",
        }
    }
}

impl fmt::Display for ReceiptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ReceiptError {}

impl Received {
    pub const fn at(at_ms: i64, precision: Precision) -> Self {
        Self {
            earliest_ms: at_ms,
            latest_ms: at_ms,
            precision,
        }
    }

    pub const fn between(
        earliest_ms: i64,
        latest_ms: i64,
        precision: Precision,
    ) -> Result<Self, ReceiptError> {
        if earliest_ms > latest_ms {
            return Err(ReceiptError::ReversedRange);
        }
        Ok(Self {
            earliest_ms,
            latest_ms,
            precision,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RuleEntry {
    revision: String,
    effective_ms: i64,
    rule: Rule,
}

impl RuleEntry {
    pub fn new(
        revision: impl Into<String>,
        effective_ms: i64,
        rule: Rule,
    ) -> Result<Self, HistoryError> {
        let revision = revision.into();
        if revision.is_empty() || !revision.bytes().all(|b| b.is_ascii_digit()) {
            return Err(HistoryError::InvalidRevision);
        }
        Ok(Self {
            revision,
            effective_ms,
            rule,
        })
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn effective_ms(&self) -> i64 {
        self.effective_ms
    }

    pub fn rule(&self) -> &Rule {
        &self.rule
    }
}

/// A checked, contiguous history for one assignment, ending with its current rule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct RuleHistory {
    entries: Vec<RuleEntry>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum HistoryError {
    InvalidJson,
    InvalidShape,
    InvalidRevision,
    Empty,
    TooManyEntries,
    Unordered,
}

impl HistoryError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidJson => "invalid_json",
            Self::InvalidShape => "invalid_history_shape",
            Self::InvalidRevision => "invalid_revision",
            Self::Empty => "empty_history",
            Self::TooManyEntries => "too_many_history_entries",
            Self::Unordered => "unordered_history",
        }
    }
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for HistoryError {}

impl RuleHistory {
    /// Validate the shape and order. The source must verify there are no gaps.
    pub fn new(entries: Vec<RuleEntry>) -> Result<Self, HistoryError> {
        check_entry_count(entries.len())?;
        if entries
            .windows(2)
            .any(|pair| pair[0].effective_ms >= pair[1].effective_ms)
        {
            return Err(HistoryError::Unordered);
        }
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[RuleEntry] {
        &self.entries
    }

    /// Parse directly from JSON text so duplicate member names cannot be lost.
    pub fn from_json(json: &str) -> Result<Self, HistoryError> {
        let wire = serde_json::from_str(json).map_err(|error| {
            if error.is_data() {
                HistoryError::InvalidShape
            } else {
                HistoryError::InvalidJson
            }
        })?;
        Self::from_wire(wire)
    }

    /// Require the whole receipt range to lie after activation in one rule's
    /// interval, and require both that rule and the current rule to match.
    pub fn admits(&self, recipient: &Address, message: Message<'_>) -> bool {
        let Some(received) = message.received else {
            return false;
        };
        let precision = received.precision;
        let earliest = precision.tick(received.earliest_ms);
        let latest = precision.tick(received.latest_ms);
        // Compare in ticks even when choosing the rule. A raw receipt time before
        // an edit in the same tick cannot be attributed to the old rule.
        let through_latest = self
            .entries
            .partition_point(|entry| precision.tick(entry.effective_ms) <= latest);
        let Some(receipt_rule) = self.entries[..through_latest].last() else {
            return false;
        };
        let Some(current_rule) = self.entries.last() else {
            return false;
        };
        // If the earliest bound is not strictly after that rule's activation
        // tick, the range touches a change or crosses from an earlier interval.
        earliest > precision.tick(receipt_rule.effective_ms)
            && matches(&receipt_rule.rule, recipient, message)
            && (through_latest == self.entries.len()
                || matches(&current_rule.rule, recipient, message))
    }

    fn from_wire(wire: Vec<Object<RuleEntryWire>>) -> Result<Self, HistoryError> {
        check_entry_count(wire.len())?;
        let entries = wire
            .into_iter()
            .map(|Object(entry)| RuleEntry::new(entry.revision, entry.effective_ms, entry.rule))
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(entries)
    }
}

fn check_entry_count(count: usize) -> Result<(), HistoryError> {
    match count {
        0 => Err(HistoryError::Empty),
        1..=MAX_ENTRIES => Ok(()),
        _ => Err(HistoryError::TooManyEntries),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleEntryWire {
    revision: String,
    effective_ms: i64,
    rule: Rule,
}

impl<'de> Deserialize<'de> for RuleHistory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = Vec::<Object<RuleEntryWire>>::deserialize(deserializer)
            .map_err(|_| de::Error::custom(HistoryError::InvalidShape))?;
        Self::from_wire(wire).map_err(de::Error::custom)
    }
}
