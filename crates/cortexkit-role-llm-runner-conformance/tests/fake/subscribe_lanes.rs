use std::time::Duration;

use cortexkit_role_llm_runner::{
    live::{
        LiveEvent, LiveSubscribeRequest, SubscribeLanes, TextDelta, EVENT_FIELD, FIRST_SEQ,
        SEQ_FIELD,
    },
    subscribe::{kinds, SubscribeEvent},
};
use cortexkit_role_llm_runner_conformance::OpenSubscription;
use tokio::sync::mpsc;

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    LiveWords,
    SeqGap,
    Snapshot,
    DropAttachControl,
    ReversedLosesDisplay,
    AcceptDisplayOnly,
    LiveId,
    Order,
    DropSwitchControl,
    NoOpen,
}

pub(super) fn parse(module: &Module, mut params: Value) -> Result<LiveSubscribeRequest, ErrorBody> {
    let bad = |field| match invalid(field) {
        Reply::Error(error) => error,
        _ => unreachable!(),
    };
    if let Some(lanes) = params.get_mut("lanes") {
        if !module.world.serves(groups::SUBSCRIBE_LANES) {
            return Err(bad("lanes"));
        }
        match module.world.defects.subscribe_lanes {
            Some(Fault::AcceptDisplayOnly) if *lanes == json!(["display"]) => {
                *lanes = json!(["control", "display"]);
            }
            Some(Fault::ReversedLosesDisplay) if *lanes == json!(["display", "control"]) => {
                *lanes = json!(["control"]);
            }
            _ => (),
        }
        serde_json::from_value::<SubscribeLanes>(lanes.clone()).map_err(|_| bad("lanes"))?;
        for (field, group) in [
            ("live_ids", groups::LIVE_IDS),
            ("block_order", groups::BLOCK_ORDER),
        ] {
            if params.get(field).is_some() && !module.world.serves(group) {
                return Err(bad(field));
            }
        }
    }
    serde_json::from_value(params).map_err(|e| {
        bad(if e.to_string().contains("limits") {
            "limits"
        } else {
            "from"
        })
    })
}

pub(super) struct Client {
    session: String,
    request: LiveSubscribeRequest,
    next: u64,
    out: mpsc::UnboundedSender<Value>,
}

impl Client {
    fn send(&mut self, mut frame: Value) -> bool {
        frame[SEQ_FIELD] = json!(self.next);
        self.next += 1;
        self.out.send(frame).is_ok()
    }
}

struct Subscription {
    module: Arc<Module>,
    session: String,
    stamp: RouteStamp,
    input: mpsc::UnboundedReceiver<Value>,
}

#[async_trait]
impl OpenSubscription for Subscription {
    async fn next_frame(&mut self, wait: Duration) -> Result<Option<Value>, RouteFailure> {
        if !self.module.alive.load(Ordering::SeqCst) {
            return Err(RouteFailure::new("the module is not running"));
        }
        let mut frame = tokio::time::timeout(wait, self.input.recv())
            .await
            .ok()
            .flatten();
        if let Some(frame) = &mut frame {
            run_reads::hide_account(
                &self.module,
                &self.stamp,
                &self.session,
                ops::SESSION_SUBSCRIBE,
                frame,
            );
        }
        Ok(frame)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.input.close();
        self.module
            .subscriptions
            .lock()
            .unwrap()
            .retain(|client| !client.out.is_closed());
    }
}

pub(super) fn open(
    route: &FakeRoute,
    params: Value,
) -> Result<Option<Box<dyn OpenSubscription>>, RouteFailure> {
    let module = &route.module;
    if !module.world.serves(groups::SUBSCRIBE_LANES)
        || module.world.defects.subscribe_lanes == Some(Fault::NoOpen)
    {
        return Ok(None);
    }
    if !module.alive.load(Ordering::SeqCst) {
        return Err(RouteFailure::new("the module is not running"));
    }
    let refusal = |error: ErrorBody| {
        RouteFailure::new(format!(
            "subscription refused {} {:?}",
            error.code, error.detail
        ))
    };
    let request = parse(module, params).map_err(refusal)?;
    let (out, input) = mpsc::unbounded_channel();
    // Holding the same lock as publication leaves no gap between replay and registration.
    let mut clients = module.subscriptions.lock().unwrap();
    let mut frames = match module.render_live(&route.session, &request, true) {
        SubscribeOutcome::Events(frames) => frames,
        SubscribeOutcome::Refused(error) => return Err(refusal(error)),
    };
    if module.world.defects.subscribe_lanes == Some(Fault::DropSwitchControl)
        && request.wants_display()
        && matches!(request.attach_point(), SubscribeFrom::After(_))
    {
        if let Some(first) = frames
            .iter()
            .position(|frame| frame["kind"] == kinds::CONTROL)
        {
            frames.remove(first);
        }
    }
    let mut client = Client {
        session: route.session.clone(),
        request,
        next: FIRST_SEQ,
        out,
    };
    for frame in frames {
        client.send(frame);
    }
    clients.push(client);
    Ok(Some(Box::new(Subscription {
        module: module.clone(),
        session: route.session.clone(),
        stamp: route.stamp.clone(),
        input,
    })))
}

/// Publish each newly applied record to the streams that are already open.
/// Unlike attach replay, this path can carry ephemeral model words.
pub(super) fn commit(module: &Module, session: &str, record: &Value) {
    let mut clients = module.subscriptions.lock().unwrap();
    if !clients.iter().any(|client| client.session == session) {
        module.apply(record);
        return;
    }
    let event_count = || {
        module
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .map_or(0, |s| s.events.len())
    };
    let before = event_count();
    module.apply(record);
    if event_count() == before {
        return;
    }
    clients.retain_mut(|client| {
        if client.session != session {
            return !client.out.is_closed();
        }
        let mut after = client.request.clone();
        after.from = Some(SubscribeFrom::After(cursor(session, before)));
        let SubscribeOutcome::Events(frames) = module.render_live(session, &after, false) else {
            return false;
        };
        let words = client.request.wants_display()
            || module.world.defects.subscribe_lanes == Some(Fault::LiveWords);
        for frame in frames {
            let started = &frame[EVENT_FIELD];
            let mid = (words && record["kind"] == "step" && started["type"] == "message_started")
                .then(|| started["mid"].as_str().unwrap_or_default().to_owned());
            if !client.send(frame) {
                return false;
            }
            if let Some(mid) = mid {
                for (i, part) in record["parts"].as_array().into_iter().flatten().enumerate() {
                    if let Some(text) = part["text"].as_str().filter(|_| part["type"] == "text") {
                        let event =
                            LiveEvent::TextDelta(TextDelta::new("", text, &mid, i.to_string()));
                        let display = SubscribeEvent::new(kinds::DISPLAY).with_event(&event);
                        if !client.send(json!(display)) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    });
}
