//! Wrong `ref`s on step receipts. The faithful runner answers the `mid` of the
//! row it stored, so these faults only replace a `ref` that is right.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepRefFault {
    /// A steer's receipt names the run it joined, not its message.
    SteerRunId,
    /// A steer's receipt names the session's first message, not its own.
    SteerOtherRow,
    /// A ride's receipt names the carrying call by its `call_key`, not the row
    /// that holds its result.
    RideCallKey,
    /// A ride's receipt never gets a `ref`, although the result is stored.
    RideMissing,
    /// A ride's receipt names the right row once and another row afterwards.
    RideChanges,
}

/// Break the receipt in `reply`, the answer to a send that went into run
/// `run_id`, when the configured fault is about it. `answered_before` says
/// whether an earlier answer to that send already carried its final receipt.
pub(super) fn apply(
    fault: Option<StepRefFault>,
    sess: &Sess,
    run_id: &str,
    answered_before: bool,
    reply: &mut Reply,
) {
    let (Some(fault), Reply::Response(body)) = (fault, reply) else {
        return;
    };
    let Some(receipt) = body
        .get_mut("delivered")
        .filter(|receipt| receipt["as"] == delivered_as::STEP)
    else {
        return;
    };
    let first_row = json!(sess.messages[0].mid);
    match (fault, receipt.get("call_key").cloned()) {
        (StepRefFault::SteerRunId, None) => receipt["ref"] = json!(run_id),
        (StepRefFault::SteerOtherRow, None) => receipt["ref"] = first_row,
        (StepRefFault::RideCallKey, Some(call_key)) => receipt["ref"] = call_key,
        (StepRefFault::RideMissing, Some(_)) => {
            receipt.as_object_mut().unwrap().remove("ref");
        }
        (StepRefFault::RideChanges, Some(_)) if answered_before => receipt["ref"] = first_row,
        _ => {}
    }
}
