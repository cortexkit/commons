use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{media::open_string_enum, Verdict};

open_string_enum!(
    /// What an owner knows about limits or rules for the kind being checked.
    Limits {
        None => "none",
        Set => "set",
    }
);

/// Persist one record per question kind, not per hold or request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct LastLimits {
    word: Option<Limits>,
    set_at: Option<u64>,
}

impl LastLimits {
    /// The last accepted word; `None` means no word has been learned.
    pub fn word(&self) -> Option<&Limits> {
        self.word.as_ref()
    }

    /// Record a decoded verdict from a capable owner on a route that asks for `limits`,
    /// or a `wait` verdict from any owner.
    /// `asked_at` and `answered_at` must use the same ordering across calls and restarts.
    /// Use ordered event positions if multiple events can occur on one clock tick.
    pub fn observe(
        &mut self,
        asked_at: u64,
        answered_at: u64,
        verdict: &Verdict,
        limits: Option<Limits>,
    ) {
        let word = match verdict {
            Verdict::Allow { .. } => limits.unwrap_or(Limits::Set),
            Verdict::Refuse { .. }
            | Verdict::Pending { .. }
            | Verdict::Ask { .. }
            | Verdict::Declined { .. }
            | Verdict::Wait { .. } => Limits::Set,
            Verdict::PlacementMismatch => return,
        };
        if word == Limits::None {
            if self.set_at.is_some_and(|set_at| asked_at <= set_at) {
                return;
            }
        } else {
            self.set_at = Some(answered_at);
        }
        self.word = Some(word);
    }
}

/// A definite catalog answer. The spender keeps it over its own restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogAnswer {
    /// An installed, not switched-off module provides `budget-limits-known/v1`.
    LimitsKnown,
    /// The complete catalog has no such module.
    CompleteWithoutProvider,
    /// The service didn't supply `catalog_complete` and has no such module.
    Legacy,
}

/// A catalog answer, or the last answer if the service itself is unreachable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnerCatalog {
    Definite(CatalogAnswer),
    IncompleteOrUnreachable { last: Option<CatalogAnswer> },
}

impl OwnerCatalog {
    /// Classify a service response. `has_provider` means an installed module provides
    /// `budget-limits-known/v1` and its `configured_enabled` isn't `false`.
    /// Also pass `Some(false)` for `catalog_complete` while a module without a known
    /// declaration is not switched off and is `starting` or `restarting`, because it
    /// could be the owner; in any other state that module does not count.
    /// If there was no response, use `IncompleteOrUnreachable` directly.
    pub fn from_response(
        has_provider: bool,
        catalog_complete: Option<bool>,
        last: Option<CatalogAnswer>,
    ) -> Self {
        if has_provider {
            return Self::Definite(CatalogAnswer::LimitsKnown);
        }
        match catalog_complete {
            Some(true) => Self::Definite(CatalogAnswer::CompleteWithoutProvider),
            None => Self::Definite(CatalogAnswer::Legacy),
            Some(false) => Self::IncompleteOrUnreachable { last },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendCheck<'a> {
    Readable(&'a Verdict),
    /// Includes owner errors, undecodable replies, and calls that did not answer.
    NoReadableVerdict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendCheckAction<'a> {
    UseVerdict(&'a Verdict),
    GoOn,
    Wait,
}

/// Apply a readable verdict or decide whether to wait for one. Pass the last word
/// for this question's kind. `GoOn` does not override a previous readable refusal,
/// open card or placement mismatch for this request. This table is for ordinary
/// spend, not strict media that requires a verdict wherever an owner is installed.
pub fn spend_check_action<'a>(
    check: SpendCheck<'a>,
    catalog: OwnerCatalog,
    last_word: Option<&Limits>,
) -> SpendCheckAction<'a> {
    if let SpendCheck::Readable(verdict) = check {
        return SpendCheckAction::UseVerdict(verdict);
    }
    let owner = match catalog {
        OwnerCatalog::Definite(owner)
        | OwnerCatalog::IncompleteOrUnreachable { last: Some(owner) } => owner,
        OwnerCatalog::IncompleteOrUnreachable { last: None } => return SpendCheckAction::Wait,
    };
    match owner {
        CatalogAnswer::LimitsKnown if last_word != Some(&Limits::None) => SpendCheckAction::Wait,
        _ => SpendCheckAction::GoOn,
    }
}

/// A new question cannot spend while waiting; after this bound the caller can retry.
pub const NEW_SPEND_CHECK_WAIT: Duration = Duration::from_secs(60);
/// The longest a request can wait for the owner to add up earlier spending.
pub const SPENDING_UNSETTLED_WAIT: Duration = Duration::from_secs(30);
/// Retry advice to use when a `wait` does not carry a readable pause.
pub const SPENDING_UNSETTLED_DEFAULT_RETRY_MS: i64 = 1_000;

/// Apply a check after the first `wait`, before the deadline. The owner must
/// answer with a new `allow` before spending, even if it is now absent.
pub fn spending_unsettled_action(check: SpendCheck<'_>) -> SpendCheckAction<'_> {
    match check {
        SpendCheck::Readable(Verdict::Wait { .. }) | SpendCheck::NoReadableVerdict => {
            SpendCheckAction::Wait
        }
        SpendCheck::Readable(verdict) => SpendCheckAction::UseVerdict(verdict),
    }
}

/// Set the deadline once, at the first `wait` for a request. Persist the result
/// with the request: later replies or silence cannot start another wait.
pub fn spending_unsettled_deadline_ms(
    first_wait_ms: u64,
    caller_end_ms: Option<u64>,
    outage_end_ms: Option<u64>,
) -> u64 {
    let end = first_wait_ms.saturating_add(SPENDING_UNSETTLED_WAIT.as_secs() * 1_000);
    end.min(caller_end_ms.unwrap_or(end))
        .min(outage_end_ms.unwrap_or(end))
}

/// The pause between spending checks after a `wait`. Missing or unreadable
/// advice takes the same pause; the deadline can end the wait sooner.
pub fn spending_unsettled_retry_pause(retry_after_ms: Option<i64>) -> Duration {
    Duration::from_millis(
        retry_after_ms
            .unwrap_or(SPENDING_UNSETTLED_DEFAULT_RETRY_MS)
            .clamp(250, 5_000) as u64,
    )
}
/// A live stream or call gets this long from its last answered spending check.
pub const LIVE_SPEND_CHECK_GRACE: Duration = Duration::from_secs(5 * 60);
/// Leave the owner time to recover before retrying instead of looping on a failed check.
pub const FIRST_VERDICT_RETRY_PAUSE: Duration = Duration::from_secs(1);
/// Check periodically even if the notification that the owner is back gets lost.
pub const MAX_VERDICT_RETRY_PAUSE: Duration = Duration::from_secs(15);

/// Pause after a failed question, doubling up to the cap. `retries` is the number
/// already made (zero for the first pause). A caller still applies its own deadline
/// and retries immediately when the catalog says the owner is running again.
pub fn verdict_retry_pause(retries: u32) -> Duration {
    let multiplier = 2_u32.saturating_pow(retries);
    FIRST_VERDICT_RETRY_PAUSE
        .saturating_mul(multiplier)
        .min(MAX_VERDICT_RETRY_PAUSE)
}
