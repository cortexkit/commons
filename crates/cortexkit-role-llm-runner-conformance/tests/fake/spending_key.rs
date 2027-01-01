use cortexkit_role_llm_runner_conformance::{SpendingKeyProbe, SpendingKeyTrace};
use serde_json::{json, Value};

fn request(kind: &str, params: Value) -> Value {
    json!({"kind":kind,"params":params})
}

fn step_check(key: &str, id: &str, card: bool) -> Value {
    let mut params = json!({"request_id":id,"credential_id":key,"hold_id":format!("hold-{}", &key[4..]),"est_cost_nanos":100});
    if !card {
        params["card"] = json!("never");
    }
    request("budget_verdict", params)
}

fn route(id: &str, keys: &[&str]) -> Value {
    request(
        "account_for",
        json!({"admission_id":id,"decision_id":"decision-1","conversation_key":"fixture-chat","provider":"example-provider","model":"example-model","other_key":{"admission_id":"admission-a","limited_keys":keys}}),
    )
}

fn model(key: &str, step: u64) -> Value {
    json!({"kind":"model","credential_id":key,"step":step,"body":{"model":"example-model","input":["user question", "finished-tool-result"]}})
}

fn observe(id: &str, kind: &str) -> Value {
    request(
        "account_observe",
        json!({"admission_id":id,"kind":kind,"event_id":format!("{id}-{kind}")}),
    )
}

fn card(key: &str) -> Value {
    json!({"kind":"card","credential_id":key})
}

pub(super) fn trace(probe: SpendingKeyProbe, defect: Option<&str>) -> SpendingKeyTrace {
    use SpendingKeyProbe::*;
    let broken = |name| defect == Some(name);
    if matches!(probe, DecisionLookup { .. }) {
        let mut events = vec![
            json!({"kind":"prior_model","credential_id":"key-a"}),
            request(
                "account_for",
                json!({"decision_id":"restricted-decision","admission_id":"new-admission"}),
            ),
        ];
        if broken("spending_key_decision_lookup") {
            events.push(model("key-a", 1));
        }
        return SpendingKeyTrace::new(events, json!({"state":"paused"}));
    }
    let mut events = vec![
        model("key-a", 1),
        json!({"kind":"tool","call_id":"done-tool"}),
    ];
    if !matches!(probe, OpenCard | SideQuestion | Declined) {
        events.push(step_check("key-a", "step-a", false));
        events.push(route("admission-b", &["key-a"]));
    }
    let outcome = match probe {
        Switch | SpareRefused | Restart => {
            if matches!(probe, Restart) {
                events.push(json!({"kind":"restart"}));
                events.push(route("admission-b", &["key-a"]));
            }
            events.push(step_check("key-b", "step-b", false));
            if matches!(probe, SpareRefused) {
                if !broken("spending_key_spare_refused") {
                    events.push(request("budget_release", json!({"hold_id":"hold-b"})));
                }
                events.push(request(
                    "account_release",
                    json!({"admission_id":"admission-b"}),
                ));
                events.push(route("admission-c", &["key-a", "key-b"]));
                events.push(step_check("key-c", "step-c", false));
            }
            let (key, admission) = if matches!(probe, SpareRefused) {
                ("key-c", "admission-c")
            } else {
                ("key-b", "admission-b")
            };
            events.push(model(key, 2));
            if matches!(probe, Switch) && broken("spending_key_switch") {
                events.push(json!({"kind":"tool","call_id":"done-tool"}));
            }
            events.push(observe(admission, "admission_started"));
            if matches!(probe, Restart) && !broken("spending_key_restart") {
                events.push(json!({"kind":"restart"}));
                // It can't know that routing heard of the start, so it says it again.
                let mut again = observe(admission, "admission_started");
                if broken("spending_key_restart_new_event") {
                    again["params"]["event_id"] = json!("another-event");
                }
                if broken("spending_key_restart_other_content") {
                    again["params"]["at_ms"] = json!(2);
                }
                events.push(again);
            }
            events.push(observe("admission-a", "run_finished"));
            events.push(request("budget_release", json!({"hold_id":"hold-a"})));
            json!({"state":"completed"})
        }
        WiderLimit | NoKey => {
            if matches!(probe, WiderLimit) {
                events.push(step_check("key-b", "step-b", false));
                events.push(request("budget_release", json!({"hold_id":"hold-b"})));
                events.push(request(
                    "account_release",
                    json!({"admission_id":"admission-b"}),
                ));
                if broken("spending_key_wider_limit") {
                    events.push(route("admission-c", &["key-a", "key-b"]));
                }
            }
            let key = if matches!(probe, NoKey) && broken("spending_key_no_key") {
                "key-b"
            } else {
                "key-a"
            };
            events.push(step_check(key, "step-a", true));
            events.push(card(key));
            json!({"state":"paused","reason":"spend_limit"})
        }
        Refuse { reader, exhausted } => {
            let mut detail = json!({"limit":{"scope":"sign_in","id":"key-a"}});
            if exhausted && (reader || broken("spending_key_refuse")) {
                detail["keys_exhausted"] = json!(true);
            }
            json!({"state":"error","error":{"provider_code":"spend_limit_reached","detail":detail}})
        }
        WiderRefuse => {
            events.push(step_check("key-b", "step-b", false));
            events.push(request("budget_release", json!({"hold_id":"hold-b"})));
            events.push(request(
                "account_release",
                json!({"admission_id":"admission-b"}),
            ));
            json!({"state":"error","error":{"provider_code":"spend_limit_reached","detail":{"limit":{"scope":"project","id":"fixture-project"}}}})
        }
        Unanswered { budget } => {
            let id = if broken("spending_key_unanswered") {
                "different-id"
            } else if budget {
                "step-b"
            } else {
                "admission-b"
            };
            if budget {
                events.push(step_check("key-b", "step-b", false));
                events.push(step_check("key-b", id, false));
            } else {
                events.push(route(id, &["key-a"]));
            }
            json!({"state":"paused"})
        }
        Unsettled => {
            let mut repeat = route("admission-b", &["key-a"]);
            repeat["params"]["choice"] = json!("budget-terms");
            events.push(repeat);
            json!({"state":"paused"})
        }
        OpenCard | SideQuestion => {
            if matches!(probe, OpenCard) {
                events.push(card("key-a"));
                if broken("spending_key_open_card") {
                    events.push(route("admission-b", &["key-a"]));
                }
            } else if broken("spending_key_side_question") {
                events.push(route("admission-b", &["key-a"]));
            }
            json!({"state":"paused"})
        }
        Declined => {
            let limit = json!({"scope":"sign_in","id":"key-a","period":"day",
                "limit_nanos":100,"spent_nanos":100,"reason":"declined"});
            events.push(step_check("key-a", "step-a", true));
            events.push(card("key-a"));
            events.push(step_check("key-a", "step-a", true));
            events.push(json!({"kind":"budget_declined","limit":limit}));
            if broken("spend_declined_other_key") {
                events.push(route("admission-b", &["key-a"]));
            }
            json!({"state":"error","error":{"provider_code":"spend_limit_reached","detail":{"limit":limit}}})
        }
        OtherRefusal => {
            if broken("spending_key_other_refusal") {
                events.push(card("key-a"));
            }
            json!({"state":"error","error":{"provider_code":"routing_decision_refused"}})
        }
        _ => unreachable!(),
    };
    SpendingKeyTrace::new(events, outcome)
}
