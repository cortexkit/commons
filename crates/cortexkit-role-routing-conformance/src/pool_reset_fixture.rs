use cortexkit_role_routing::pool_reset::BlockingWindow;

/// Which account decision the fixture prepares the router to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PoolResetOutcome {
    QuotaRefusal,
    ContinuationHold,
    ConcurrencyRefusal,
}

/// A sign-in for the fixture's subscription model.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PoolResetSignIn {
    pub account_id: &'static str,
    pub credential_id: &'static str,
    pub usable: bool,
    pub blocking_windows: Vec<BlockingWindow<'static>>,
}

/// Facts to install before the kit asks the router for an account.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PoolResetFixture {
    pub outcome: PoolResetOutcome,
    pub provider: &'static str,
    pub model: &'static str,
    pub sign_ins: Vec<PoolResetSignIn>,
    /// False when the router cannot establish the size of the eligible pool.
    pub count_known: bool,
}

/// The legacy timer for this fixture, independently of display information.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PoolResetBaseline {
    /// Refusals use `reset_at_ms`; continuation holds use `until_ms`.
    pub recheck_at_ms: Option<u64>,
}

impl PoolResetBaseline {
    pub fn new(recheck_at_ms: Option<u64>) -> Self {
        Self { recheck_at_ms }
    }
}
