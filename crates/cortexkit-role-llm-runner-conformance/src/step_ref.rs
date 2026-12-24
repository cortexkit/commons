//! What the `ref` of a `delivered: {as: step, ref}` receipt names (`CONTRACT.md`
//! §9 and §9.7 in `cortexkit-role-llm-runner`): the `mid` that `session.read`
//! serves for one stored row.
//!
//! - A steer became a message of its own, so `ref` names that user message.
//! - A ride (a send that went out with a tool result, whose receipt carries
//!   `call_key`) wrote no message, so `ref` names the row that holds the
//!   result of that call.

use cortexkit_role_llm_runner::{
    ops,
    read::{role, ReadMessage},
    send::{Delivered, DeliveredAs, SendReply},
};
use serde_json::Value;

use crate::{
    cases::check_delivered_move,
    drive::{call, decode, expect_ok, send_status},
    route::RunnerRoute,
};

type Check = Result<(), String>;

/// `reply` is a step receipt for a steer, and its `ref` names the user message
/// on `messages` that holds `words`, the text that was steered in. `run_id` is
/// the run that the steer joined, when the case knows it: a `ref` that repeats
/// it gets a failure of its own.
///
/// `messages` must be read after the message was stored, so read them once the
/// run has ended.
pub(crate) fn expect_steer_ref(
    what: &str,
    reply: &SendReply,
    messages: &[ReadMessage],
    words: &str,
    run_id: Option<&str>,
) -> Check {
    let receipt = step(what, reply)?;
    let is_the_message = |row: &ReadMessage| {
        row.role.as_deref().is_none_or(|role| role == role::USER) && holds(&row.message, words)
    };
    let wanted = format!("the user message with the text {words:?}");
    let Some(reference) = receipt.r#ref.as_deref() else {
        return Err(format!(
            "{what} answered delivered as step without a ref: ref is required and names {wanted} \
             by the mid that session.read serves for it{}",
            served_as(messages, is_the_message)
        ));
    };
    expect_names(
        what,
        reference,
        messages,
        &wanted,
        is_the_message,
        &[(run_id.or(reply.run_id.as_deref()), "the id of the run")],
    )
}

/// `reply` is a step receipt for a ride, and its `ref` names the row on
/// `messages` that holds `result`, a text that only the result of the carrying
/// call contains.
///
/// A runner may leave `ref` out as long as it hasn't stored that row. `messages`
/// must be read before `reply` was asked for: a row that they already show was
/// stored by then, so `ref` is required.
pub(crate) fn expect_ride_ref(
    what: &str,
    reply: &SendReply,
    messages: &[ReadMessage],
    result: &str,
) -> Check {
    let receipt = step(what, reply)?;
    let Some(call_key) = receipt.call_key.as_deref() else {
        return Err(format!(
            "{what} answered {receipt:?} without a call_key: a send that went out with a tool \
             result names the carrying call from its first receipt on"
        ));
    };
    let is_the_carrier = |row: &ReadMessage| holds(&row.message, result);
    let wanted = format!("the row that holds the result of the carrying call {call_key}");
    let Some(reference) = receipt.r#ref.as_deref() else {
        if !messages.iter().any(is_the_carrier) {
            return Ok(());
        }
        return Err(format!(
            "{what} answered delivered as step without a ref, but the tool result is stored: ref \
             names {wanted} by the mid that session.read serves for it{}",
            served_as(messages, is_the_carrier)
        ));
    };
    expect_names(
        what,
        reference,
        messages,
        &wanted,
        is_the_carrier,
        &[
            (Some(call_key), "the call_key of the carrying call"),
            (reply.run_id.as_deref(), "the id of the run"),
        ],
    )
}

/// Check `first`, an answer to a ride whose carrying result `messages` already
/// showed, and that every later answer carries the same receipt: another
/// re-send of `request` and, when the runner declares `send_status`,
/// `session.send_status`.
pub(crate) async fn expect_settled_ride<R: RunnerRoute>(
    route: &R,
    first: &SendReply,
    request: &Value,
    declares_send_status: bool,
    messages: &[ReadMessage],
    result: &str,
) -> Check {
    expect_ride_ref("a re-send of the ride", first, messages, result)?;
    let what = "another re-send of the ride";
    let reply = call(route, ops::SESSION_SEND, request.clone()).await?;
    let mut later = vec![(what, decode::<SendReply>(what, expect_ok(what, reply)?)?)];
    if declares_send_status {
        let send_id = request["send_id"].as_str().ok_or("a ride has no send_id")?;
        let status = send_status(route, send_id).await?;
        later.push(("session.send_status of the ride", status));
    }
    for (what, reply) in &later {
        check_delivered_move(first.delivered.as_ref(), reply.delivered.as_ref())
            .map_err(|e| format!("{what}: {e}"))?;
        expect_ride_ref(what, reply, messages, result)?;
    }
    Ok(())
}

fn step<'a>(what: &str, reply: &'a SendReply) -> Result<&'a Delivered, String> {
    reply
        .delivered
        .as_ref()
        .filter(|receipt| receipt.r#as() == DeliveredAs::Step)
        .ok_or_else(|| {
            format!(
                "{what} answered delivered {:?}, not as step",
                reply.delivered
            )
        })
}

/// `reference` is the `mid` of a row on `messages` that `is_wanted` accepts.
/// `mistakes` lists ids that a runner may have put there instead, each with
/// its meaning, so that the failure can say which one it was.
fn expect_names(
    what: &str,
    reference: &str,
    messages: &[ReadMessage],
    wanted: &str,
    is_wanted: impl Fn(&ReadMessage) -> bool,
    mistakes: &[(Option<&str>, &str)],
) -> Check {
    let named = messages.iter().find(|row| row.mid == reference);
    if named.is_some_and(&is_wanted) {
        return Ok(());
    }
    let got = if let Some((_, meaning)) = mistakes.iter().find(|(id, _)| *id == Some(reference)) {
        format!("{meaning}, not the id of a stored row")
    } else if let Some(row) = named {
        format!(
            "the mid of another row (ordinal {}, role {})",
            row.ordinal,
            row.role.as_deref().unwrap_or("unknown")
        )
    } else {
        "an id that no row of session.read has".to_owned()
    };
    Err(format!(
        "{what} answered delivered as step with ref {reference:?}, which is {got}: ref names \
         {wanted} by the mid that session.read serves for it{}",
        served_as(messages, is_wanted)
    ))
}

/// The end of a failure: which `mid` was expected.
fn served_as(messages: &[ReadMessage], is_wanted: impl Fn(&ReadMessage) -> bool) -> String {
    match messages.iter().find(|row| is_wanted(row)) {
        Some(row) => format!(", here {:?}", row.mid),
        None => ", but session.read serves no such row".to_owned(),
    }
}

/// Whether a string anywhere in `value` holds `words`. The suite's texts end in
/// a number, so a match that goes on with another digit is a different text:
/// `prompt-1` is not in `prompt-12`.
fn holds(value: &Value, words: &str) -> bool {
    match value {
        Value::String(text) => text.match_indices(words).any(|(at, _)| {
            !text[at + words.len()..].starts_with(|next: char| next.is_ascii_digit())
        }),
        Value::Array(items) => items.iter().any(|item| holds(item, words)),
        Value::Object(members) => members.values().any(|member| holds(member, words)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortexkit_role_llm_runner::send::delivered_as;
    use serde_json::json;

    const STEER: &str = "cf-prompt-1";
    const RESULT: &str = "cf-call-3-result";

    fn row(ordinal: u64, mid: &str, role: &str, text: &str) -> ReadMessage {
        ReadMessage::new(ordinal, mid, json!({ "text": text })).with_role(role)
    }

    /// The assistant repeats the steered words, and a later message has a text
    /// that starts like them.
    fn transcript() -> Vec<ReadMessage> {
        vec![
            row(1, "m-1", role::USER, "opening"),
            row(2, "m-2", role::TOOL, RESULT),
            row(3, "m-3", role::USER, STEER),
            row(4, "m-4", role::ASSISTANT, STEER),
            row(5, "m-5", role::USER, "cf-prompt-12"),
        ]
    }

    fn reply(receipt: Delivered) -> SendReply {
        SendReply::new("finished")
            .with_run_id("run-7")
            .with_delivered(receipt)
    }

    fn steer(reference: &str) -> Result<(), String> {
        let reply = reply(Delivered::new(delivered_as::STEP).with_ref(reference));
        expect_steer_ref("the steer", &reply, &transcript(), STEER, Some("run-7"))
    }

    #[test]
    fn a_steer_ref_is_the_mid_of_its_user_message() {
        assert_eq!(steer("m-3"), Ok(()));
        for (wrong, says) in [
            ("run-7", "\"run-7\", which is the id of the run"),
            ("row-3", "\"row-3\", which is an id that no row"),
            ("", "\"\", which is an id that no row"),
            ("m-1", "\"m-1\", which is the mid of another row"),
            ("m-4", "(ordinal 4, role assistant)"),
            ("m-5", "\"m-5\", which is the mid of another row"),
        ] {
            let error = steer(wrong).unwrap_err();
            assert!(error.contains(says), "{wrong}: {error}");
            assert!(error.ends_with("here \"m-3\""), "{wrong}: {error}");
        }
    }

    #[test]
    fn a_steer_receipt_needs_a_ref_even_when_its_message_is_missing() {
        let without = reply(Delivered::new(delivered_as::STEP));
        for messages in [transcript(), Vec::new()] {
            let error = expect_steer_ref("the steer", &without, &messages, STEER, None);
            assert!(error.unwrap_err().contains("without a ref"));
        }
    }

    #[test]
    fn a_ride_ref_is_the_mid_of_the_row_with_the_carrying_result() {
        let ride = |reference: &str| {
            reply(
                Delivered::new(delivered_as::STEP)
                    .with_ref(reference)
                    .with_call_key("key-3"),
            )
        };
        let check = |reply: &SendReply| expect_ride_ref("the ride", reply, &transcript(), RESULT);
        assert_eq!(check(&ride("m-2")), Ok(()));
        for (wrong, says) in [
            ("key-3", "is the call_key of the carrying call"),
            ("run-7", "is the id of the run"),
            ("m-3", "is the mid of another row"),
        ] {
            let error = check(&ride(wrong)).unwrap_err();
            assert!(error.contains(says), "{wrong}: {error}");
        }
        let keyless = reply(Delivered::new(delivered_as::STEP).with_ref("m-2"));
        assert!(check(&keyless).unwrap_err().contains("without a call_key"));
    }

    #[test]
    fn a_ride_ref_may_be_missing_only_until_the_result_is_stored() {
        let early = reply(Delivered::new(delivered_as::STEP).with_call_key("key-3"));
        let before = &transcript()[..1];
        assert_eq!(expect_ride_ref("the ride", &early, before, RESULT), Ok(()));
        let error = expect_ride_ref("the ride", &early, &transcript(), RESULT).unwrap_err();
        assert!(error.contains("the tool result is stored"), "{error}");
    }
}
