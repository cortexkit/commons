//! Keeping a person's message when no account can take it right now
//! (`wait_for_account`, CONTRACT §9.35).
//!
//! An opt-in group: a declaring runner adds the optional top-level member
//! `wait_for_account: true` to `session.send` and `waiting_send` to
//! `session.head`. Absent `wait_for_account` leaves admission exactly as
//! without the group; `false`, `null` or any other value is refused
//! `invalid_params` naming `wait_for_account`. The member needs a `send_id`,
//! because otherwise nobody could follow the send or take it back.
//!
//! The member decides only whether the send is accepted. A repeat of an
//! accepted `send_id` gets that send's state with or without the member, the
//! stored send keeps the member it came with, and the difference is never
//! `send_id_reuse` — like `expires_at_ms`, the member is not part of payload
//! identity.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{awaits::RunAwaits, send::SendRequest, send_status::SEND_ID_FIELD};

/// The `session.send` member `wait_for_account: true`, and the `field` its
/// `invalid_params` refusals name (`send_id` for a send that omits `send_id`).
pub const WAIT_FOR_ACCOUNT_FIELD: &str = "wait_for_account";

/// One entry of `session.head`'s `waiting_send` (CONTRACT §9.35): the oldest
/// send still waiting for an account to take it, with the same `awaits` as
/// that send's `send_awaits`.
///
/// Decoded leniently, following the neighbouring optional `session.head`
/// objects (`read::HeadFallback`, `read::HeadMeta::last_run_spend_limit`):
/// unknown extra members are ignored, and an unknown `party` or `reason`
/// string inside `awaits` decodes as `Unknown` and round-trips (§6.1.1). A
/// structurally malformed `waiting_send` — a missing member or a wrong
/// member type, including a malformed `awaits` — fails `HeadMeta` decoding,
/// just as a malformed `fallback` or `last_run_spend_limit` does. It is
/// independent of `last_run_state`, so `HeadMeta::snapshot_consistent` does
/// not read it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct WaitingSend {
    /// The caller's `send_id` of the oldest send waiting for an account.
    pub send_id: String,
    /// Unix-epoch milliseconds when the send's account wait began.
    pub since_ms: u64,
    /// The §6.1.1 `RunAwaits` the send waits under, the same as its
    /// `send_awaits`.
    pub awaits: RunAwaits,
}

impl WaitingSend {
    pub fn new(send_id: impl Into<String>, since_ms: u64, awaits: RunAwaits) -> Self {
        Self {
            send_id: send_id.into(),
            since_ms,
            awaits,
        }
    }

    /// Whether `awaits` satisfies `RunAwaits`'s bounded-field rules.
    pub fn well_formed(&self) -> bool {
        self.awaits.well_formed()
    }
}

/// Check raw `session.send` params for the `wait_for_account` rules before
/// they are admitted, including from senders that may otherwise omit
/// `send_id`. An error is the exact field for an `invalid_params` refusal:
/// `wait_for_account` when the member is present with anything but `true`,
/// `send_id` when `wait_for_account: true` carries no non-empty string
/// `send_id`. Absent `wait_for_account` returns `Ok(())` without looking at
/// any other member.
pub fn check_params(params: &Map<String, Value>) -> Result<(), &'static str> {
    match params.get(WAIT_FOR_ACCOUNT_FIELD) {
        None => return Ok(()),
        Some(Value::Bool(true)) => {}
        Some(_) => return Err(WAIT_FOR_ACCOUNT_FIELD),
    }
    if params
        .get(SEND_ID_FIELD)
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(SEND_ID_FIELD);
    }
    Ok(())
}

/// Validate an already-built [`SendRequest`] before writing anything. Wire
/// decoding already refuses non-`true` values; this also catches a value
/// set directly on the public field in Rust.
pub fn check(request: &SendRequest) -> Result<(), &'static str> {
    if request.wait_for_account == Some(false) {
        return Err(WAIT_FOR_ACCOUNT_FIELD);
    }
    if request.wait_for_account() && request.send_id.is_empty() {
        return Err(SEND_ID_FIELD);
    }
    Ok(())
}

/// Only JSON `true` decodes to `Some(true)`. Going through `Option<bool>`
/// would read JSON `null` as absent and `false` as `Some(false)`; both are
/// refused by §9.35 with a message naming `wait_for_account`.
pub(crate) fn deserialize_wait_for_account<'de, D>(
    deserializer: D,
) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    match bool::deserialize(deserializer) {
        Ok(true) => Ok(Some(true)),
        Ok(false) | Err(_) => Err(serde::de::Error::custom(
            "invalid_params: wait_for_account must be true (or absent)",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        awaits::{AwaitAction, AwaitParty, AwaitPerson},
        errors,
        read::HeadMeta,
        run::RunReason,
        send::{states, SendReply},
    };
    use serde_json::json;

    #[test]
    fn wire_accepts_only_absent_or_true_and_names_field() {
        let absent: SendRequest =
            serde_json::from_value(json!({"prompt": "hi", "send_id": "s-1"})).unwrap();
        assert_eq!(absent.wait_for_account, None);
        assert!(!absent.wait_for_account());
        assert_eq!(
            serde_json::to_value(&absent).unwrap()["wait_for_account"],
            Value::Null
        );

        let present: SendRequest = serde_json::from_value(
            json!({"prompt": "hi", "send_id": "s-1", "wait_for_account": true}),
        )
        .unwrap();
        assert_eq!(present.wait_for_account, Some(true));
        assert!(present.wait_for_account());
        assert_eq!(present.check_wait_for_account(), Ok(()));
        assert_eq!(
            serde_json::to_value(&present).unwrap(),
            json!({"prompt": "hi", "send_id": "s-1", "wait_for_account": true})
        );

        for bad in [
            json!(false),
            Value::Null,
            json!("true"),
            json!("wait"),
            json!(1),
            json!(0),
            json!([]),
            json!([true]),
            json!({}),
        ] {
            let error = serde_json::from_value::<SendRequest>(json!({
                "prompt": "hi", "send_id": "s-1", "wait_for_account": bad,
            }))
            .expect_err("only true or absent is valid");
            assert!(
                error.to_string().contains(WAIT_FOR_ACCOUNT_FIELD),
                "{bad}: {error}"
            );
            let params = json!({"prompt": "hi", "send_id": "s-1", "wait_for_account": bad});
            assert_eq!(
                check_params(params.as_object().unwrap()),
                Err(WAIT_FOR_ACCOUNT_FIELD)
            );
        }

        for body in [
            json!({"prompt": "hi", "wait_for_account": true}),
            json!({"prompt": "hi", "send_id": Value::Null, "wait_for_account": true}),
        ] {
            assert!(serde_json::from_value::<SendRequest>(body.clone()).is_err());
            assert_eq!(check_params(body.as_object().unwrap()), Err(SEND_ID_FIELD));
        }
        let missing: serde_json::Error = serde_json::from_value::<SendRequest>(json!({
            "prompt": "hi", "wait_for_account": true,
        }))
        .unwrap_err();
        assert!(missing.to_string().contains(SEND_ID_FIELD), "{missing}");
        let empty_id = SendRequest::new("hi", "").with_wait_for_account(true);
        assert_eq!(empty_id.check_wait_for_account(), Err(SEND_ID_FIELD));

        let built = SendRequest::new("hi", "s-2").with_wait_for_account(true);
        assert!(built.wait_for_account());
        assert_eq!(built.check_wait_for_account(), Ok(()));
        assert_eq!(
            serde_json::to_value(&built).unwrap(),
            json!({"prompt": "hi", "send_id": "s-2", "wait_for_account": true})
        );
        let cleared = built.with_wait_for_account(false);
        assert!(!cleared.wait_for_account());
        assert_eq!(cleared.wait_for_account, None);
        assert_eq!(
            serde_json::to_value(&cleared).unwrap(),
            json!({"prompt": "hi", "send_id": "s-2"})
        );
    }

    #[test]
    fn send_awaits_reasons_all_exist_as_run_reasons() {
        // §9.35 names five reasons that send_awaits may carry; every one is
        // already a RunReason variant, so none needs a new string constant.
        for reason in [
            RunReason::AccountLimit,
            RunReason::AccountFree,
            RunReason::ConcurrencyFull,
            RunReason::RoutingHold,
            RunReason::AuthRequired,
        ] {
            let text: String = reason.clone().into();
            assert!(!text.is_empty());
            assert_eq!(RunReason::from(text), reason);
        }
        assert_eq!(errors::MODEL_UNKNOWN, "model_unknown");
        assert_eq!(errors::PROVIDER_NOT_SIGNED_IN, "provider_not_signed_in");
        assert_eq!(errors::ACCOUNT_SELECTION_FINAL, "account_selection_final");
    }

    #[test]
    fn waiting_send_open_words_round_trip_and_neighbour_leniency() {
        let mut wait = RunAwaits::new(AwaitParty::Unknown("future_party".into()), 10);
        wait.reason = Some(RunReason::Unknown("future_reason".into()));
        wait.person = Some(AwaitPerson::new(AwaitAction::SignIn));
        let waiting = WaitingSend::new("send-1", 9, wait);
        assert!(waiting.well_formed());
        let head = HeadMeta::empty(0, "inc-1").with_waiting_send(waiting.clone());
        assert!(head.snapshot_consistent());
        let encoded = serde_json::to_value(&head).unwrap();
        assert_eq!(encoded["waiting_send"]["send_id"], json!("send-1"));
        assert_eq!(
            serde_json::from_value::<HeadMeta>(encoded)
                .unwrap()
                .waiting_send,
            Some(waiting)
        );

        // An unknown enum string and an unknown member inside waiting_send
        // leave the rest of the head readable; extra members are ignored on
        // read like other lenient head objects.
        let mut raw = serde_json::to_value(HeadMeta::empty(0, "inc-1")).unwrap();
        raw["waiting_send"] = json!({
            "send_id": "send-2",
            "since_ms": 12,
            "future_member": {"x": 1},
            "awaits": {"party": "later_party", "reason": "later_reason", "since_ms": 11}
        });
        let decoded: HeadMeta = serde_json::from_value(raw).unwrap();
        let got = decoded.waiting_send.clone().unwrap();
        assert_eq!(got.send_id, "send-2");
        assert_eq!(got.awaits.party, AwaitParty::Unknown("later_party".into()));
        assert_eq!(
            got.awaits.reason,
            Some(RunReason::Unknown("later_reason".into()))
        );
        assert!(decoded.snapshot_consistent());
        // Awaiting's known members are kept on re-encode.
        assert_eq!(
            serde_json::to_value(&got).unwrap()["awaits"]["reason"],
            json!("later_reason")
        );

        // Absent and null both read as no waiting send; snapshot stays valid.
        for value in [None, Some(Value::Null)] {
            let mut raw = serde_json::to_value(HeadMeta::new(1, "inc-1", 1, 20)).unwrap();
            if let Some(value) = value {
                raw["waiting_send"] = value;
            }
            let decoded: HeadMeta = serde_json::from_value(raw).unwrap();
            assert_eq!(decoded.waiting_send, None);
            assert!(decoded.snapshot_consistent());
        }

        // Follows neighbours (fallback, last_run_spend_limit): a structurally
        // malformed optional object member fails HeadMeta decoding, the same
        // way a malformed fallback does.
        for bad_waiting in [
            json!({"since_ms": 1, "awaits": {"party": "runner", "since_ms": 1}}),
            json!({"send_id": 7, "since_ms": 1, "awaits": {"party": "runner", "since_ms": 1}}),
            json!({"send_id": "s", "since_ms": -1, "awaits": {"party": "runner", "since_ms": 1}}),
            json!({"send_id": "s", "since_ms": 1}),
            json!({"send_id": "s", "since_ms": 1, "awaits": {"party": "runner", "since_ms": 1, "attempt": 0}}),
        ] {
            let mut raw = serde_json::to_value(HeadMeta::empty(0, "inc-1")).unwrap();
            raw["waiting_send"] = bad_waiting.clone();
            assert!(
                serde_json::from_value::<HeadMeta>(raw).is_err(),
                "accepted malformed waiting_send {bad_waiting}"
            );
            raw = serde_json::to_value(HeadMeta::empty(0, "inc-1")).unwrap();
            raw["fallback"] = json!({"requested": 7});
            assert!(serde_json::from_value::<HeadMeta>(raw).is_err());
        }
    }

    #[test]
    fn send_reply_keeps_send_awaits_only_on_pending() {
        let reply: SendReply = serde_json::from_value(json!({
            "state": "pending",
            "send_awaits": {"party": "person", "reason": "auth_required", "since_ms": 1,
                            "person": {"action": "sign_in"}}
        }))
        .unwrap();
        assert_eq!(
            reply.send_state(),
            crate::send::SendState::parse(states::PENDING)
        );
        assert!(reply.send_awaits.as_ref().unwrap().well_formed());
        assert!(serde_json::from_value::<SendReply>(json!({
            "state": "not_delivered", "reason": "start_refused",
            "send_awaits": {"party": "person", "since_ms": 1}
        }))
        .is_err());
    }
}
