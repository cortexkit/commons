//! The stamp of each reply's end-of-turn word, and the plan in force on the
//! head, with narrowly scoped defects for the kit's own tests.

use super::{Module, Msg, Sess, World};
use cortexkit_role_llm_runner::{
    capabilities as groups,
    turn_end_stamp::{PlanReply, TurnEndStamp},
};

pub(super) fn fault(world: &World) -> Option<&'static str> {
    let (case, fault) = world.defects.turn_end_stamp?;
    (*world.current_case.lock().unwrap() == Some(case)).then_some(fault)
}

/// What the plan in force says, or `None` when no plan is in force or the
/// group isn't declared.
pub(super) fn in_force(world: &World, sess: &Sess) -> Option<TurnEndStamp> {
    (world.serves(groups::TURN_END_STAMP) && sess.plan_digest.is_some())
        .then(|| stamp(sess.change.applied_turn_end_word.as_deref()))
}

pub(super) fn stamp(word: Option<&str>) -> TurnEndStamp {
    word.map_or(TurnEndStamp::NoWord, |word| {
        TurnEndStamp::Word(word.to_owned())
    })
}

/// The stamp that a display row or a read entry of `message` serves.
pub(super) fn served(world: &World, sess: &Sess, message: &Msg) -> Option<TurnEndStamp> {
    let stored = message.turn_end_word.clone();
    match fault(world) {
        Some("omit") => None,
        Some("omit_null") => stored.filter(|stamp| stamp.word().is_some()),
        Some("todays_word") => stored.and_then(|_| in_force(world, sess)),
        Some("every_role") => in_force(world, sess),
        _ => stored,
    }
}

/// [`served`] on a read, which has to opt in.
pub(super) fn read(
    world: &World,
    sess: &Sess,
    message: &Msg,
    opted_in: bool,
) -> Option<TurnEndStamp> {
    (opted_in || fault(world) == Some("without_opt_in"))
        .then(|| served(world, sess, message))
        .flatten()
}

pub(super) fn plan_reply(module: &Module, sess: &Sess) -> Option<PlanReply> {
    let mut reply = PlanReply::default();
    reply.turn_end_word = Some(in_force(&module.world, sess)?);
    reply.reply_method = sess.change.applied_reply_method;
    match fault(&module.world) {
        Some("head_omits_null") => {
            reply.turn_end_word = reply.turn_end_word.filter(|stamp| stamp.word().is_some());
        }
        Some("head_serves_pending") => {
            if let Some((word, method)) = sess.change.pending_reply() {
                reply.turn_end_word = Some(stamp(word));
                reply.reply_method = method;
            }
        }
        _ => {}
    }
    Some(reply)
}
