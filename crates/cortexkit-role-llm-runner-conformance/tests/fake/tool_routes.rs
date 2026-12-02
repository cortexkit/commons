//! The fake runner's routed dispatch and the scripted providers' request log.

use super::{json, Map, ScriptedToolOutcome, Sess, Value, World, SCRIPTED_TOOL, TOOL_MODULE};
use cortexkit_role_llm_runner::tool_routes::ToolRoutes;
use cortexkit_role_tool_provider::call::{step_body, CallStep, STEP_FIELD};
use std::{collections::BTreeMap, sync::Mutex};

pub(super) type ProviderCalls = Mutex<BTreeMap<String, Vec<(String, Value)>>>;

#[derive(Clone, Copy, Debug)]
pub enum CallStepDefect {
    WrongIndex,
    CrossProviderEarlier,
    DoneOutsideEarlier,
}

pub(super) fn plan_fields(routes: &Value) -> Map<String, Value> {
    Map::from_iter([(
        "plan".into(),
        json!({"tools":[SCRIPTED_TOOL], "tool_items":[{
            "provider":TOOL_MODULE, "preset":"default", "routes":routes
        }]}),
    )])
}

pub(super) fn dispatch(
    world: &World,
    session: &str,
    sess: &Sess,
    item: &Value,
    key: &str,
) -> Result<Option<Value>, ScriptedToolOutcome> {
    let routes: ToolRoutes = serde_json::from_value(item["routes"].clone()).unwrap();
    let default = item["provider"].as_str().unwrap();
    let route = |args| routes.dispatch(default, args).unwrap();
    let (provider, arguments, _) = route(&sess.calls[key].arguments);
    let (message, index) = sess
        .messages
        .iter()
        .find_map(|message| {
            message
                .calls
                .iter()
                .position(|candidate| candidate == key)
                .map(|index| (message, index))
        })
        .unwrap();
    let mut earlier = Vec::new();
    let mut done = Vec::new();
    for (index, sibling) in message.calls[..index].iter().enumerate() {
        let call = &sess.calls[sibling];
        if !call.denied && route(&call.arguments).0 == provider {
            earlier.push(index as u32);
            if call.result {
                done.push(index as u32);
            }
        }
    }
    let mut body = step_body(
        json!({"name":SCRIPTED_TOOL,"arguments":arguments,"call_key":key}),
        &CallStep::new(&message.mid, index as u32, earlier, done),
    )
    .unwrap();
    if index == 2 {
        match world.defects.call_step {
            Some(CallStepDefect::WrongIndex) => body[STEP_FIELD]["index"] = json!(3),
            Some(CallStepDefect::CrossProviderEarlier) => {
                body[STEP_FIELD]["earlier"] = json!([0, 1]);
            }
            Some(CallStepDefect::DoneOutsideEarlier) => body[STEP_FIELD]["done"] = json!([1]),
            None => {}
        }
    }
    receive(world, session, provider, body)
}

fn receive(
    world: &World,
    session: &str,
    provider: String,
    body: Value,
) -> Result<Option<Value>, ScriptedToolOutcome> {
    let marker = body["arguments"]["marker"].clone();
    world
        .tool_route_calls
        .lock()
        .unwrap()
        .entry(session.to_owned())
        .or_default()
        .push((provider, body));
    // The marker still identifies the scripted result after routing strips
    // the selector from the provider's arguments.
    let scripted_arguments = world.scripts.lock().unwrap()[session]
        .tool_calls()
        .find(|call| call.arguments["marker"] == marker)
        .unwrap()
        .arguments
        .clone();
    world.dispatch_tool(&scripted_arguments)
}
