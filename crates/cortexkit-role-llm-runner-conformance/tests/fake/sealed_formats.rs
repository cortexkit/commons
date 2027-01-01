//! Format names of sealed parts, on describe, the head and an idle freeze.

use super::*;
use cortexkit_role_llm_runner::{
    harness_move::{HarnessMove, Model},
    sealed::{
        Formats, FreezeAnswer, FreezeDestination, FreezeRequest, FreezeSealedAnswer,
        FreezeSealedRequest, FreezeThrough, PartRef, SealedHistory, SealedPart, SealedThrough,
        SealingProgress,
    },
};

const OWN: &str = "maple";
const OTHER: &str = "cedar";

fn formats(entries: &[(&str, &[&str])]) -> Formats {
    entries
        .iter()
        .map(|(store, names)| {
            (
                (*store).to_owned(),
                names.iter().map(|name| (*name).to_owned()).collect(),
            )
        })
        .collect()
}

fn needed(fault: Option<&str>) -> Formats {
    let mut needed = formats(&[(OTHER, &["row/v1"]), (OWN, &["row/v4", "tool.output/v2"])]);
    match fault {
        Some("own_store_left_out") => needed.remove(OWN),
        Some("part_store_left_out") => needed.remove(OTHER),
        _ => None,
    };
    needed
}

pub(super) fn describe(module: &Module, describe: RoleDescribe) -> RoleDescribe {
    let mut member = SealedHistory::new(OWN, vec![OWN.into(), OTHER.into()]);
    let mut readable = formats(&[
        (OTHER, &["row/v1"]),
        (OWN, &["row/v3", "row/v4", "tool.output/v2"]),
    ]);
    match module.world.defects.sealed_formats {
        Some("describe_without_formats") => {}
        fault => {
            if fault == Some("describe_store_left_out") {
                readable.remove(OTHER);
            }
            member = member.with_formats(readable);
        }
    }
    describe
        .with_sealed_history(member)
        .with_harness_move(HarnessMove::new(vec!["host".into()], vec![]))
}

pub(super) fn head(module: &Module, head: HeadMeta) -> HeadMeta {
    match module.world.defects.sealed_formats {
        Some("head_without_formats") => head,
        fault => head.with_sealed_formats(needed(fault)),
    }
}

/// The first request still seals. Its repetition finds the session idle.
pub(super) fn freeze(module: &Module, stamp: &RouteStamp, session: &str, params: Value) -> Reply {
    let Ok(request) = serde_json::from_value::<FreezeRequest>(params) else {
        return invalid("params");
    };
    let sessions = module.sessions.lock().unwrap();
    let Some(sess) = sessions
        .get(session)
        .filter(|sess| sess.owner == stamp.principal)
    else {
        return refuse(errors::HARNESS_MOVE_NOT_PERMITTED, None);
    };
    let mut moves = module.world.moves.lock().unwrap();
    if moves.insert(session.to_owned(), request.move_id).is_none() {
        let mut answer = FreezeAnswer::new(false, 0);
        answer.sealing = Some(SealingProgress::new(1, 2));
        return respond(answer);
    }
    let part = |store: &str, first: u64, tag_before: u64| {
        SealedPart::new(
            PartRef::new(store, "part-of-chat", "generation-1"),
            "checkpoint",
            first,
            tag_before,
            SealedThrough::new(first, format!("sealed-{first}"), tag_before + 1),
        )
    };
    let fault = module.world.defects.sealed_formats;
    let mut again = needed(fault);
    // The order of the names means nothing.
    again.values_mut().for_each(|names| names.reverse());
    if fault == Some("freeze_names_more") {
        again.get_mut(OWN).unwrap().push("row/v5".into());
    }
    if fault == Some("freeze_names_less") {
        again.get_mut(OWN).unwrap().pop();
    }
    let mut sealed = FreezeSealedAnswer::new(vec![part(OTHER, 1, 0), part(OWN, 2, 1)], true);
    if fault != Some("freeze_without_formats") {
        sealed = sealed.with_formats(again);
    }
    let mut answer = FreezeAnswer::new(true, 0);
    answer.through = sess
        .messages
        .last()
        .map(|last| FreezeThrough::new(&last.mid, last.ordinal));
    if module.world.serves(groups::SEALED_FIRST) {
        if let Some(first) = sess.messages.first() {
            let last = sess
                .messages
                .iter()
                .take_while(|row| row.run_id == first.run_id)
                .last()
                .unwrap_or(first);
            let part = SealedPart::new(
                PartRef::new(OWN, "part-of-chat", "generation-1"),
                "checkpoint",
                first.ordinal,
                0,
                SealedThrough::new(last.ordinal, &last.mid, 0),
            );
            sealed.parts = vec![part];
            sealed_first::install(module, session, last.ordinal);
        }
    }
    answer.sealed = Some(sealed);
    respond(answer)
}

pub(super) fn abort(module: &Module, session: &str) -> Reply {
    module.world.moves.lock().unwrap().remove(session);
    respond(json!({}))
}

pub(super) fn prepare(subject: &FakeSubject) -> Option<FreezeSealedRequest> {
    (subject.defects.sealed_formats != Some("no_hook")).then(|| {
        FreezeSealedRequest::new(
            FreezeDestination::new(
                "other-host",
                Model::new("example".into(), "example/model".into()),
            ),
            None,
        )
    })
}
