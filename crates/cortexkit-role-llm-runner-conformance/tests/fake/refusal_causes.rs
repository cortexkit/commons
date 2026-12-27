use cortexkit_role_llm_runner::{
    causes::{CauseThing, LlmRunnerCause},
    errors, ops,
};
use serde_json::{json, Value};
use subc_protocol::ErrorBody;

use super::{FakeRoute, Reply};

pub(super) const UNAVAILABLE_MODEL: &str = "fixture-unavailable-model";

pub(super) fn refuse(route: &FakeRoute, method: &str, params: &Value) -> Option<Reply> {
    let opted_in = route.refusal_consumer?;
    if method != ops::SESSION_SEND || params["model"] != UNAVAILABLE_MODEL {
        return None;
    }
    let mode = route.module.world.defects.refusal_causes;
    let defect = if opted_in { mode } else { None };
    if defect == Some("accepted") {
        return Some(Reply::Response(json!({"state": "pending"})));
    }
    let code = if defect == Some("changed_code") {
        errors::PROVIDER_NOT_SIGNED_IN
    } else {
        errors::MODEL_UNKNOWN
    };
    let message = if defect == Some("changed_message") {
        "Select another model."
    } else {
        "The chosen model is not available."
    };
    let mut error = ErrorBody::new(code, message);

    if (opted_in && defect != Some("missing")) || mode == Some("control_has_causes") {
        const MODEL: CauseThing = CauseThing::from_static(UNAVAILABLE_MODEL);
        let model = MODEL;
        let cause = LlmRunnerCause::ModelMissing {
            model,
            provider: None,
        }
        .cause();
        let mut first = serde_json::to_value(cause).unwrap();
        let entries = match defect {
            Some("foreign_first") => json!([
                {"code": "provider_missing", "group": "not_found", "module": "fixture-catalog"},
                first
            ]),
            Some("unlisted_code") => {
                first["code"] = json!("model_removed_from_registry");
                json!([first])
            }
            Some("missing_model") => {
                first.as_object_mut().unwrap().remove("values");
                json!([first])
            }
            _ => json!([first]),
        };
        error.detail = Some(json!({"causes": entries}));
    }
    Some(Reply::Error(error))
}
