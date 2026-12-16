//! Admission and narrowly scoped defects for the reply method cases.

use super::{invalid, Module, Reply};
use serde_json::{Map, Value};

pub(super) use cortexkit_role_llm_runner::reply_method::ReplyMethod;

pub(super) fn fault(module: &Module) -> Option<&'static str> {
    let (case, fault) = module.world.defects.reply_method?;
    (*module.world.current_case.lock().unwrap() == Some(case)).then_some(fault)
}

pub(super) fn admit(module: &Module, plan: &Map<String, Value>) -> Option<Reply> {
    if matches!(fault(module), Some("accept_plan")) {
        return None;
    }
    cortexkit_role_llm_runner::reply_method::check_plan(plan, &module.world.groups)
        .err()
        .map(invalid)
}
