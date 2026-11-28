use cortexkit_role_llm_runner::{
    read::ToolCallAttribution,
    tool_calls::RunToolCall,
    tool_routes::{self, ToolRoutes},
};
use cortexkit_role_tool_provider::{call::SchemaPin, catalog::CatalogTool};
use serde_json::{json, Value};

fn samples() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/tool-routes.json"
    ))
    .unwrap()
}

fn routes(samples: &Value) -> ToolRoutes {
    serde_json::from_value(samples["plan"]["tool_items"][0]["routes"].clone()).unwrap()
}

#[test]
fn tool_routes_admission_refuses_every_shape_and_schema_clash() {
    let samples = samples();
    let valid = &samples["plan"];
    tool_routes::check_plan(valid, true).unwrap();
    let undeclared = samples["undeclared"]["error"]["detail"]["field"]
        .as_str()
        .unwrap();
    assert_eq!(
        tool_routes::check_plan(valid, false),
        Err(undeclared.into())
    );
    let field = samples["shape_error"]["detail"]["field"].as_str().unwrap();
    for sample in samples["refused"].as_array().unwrap() {
        let mut plan = valid.clone();
        let routes = plan["tool_items"][0]["routes"].as_object_mut().unwrap();
        if let Some(patch) = sample["patch"].as_object() {
            routes.extend(patch.clone());
        }
        if let Some(remove) = sample["remove"].as_str() {
            routes.remove(remove);
        }
        assert_eq!(
            tool_routes::check_plan(&plan, true),
            Err(field.into()),
            "{}",
            sample["rule"]
        );
    }
    for bad in [Value::Null, json!(false), json!([])] {
        let mut plan = valid.clone();
        plan["tool_items"][0]["routes"] = bad;
        assert_eq!(tool_routes::check_plan(&plan, true), Err(field.into()));
    }
    let routes = routes(&samples);
    let clash: CatalogTool = serde_json::from_value(samples["clash"]["tool"].clone()).unwrap();
    let clash_field = samples["clash"]["error"]["detail"]["field"]
        .as_str()
        .unwrap();
    assert!(routes.offered(&clash));
    assert_eq!(
        routes.check_schema(&clash.input_schema, 0),
        Err(clash_field.into())
    );
    let unmarked: CatalogTool =
        serde_json::from_value(samples["unmarked"]["tool"].clone()).unwrap();
    assert_eq!(unmarked.input_schema, clash.input_schema);
    assert!(!routes.offered(&unmarked));
    let mut boundary = routes.clone();
    boundary.argument = format!("a{}", "_".repeat(31));
    boundary.description = "é".repeat(256);
    boundary.values[0].value = "é".repeat(32);
    assert!(boundary.valid());
    boundary.description.push('x');
    assert!(!boundary.valid());
}

#[test]
fn tool_routes_offered_definition_and_stripped_dispatch_are_pinned() {
    let samples = samples();
    let routes = routes(&samples);
    let marked: CatalogTool = serde_json::from_value(samples["marked"]["tool"].clone()).unwrap();
    let pin = SchemaPin::parse(samples["dispatch"]["schema_pin"].as_str().unwrap()).unwrap();
    assert_eq!(pin.schema_digest, marked.schema_digest);
    for (key, should_offer) in [("marked", true), ("unmarked", false)] {
        let sample = &samples[key];
        let tool: CatalogTool = serde_json::from_value(sample["tool"].clone()).unwrap();
        assert_eq!(
            cortexkit_role_tool_provider::catalog::schema_digest(&tool.input_schema).unwrap(),
            tool.schema_digest
        );
        assert_eq!(routes.offered(&tool), should_offer, "{key}");
        let rendered = if routes.offered(&tool) {
            routes.check_schema(&tool.input_schema, 0).unwrap();
            routes.offer(&tool.input_schema)
        } else {
            tool.input_schema
        };
        assert_eq!(rendered, sample["offered_schema"], "{key}");
    }
    let mut paired = routes.clone();
    paired.values.remove(0);
    assert_eq!(
        paired.offer(&marked.input_schema),
        samples["marked"]["offered_schema"]
    );
    let original = samples["model_arguments"].clone();
    let (target, stripped, fact) = routes.dispatch("aft", &original).unwrap();
    assert_eq!(json!(target), samples["dispatch"]["provider"]);
    assert_eq!(stripped, samples["dispatch"]["arguments"]);
    assert_eq!(
        serde_json::to_value(&fact).unwrap(),
        samples["read"]["tool_route"]
    );
    let fact = fact.unwrap();
    assert_eq!(
        json!({"type": "text", "text": ToolRoutes::ran_on_text(&fact.value)}),
        samples["ran_on_part"]
    );
    assert_eq!(original["machine"], "laptop");
    let (target, args, fact) = routes
        .dispatch("aft", &json!({"path":"notes.txt"}))
        .unwrap();
    assert_eq!(target, "aft");
    assert_eq!(args, json!({"path":"notes.txt"}));
    assert!(fact.is_none());
    let read: ToolCallAttribution = serde_json::from_value(samples["read"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), samples["read"]);
    let call = RunToolCall::new("model-call-1", "read", stripped, "succeeded", 1)
        .with_dispatched_to(read.dispatched_to.unwrap())
        .with_tool_route(read.tool_route.unwrap());
    let encoded = serde_json::to_value(&call).unwrap();
    assert_eq!(encoded["tool_route"], samples["read"]["tool_route"]);
    assert_eq!(
        serde_json::from_value::<RunToolCall>(encoded).unwrap(),
        call
    );
}

#[test]
fn tool_routes_default_provider_selection_strips_argument_without_route_fact() {
    let samples = samples();
    let routes = routes(&samples);
    let default = samples["plan"]["tool_items"][0]["provider"]
        .as_str()
        .unwrap();
    let selection = &samples["default_dispatch"];
    let (target, stripped, fact) = routes
        .dispatch(default, &selection["model_arguments"])
        .unwrap();
    assert_eq!(target, default);
    assert_eq!(stripped, selection["arguments"]);
    assert_eq!(fact, None);
    let id = selection["read"]["tool_call_id"].as_str().unwrap();
    let read = ToolCallAttribution::new(id).with_dispatched_to(&target);
    assert_eq!(serde_json::to_value(read).unwrap(), selection["read"]);
    let call = RunToolCall::new(id, "read", stripped, "succeeded", 1).with_dispatched_to(target);
    let encoded = serde_json::to_value(call).unwrap();
    assert!(encoded.get("tool_route").is_none());
}

#[test]
fn tool_routes_invalid_values_refuse_dispatch_and_render_model_error() {
    let samples = samples();
    let routes = routes(&samples);
    for sample in samples["invalid_calls"].as_array().unwrap() {
        let arguments = &sample["arguments"];
        assert!(routes.dispatch("aft", arguments).is_err());
        assert_eq!(
            routes.unknown_value_text(&arguments[&routes.argument]),
            sample["text"]
        );
    }
}
