//! Shared wire types for the `ai-provider-quota` module's `usage.get` payload.
//!
//! The quota module serves an array of [`ProviderUsage`] per request; ALF's
//! router (`codexbar-window-extractors.ts`), astrocyte's capacity axis, and the
//! `ck quota` renderer all consume that shape. This crate is the single
//! definition those consumers compile against, so the wire shape cannot drift
//! without a shared-crate PR every side reviews.
//!
//! # Shape, not policy
//!
//! These are pure data types. Read-time transform semantics are PRODUCER
//! behavior documented on the relevant fields but NOT enforced here:
//! - **Banked-reset relaxation:** the quota module may zero
//!   [`RateWindow::used_percent`] (the EFFECTIVE number consumers pace on) and
//!   carry the provider-reported truth in [`RateWindow::raw_used_percent`].
//!   A consumer renders whatever the wire says; a sudden `0 → high` transition
//!   is an honest disarm (credits spent / auth broke), not a glitch.
//! - **Cache-only partial arrays:** the quota module never blocks on a fetch,
//!   so a result may omit providers not yet swept. Missing ≠ zero.
//! - **Degraded entries ride in-band:** a provider fetch failure is a normal
//!   [`ProviderUsage`] carrying `error`, not a request-level failure.
//!
//! # Serialization contract consumers depend on
//! - camelCase keys (`usedPercent`, `resetsAt`, `windowMinutes`, `windowKind`,
//!   `extraRateWindows`, `rawUsedPercent`, `accountInfo`, `savedResets`,
//!   `usedCount`, `totalCount`).
//! - A healthy entry MUST NOT carry `error` (consumers skip truthy-`error`
//!   entries), so it is omitted when absent.
//! - A window is emitted when it has a `usedPercent`; `resetsAt` is OPTIONAL and
//!   omitted when the provider reports no reset (never fabricated).

pub use cortexkit_causes::{Cause, Causes};
use serde::{Deserialize, Serialize};

/// One rate-limit window: how much of a quota pool is spent and when it resets.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RateWindow {
    /// 0..100 percent of the window's quota consumed. This is the EFFECTIVE
    /// number consumers pace on: when banked-reset relaxation applies it is
    /// zeroed, and the provider-reported percent moves to `raw_used_percent`.
    pub used_percent: f64,
    /// The provider-reported percent when `used_percent` has been relaxed to
    /// an effective value (banked resets guarantee the window resets before
    /// the wall).
    ///
    /// **Pace on `used_percent`, not on this.** The effective number is the real
    /// headroom: a reset that is going to happen has already been accounted for.
    /// Treating this as the truer figure routes work away from an account whose
    /// credit is about to be spent — and the credit expires whether or not it is
    /// used, so the cautious-looking reading is the lossy one. Display it beside
    /// the effective number in a human-facing view, where a zero next to real
    /// consumption would otherwise look like a fault.
    ///
    /// Emitted **only where the two diverge**, so its absence means they agree
    /// and falling back to `used_percent` is exact rather than approximate.
    /// Rendering a placeholder for absence would be wrong on every unrelaxed
    /// window, which is nearly all of them.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub raw_used_percent: Option<f64>,
    /// ISO 8601 / RFC 3339 timestamp when the window resets. Omitted when the
    /// provider reports no reset (e.g. an idle session window with nothing
    /// pending) — never fabricated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    /// Window length in minutes. Omitted when the provider does not report one;
    /// the consumer then paces on utilization alone rather than a burn rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<i64>,
    /// The period this window covers, when the upstream names it: one of the
    /// values in [`window_kind`], or a value a consumer has not seen yet.
    ///
    /// It exists for windows whose length cannot be stated in minutes. A month
    /// varies, so a monthly window carries no `window_minutes`, and without a
    /// name a consumer cannot tell it from any other window with no stated
    /// length, or from whatever a provider's other page shape puts in the same
    /// slot. The first reader matches a refusal that names its limit ("monthly
    /// usage limit reached") to the window it refers to.
    ///
    /// **Absence means the upstream did not name the period, never "some other
    /// kind".** A producer sets it only from the upstream's own label or field (a
    /// page's "Monthly usage" heading, an API key such as `seven_day`), mapped
    /// onto this vocabulary. A consumer that needs the period of an unnamed
    /// window falls back to `window_minutes`.
    ///
    /// An open string, not an enum: an unknown kind must reach the consumer
    /// intact, not fail the decode of the whole response.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub window_kind: Option<String>,
    /// Absolute consumed count in the window (e.g. tokens, requests). A count
    /// of things, so integral by contract, and only ever the upstream's own
    /// figure — never recovered from a percentage and a cap (a derived figure
    /// can carry a disagreement between two provider endpoints while wearing
    /// a type that claims exactness). Omitted when the upstream reports only
    /// a percentage. Human-facing UIs can show "10,336 / 40,000" alongside
    /// the percentage for richer context.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub used_count: Option<f64>,
    /// Absolute total cap for the window, when the upstream states one. May
    /// appear without `used_count`: the cap can be known while the consumed
    /// figure is only a percentage.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub total_count: Option<f64>,
    /// How the window's quota comes back, when the upstream STATES a mechanic.
    ///
    /// **Absence licenses nothing.** It means the upstream said nothing about
    /// replenishment — never "this is a fixed window". Most providers state
    /// nothing, so absence is the common case and carries no information.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub regeneration: Option<Regeneration>,
    /// How the window's consumption divides among the upstream's own
    /// categories, when the upstream states that split.
    ///
    /// **Absence means not fetched or not published, never "all zero".** Most
    /// providers state no split, so absence is the common case.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub breakdown: Option<UsageBreakdown>,
    /// Which of the account's models draw on this window, as far as the
    /// upstream says: one of the values in [`model_scope`], or a value a
    /// consumer has not seen yet.
    ///
    /// [`ALL`](model_scope::ALL) means the upstream applies the window to the
    /// account's usage as a whole: every model counts against it.
    /// [`SUBSET`](model_scope::SUBSET) means the upstream limits it to some of
    /// the account's models without listing them in the reading; the window's
    /// own identifier and title are the only names it gives that group, so a
    /// consumer that needs the models keeps its own mapping from those.
    ///
    /// **Absence means the producer did not say, never "all".** A producer sets
    /// it only where the upstream's reply shows the window's scope. A consumer
    /// that needs a decision for an unmarked window must treat it as unknown.
    ///
    /// An open string, not an enum: an unknown value must reach the consumer
    /// intact, not fail the decode of the whole response.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub model_scope: Option<String>,
}

/// The values [`RateWindow::model_scope`] carries today.
///
/// The list is open. A consumer must handle a value it does not know.
pub mod model_scope {
    /// Every model the account uses draws on the window.
    pub const ALL: &str = "all";
    /// Only some of the account's models draw on the window, and the reading
    /// does not list which.
    pub const SUBSET: &str = "subset";
}

/// The values [`RateWindow::window_kind`] carries today.
///
/// Named by PERIOD, not by each upstream's own term, so a consumer branches on
/// one vocabulary across providers. A producer maps the upstream's name onto it:
/// Anthropic's `five_hour` and Ollama's "Session usage" are both
/// [`FIVE_HOUR`](window_kind::FIVE_HOUR); Anthropic's `seven_day` and Ollama's
/// "Weekly usage" are both [`WEEKLY`](window_kind::WEEKLY).
///
/// The list is open. A consumer must handle a value it does not know, and a
/// new period is a new constant here, never a reuse of an existing one.
pub mod window_kind {
    /// A window that rolls over hourly, as the upstream names it. Its length can
    /// still be unstated: Ollama's "Hourly usage" block gives none.
    pub const HOURLY: &str = "hourly";
    /// A five-hour window, which several upstreams call a session.
    pub const FIVE_HOUR: &str = "five_hour";
    /// A one-day window.
    pub const DAILY: &str = "daily";
    /// A seven-day window.
    pub const WEEKLY: &str = "weekly";
    /// A month-long window. Its length changes with the month, so it carries no
    /// `window_minutes`, and it resets on the upstream's billing anchor, which
    /// need not be the first of a calendar month.
    pub const MONTHLY: &str = "monthly";
}

/// A window's consumption split by category, as the upstream reports it.
///
/// First observed on Anthropic's weekly window, which splits consumption across
/// `claude_code`, `chat`, `cowork` and `other`. A consumer that sees only some
/// of an account's traffic uses the split to tell which share of a movement in
/// `used_percent` it can account for.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdown {
    /// When the upstream computed the split, RFC 3339. Omitted when unstated.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub as_of: Option<String>,
    /// When the window this split describes began, RFC 3339, as the upstream
    /// states it. Lets a consumer tell which window a split belongs to across a
    /// reset. Omitted when unstated.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub window_started_at: Option<String>,
    /// One row per category, in the upstream's order.
    pub rows: Vec<BreakdownRow>,
}

/// One category's part of a window's consumption.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BreakdownRow {
    /// The upstream's own category key, verbatim: never mapped or renamed.
    ///
    /// A `String` rather than an enum, because this is an observability wire: a
    /// category added upstream must arrive as itself, not fail the record.
    pub key: String,
    /// This category's share of what the window has CONSUMED, 0..=100.
    ///
    /// **A share, not a used-percent.** Across rows it sums to about 100 whatever
    /// the window's `used_percent`: a window 85% used whose consumption was all
    /// one category reads 100 on that row, not 85. The part of `used_percent` a
    /// category accounts for is `used_percent * share_percent / 100`.
    ///
    /// Omitted, never zero, when the upstream's row carries no figure.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub share_percent: Option<f64>,
}

/// A stated replenishment mechanic for a window.
///
/// Present only where an upstream describes how the quota returns. It exists
/// because the alternative — projecting a replenishment onto `resets_at` — makes
/// a continuously refilling pool indistinguishable from a hard cutoff, and the
/// projection is unrecoverable once published.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Regeneration {
    /// Which mechanic the upstream describes: `cliff`, `drip`, `step` or
    /// `unstated`.
    ///
    /// **PACING DEPENDS ON THIS AND THE ANSWERS DIFFER SHARPLY.** A rate
    /// alone cannot separate them: "1,000,000 units per 720h" describes both a
    /// lump arriving on one instant and a steady accrual every hour, and the two
    /// give opposite answers about headroom on day 14.
    ///
    /// - `cliff` — the whole amount lands at `resets_at`, and **accrual before
    ///   that instant is exactly zero**. A consumer treating this as gradual
    ///   expects headroom to grow before that instant, when none is added until
    ///   it lands.
    /// - `drip` — the quota accrues continuously at `rate`, so headroom grows
    ///   between reads and an exhausted pool becomes usable again without any
    ///   reset event.
    /// - `step` — quota comes back in discrete partial steps at stated instants,
    ///   and accrual between them is zero. Unlike `cliff`, a step is not a
    ///   window reset: its instant goes in `next_step`, and `resets_at` is set
    ///   only when the upstream separately reports a reset. `next_step` may be
    ///   absent, meaning the next step is not stated, not that none is coming;
    ///   and one stated step says nothing about the interval to later ones.
    /// - `unstated` — the upstream states that quota replenishes but nothing
    ///   establishes which mechanic. **No pacing claim exists: display the rate,
    ///   never derive headroom from it.** Same contract as `PoolFunding::Unknown`
    ///   and `PoolBasis::Unstated`, for the same reason — an honest arm keeps a
    ///   producer from guessing to satisfy the type.
    ///
    /// A plain `String` rather than an enum, and REQUIRED rather than optional.
    /// String because this is an observability wire: a variant added later must
    /// not make an old consumer drop the record that reports a state it has never
    /// seen. Required because an optional discriminator invites exactly the
    /// inference this field exists to prevent — with no value present, a consumer
    /// picks one, and the picker has less evidence than the producer.
    ///
    /// Treat an unrecognised value as `unstated`: render it, pace on nothing.
    /// A consumer from before `step` existed does exactly that with `step`; it
    /// never reads a step as a `cliff` or `drip`, or its instant as a reset.
    pub mechanic: String,
    /// The stated replenishment rate, when the upstream gives one.
    ///
    /// Absent means no amount per period is stated — a real and common shape
    /// ("credits refresh monthly" with no amount). Absence here says nothing
    /// about `mechanic`, which stays authoritative, and a `step` mechanic may
    /// still state one step's size in `next_step`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rate: Option<RegenerationRate>,
    /// The next regeneration step, when the upstream states one. A producer sets
    /// it only with `mechanic: "step"`; a consumer that does not recognise the
    /// mechanic derives no headroom from it. Absent means no step is stated.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub next_step: Option<RegenerationStep>,
}

/// One stated regeneration step: when it lands and, if stated, how much of the
/// window it returns. This crate stores what the upstream stated and checks
/// neither field.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RegenerationStep {
    /// When the step lands. Producers send RFC 3339; this crate keeps the string
    /// as received and does not check its format or that it is in the future.
    /// A consumer that cannot parse it, or finds it already past, forecasts
    /// nothing from this step.
    pub at: String,
    /// How much the step returns, in percentage points of the window's total
    /// (the 0-100 scale of `used_percent`), not of what remains. Producers send
    /// a finite value above 0 and at most 100; this crate does not check it.
    /// Absent when the upstream states the time without the size; a consumer
    /// must then not assume any amount.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub percent: Option<f64>,
}

/// How much quota returns, and over what period.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RegenerationRate {
    /// Amount replenished per period, in the SAME units as `used_count` and
    /// `total_count` on the window. Not integral by contract: unlike a count, a
    /// rate is legitimately fractional (a monthly grant read per hour).
    pub amount: f64,
    /// Length of the replenishment period in minutes.
    ///
    /// Distinct from the window's own `window_minutes`, which they need not
    /// match: an observed payload states a 720h refill period on a balance whose
    /// percentage is measured against a larger total that includes a purchased
    /// pool that never refills.
    pub per_minutes: i64,
}

/// A per-model window bundled under one account (e.g. Antigravity's Geminis).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtraWindow {
    /// Human-facing label. Absent when the producer has no display text for this
    /// window; render `id` instead rather than dropping the entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Stable identifier to match on. Absent when the producer cannot name the
    /// window stably. **Not unique across providers** — one provider's ids are
    /// model names, another's its own scope labels — so key on
    /// `(provider, id)`, never on `id` alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The figures for this window. Absent means the provider **named a limit it
    /// could not read a figure for**, which is not the same as no limit: the
    /// entry is still evidence the limit exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<RateWindow>,
}

/// The window topology for one account: up to three account-wide pools plus an
/// optional list of per-model pools.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// The provider's **shortest** window, not its most constrained one. Absent
    /// when the provider reported no window of that cadence.
    ///
    /// The three slots are positions, not a ranking, and **they can have holes**:
    /// each is filled from its own optional upstream field, so `secondary` may be
    /// absent while `tertiary` is present. Walk all three plus
    /// `extra_rate_windows` rather than stopping at the first gap, and take the
    /// maximum when asking how much headroom an account has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<RateWindow>,
    /// The next cadence up, typically weekly. Absent means not reported — never
    /// that the window exists at zero. See [`Usage::primary`] on slot holes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<RateWindow>,
    /// A third account-wide window where a provider has one. Absent means not
    /// reported. See [`Usage::primary`] on slot holes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tertiary: Option<RateWindow>,
    /// Windows whose meaning has no slot — per-model pools, scoped weeklies.
    /// Absent means the provider published none.
    ///
    /// These are **real limits**, not extras in the dispensable sense: a consumer
    /// ignoring this list silently ignores whichever limits did not fit three
    /// slots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_rate_windows: Option<Vec<ExtraWindow>>,
    /// Pools the account has but the provider doesn't measure: it states that
    /// the pool exists, and how it is charged, but gives no usage figure.
    ///
    /// **Neither 0% nor 100% used.** A pool listed here has no window because
    /// the provider sends none, not because it is idle or exhausted. An entry
    /// with only unmetered pools is still a reading: it carries no error.
    /// Absent means the provider named no such pool.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub unmetered_pools: Option<Vec<UnmeteredPool>>,
}

/// A pool the provider doesn't measure. See [`Usage::unmetered_pools`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnmeteredPool {
    /// Stable identifier, unique within the entry.
    pub id: String,
    /// Display name, when the provider gives one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub title: Option<String>,
    /// How use of the pool is charged. Open vocabulary, see [`charge`]; a
    /// consumer must handle a value it doesn't know, and the cautious reading
    /// of an unknown value is that use costs money.
    pub charge: String,
    /// Which of the account's models draw on the pool, as on
    /// [`RateWindow::model_scope`]. Absent means the producer didn't say.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub model_scope: Option<String>,
}

/// The values [`UnmeteredPool::charge`] carries today.
pub mod charge {
    /// Use is covered by the account's plan; the provider doesn't report how
    /// much of the allowance is used.
    pub const INCLUDED: &str = "included";
    /// Every use is billed beyond the plan.
    pub const PAY_AS_YOU_GO: &str = "pay_as_you_go";
}

/// An amount of money or credit, in integer minor units.
///
/// Not a float, and the reason is not stylistic. A balance is compared against
/// zero on every routing decision that reads it, and binary floating point
/// cannot hold ordinary decimal amounts exactly — the nearest `f64` to `0.1` is
/// not `0.1`, so sums drift and a comparison near zero can fall either way. The
/// providers agree: DeepSeek and MiniMax both send decimal strings, and
/// Anthropic sends integer minor units with an exponent.
///
/// Parse a provider's own representation once, where its precision is still
/// known, rather than passing a float along and re-rendering it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Amount {
    /// The amount in minor units: `1050` with `exponent: 2` is 10.50.
    pub minor: i64,
    /// Decimal places in `minor`. `2` for currencies with cents; `0` for whole
    /// credits or points.
    pub exponent: u8,
    /// What the amount is denominated in: a currency code like `"USD"`, or a
    /// provider's own label for its credits.
    ///
    /// A free string rather than a currency enum, because not every pool is
    /// money — some are points that convert to no currency, and an enum would
    /// force those into a currency slot or drop them.
    pub unit: String,
}

/// Where a pool's balance came from, which decides what a consumer may promise.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoolFunding {
    /// Given by the provider: a promotion, a trial grant, a voucher. Spendable
    /// without a bill.
    Granted,
    /// Bought. Spending it costs money.
    Purchased,
    /// Included in a subscription the account already pays for.
    Subscription,
    /// The provider separates this pool but does not say what funds it, **or**
    /// the producer named a funding kind this consumer does not recognise.
    ///
    /// A correct answer rather than a failure one: some providers name their
    /// pools without defining them, and guessing the funding is how a consumer
    /// ends up spending money it meant to protect.
    ///
    /// It is also the deserialization fallback, and the two meanings genuinely
    /// agree — a funding kind added after this consumer was built is, to this
    /// consumer, of unknown funding. Without the fallback an unrecognised value
    /// fails the whole `ProviderUsage` entry rather than this one field, so a
    /// new pool kind would take an account's *usage* down with it and read as
    /// the provider being unavailable.
    #[serde(other)]
    Unknown,
}

/// How a pool's `remaining` was obtained.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoolBasis {
    /// The provider states this pool's remaining balance directly.
    Reported,
    /// Computed from a total and a consumption figure that covers several pools
    /// at once, so the split between them is not known.
    ///
    /// The distinction is load-bearing for any "spend only granted credits"
    /// policy: against a `Reported` pool it is exact, and against a `Derived`
    /// one it can only be a ceiling.
    Derived,
    /// No basis was stated, or one was stated that this consumer does not
    /// recognise. **Treat `remaining` as a ceiling, never as exact.**
    ///
    /// This is deliberately its own variant rather than folding an unrecognised
    /// value into [`Self::Derived`]. Both are read conservatively, so the
    /// spending behaviour is the same either way — but `Derived` is a statement
    /// about how a number was obtained, and answering "I do not know" with it
    /// would have the producer assert a fact it does not hold. That is the
    /// failure this type exists to prevent, one level up.
    ///
    /// Reading it conservatively is safe in the direction that matters: an
    /// exact remainder treated as a ceiling under-spends, while a ceiling
    /// treated as exact spends money that may not be there.
    #[serde(other)]
    Unstated,
}

/// A prepaid balance or credit pool on an account.
///
/// Plural by necessity: one figure cannot express "9.50 granted and 40
/// purchased", which is exactly the distinction a consumer needs to spend the
/// first without spending the second.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pool {
    /// The provider's own name for this pool, never one invented here.
    ///
    /// Providers separate pools without always defining them — a wallet may list
    /// voucher, cash and credit balances and document none of them. Passing the
    /// provider's name through lets a consumer decide; renaming one `granted`
    /// would be inventing the label a spend policy keys on.
    pub id: String,
    /// Human-readable name for display.
    pub label: String,
    /// What funds this pool.
    pub funding: PoolFunding,
    /// What is left, when it can be established.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub remaining: Option<Amount>,
    /// The pool's size, when the provider reports one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub total: Option<Amount>,
    /// How `remaining` was obtained. Read it before acting on `remaining`.
    pub basis: PoolBasis,
    /// Whether the provider says this pool may currently be drawn on.
    ///
    /// Read from the provider, never inferred from `remaining > 0`: a pool can
    /// be non-empty and closed, which several providers publish directly through
    /// their own enable flags. Absent means the provider does not say.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub spendable: Option<bool>,
    /// When the pool's period renews, as RFC 3339, if the provider states one.
    ///
    /// **Absent means not stated, never "does not renew".** Some providers state
    /// a period for a money pool (a monthly workspace credit limit with its own
    /// reset time); others state none for a pool that may well be monthly (paid
    /// overage named `monthly_limit` with no date anywhere in the payload). A
    /// consumer that reads absence as "this balance is all there will ever be"
    /// under-spends at best, and at worst treats a pool that refills on the 1st
    /// as permanently exhausted.
    ///
    /// A producer sets it only from a value the provider sent. A period guessed
    /// from a field name is the fabricated-precision failure this crate refuses
    /// everywhere else.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub resets_at: Option<String>,
    /// When unused credit in this pool stops being spendable, as RFC 3339, if
    /// the provider states one.
    ///
    /// **Expiry is not a reset.** At `resets_at` a pool refills; at `expires_at`
    /// whatever is left is lost and nothing comes back in its place. A grant
    /// that lapses at the end of a billing cycle may be followed by a new grant,
    /// but that is a separate pool, not this one refilling. Kept apart from
    /// `resets_at` so a consumer never schedules spending around a refill that
    /// will not happen, and can spend expiring credit first.
    ///
    /// **Absent means not stated, never "does not expire".** A producer sets it
    /// only from a value the provider sent.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expires_at: Option<String>,
    /// Whether the provider says this pool has no limit, if it says so.
    ///
    /// **`true` is a stated fact, not an inference from a missing `total`.** An
    /// absent `total` means only that no ceiling was stated, and a pool whose
    /// balance is unstated may still be finite. Some providers state it outright
    /// (OpenAI's Codex `credits.unlimited` for a workspace on an unlimited plan),
    /// and a router that reads such a pool as merely "has some credits" will
    /// ration a workspace it never needed to.
    ///
    /// `false` is also a statement: the provider says the pool is finite.
    /// **Absent means not stated.** A producer sets it only from a value the
    /// provider sent.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub unlimited: Option<bool>,
}

/// Account labels and subscription information supplied by a provider or vault.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    /// Account email. Absent when the upstream does not identify the account that
    /// way — not a signal about the account itself.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub email: Option<String>,
    /// Organisation label. Absent when the upstream reports none; absent does not
    /// mean a personal account.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub org_name: Option<String>,
    /// The upstream's **own** plan label, not a normalised vocabulary, so it is
    /// not comparable across providers. Display and grouping only. Absent when
    /// the upstream states no plan.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub plan_type: Option<String>,
    /// When the subscription next charges and renews. Stated only for an active
    /// or trialing subscription with no scheduled end; when the upstream states
    /// an end, this is absent and [`Self::subscription_ends_at`] carries it.
    ///
    /// An RFC 3339 date-time, or a full date (`YYYY-MM-DD`) when the upstream
    /// gives only a date. Accept both. A full date means that day, not midnight
    /// UTC, so a producer must not turn one into a timestamp. Absent means the
    /// upstream did not state it, not that the plan never renews.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub subscription_renews_at: Option<String>,
    /// When the subscription is scheduled to end, for example after it was
    /// cancelled. Same format as [`Self::subscription_renews_at`]. Absent means
    /// the upstream stated no end.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub subscription_ends_at: Option<String>,
}

impl AccountInfo {
    pub fn is_empty(&self) -> bool {
        self.email.is_none()
            && self.org_name.is_none()
            && self.plan_type.is_none()
            && self.subscription_renews_at.is_none()
            && self.subscription_ends_at.is_none()
    }
}

/// One saved reset credit and its expiry time.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreditExpiry {
    pub expires_at: String,
}

/// Saved reset credits an upstream reports for an account.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SavedResets {
    #[serde(default)]
    pub available_count: u32,
    /// When the next credit lapses. Absent means **no credit states an expiry**,
    /// which is not the same as none expiring soon.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub soonest_expires_at: Option<String>,
    #[serde(default)]
    pub credits: Vec<CreditExpiry>,
    /// The same credits grouped by what a reset restores, for an upstream that
    /// offers more than one kind. Empty, and omitted, when the upstream states
    /// no kind: that means the kinds are unknown, not that there is one kind.
    /// When present, the groups' counts add up to `available_count`.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub kinds: Vec<SavedResetKind>,
}

/// The saved resets of one kind.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedResetKind {
    /// What a reset of this kind restores. One of the [`saved_reset_kind`]
    /// values; the list is open, so a consumer must render an unknown value.
    pub kind: String,
    pub available_count: u32,
    /// When this kind's next credit lapses. Absent means none of them states
    /// an expiry.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub soonest_expires_at: Option<String>,
}

/// What a saved reset restores, named by the windows it clears.
///
/// The list is open. A consumer must handle a value it does not know, and a
/// new kind is a new constant here, never a reuse of an existing one.
pub mod saved_reset_kind {
    /// Restores the five-hour (session) window only.
    pub const SESSION: &str = "session";
    /// Restores the weekly window only.
    pub const WEEKLY: &str = "weekly";
    /// Restores both the five-hour and the weekly window.
    pub const FULL: &str = "full";
    /// Restores one model's own weekly limit, and gives back that model's share
    /// of the general weekly window.
    pub const MODEL_WEEKLY: &str = "model_weekly";
}

fn account_info_is_empty(value: &Option<AccountInfo>) -> bool {
    value.as_ref().map(AccountInfo::is_empty).unwrap_or(true)
}

/// One provider/account's usage entry. The `/usage` response is an array of
/// these. A fetch failure becomes an entry carrying `error` (silent-degrade),
/// never a failure of the whole array.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsage {
    /// CodexBar provider name (e.g. "codex"), which consumers map to their own id.
    pub provider: String,
    /// Canonical API provider identifier — the models.dev slug for the same
    /// provider (e.g. "openai" when `provider == "codex"`, "anthropic" for
    /// "claude", "google" for "gemini", "xai" for "grok"). Present when the
    /// producer knows the canonical name; absent for providers with no models.dev
    /// counterpart, where consumers fall back to `provider`. Lets every consumer
    /// key on one canonical name instead of each maintaining its own
    /// CodexBar-name → canonical map.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub api_provider: Option<String>,
    /// The account this entry describes, as the credential store identifies it.
    ///
    /// Absent means the producer **could not resolve an identity for this
    /// credential**, not that the provider has one account. Some credentials
    /// carry no account identity at all (a bare API key), and an entry is also
    /// emitted unlabelled while an identity is still being confirmed — so an
    /// unlabelled entry is not evidence that a labelled one does not exist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The person within [`Self::account`] this entry describes, as the
    /// credential store identifies them, for providers where one account (a
    /// shared workspace) holds several people, each with their own allowance.
    ///
    /// Two entries with the same `provider` and `account` but different
    /// `person_id` are two different allowances: never merge them, and key
    /// per-account state on `(account, person_id)`. Absent means the producer
    /// does not know the person (the provider has no such split, or the
    /// credential store hasn't resolved it yet), not that the account has one
    /// person; it never means "the same person as another entry".
    ///
    /// Like `account`, it is an identity: a renderer that hides identifying
    /// details should hide it too.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub person_id: Option<String>,
    /// The credential-store record this reading was fetched with, when the
    /// producer read it from one (for example `apikey:<provider>` or
    /// `oauth:<provider>:<label>`).
    ///
    /// **Not an account identity.** It names a stored credential, not the
    /// upstream account behind it, so never join it to [`Self::account`] or to
    /// a credential store's account id. It exists for entries that have no
    /// `account` (a bare API key carries no identity): a consumer that keeps
    /// per-lane history can key such an entry by `(provider, credential_ref)`,
    /// so a second key for the same provider shows up as a second lane instead
    /// of silently merging two accounts' readings under one provider.
    ///
    /// The value is a label chosen when the credential was stored, so it can
    /// read like a nickname. A renderer that hides identifying details should
    /// hide it too.
    ///
    /// Absent when the reading came from anywhere else (a local file, an
    /// environment variable, a browser session) or from a producer that
    /// predates this field.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub credential_ref: Option<String>,
    /// The word that the person chose when they stored this credential, for
    /// telling two of one provider apart ("DeepSeek" and "DeepSeek · server").
    ///
    /// For display only: never key on it, and never join two entries because
    /// their labels are equal. It can hold a name or an address, so a renderer
    /// that hides [`Self::credential_ref`] hides it too. Absent when the person
    /// chose none.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub label: Option<String>,
    /// The credential store's id for this stored credential, the same on every
    /// computer of the person that holds the same one.
    ///
    /// Two entries from different computers with an equal `same_key` are one
    /// key, so show them as one line. **Anything else stays two lines:** absent
    /// or different ids don't say whether the keys, or the accounts behind them,
    /// are the same, and neither does an equal `credential_ref` or `label`.
    ///
    /// Opaque, and not for history: it changes when the key is replaced on
    /// another computer, and can differ for a moment while the computers
    /// exchange their lists. Key history on `credential_ref` instead.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub same_key: Option<String>,
    /// Which retrieval path produced this (e.g. "oauth") — observability only.
    ///
    /// **Per lane, not per account, and it moves.** One account can be reached
    /// through more than one credential path, and which one answers is decided
    /// per fetch by whichever is healthy. So the same account can report one
    /// value on a poll and another on the next with nothing having changed about
    /// the account, the credential, or anything the consumer did. Do not key on
    /// it, branch on it, or treat a change in it as an event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Display labels for the account. Absent when the upstream supplies none of
    /// them; carries no operational meaning.
    #[serde(skip_serializing_if = "account_info_is_empty", default)]
    pub account_info: Option<AccountInfo>,
    /// When this entry's figures were last **successfully** fetched — producer
    /// time, per entry, never a common instant across the array.
    ///
    /// Absent means this credential has never had a successful fetch. It keeps
    /// its old value while a failure is being retried, so it ages honestly rather
    /// than pausing; never restamp it with your own poll time.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fetched_at: Option<String>,
    /// Banked quota-reset credits held by this account.
    ///
    /// Absent means there is no credit inventory to report — which includes the
    /// inventory lookup having **failed** on this fetch, since it is separate
    /// from the usage fetch and may fail without degrading the entry. Absent is
    /// therefore not "zero credits held".
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub saved_resets: Option<SavedResets>,
    /// The windows. Absent on a degraded entry, and on an entry whose credential
    /// works but whose account reports no quota at all — read `error` and
    /// `error_class` to tell those apart, rather than inferring from this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Prepaid balances and credit pools on this account, when the provider
    /// reports any.
    ///
    /// Deliberately apart from [`Self::usage`], because a pool and a rate window
    /// are different facts that fail in opposite directions: over-consuming a
    /// window gets you throttled and recovers by waiting, while over-consuming a
    /// balance gets you billed and recovers by paying. Nothing in a routing loop
    /// can undo the second, so a balance is never expressed as a window, never
    /// carries a reset, and never appears as a percentage — a consumer that
    /// found one where it expects headroom would pace into a bill.
    ///
    /// Absent means the producer has nothing to say, which is not the same as an
    /// account having no credit. Empty means it looked and the provider reports
    /// no pools.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub spend: Option<Vec<Pool>>,
    /// Present only on a degraded entry. The consumer skips any entry with a
    /// truthy `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A stable, machine-readable name for *why* a degraded entry failed,
    /// published beside the human-readable `error`.
    ///
    /// `error` is prose with no stability promise, so consumers are told not to
    /// branch on it — which leaves them no way to separate failures that mean
    /// something from failures that are a permanent, correct state. A host that
    /// never configured a provider and a host whose credential broke this
    /// morning both produce a degraded entry, and only the second is worth
    /// anyone's attention.
    ///
    /// Classes currently produced:
    ///
    /// | Value | Meaning |
    /// |---|---|
    /// | `credential_absent` | No credential was found. Permanent and correct on a host that never configured this provider; nothing to fix. |
    /// | `credential_unusable` | A credential was found but cannot be used as it stands (empty, incomplete, or refused by the credential store). Someone configured this and it needs fixing. |
    /// | `credential_rejected` | The upstream rejected the credential (401/403). Usually means logging in again. |
    /// | `no_quota_reported` | The credential works and the account genuinely has no quota to report. Not a failure. |
    /// | `upstream_failed` | The upstream could not be reached or returned an error status. Usually transient. |
    /// | `decode_failed` | The response arrived but was not the expected shape. |
    ///
    /// **This list will grow.** A consumer must render an unrecognised class as
    /// a degraded entry with an unknown reason — never drop the entry, and
    /// never fold it into an existing bucket. It is a `String` rather than an
    /// enum for exactly that reason: on an observability surface, meeting an
    /// unknown value must not turn into a parse failure that makes a provider
    /// disappear at the moment its state changed.
    ///
    /// Absent on healthy entries, and absent from any producer that predates
    /// this field.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error_class: Option<String>,
    /// Present when this entry is a last-known-good reading served through an
    /// ongoing failure, absent when it is a fresh success.
    ///
    /// Without it a preserved reading is byte-identical to a fresh one apart
    /// from `fetched_at`, so a consumer cannot separate "this figure is old
    /// because the producer has been unable to reach the provider" from "this
    /// figure is old because nothing polled recently". Those have opposite
    /// remedies — the first is a reason to stop acting on the number, the
    /// second is not — and a consumer with only a timestamp has to guess with a
    /// wall-clock threshold, which denies fresh-enough data to catch stale data.
    ///
    /// A producer serving preserved readings is behaving correctly: a brief
    /// upstream failure should not blank a window. This field discloses that it
    /// is happening rather than reporting a fault.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stale: Option<Stale>,
    /// What went wrong, as facts that an app can say in the person's language:
    /// on an entry without figures, and on one whose figures are old
    /// ([`Self::stale`]). Absent on a healthy entry and from a producer that
    /// predates this field.
    ///
    /// The codes and their values are the producer's published list
    /// (`cortexkit.causes/v1`). [`Self::error_class`] stays what programs decide
    /// by, and [`Self::error`] stays the text for whoever repairs something.
    ///
    /// Reading is lenient, so that an entry never disappears because of it: a
    /// cause without a valid code or group is passed over, and a member that
    /// holds none is absent.
    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        deserialize_with = "lenient_causes"
    )]
    pub causes: Option<Causes>,
}

fn lenient_causes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Causes>, D::Error> {
    let causes = serde_json::Value::deserialize(deserializer)?;
    Ok(Causes::from_object(
        &serde_json::json!({ "causes": causes }),
    ))
}

/// Why an entry is being served through a failure, and since when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stale {
    /// When the producer first failed to refresh this entry, RFC3339.
    ///
    /// Distinct from `fetched_at`, which is when the served reading was
    /// obtained. The gap between them is how long the producer has been unable
    /// to look, which is the quantity a staleness policy actually wants: a
    /// reading can be minutes old with the producer perfectly healthy, or
    /// seconds old with the producer failing since just after it was taken.
    pub since: String,
    /// The failure class, using the same vocabulary as `error_class` on a
    /// degraded entry.
    ///
    /// Carried so a consumer can tell a flapping upstream from a credential
    /// that has started refusing, without branching on prose. Optional because
    /// a producer may preserve a reading for a reason it cannot classify.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub class: Option<String>,
}

impl ProviderUsage {
    /// A healthy entry with resolved windows.
    pub fn healthy(provider: &str, account: Option<String>, source: &str, usage: Usage) -> Self {
        Self {
            provider: provider.to_string(),
            api_provider: None,
            account,
            person_id: None,
            credential_ref: None,
            label: None,
            same_key: None,
            source: Some(source.to_string()),
            account_info: None,
            fetched_at: None,
            saved_resets: None,
            usage: Some(usage),
            spend: None,
            error: None,
            error_class: None,
            stale: None,
            causes: None,
        }
    }

    /// A degraded entry: the provider is named so the consumer can correlate,
    /// but it carries only an error string and no windows.
    pub fn degraded(provider: &str, error: impl std::fmt::Display) -> Self {
        Self {
            provider: provider.to_string(),
            api_provider: None,
            account: None,
            person_id: None,
            credential_ref: None,
            label: None,
            same_key: None,
            source: None,
            account_info: None,
            fetched_at: None,
            saved_resets: None,
            usage: None,
            spend: None,
            error: Some(error.to_string()),
            error_class: None,
            stale: None,
            causes: None,
        }
    }

    /// A degraded entry that also names *why* it failed.
    ///
    /// Prefer this over [`Self::degraded`] wherever the producer knows the
    /// class: without it a consumer can only tell an unconfigured provider from
    /// a broken one by reading prose it has been told not to parse. See
    /// [`ProviderUsage::error_class`] for the classes and for the rule that an
    /// unrecognised one must still render.
    pub fn degraded_with_class(
        provider: &str,
        error: impl std::fmt::Display,
        error_class: impl Into<String>,
    ) -> Self {
        Self {
            error_class: Some(error_class.into()),
            ..Self::degraded(provider, error)
        }
    }
}

/// Shared account-identity type (commons#13, operator-ratified 2026-08-29).
///
/// `provider` was two namespaces wearing one name across the fleet: usage
/// sources, credential configs, sweep-unit names, and catalog slugs all emit
/// plausible provider strings, so a wrong join never fails loudly. This type
/// makes the namespace explicit so no consumer ever writes the alias map that
/// a silent join failure invites.
///
/// Absence is ordinary here, not exceptional: at ratification time 34 of 40
/// live wire entries carried no verified identity. Consumers must treat a
/// missing `account_ref` as the expected shape, never as an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountIdentity {
    /// Source-scoped provider name, spelled in the emitting module's own
    /// namespace (a usage source's "claude", a registry's invented plan
    /// name). MANDATORY. The same string under two sources need not mean the
    /// same thing; this field never claims cross-source meaning.
    pub provider: String,

    /// The models.dev slug for this provider, when a join to the model
    /// catalog EXISTS. Named for its source deliberately: a second catalog
    /// source would get its own field rather than silently changing this
    /// one's meaning.
    ///
    /// `None` means NO JOIN EXISTS — never fall back to [`Self::provider`].
    /// models.dev publishes no alias metadata of any kind (measured:
    /// no `alias`, `renamed_from`, `supersedes`, or `deprecated_by`), so
    /// there is nothing for a fallback to fall back to; "use the other name"
    /// fabricates a join, and a fabricated join produces plausible rows
    /// forever instead of erroring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_dev_provider_slug: Option<String>,

    /// Verified account identity, when the provider disclosed one.
    ///
    /// PROPAGATION RULE: provenance travels with the value and is NEVER
    /// re-derived downstream. The moment a consumer writes
    /// `if provider == "anthropic" { assume frozen }` they have re-implemented
    /// the producer's discriminant from the outside, keyed on a provider
    /// string — the exact namespace hazard this type exists to prevent,
    /// recreated one level down. The producer that holds the value at its
    /// source knows which branch produced it; nobody else does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_ref: Option<AccountRef>,
}

/// An account identity value bundled with how it was obtained.
///
/// Bundled rather than parallel fields, so the bug-causing states — a value
/// with no provenance, or a provenance with no value — are unrepresentable.
/// Absent identity carries no provenance because there is nothing to qualify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRef {
    /// The identity value as the provider disclosed it (an email, an account
    /// id, an org slug — whatever the source speaks).
    pub value: String,
    /// Which staleness story produced [`Self::value`]. See
    /// [`AccountRefProvenance`] for why the two must never be conflated.
    pub provenance: AccountRefProvenance,
}

/// The two ways an account identity reaches the wire, with opposite staleness
/// properties.
///
/// The discriminant says a value *could* be wrong, not that it *is*: the
/// frozen branch goes stale only if a record is re-pointed without a
/// re-login. A consumer holding a [`Self::StoredLogin`] value knows it needs
/// watching; a [`Self::LiveClaim`] value re-corrects on every read.
///
/// This enum is CLOSED on purpose — identity-bearing, not diagnostic. An
/// unknown provenance must refuse to decode rather than default: a wrong
/// guess here poisons joins silently, which is worse than a loud decode
/// error on a version skew.
///
/// WHAT CLOSURE COSTS: because decoders refuse unknown spellings, adding a
/// variant is a WIRE-BREAKING change for every consumer on an older crate
/// version — a coordinated version boundary across all adopters, never an
/// additive edit. That cost is deliberate. It is also a boundary nobody
/// should be crossing:
///
/// This enum discriminates STALENESS AMONG CUSTODIAN-VOUCHED VALUES. A
/// consumer-derived identity — parsed from a logged-in page, say — is not a
/// third staleness case: it changes WHO VOUCHES, and belongs in its own
/// field rather than as a variant here. [`AccountIdentity::account_ref`]
/// means "the custodian observed this"; a value the custodian did not vouch
/// for does not belong in it at any spelling, because then a provenance tag
/// does load-bearing work AGAINST its own field's semantics — the shape
/// that fails quietly. A separate field is additive and breaks no decoder;
/// a variant here is the coordinated wire boundary AND an unattested value
/// in an attested field — the expensive mistake and the semantic one at
/// once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountRefProvenance {
    /// Parsed from the served token at read time — re-derived on every get,
    /// self-correcting.
    LiveClaim,
    /// Stored at login time and returned unchanged — frozen, can go stale
    /// silently if the account is re-pointed without a re-login.
    StoredLogin,
}

#[cfg(test)]
mod tests {
    /// `AccountInfo` IS AN IDENTITY STRUCT, SO AN ADDITIVE FIELD HERE IS A
    /// DECISION RATHER THAN A DETAIL. This pins its serialised key set closed
    /// in both directions so adding one reddens here, at the moment it is
    /// written, rather than at whatever a consumer notices later.
    ///
    /// Why an identity struct earns a pin that an ordinary payload does not:
    /// downstream, `ck quota --redact` renders these fields for screenshots and
    /// removes the identifying ones BY NAME -- so a new identifying field
    /// defaults to visible, the redaction filter keeps passing, its tests keep
    /// going green, and a published screenshot carries a name nobody can
    /// unpublish. Measured live 2026-09-18: Anthropic's `/api/oauth/profile`
    /// carries `account.full_name`, `account.display_name` and
    /// `organization.name` beside the subscription tier a consumer wanted, so
    /// the pressure to widen this struct is real and already arrived once.
    ///
    /// THE THREE-LINK CHAIN, so nobody mistakes one link for the whole:
    /// 1 the capturing consumer decodes only the fields it means to keep,
    /// 2 THIS PIN (the shared struct's key set, closed at the producer),
    /// 3 the rendering consumer's redaction filter, downstream.
    ///
    /// Link 2 alone does not stop a field being added; it stops one being added
    /// WITHOUT SOMEONE SAYING SO. If you are here because this test is red and
    /// the field is genuinely wanted, add it, update this test, and tell the
    /// `ck quota --redact` owner -- that last step is the whole reason the test
    /// exists.
    #[test]
    fn the_account_info_key_set_is_closed_in_both_directions() {
        let populated = AccountInfo {
            email: Some("operator@example.com".to_string()),
            org_name: Some("Example Org".to_string()),
            plan_type: Some("max".to_string()),
            subscription_renews_at: Some("2026-11-03".to_string()),
            subscription_ends_at: Some("2026-12-01T00:00:00Z".to_string()),
        };
        let value = serde_json::to_value(&populated).expect("serialise");
        let object = value.as_object().expect("object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "email",
                "orgName",
                "planType",
                "subscriptionEndsAt",
                "subscriptionRenewsAt"
            ],
            "AccountInfo's serialised key set changed. If a field was ADDED: is it \
             personally identifying? If so it reaches `ck quota --redact`, whose filter \
             removes fields by name and will pass it straight through into a screenshot. \
             Update this test and notify that owner."
        );

        // The other direction: every empty account must serialise to nothing at
        // all, so a consumer cannot read an absent identity as an empty one.
        let empty = serde_json::to_value(AccountInfo::default()).expect("serialise");
        assert_eq!(
            empty.as_object().expect("object").len(),
            0,
            "an empty AccountInfo must emit no keys; a present-but-null field reads to a \
             consumer as a resolved-and-blank identity rather than an unresolved one"
        );
    }

    /// The subscription dates round-trip under their camelCase names, a
    /// date-only value survives byte for byte, and a payload written before
    /// the fields existed still decodes with both absent.
    #[test]
    fn subscription_dates_round_trip_and_older_payloads_still_decode() {
        let info = AccountInfo {
            subscription_renews_at: Some("2026-11-03".to_string()),
            subscription_ends_at: Some("2026-12-01T09:30:00Z".to_string()),
            ..AccountInfo::default()
        };
        let value = serde_json::to_value(&info).expect("serialise");
        assert_eq!(value["subscriptionRenewsAt"], "2026-11-03");
        assert_eq!(value["subscriptionEndsAt"], "2026-12-01T09:30:00Z");
        let back: AccountInfo = serde_json::from_value(value).expect("decode");
        assert_eq!(back, info);

        let older: AccountInfo =
            serde_json::from_str(r#"{"email":"a@example.com","planType":"max"}"#)
                .expect("a payload without the new fields decodes");
        assert_eq!(older.subscription_renews_at, None);
        assert_eq!(older.subscription_ends_at, None);

        let one = AccountInfo {
            subscription_renews_at: Some("2026-11-03".to_string()),
            ..AccountInfo::default()
        };
        let object = serde_json::to_value(&one).expect("serialise");
        assert!(
            object.get("subscriptionEndsAt").is_none(),
            "an unstated end is omitted, not sent as null: {object}"
        );

        // Each date alone makes the account info non-empty, so it is published
        // rather than dropped as an empty label set.
        assert!(!one.is_empty(), "a renewal date alone is not empty");
        let ends_only = AccountInfo {
            subscription_ends_at: Some("2026-12-01".to_string()),
            ..AccountInfo::default()
        };
        assert!(!ends_only.is_empty(), "an end date alone is not empty");
    }

    /// Full AccountIdentity round-trips with every field present, and the
    /// wire spelling of both provenance branches is pinned.
    #[test]
    fn account_identity_full_round_trip_pins_provenance_spellings() {
        let full = AccountIdentity {
            provider: "claude".into(),
            models_dev_provider_slug: Some("anthropic".into()),
            account_ref: Some(AccountRef {
                value: "ufuk@example.com".into(),
                provenance: AccountRefProvenance::StoredLogin,
            }),
        };
        let wire = serde_json::to_string(&full).unwrap();
        assert!(
            wire.contains("\"stored_login\""),
            "frozen branch spelling: {wire}"
        );
        let back: AccountIdentity = serde_json::from_str(&wire).unwrap();
        assert_eq!(back, full);

        let live = serde_json::to_string(&AccountRefProvenance::LiveClaim).unwrap();
        assert_eq!(live, "\"live_claim\"");
    }

    /// A minimal identity (provider only) keeps absent fields ABSENT on the
    /// wire — not null — so pre-identity consumers see byte-identical output.
    #[test]
    fn a_minimal_identity_serializes_provider_only() {
        let min = AccountIdentity {
            provider: "kimi-for-coding".into(),
            models_dev_provider_slug: None,
            account_ref: None,
        };
        let wire = serde_json::to_string(&min).unwrap();
        assert_eq!(wire, r#"{"provider":"kimi-for-coding"}"#);
        let back: AccountIdentity = serde_json::from_str(&wire).unwrap();
        assert_eq!(back, min);
    }

    /// A null slug stays None through a round trip and never inherits the
    /// provider's value: the fallback is fabrication, and this asserts the
    /// bytes, not the intent.
    #[test]
    fn a_none_slug_never_becomes_the_provider_value() {
        let id = AccountIdentity {
            provider: "qwen-cloud".into(),
            models_dev_provider_slug: None,
            account_ref: None,
        };
        let wire = serde_json::to_string(&id).unwrap();
        assert!(
            !wire.contains("models_dev_provider_slug"),
            "absent, not null: {wire}"
        );
        let back: AccountIdentity = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.models_dev_provider_slug, None);
        assert_ne!(
            back.models_dev_provider_slug.as_deref(),
            Some(back.provider.as_str()),
            "a decode path that mirrors provider into the slug has fabricated a join"
        );
    }

    /// Unknown provenance REFUSES to decode. Identity-bearing enum: a
    /// wrong-guess default poisons joins silently, so version skew must fail
    /// loud here, unlike the diagnostic value enums.
    #[test]
    fn an_unknown_provenance_refuses_to_decode() {
        let err = serde_json::from_str::<AccountRef>(r#"{"value":"x","provenance":"vibes"}"#);
        assert!(err.is_err(), "unknown provenance must refuse, got {err:?}");
        // And a bare value with no provenance is unrepresentable:
        let err2 = serde_json::from_str::<AccountRef>(r#"{"value":"x"}"#);
        assert!(
            err2.is_err(),
            "value without provenance must refuse, got {err2:?}"
        );
    }

    /// A window with no stated mechanic serializes exactly as before.
    ///
    /// The additive guarantee: every existing producer omits the field, so a
    /// consumer on the previous version sees byte-identical output. Pinned as
    /// the exact bytes of the pre-regeneration shape.
    #[test]
    fn a_window_without_regeneration_is_unchanged_on_the_wire() {
        let window = RateWindow {
            used_percent: 42.0,
            raw_used_percent: None,
            resets_at: Some("2026-08-17T00:00:00Z".to_string()),
            window_minutes: Some(300),
            used_count: None,
            total_count: None,
            regeneration: None,
            window_kind: None,
            breakdown: None,
            model_scope: None,
        };
        let json = serde_json::to_string(&window).expect("serializes");
        assert_eq!(
            json, r#"{"usedPercent":42.0,"resetsAt":"2026-08-17T00:00:00Z","windowMinutes":300}"#,
            "an absent mechanic must leave the wire exactly as before"
        );
    }

    /// A payload from before this field decodes into the new shape.
    #[test]
    fn a_pre_regeneration_payload_still_decodes() {
        let json = r#"{"usedPercent":42.0,"resetsAt":"2026-08-17T00:00:00Z","windowMinutes":300}"#;
        let window: RateWindow = serde_json::from_str(json).expect("older payloads must decode");
        assert_eq!(window.regeneration, None);
    }

    /// The observed cliff shape round-trips, rate and all.
    ///
    /// SHAPE FROM A LIVE CAPTURE (insula#1, 2026-08-17): a credentialed JetBrains
    /// account stating `tariff: { amount: "1000000", duration: "PT720H" }` beside
    /// a known next-refill instant. First observed rate-bearing payload; the
    /// numbers here are its scrubbed values.
    #[test]
    fn a_stated_cliff_refill_round_trips() {
        let window = RateWindow {
            used_percent: 0.67,
            raw_used_percent: None,
            resets_at: Some("2026-08-15T06:00:00.000Z".to_string()),
            window_minutes: None,
            used_count: Some(8100.0),
            total_count: Some(1_207_000.0),
            regeneration: Some(Regeneration {
                mechanic: "cliff".to_string(),
                rate: Some(RegenerationRate {
                    amount: 1_000_000.0,
                    per_minutes: 43_200,
                }),
                next_step: None,
            }),
            window_kind: None,
            breakdown: None,
            model_scope: None,
        };
        let json = serde_json::to_string(&window).expect("serializes");
        let back: RateWindow = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, window);
        assert!(
            json.contains("\"perMinutes\":43200"),
            "camelCase on the wire: {json}"
        );
    }

    /// A stated step round-trips under camelCase keys, and a step with no
    /// stated size omits `percent` rather than sending zero.
    #[test]
    fn a_stated_step_round_trips() {
        let mut window: RateWindow =
            serde_json::from_str(r#"{"usedPercent":37.5}"#).expect("decodes");
        window.regeneration = Some(Regeneration {
            mechanic: "step".to_string(),
            rate: None,
            next_step: Some(RegenerationStep {
                at: "2026-11-01T18:00:00Z".to_string(),
                percent: Some(2.0),
            }),
        });
        let json = serde_json::to_string(&window).expect("serializes");
        assert!(
            json.contains(r#""nextStep":{"at":"2026-11-01T18:00:00Z","percent":2.0}"#),
            "camelCase on the wire: {json}"
        );
        let back: RateWindow = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, window);

        let unsized_step = RegenerationStep {
            at: "2026-11-01T18:00:00Z".to_string(),
            percent: None,
        };
        let json = serde_json::to_string(&unsized_step).expect("serializes");
        assert!(
            !json.contains("percent"),
            "an unstated size must be absent, not zero: {json}"
        );
        let old = r#"{"usedPercent":10.0,"regeneration":{"mechanic":"drip"}}"#;
        let window: RateWindow = serde_json::from_str(old).expect("older shape decodes");
        assert_eq!(window.regeneration.expect("present").next_step, None);
    }

    /// A mechanic with no rate is a valid statement.
    ///
    /// "Credits refresh monthly" with no amount is a real upstream shape, and it
    /// is precisely the case a rate-only field could not have expressed — which
    /// is why this is an object rather than a bare rate.
    #[test]
    fn a_mechanic_without_a_rate_is_valid() {
        let json = r#"{"usedPercent":10.0,"regeneration":{"mechanic":"drip"}}"#;
        let window: RateWindow = serde_json::from_str(json).expect("decodes");
        let regeneration = window.regeneration.expect("the mechanic is stated");
        assert_eq!(regeneration.mechanic, "drip");
        assert_eq!(
            regeneration.rate, None,
            "the mechanic stands without a rate"
        );
    }

    /// A mechanic this version has never seen decodes intact.
    ///
    /// THE REASON `mechanic` IS A STRING. On an observability wire a new variant
    /// must not delete the record that reports it: an enum here would fail the
    /// whole entry, so the state a consumer most needs to see is the one that
    /// would vanish. Consumers treat an unrecognised value as `unstated` --
    /// render it, pace on nothing.
    #[test]
    fn an_unrecognised_mechanic_decodes_rather_than_dropping_the_window() {
        let json = r#"{"usedPercent":10.0,"regeneration":{"mechanic":"stepped_thaw"}}"#;
        let window: RateWindow = serde_json::from_str(json).expect("a future variant must decode");
        assert_eq!(
            window.regeneration.expect("present").mechanic,
            "stepped_thaw"
        );
        assert_eq!(window.used_percent, 10.0, "the rest of the window survives");
    }

    /// An entry without the field serializes exactly as before.
    ///
    /// Every consumer decoding today's shape must keep working, so absence has
    /// to be byte-identical rather than merely tolerated.
    #[test]
    fn a_fresh_entry_carries_no_stale_key() {
        let entry = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        let json = serde_json::to_string(&entry).expect("entry serializes");

        assert!(
            !json.contains("stale"),
            "a fresh entry must not emit the key at all: {json}"
        );
    }

    /// A preserved reading states when the producer stopped being able to look.
    ///
    /// `since` is deliberately not `fetchedAt`: the reading was taken when it
    /// was taken, and the failure began afterwards. The gap between the two is
    /// how long the producer has been blind, which is the quantity a staleness
    /// policy wants -- an entry can be minutes old with the producer healthy,
    /// or seconds old with it failing since just after the read.
    #[test]
    fn a_preserved_reading_states_when_the_failure_began() {
        let mut entry = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        entry.fetched_at = Some("2026-08-13T10:00:00Z".to_string());
        entry.stale = Some(Stale {
            since: "2026-08-13T10:02:00Z".to_string(),
            class: Some("upstream_failed".to_string()),
        });

        let json = serde_json::to_string(&entry).expect("entry serializes");
        let back: ProviderUsage = serde_json::from_str(&json).expect("entry round-trips");
        let stale = back.stale.expect("the disclosure survives the round trip");

        assert_eq!(stale.since, "2026-08-13T10:02:00Z");
        assert_eq!(stale.class.as_deref(), Some("upstream_failed"));
        assert_ne!(
            Some(stale.since.as_str()),
            back.fetched_at.as_deref(),
            "the two timestamps answer different questions and must not be conflated"
        );
        assert!(
            json.contains("\"stale\""),
            "the key is camelCase on the wire: {json}"
        );
    }

    #[test]
    fn unmetered_pools_are_camel_case_omitted_when_absent_and_keep_unknown_charges() {
        let usage = Usage::default();
        let json = serde_json::to_string(&usage).unwrap();
        assert!(
            !json.contains("unmeteredPools"),
            "absent pools must be omitted"
        );

        let usage = Usage {
            unmetered_pools: Some(vec![UnmeteredPool {
                id: "gemini".to_string(),
                title: Some("Gemini Models".to_string()),
                charge: charge::INCLUDED.to_string(),
                model_scope: Some(model_scope::SUBSET.to_string()),
            }]),
            ..Usage::default()
        };
        let json = serde_json::to_string(&usage).unwrap();
        assert_eq!(
            json,
            r#"{"unmeteredPools":[{"id":"gemini","title":"Gemini Models","charge":"included","modelScope":"subset"}]}"#
        );
        assert_eq!(serde_json::from_str::<Usage>(&json).unwrap(), usage);

        // A charge from the future decodes intact for the consumer to handle.
        let future: Usage =
            serde_json::from_str(r#"{"unmeteredPools":[{"id":"x","charge":"future_kind"}]}"#)
                .unwrap();
        assert_eq!(future.unmetered_pools.unwrap()[0].charge, "future_kind");
        // A reading from a producer that predates the field still decodes.
        let older: Usage = serde_json::from_str("{}").unwrap();
        assert_eq!(older.unmetered_pools, None);
    }

    /// A producer that cannot classify the failure still discloses the state.
    ///
    /// Optional rather than required so a preserved reading is never suppressed
    /// for want of a label -- disclosing "this is stale, cause unstated" beats
    /// looking fresh.
    #[test]
    fn a_disclosure_without_a_class_still_decodes() {
        let json = r#"{"provider":"codex","stale":{"since":"2026-08-13T10:02:00Z"}}"#;
        let entry: ProviderUsage = serde_json::from_str(json).expect("decodes");
        let stale = entry.stale.expect("present");

        assert_eq!(stale.class, None);
        assert_eq!(stale.since, "2026-08-13T10:02:00Z");
    }

    /// An entry from a producer that predates the field decodes unchanged.
    #[test]
    fn an_entry_without_the_field_decodes() {
        let json = r#"{"provider":"codex","source":"oauth"}"#;
        let entry: ProviderUsage = serde_json::from_str(json).expect("decodes");

        assert_eq!(entry.stale, None);
        assert_eq!(entry.provider, "codex");
    }

    use super::*;

    #[test]
    fn account_info_is_omitted_when_empty_and_keeps_partial_labels() {
        let bare = ProviderUsage::healthy(
            "codex",
            None,
            "oauth",
            Usage {
                primary: Some(RateWindow {
                    used_percent: 10.0,
                    raw_used_percent: None,
                    resets_at: None,
                    window_minutes: Some(300),
                    used_count: None,
                    total_count: None,
                    regeneration: None,
                    window_kind: None,
                    breakdown: None,
                    model_scope: None,
                }),
                ..Default::default()
            },
        );
        let json = serde_json::to_string(&bare).unwrap();
        assert!(
            !json.contains("accountInfo"),
            "empty accountInfo must be omitted"
        );

        let mut labeled = bare.clone();
        labeled.account_info = Some(AccountInfo {
            email: Some("a@b.com".to_string()),
            org_name: None,
            plan_type: Some("pro".to_string()),
            ..AccountInfo::default()
        });
        let json = serde_json::to_string(&labeled).unwrap();
        assert!(json.contains("\"email\":\"a@b.com\""));
        assert!(json.contains("\"planType\":\"pro\""));
        assert!(!json.contains("orgName"), "absent orgName must be omitted");
    }

    #[test]
    fn saved_resets_use_camel_case_and_round_trip() {
        let entry = ProviderUsage {
            saved_resets: Some(SavedResets {
                available_count: 2,
                soonest_expires_at: Some("2026-07-31T20:11:35Z".to_string()),
                credits: vec![CreditExpiry {
                    expires_at: "2026-07-31T20:11:35Z".to_string(),
                }],
                kinds: Vec::new(),
            }),
            ..ProviderUsage::degraded("codex", "x")
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"savedResets\""));
        assert!(json.contains("\"availableCount\":2"));
        assert!(json.contains("\"soonestExpiresAt\""));
        assert!(
            !json.contains("\"kinds\""),
            "no stated kinds must be omitted"
        );
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn saved_reset_kinds_serialize_camel_case_and_old_bodies_still_decode() {
        let resets = SavedResets {
            available_count: 2,
            soonest_expires_at: None,
            credits: Vec::new(),
            kinds: vec![
                SavedResetKind {
                    kind: saved_reset_kind::SESSION.to_string(),
                    available_count: 1,
                    soonest_expires_at: Some("2026-12-01T00:00:00Z".to_string()),
                },
                SavedResetKind {
                    kind: "from_the_future".to_string(),
                    available_count: 1,
                    soonest_expires_at: None,
                },
            ],
        };
        let json = serde_json::to_value(&resets).unwrap();
        assert_eq!(
            json["kinds"],
            serde_json::json!([
                {"kind": "session", "availableCount": 1, "soonestExpiresAt": "2026-12-01T00:00:00Z"},
                {"kind": "from_the_future", "availableCount": 1}
            ])
        );
        let back: SavedResets = serde_json::from_value(json).unwrap();
        assert_eq!(back, resets, "an unknown kind decodes intact");
        let old: SavedResets =
            serde_json::from_str(r#"{"availableCount":1,"credits":[]}"#).unwrap();
        assert!(old.kinds.is_empty(), "a body from before kinds decodes");
    }

    #[test]
    fn raw_used_percent_is_absent_from_unrelaxed_windows_and_camel_case_when_present() {
        let unrelaxed = RateWindow {
            used_percent: 41.0,
            raw_used_percent: None,
            resets_at: Some("2026-07-20T00:00:00Z".to_string()),
            window_minutes: Some(10080),
            used_count: None,
            total_count: None,
            regeneration: None,
            window_kind: None,
            breakdown: None,
            model_scope: None,
        };
        let json = serde_json::to_string(&unrelaxed).unwrap();
        assert!(
            !json.contains("rawUsedPercent"),
            "unrelaxed window must not carry the field"
        );

        let relaxed = RateWindow {
            used_percent: 0.0,
            raw_used_percent: Some(70.0),
            resets_at: Some("2026-07-20T00:00:00Z".to_string()),
            window_minutes: Some(10080),
            used_count: None,
            total_count: None,
            regeneration: None,
            window_kind: None,
            breakdown: None,
            model_scope: None,
        };
        let json = serde_json::to_string(&relaxed).unwrap();
        assert!(json.contains("\"rawUsedPercent\":70.0"));
        let back: RateWindow = serde_json::from_str(&json).unwrap();
        assert_eq!(back, relaxed);
    }

    #[test]
    fn healthy_entry_omits_error_and_degraded_entry_omits_usage() {
        let healthy = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        let json = serde_json::to_string(&healthy).unwrap();
        assert!(!json.contains("error"));

        let degraded = ProviderUsage::degraded("codex", "no session");
        let json = serde_json::to_string(&degraded).unwrap();
        assert!(json.contains("\"error\":\"no session\""));
        assert!(!json.contains("usage"));
    }

    #[test]
    fn api_provider_is_camel_case_present_when_set_and_omitted_when_absent() {
        let mut entry = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(
            !json.contains("apiProvider"),
            "absent api_provider must be omitted"
        );

        entry.api_provider = Some("openai".to_string());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"apiProvider\":\"openai\""));
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn credential_ref_is_camel_case_present_when_set_and_omitted_when_absent() {
        let mut entry = ProviderUsage::healthy("codex", None, "vault", Usage::default());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(
            !json.contains("credentialRef"),
            "absent credential_ref must be omitted"
        );

        entry.credential_ref = Some("apikey:example".to_string());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"credentialRef\":\"apikey:example\""));
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
        // An entry from a producer that predates the field still decodes.
        let older: ProviderUsage =
            serde_json::from_str(r#"{"provider":"codex","source":"vault"}"#).unwrap();
        assert_eq!(older.credential_ref, None);
    }

    #[test]
    fn causes_are_optional_and_never_cost_the_entry() {
        let mut entry = ProviderUsage::degraded("deepseek", "text for a repairer");
        assert!(!serde_json::to_string(&entry).unwrap().contains("causes"));

        let cause = Cause::new("key_refused", cortexkit_causes::Group::SIGN_IN)
            .with_value("provider", cortexkit_causes::Value::thing("deepseek"));
        entry.causes = Some(cause.into());
        let mut wire = serde_json::to_value(&entry).unwrap();
        assert_eq!(wire["causes"][0]["code"], "key_refused");
        assert_eq!(
            serde_json::from_value::<ProviderUsage>(wire.clone()).unwrap(),
            entry
        );

        // One bad cause is passed over, the good one beside it counts.
        wire["causes"]
            .as_array_mut()
            .unwrap()
            .insert(0, serde_json::json!({"code": 7}));
        let back: ProviderUsage = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(back, entry);
        for nothing in [
            serde_json::json!(null),
            serde_json::json!([]),
            serde_json::json!("a sentence"),
            serde_json::json!([{"group": "sign_in"}]),
        ] {
            wire["causes"] = nothing;
            let back: ProviderUsage = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(back.causes, None);
            assert_eq!(back.provider, "deepseek");
        }
    }

    #[test]
    fn label_and_same_key_are_camel_case_and_omitted_when_absent() {
        let mut entry = ProviderUsage::healthy("deepseek", None, "vault", Usage::default());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(
            !json.contains("label") && !json.contains("sameKey"),
            "{json}"
        );

        entry.label = Some("server".to_string());
        entry.same_key = Some("0123456789abcdef0123456789abcdef".to_string());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"label\":\"server\""), "{json}");
        assert!(
            json.contains("\"sameKey\":\"0123456789abcdef0123456789abcdef\""),
            "{json}"
        );
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
        // An entry from a producer that predates the fields still decodes.
        let older: ProviderUsage =
            serde_json::from_str(r#"{"provider":"deepseek","source":"vault"}"#).unwrap();
        assert_eq!((older.label, older.same_key), (None, None));
    }

    #[test]
    fn person_id_is_camel_case_present_when_set_and_omitted_when_absent() {
        let mut entry = ProviderUsage::healthy(
            "codex",
            Some("workspace-1".to_string()),
            "vault",
            Usage::default(),
        );
        let json = serde_json::to_string(&entry).unwrap();
        assert!(
            !json.contains("personId"),
            "absent person_id must be omitted"
        );

        entry.person_id = Some("user-1".to_string());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"personId\":\"user-1\""));
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
        // An entry from a producer that predates the field still decodes.
        let older: ProviderUsage = serde_json::from_str(
            r#"{"provider":"codex","account":"workspace-1","source":"vault"}"#,
        )
        .unwrap();
        assert_eq!(older.person_id, None);
    }

    #[test]
    fn used_count_and_total_count_are_camel_case_and_omitted_when_absent() {
        let window = RateWindow {
            used_percent: 25.8,
            raw_used_percent: None,
            resets_at: Some("2026-07-26T14:09:00Z".to_string()),
            window_minutes: Some(10080),
            used_count: None,
            total_count: None,
            regeneration: None,
            window_kind: None,
            breakdown: None,
            model_scope: None,
        };
        let json = serde_json::to_string(&window).unwrap();
        assert!(
            !json.contains("usedCount"),
            "absent used_count must be omitted"
        );
        assert!(
            !json.contains("totalCount"),
            "absent total_count must be omitted"
        );

        let enriched = RateWindow {
            used_count: Some(10336.0),
            total_count: Some(40000.0),
            ..window
        };
        let json = serde_json::to_string(&enriched).unwrap();
        assert!(json.contains("\"usedCount\":10336.0"));
        assert!(json.contains("\"totalCount\":40000.0"));
        let back: RateWindow = serde_json::from_str(&json).unwrap();
        assert_eq!(back, enriched);
    }

    /// The field is additive: a producer that does not set it must serialize
    /// exactly as before, or adding it changes every existing entry on the wire.
    #[test]
    fn an_entry_without_a_class_serializes_as_it_did_before_the_field_existed() {
        let entry = ProviderUsage::degraded("codex", "no session: nothing configured");
        let json = serde_json::to_string(&entry).unwrap();

        assert!(!json.contains("errorClass"), "absent class must be omitted");
        // Not vacuous: the entry really is a degraded one carrying its message,
        // so this cannot pass by serializing something empty.
        assert!(json.contains("\"error\":\"no session: nothing configured\""));

        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
        assert_eq!(back.error_class, None);
    }

    #[test]
    fn a_class_round_trips_under_its_camel_case_wire_name() {
        let entry = ProviderUsage::degraded_with_class(
            "gemini",
            "credential unusable: gemini creds have no refresh_token",
            "credential_unusable",
        );
        let json = serde_json::to_string(&entry).unwrap();

        assert!(json.contains("\"errorClass\":\"credential_unusable\""));
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    /// The classes are open by design, so a consumer built today must survive a
    /// producer that ships a class it has never heard of. Modelling the field as
    /// a `String` is what buys that: an enum would make this a parse failure,
    /// and on an observability surface a parse failure means the entry vanishes
    /// at the moment its state changed.
    #[test]
    fn an_unknown_class_decodes_rather_than_failing() {
        let json = r#"{"provider":"someprovider","error":"something new","errorClass":"a_class_from_the_future"}"#;

        let entry: ProviderUsage =
            serde_json::from_str(json).expect("an unrecognised class must not fail to decode");

        assert_eq!(
            entry.error_class.as_deref(),
            Some("a_class_from_the_future")
        );
        // The rest of the entry survives intact, so a consumer can still render
        // it as degraded-with-unknown-reason rather than dropping it.
        assert_eq!(entry.provider, "someprovider");
        assert_eq!(entry.error.as_deref(), Some("something new"));
    }

    /// An entry with no pools serializes exactly as it did before pools existed.
    ///
    /// Consumers pin these payloads, so an additive field that appears as `null`
    /// on every existing entry is not additive in practice. The check is on the
    /// rendered text rather than on the field, because that is what a consumer
    /// parses.
    #[test]
    fn an_entry_without_pools_does_not_mention_them() {
        let entry = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        let json = serde_json::to_string(&entry).unwrap();
        assert!(!json.contains("spend"), "unexpected spend key: {json}");
    }

    /// Pools survive a round trip, including the two fields a consumer must read
    /// before acting on an amount.
    ///
    /// `basis` and `funding` are what separate "you have 10 granted credits
    /// left" from "you were granted 10 credits and we cannot tell how many
    /// remain". A consumer that loses either one is left with a number it cannot
    /// safely spend against.
    #[test]
    fn pools_round_trip_with_their_basis_and_funding() {
        let pool = Pool {
            id: "granted_balance".to_string(),
            label: "Granted".to_string(),
            funding: PoolFunding::Granted,
            remaining: Some(Amount {
                minor: 1050,
                exponent: 2,
                unit: "CNY".to_string(),
            }),
            total: None,
            basis: PoolBasis::Reported,
            spendable: Some(true),
            resets_at: None,
            expires_at: None,
            unlimited: None,
        };
        let mut entry = ProviderUsage::healthy("deepseek", None, "api", Usage::default());
        entry.spend = Some(vec![pool.clone()]);

        let json = serde_json::to_string(&entry).unwrap();
        let back: ProviderUsage = serde_json::from_str(&json).unwrap();
        assert_eq!(back.spend, Some(vec![pool]));

        // Rendered as the wire spells them, since consumers key on these.
        assert!(json.contains(r#""funding":"granted""#), "{json}");
        assert!(json.contains(r#""basis":"reported""#), "{json}");
        // 10.50 CNY is carried as minor units, never as a float.
        assert!(json.contains(r#""minor":1050"#), "{json}");
        assert!(
            !json.contains("10.5"),
            "an amount was rendered as a decimal: {json}"
        );
    }

    /// A stated reset survives a round trip under its wire name, and an absent
    /// one is not rendered at all.
    #[test]
    fn a_pool_reset_round_trips_and_is_omitted_when_absent() {
        let pool = Pool {
            id: "individual_limit".to_string(),
            label: "Credit limit".to_string(),
            funding: PoolFunding::Unknown,
            remaining: None,
            total: None,
            basis: PoolBasis::Unstated,
            spendable: None,
            resets_at: Some("2026-10-01T00:00:00Z".to_string()),
            expires_at: None,
            unlimited: None,
        };
        let json = serde_json::to_string(&pool).unwrap();
        assert!(
            json.contains(r#""resetsAt":"2026-10-01T00:00:00Z""#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<Pool>(&json).unwrap(), pool);

        let unstated = Pool {
            resets_at: None,
            ..pool
        };
        let json = serde_json::to_string(&unstated).unwrap();
        assert!(!json.contains("resetsAt"), "{json}");
    }

    /// A stated expiry round-trips under its own wire name, separate from
    /// `resetsAt`, and an absent one is not rendered at all.
    #[test]
    fn a_pool_expiry_round_trips_apart_from_reset_and_is_omitted_when_absent() {
        let pool = Pool {
            id: "grant_1".to_string(),
            label: "API credit (Max 20x)".to_string(),
            funding: PoolFunding::Subscription,
            remaining: Some(Amount {
                minor: 19663,
                exponent: 2,
                unit: "USD".to_string(),
            }),
            total: Some(Amount {
                minor: 20000,
                exponent: 2,
                unit: "USD".to_string(),
            }),
            basis: PoolBasis::Reported,
            spendable: None,
            resets_at: None,
            expires_at: Some("2026-11-06T00:00:00Z".to_string()),
            unlimited: None,
        };
        let json = serde_json::to_string(&pool).unwrap();
        assert!(
            json.contains(r#""expiresAt":"2026-11-06T00:00:00Z""#),
            "{json}"
        );
        assert!(
            !json.contains("resetsAt"),
            "an expiry was rendered as a reset: {json}"
        );
        assert_eq!(serde_json::from_str::<Pool>(&json).unwrap(), pool);

        let unstated = Pool {
            expires_at: None,
            unlimited: None,
            ..pool
        };
        let json = serde_json::to_string(&unstated).unwrap();
        assert!(!json.contains("expiresAt"), "{json}");
    }

    /// A pool written before `resetsAt` existed still decodes, to `None`.
    ///
    /// The direction that bites: a producer on an older crate, or a stored
    /// payload, has no such key. A required field would fail every such pool,
    /// and the whole entry with it, rate windows included. serde already decodes
    /// a missing `Option` as `None` (dropping `default` alone leaves this green,
    /// A stated "no limit" round-trips under its own wire name, `false` is kept
    /// as a statement, and an unstated one is not rendered at all.
    #[test]
    fn a_pool_states_unlimited_only_when_the_provider_does() {
        let pool = Pool {
            id: "credits".to_string(),
            label: "Credits".to_string(),
            funding: PoolFunding::Subscription,
            remaining: None,
            total: None,
            basis: PoolBasis::Unstated,
            spendable: None,
            resets_at: None,
            expires_at: None,
            unlimited: Some(true),
        };
        let json = serde_json::to_string(&pool).unwrap();
        assert!(json.contains(r#""unlimited":true"#), "{json}");
        assert_eq!(serde_json::from_str::<Pool>(&json).unwrap(), pool);

        let finite = Pool {
            unlimited: Some(false),
            ..pool.clone()
        };
        let json = serde_json::to_string(&finite).unwrap();
        assert!(
            json.contains(r#""unlimited":false"#),
            "false is a statement: {json}"
        );

        let unstated = Pool {
            unlimited: None,
            ..pool
        };
        let json = serde_json::to_string(&unstated).unwrap();
        assert!(!json.contains("unlimited"), "{json}");
        assert_eq!(serde_json::from_str::<Pool>(&json).unwrap().unlimited, None);
    }

    /// measured), so what this pins is that the field stays optional.
    #[test]
    fn a_pool_without_a_reset_key_decodes_to_none() {
        let json = r#"{ "id": "credits", "label": "Credits", "funding": "unknown", "basis": "reported",
                       "remaining": { "minor": 2402, "exponent": 2, "unit": "credit" } }"#;
        let pool: Pool = serde_json::from_str(json).unwrap();
        assert_eq!(pool.resets_at, None);
        assert_eq!(pool.expires_at, None);
        assert_eq!(pool.unlimited, None);
    }

    /// An unrecognised funding kind must not take the entry down with it.
    ///
    /// This payload crosses a repository boundary: one project produces it,
    /// others consume it, and their versions move independently. A closed enum
    /// makes the first new funding kind fail deserialization of the WHOLE
    /// `ProviderUsage` entry rather than one field, so an account's rate windows
    /// would vanish because of a credit pool the consumer had never heard of --
    /// and a vanished entry reads as the provider being unavailable.
    ///
    /// Asserted on a mixed entry rather than on the enum alone, because the
    /// blast radius is the point: the usage figure below is what a router acts
    /// on, and it is downstream of the pool that failed.
    #[test]
    fn an_unknown_funding_kind_does_not_discard_the_entry() {
        let json = r#"{
            "provider": "minimax",
            "usage": { "primary": { "usedPercent": 42.0 } },
            "spend": [
              { "id": "a", "label": "A", "funding": "granted",     "basis": "reported" },
              { "id": "b", "label": "B", "funding": "crypto_grant", "basis": "reported" }
            ]
        }"#;

        let entry: ProviderUsage = serde_json::from_str(json).expect("entry must survive");
        let pools = entry.spend.expect("pools present");
        assert_eq!(pools.len(), 2, "no pool may be dropped");
        assert_eq!(pools[0].funding, PoolFunding::Granted);
        // The unrecognised kind lands on Unknown, which is the correct reading:
        // a funding this consumer cannot name is one it must not spend from.
        assert_eq!(pools[1].funding, PoolFunding::Unknown);
        // And the part a router acts on survived.
        assert_eq!(
            entry.usage.and_then(|u| u.primary).map(|w| w.used_percent),
            Some(42.0)
        );
    }

    /// An unrecognised basis reads as unstated, never as exact.
    ///
    /// The two poles are not symmetrical. Treating an exact remainder as a
    /// ceiling under-spends and costs nothing; treating a ceiling as exact
    /// spends money that may not be there. So the fallback folds to the
    /// conservative side, and does so under its own name rather than claiming
    /// the number was derived -- which would assert a fact about a computation
    /// the consumer knows nothing about.
    #[test]
    fn an_unknown_basis_is_unstated_rather_than_exact() {
        let json = r#"{ "id": "a", "label": "A", "funding": "granted",
                        "basis": "sampled_hourly" }"#;
        let pool: Pool = serde_json::from_str(json).expect("pool must survive");
        assert_eq!(pool.basis, PoolBasis::Unstated);
        assert_ne!(
            pool.basis,
            PoolBasis::Reported,
            "an unknown basis must never read as an exact remainder"
        );
    }

    /// A healthy entry must never carry a class: the field's presence is itself
    /// a signal, and a class on a working provider would be a contradiction a
    /// consumer has to resolve.
    #[test]
    fn a_healthy_entry_carries_no_class() {
        let entry = ProviderUsage::healthy("codex", None, "oauth", Usage::default());
        assert_eq!(entry.error_class, None);
        assert!(!serde_json::to_string(&entry)
            .unwrap()
            .contains("errorClass"));
    }

    fn weekly(breakdown: Option<UsageBreakdown>) -> RateWindow {
        RateWindow {
            used_percent: 85.0,
            raw_used_percent: None,
            resets_at: Some("2026-09-30T14:00:00Z".to_string()),
            window_minutes: Some(10_080),
            used_count: None,
            total_count: None,
            regeneration: None,
            window_kind: None,
            breakdown,
            model_scope: None,
        }
    }

    /// `windowKind` is additive: a window that names no period serializes with no
    /// key, so every existing entry is byte-for-byte unchanged.
    #[test]
    fn a_window_naming_no_period_omits_the_kind_key() {
        let json = serde_json::to_string(&weekly(None)).unwrap();
        assert!(!json.contains("windowKind"), "{json}");
    }

    /// A window written before `windowKind` existed still decodes, to `None`.
    #[test]
    fn a_window_from_before_the_kind_decodes_without_one() {
        let json =
            r#"{"usedPercent":85.0,"resetsAt":"2026-09-30T14:00:00Z","windowMinutes":10080}"#;
        let window: RateWindow = serde_json::from_str(json).unwrap();
        assert_eq!(window.window_kind, None);
    }

    /// The case the field exists for: a monthly window with no stated length
    /// carries its kind under the camelCase key and round-trips.
    #[test]
    fn a_monthly_window_with_no_length_carries_its_kind() {
        let window = RateWindow {
            window_minutes: None,
            window_kind: Some(window_kind::MONTHLY.to_string()),
            ..weekly(None)
        };
        let json = serde_json::to_string(&window).unwrap();
        assert!(json.contains(r#""windowKind":"monthly""#), "{json}");
        assert!(!json.contains("windowMinutes"), "{json}");
        let back: RateWindow = serde_json::from_str(&json).unwrap();
        assert_eq!(back, window);
    }

    /// A kind no consumer has seen arrives as itself rather than failing the
    /// decode: the field is an open string, and an enum here would turn one new
    /// period into a response nobody can read.
    #[test]
    fn an_unknown_kind_decodes_as_itself() {
        let json = r#"{"usedPercent":5.0,"windowKind":"fortnightly"}"#;
        let window: RateWindow = serde_json::from_str(json).unwrap();
        assert_eq!(window.window_kind.as_deref(), Some("fortnightly"));
    }

    /// The vocabulary is pinned, so renaming a value (which every consumer
    /// matches as a string) fails here instead of silently on the wire.
    #[test]
    fn the_window_kind_vocabulary_is_pinned() {
        assert_eq!(
            [
                window_kind::HOURLY,
                window_kind::FIVE_HOUR,
                window_kind::DAILY,
                window_kind::WEEKLY,
                window_kind::MONTHLY,
            ],
            ["hourly", "five_hour", "daily", "weekly", "monthly"]
        );
    }

    /// The vocabulary is pinned, so renaming a value (which every consumer
    /// matches as a string) fails here instead of silently on the wire.
    #[test]
    fn the_model_scope_vocabulary_is_pinned() {
        assert_eq!([model_scope::ALL, model_scope::SUBSET], ["all", "subset"]);
    }

    /// `model_scope` serializes as `modelScope`, is omitted when unset (so a
    /// window from a producer that doesn't mark scope is byte-identical to
    /// before), and an unknown value decodes intact.
    #[test]
    fn model_scope_round_trips_is_omitted_when_unset_and_keeps_unknown_values() {
        let unset = serde_json::to_string(&weekly(None)).unwrap();
        assert!(!unset.contains("modelScope"), "{unset}");
        let old: RateWindow = serde_json::from_str(r#"{"usedPercent":5.0}"#).unwrap();
        assert_eq!(old.model_scope, None);

        let mut window = weekly(None);
        window.model_scope = Some(model_scope::SUBSET.to_string());
        let json = serde_json::to_value(&window).unwrap();
        assert_eq!(json["modelScope"], "subset");
        let back: RateWindow = serde_json::from_value(json).unwrap();
        assert_eq!(back, window);

        let future: RateWindow =
            serde_json::from_str(r#"{"usedPercent":5.0,"modelScope":"per_region"}"#).unwrap();
        assert_eq!(future.model_scope.as_deref(), Some("per_region"));
    }

    /// The field is additive: a window without a split serializes exactly as
    /// before, with no `breakdown` key, so every existing entry is unchanged.
    #[test]
    fn a_window_without_a_breakdown_omits_the_key() {
        let json = serde_json::to_string(&weekly(None)).unwrap();
        assert!(!json.contains("breakdown"), "{json}");
    }

    /// A window written before `breakdown` existed still decodes, to `None`.
    #[test]
    fn a_window_from_before_the_field_decodes_without_one() {
        let json =
            r#"{"usedPercent":85.0,"resetsAt":"2026-09-30T14:00:00Z","windowMinutes":10080}"#;
        let window: RateWindow = serde_json::from_str(json).unwrap();
        assert_eq!(window.breakdown, None);
    }

    /// The split round-trips with the upstream's keys verbatim, including one no
    /// consumer has seen, and a row with no figure stays without one rather than
    /// becoming zero.
    #[test]
    fn a_breakdown_round_trips_keys_verbatim_and_keeps_a_missing_share_absent() {
        let breakdown = UsageBreakdown {
            as_of: Some("2026-09-27T08:37:37Z".to_string()),
            window_started_at: Some("2026-09-23T14:00:00Z".to_string()),
            rows: vec![
                BreakdownRow {
                    key: "claude_code".to_string(),
                    share_percent: Some(100.0),
                },
                BreakdownRow {
                    key: "chat".to_string(),
                    share_percent: Some(0.0),
                },
                BreakdownRow {
                    key: "a_surface_from_the_future".to_string(),
                    share_percent: None,
                },
            ],
        };
        let window = weekly(Some(breakdown));
        let json = serde_json::to_string(&window).unwrap();
        assert!(
            json.contains(r#""breakdown":{"asOf":"2026-09-27T08:37:37Z","windowStartedAt":"2026-09-23T14:00:00Z","rows":[{"key":"claude_code","sharePercent":100.0},{"key":"chat","sharePercent":0.0},{"key":"a_surface_from_the_future"}]}"#),
            "{json}"
        );
        let back: RateWindow = serde_json::from_str(&json).unwrap();
        assert_eq!(back, window);
        assert_eq!(back.breakdown.unwrap().rows[2].share_percent, None);
    }
}
