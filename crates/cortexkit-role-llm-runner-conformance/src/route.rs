//! What the suite needs from a runner's management route.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use subc_protocol::ErrorBody;

/// How a runner answered one request.
///
/// The suite sees decoded answers, never a reply's raw bytes. A runner's
/// `RESPONSE` body is `{"result": <answer>}`; the adapter decodes it with
/// `cortexkit_role_llm_runner::wire::read_reply` and returns the answer
/// inside as [`Reply::Response`]. A body `read_reply` refuses (a bare
/// answer, extra top-level keys) is the runner's failure, which the adapter
/// reports as a [`RouteFailure`] naming the problem, never as an answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// A `RESPONSE` frame's answer: what its `{"result": ...}` body holds.
    Response(Value),
    /// An `ERROR` frame with its body.
    Error(ErrorBody),
}

/// How a runner answered one `session.subscribe`.
#[derive(Clone, Debug, PartialEq)]
pub enum SubscribeOutcome {
    /// The runner refused the subscription.
    Refused(ErrorBody),
    /// Every event the runner sent, in order, until the stream went quiet.
    Events(Vec<Value>),
}

/// A subscription that stays open while the suite drives the runner.
/// Dropping the handle must close the subscription.
#[async_trait]
pub trait OpenSubscription: Send {
    /// Return the next bare `STREAM_DATA` body in wire order, or `None` if
    /// the stream closed normally or no frame arrived within `wait`.
    async fn next_frame(&mut self, wait: Duration) -> Result<Option<Value>, RouteFailure>;
}

/// The route closed or broke before the runner answered, for example
/// because the runner was killed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteFailure {
    pub message: String,
}

impl RouteFailure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// The body of a role request: `{method, params}`.
pub fn envelope(method: &str, params: Value) -> Value {
    json!({ "method": method, "params": params })
}

/// A session-bound management route to a live runner, opened by the
/// subject under a given stamp.
///
/// The adapter behind it must use a real route to the real module: the
/// daemon's route for a subc module, never an in-process shortcut into the
/// runner's code.
#[async_trait]
pub trait RunnerRoute: Send + Sync {
    /// Send one `REQUEST` whose body is [`envelope`]`(method, params)` and
    /// return the terminal frame the runner answered with: the answer read
    /// from a `RESPONSE` body with `wire::read_reply`, or an `ERROR` body.
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure>;

    /// Send `session.subscribe` with `params` and collect every event the
    /// runner streams back (each `STREAM_DATA` frame carries one bare event,
    /// never wrapped in `result`), in order, until no event has arrived for a
    /// short quiet window; then close the subscription. The suite only
    /// reads finite replays, including while a held tool call waits without
    /// producing further events, and resumes from durable cursors as needed.
    async fn subscribe(&self, params: Value) -> Result<SubscribeOutcome, RouteFailure>;

    /// Open a real `session.subscribe` and return once the runner accepts
    /// it, even if it has no frames to send yet. Keep all frames (including
    /// attach replay) available on the handle and allow other requests and
    /// subscriptions on this route while it is open. Report refusals as
    /// route failures naming the refusal; `None` means the hook is unsupported.
    async fn open_subscription(
        &self,
        _params: Value,
    ) -> Result<Option<Box<dyn OpenSubscription>>, RouteFailure> {
        Ok(None)
    }

    /// Observe display rows at live `message_started` receipt while driving
    /// `operation`. The start operation only sends; the join operation also
    /// releases the held model answer and obtains the settled receipt. Drive
    /// it as given and never release a hold independently.
    ///
    /// Open a live subscription before polling the operation. For every
    /// `message_started` frame, immediately read `session.history` with
    /// `from_mid: mid`, `limit: 1`, `form: "display"`, before awaiting more
    /// frames or a quiet window. Return the operation's reply and pairs of
    /// the original frame and that read's reply. Keep observing until the
    /// operation completes and the stream goes quiet. Never replace a
    /// receipt-time reply with a later read: if the binding was absent at
    /// receipt, that absence must stay in the captured reply even when the
    /// runner binds the sender later.
    ///
    /// `None` means unsupported and MUST leave `operation` unpolled, so the
    /// caller can still drive it and check the buffered rows. Existing
    /// adapters then leave only the receipt-time rule inapplicable.
    async fn observe_message_started(
        &self,
        _operation: std::pin::Pin<
            &mut (dyn std::future::Future<Output = Result<Reply, RouteFailure>> + Send),
        >,
    ) -> Result<Option<(Reply, Vec<(Value, Reply)>)>, RouteFailure> {
        Ok(None)
    }
}
