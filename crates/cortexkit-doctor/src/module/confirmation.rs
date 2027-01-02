#[cfg(feature = "presence")]
use std::sync::{mpsc, Arc, Mutex};
#[cfg(feature = "presence")]
use std::thread;
use std::time::{Duration, Instant};

use crate::{Finding, Mode, ModuleId, CONFIRMATION_LIMIT, FULL_CHECK_LIMIT, QUICK_CHECK_LIMIT};

use super::Stop;
#[cfg(feature = "presence")]
use super::{callback, LocalAuthenticationFailure, Outcome, Withdraw};

/// Limits for the confirmation waits and the gates measured from helper entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub prompt_limit: Duration,
    pub confirm_gate: Duration,
    pub fix_gate: Duration,
    pub full_confirm_gate: Duration,
    pub full_fix_gate: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            prompt_limit: CONFIRMATION_LIMIT,
            confirm_gate: QUICK_CHECK_LIMIT,
            fix_gate: QUICK_CHECK_LIMIT * 2 + CONFIRMATION_LIMIT,
            full_confirm_gate: FULL_CHECK_LIMIT,
            full_fix_gate: FULL_CHECK_LIMIT * 2 + CONFIRMATION_LIMIT,
        }
    }
}

/// Supplies the handle the helper calls to withdraw a timed-out prompt.
#[cfg(feature = "presence")]
pub type PublishWithdraw = Box<dyn FnOnce(Arc<dyn Withdraw>) + Send>;

/// A blocking Verify it's you prompt, run on a separate thread.
#[cfg(feature = "presence")]
pub type Presence = dyn Fn(&str, PublishWithdraw) -> Outcome + Send + Sync;

/// Test-only inputs to [`super::run_with`]. Production code calls [`super::run`].
///
/// For `cortexkit-doctor-conformance`, supply these hooks only through the
/// module binary's test-only switch. See [`super::run_with`].
pub struct Hooks<'a> {
    pub now: &'a dyn Fn() -> Instant,
    #[cfg(feature = "presence")]
    pub presence: Arc<Presence>,
    pub timing: Timing,
}

impl Default for Hooks<'_> {
    fn default() -> Self {
        Self {
            now: &Instant::now,
            #[cfg(feature = "presence")]
            presence: Arc::new(subc_presence::prompt),
            timing: Timing::default(),
        }
    }
}

pub(super) fn confirm(
    hooks: &Hooks<'_>,
    entry: Instant,
    module_id: &ModuleId,
    finding: &Finding,
    mode: Mode,
) -> Result<(), Stop> {
    let confirm_gate = match mode {
        Mode::Quick => hooks.timing.confirm_gate,
        Mode::Full => hooks.timing.full_confirm_gate,
    };
    if (hooks.now)().duration_since(entry) > confirm_gate {
        return Err(Stop::Refused("out_of_time"));
    }
    #[cfg(feature = "presence")]
    {
        ask(hooks, module_id, finding)
    }
    #[cfg(not(feature = "presence"))]
    {
        // Built without the OS prompt: no fix is applied without one.
        let _ = (module_id, finding);
        Err(Stop::Refused("not_confirmed"))
    }
}

#[cfg(feature = "presence")]
fn ask(hooks: &Hooks<'_>, module_id: &ModuleId, finding: &Finding) -> Result<(), Stop> {
    let steps = finding
        .fix()
        .plan()
        .expect("finding was verified")
        .steps()
        .join("; ");
    let text = format!(
        "CortexKit {}: {} Fix: {steps}",
        super::names::module_name(module_id.as_str()),
        finding.summary()
    );
    let prompt = text.chars().take(400).collect();
    match prompt_until(&hooks.presence, prompt, hooks.timing.prompt_limit)? {
        Outcome::Approved => Ok(()),
        Outcome::Declined
        | Outcome::AuthorizedWithoutPrompt
        | Outcome::LocalAuthenticationError {
            failure: LocalAuthenticationFailure::Declined,
            ..
        } => Err(Stop::Refused("not_confirmed")),
        // The computer has no usable OS prompt. Nothing else can stand in for
        // it: a line typed on the terminal proves only that some program
        // controls the terminal, not that a person approved the fix. The
        // distinct code lets the caller suggest running the steps by hand.
        _ => Err(Stop::Refused("no_presence_prompt")),
    }
}

#[cfg(feature = "presence")]
#[derive(Default)]
enum PromptState {
    #[default]
    Pending,
    Published(Arc<dyn Withdraw>),
    TimedOut,
}

#[cfg(feature = "presence")]
fn prompt_until(presence: &Arc<Presence>, text: String, limit: Duration) -> Result<Outcome, Stop> {
    let started = Instant::now();
    let (send, receive) = mpsc::channel();
    let state = Arc::new(Mutex::new(PromptState::Pending));
    let publish_state = state.clone();
    let publish = Box::new(move |handle: Arc<dyn Withdraw>| {
        {
            let mut state = publish_state.lock().expect("prompt state lock");
            if !matches!(*state, PromptState::TimedOut) {
                *state = PromptState::Published(handle);
                return;
            }
        }
        // The provider can publish while initializing, after the deadline.
        // Withdraw even then, without holding the lock over a provider call.
        handle.withdraw();
    });

    let presence = presence.clone();
    if thread::Builder::new()
        .spawn(move || {
            let result = callback(|| presence(&text, publish));
            let _ = send.send((started.elapsed(), result));
        })
        .is_err()
    {
        return Ok(Outcome::ProviderError);
    }

    if let Ok((elapsed, result)) = receive.recv_timeout(limit.saturating_sub(started.elapsed())) {
        if elapsed <= limit {
            return result;
        }
    }
    let previous = {
        let mut state = state.lock().expect("prompt state lock");
        std::mem::replace(&mut *state, PromptState::TimedOut)
    };
    if let PromptState::Published(handle) = previous {
        let _ = callback(|| handle.withdraw());
    }
    // Do not join the provider thread: some OS calls may still be blocked.
    Err(Stop::Refused("not_confirmed"))
}

#[cfg(all(test, not(feature = "presence")))]
mod no_presence_tests {
    use super::*;
    use crate::{Evidence, EvidenceValue, FindingId, Fix, Severity};

    #[test]
    fn without_the_os_prompt_every_fix_is_refused_unconfirmed() {
        let id = FindingId::new("history.backlog").unwrap();
        let fix = Fix::safe(&id, true, vec!["Trim the backlog.".into()], 1_000).unwrap();
        let evidence = Evidence::new("count", EvidenceValue::Count(1)).unwrap();
        let finding = Finding::new(id, Severity::Warning, "Backlog.", vec![evidence], fix).unwrap();
        let module = ModuleId::new("fixture-module").unwrap();
        let result = confirm(
            &Hooks::default(),
            Instant::now(),
            &module,
            &finding,
            Mode::Quick,
        );
        assert!(
            matches!(result, Err(Stop::Refused("not_confirmed"))),
            "{result:?}"
        );
    }
}
