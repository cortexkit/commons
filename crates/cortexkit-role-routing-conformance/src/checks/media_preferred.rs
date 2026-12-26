//! Engines on this computer in `route.select`: the ones that their provider puts first, and
//! what holds for the others.

use super::select_media::{entry, request, selected, MEDIA};
use super::*;
use crate::wire::select_engine as engine;

const PROVIDER: &str = fixture::SUBSCRIPTION_PROVIDER;
/// An hour is longer than any check runs.
const PAUSE_MS: u64 = 3_600_000;

fn listing(principal: &str, engines: Vec<Value>, preferred: Option<Value>) -> CatalogModule {
    let mut slot = json!({"engines":engines});
    if let Some(preferred) = preferred {
        slot["preferred"] = preferred;
    }
    CatalogModule {
        principal: principal.into(),
        nonce_verified: true,
        role_declarations: [(engine::ROLE_DECLARATIONS_KEY.into(), slot)].into(),
    }
}

fn listed(model: &str) -> Value {
    json!({"kind":"transcribe","provider":PROVIDER,"model":model})
}

fn key(model: &str) -> String {
    format!("{PROVIDER}/{model}")
}

fn with(model: &str, local: bool, fact: &str, value: Value) -> Value {
    let mut engine = entry(model, local);
    engine[fact] = value;
    engine
}

fn word_list(model: &str, local: bool) -> Value {
    with(model, local, "bias_limit", json!({"unit":"phrase","max":3}))
}

async fn expect<R: RoutingRoute>(route: &R, params: &Value, model: &str, why: &str) -> Check {
    let answer = selected(route, params)
        .await
        .map_err(|error| format!("{why}: {error}"))?;
    if answer["engine"]["model"] != model {
        return Err(format!("{why}: got {}, not {model}", answer["engine"]));
    }
    Ok(())
}

impl<S: RoutingSubject> Suite<'_, S> {
    async fn media_slot(&self, engines: Vec<Value>, preferred: Option<Value>) -> Check {
        self.subject
            .configure_catalog_declarations(&[listing(MEDIA, engines, preferred)])
            .await
    }

    async fn media_grades(&self, grades: &[(&str, u64)]) -> Check {
        let mut facts = crate::SelectionFacts::new();
        for (model, grade) in grades {
            let mut media = crate::MediaRouteFacts::new();
            media.grade = Some(*grade);
            facts.media.insert(key(model), media);
        }
        self.subject.configure_selection_facts(&facts).await
    }

    async fn media_costs(&self, costs: &[(&str, u64)]) -> Check {
        let facts: Vec<_> = costs
            .iter()
            .map(|(model, cost)| {
                crate::EngineFacts::new(engine::Kind::Transcribe, PROVIDER, *model).with_cost(*cost)
            })
            .collect();
        self.subject.configure_engine_facts(&facts).await
    }

    pub(super) async fn media_preferred_check(
        &self,
        name: &str,
        route: &S::Route,
        describe: &RoleDescribe,
    ) -> Check {
        let mut params = request();
        let online_and_local = || vec![entry("model-c", false), entry("local-a", true)];
        match name {
            "select_media_preferred_first" => {
                self.media_grades(&[("model-c", 400), ("local-a", 100)])
                    .await?;
                self.media_costs(&[("model-c", 1), ("caller", 0)]).await?;
                self.media_slot(online_and_local(), None).await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "without a list the better grade wins",
                )
                .await?;
                self.media_slot(online_and_local(), Some(json!([listed("local-a")])))
                    .await?;
                expect(route, &params, "local-a", "listed before a better grade").await?;
                params["requirements"] = json!({"iq":75});
                expect(
                    route,
                    &params,
                    "local-a",
                    "listed before a cheaper engine, although its grade is below the level",
                )
                .await?;
                // The caller's own copy of the listed model isn't the listed engine.
                params["caller_local"] = json!([entry("caller", true), entry("local-a", true)]);
                for requirements in [json!({"iq":75}), json!({})] {
                    params["requirements"] = requirements;
                    let answer = selected(route, &params).await?;
                    if answer["engine"]["module"] != MEDIA || answer["engine"]["model"] != "local-a"
                    {
                        return Err(format!(
                            "listed before a caller-local engine: got {}",
                            answer["engine"]
                        ));
                    }
                }
            }
            "select_media_preferred_order" => {
                let locals = || vec![entry("a-local", true), entry("z-local", true)];
                for (first, second) in [("z-local", "a-local"), ("a-local", "z-local")] {
                    self.media_slot(locals(), Some(json!([listed(first), listed(second)])))
                        .await?;
                    params["exclude"] = json!([]);
                    expect(
                        route,
                        &params,
                        first,
                        "the first listed engine is the best one",
                    )
                    .await?;
                    params["exclude"] = json!([key(first)]);
                    expect(route, &params, second, "the next listed engine moves up").await?;
                }
                params["exclude"] = json!([]);
                self.subject
                    .configure_catalog_declarations(&[
                        listing(
                            "other-media",
                            vec![entry("a-local", true)],
                            Some(json!([listed("a-local")])),
                        ),
                        listing(
                            MEDIA,
                            vec![entry("z-local", true)],
                            Some(json!([listed("z-local")])),
                        ),
                    ])
                    .await?;
                expect(
                    route,
                    &params,
                    "z-local",
                    "the smaller module id comes first",
                )
                .await?;
            }
            "select_media_preferred_policy" => {
                self.media_slot(online_and_local(), Some(json!([listed("local-a")])))
                    .await?;
                params["pin"] = json!(key("model-c"));
                expect(route, &params, "model-c", "a pin decides before the list").await?;
                params.as_object_mut().unwrap().remove("pin");
                params["exclude"] = json!([key("local-a")]);
                expect(route, &params, "model-c", "an excluded engine isn't chosen").await?;
                params.as_object_mut().unwrap().remove("exclude");
                if describe.serves(capabilities::SELECT_ELIGIBLE_ROUTES) {
                    params["eligible_routes"] = json!([{"provider":PROVIDER,"model":"model-c"}]);
                    expect(
                        route,
                        &params,
                        "model-c",
                        "an engine outside eligible_routes",
                    )
                    .await?;
                    params.as_object_mut().unwrap().remove("eligible_routes");
                }
                self.subject
                    .configure_consumer_mode(
                        SUMMARY,
                        &ConsumerMode::Ladder {
                            entries: vec![key("model-c")],
                        },
                    )
                    .await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "the person's ladder decides first",
                )
                .await?;
            }
            "select_media_preferred_filters" => {
                self.media_slot(
                    vec![
                        with("model-c", false, "languages", json!(["en"])),
                        with("local-a", true, "languages", json!(["de"])),
                    ],
                    Some(json!([listed("local-a")])),
                )
                .await?;
                params["requirements"] = json!({"language":"en"});
                expect(
                    route,
                    &params,
                    "model-c",
                    "a listed engine without the language",
                )
                .await?;
                params["requirements"] = json!({"language":"de"});
                expect(
                    route,
                    &params,
                    "local-a",
                    "a listed engine with the language",
                )
                .await?;
                let reads_limit = describe
                    .requirement_fields
                    .iter()
                    .any(|field| field == "metric_limit");
                if reads_limit && describe.serves(capabilities::ENGINE_EVALS) {
                    let media = self.route_as(MEDIA).await?;
                    let eval = json!({"kind":"transcribe",
                        "engine":{"provider":PROVIDER,"model":"model-c"},"metric":"wer",
                        "score":0.9,"set":{"id":"canonical","items":10},"measured_at_ms":now_ms()});
                    let _: Value =
                        answer(&media, ops::ROUTE_ENGINE_EVAL, &eval, "online evaluation").await?;
                    params["requirements"] =
                        json!({"metric_limit":{"metric":"wer","at_least":0.8}});
                    expect(
                        route,
                        &params,
                        "model-c",
                        "a listed engine without a result",
                    )
                    .await?;
                }
            }
            "select_media_preferred_malformed" => {
                self.media_grades(&[("model-c", 400)]).await?;
                let good = listed("local-a");
                let mut newer = good.clone();
                newer["future_member"] = json!(true);
                for (preferred, model, why) in [
                    (
                        json!([{"kind":"transcribe","model":"local-a"}, good]),
                        "local-a",
                        "an entry without a provider beside a good one",
                    ),
                    (
                        json!([7, null, good]),
                        "local-a",
                        "entries that are no objects",
                    ),
                    (
                        json!([listed("model-c"), good]),
                        "local-a",
                        "an online engine beside a good entry",
                    ),
                    (json!([good, good]), "local-a", "a repeated entry"),
                    (json!([newer]), "local-a", "an entry with an unknown member"),
                    (json!([{"kind":1}]), "model-c", "only a malformed entry"),
                    (json!("local-a"), "model-c", "a string instead of a list"),
                    (Value::Null, "model-c", "null instead of a list"),
                ] {
                    self.media_slot(online_and_local(), Some(preferred)).await?;
                    expect(route, &params, model, why).await?;
                }
                if describe
                    .requirement_fields
                    .iter()
                    .any(|field| field == "bias")
                {
                    // Only a module that knows the list sends it, so also a list that can't
                    // be read says that the module takes the words for its local engines.
                    params["requirements"] = json!({"bias":true});
                    params["pin"] = json!(key("local-a"));
                    for preferred in [Value::Null, json!("local-a"), json!([7])] {
                        self.media_slot(online_and_local(), Some(preferred)).await?;
                        expect(route, &params, "local-a", "bias beside a malformed list").await?;
                    }
                }
            }
            "select_media_preferred_removed_engine" => {
                self.media_grades(&[("model-c", 400)]).await?;
                let gone = listed("local-gone");
                self.media_slot(online_and_local(), Some(json!([gone, listed("local-a")])))
                    .await?;
                expect(route, &params, "local-a", "the engine after a removed one").await?;
                self.media_slot(online_and_local(), Some(json!([gone])))
                    .await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "the other engines after a removal",
                )
                .await?;
            }
            "select_media_preferred_paused" => {
                self.media_grades(&[("model-c", 400)]).await?;
                let engines = || {
                    vec![
                        word_list("model-c", false),
                        entry("local-a", true),
                        entry("z-local", true),
                    ]
                };
                self.media_slot(engines(), Some(json!([listed("local-a")])))
                    .await?;
                expect(route, &params, "local-a", "before the pause").await?;
                self.subject
                    .cool_down(&key("local-a"), now_ms() + PAUSE_MS)
                    .await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "a paused engine ranks as unlisted",
                )
                .await?;
                self.media_slot(
                    engines(),
                    Some(json!([listed("local-a"), listed("z-local")])),
                )
                .await?;
                expect(route, &params, "z-local", "the next listed engine moves up").await?;

                // It stays in the set: with the best grade it still wins, but not a request
                // with bias, which only its place in the list would have let it take.
                self.media_slot(engines(), Some(json!([listed("local-a")])))
                    .await?;
                self.media_grades(&[("model-c", 400), ("local-a", 500)])
                    .await?;
                expect(
                    route,
                    &params,
                    "local-a",
                    "a paused engine stays selectable",
                )
                .await?;
                if describe
                    .requirement_fields
                    .iter()
                    .any(|field| field == "bias")
                {
                    params["requirements"] = json!({"bias":true});
                    expect(
                        route,
                        &params,
                        "model-c",
                        "a paused engine without bias_limit",
                    )
                    .await?;
                }
            }
            "select_media_local_unlisted" => {
                self.media_slot(online_and_local(), None).await?;
                for costs in [
                    &[("model-c", 100)][..],
                    &[("model-c", 100), ("local-a", 1)][..],
                ] {
                    self.media_costs(costs).await?;
                    for requirements in [json!({}), json!({"iq":50})] {
                        params["requirements"] = requirements;
                        expect(
                            route,
                            &params,
                            "model-c",
                            "an unlisted local engine must not win by being free",
                        )
                        .await?;
                    }
                }
            }
            "select_media_local_price" => {
                let mut facts = crate::SelectionFacts::new();
                for model in ["model-c", "local-a"] {
                    let mut media = crate::MediaRouteFacts::new();
                    media.price = Some(
                        serde_json::from_value(
                            json!({"basis":"metered","rates":{"input.per_audio_second":{"rate":2}}}),
                        )
                        .unwrap(),
                    );
                    facts.media.insert(key(model), media);
                }
                self.subject.configure_selection_facts(&facts).await?;
                let priced = |answer: &Value| answer.get("price").is_some();
                self.media_slot(online_and_local(), Some(json!([listed("local-a")])))
                    .await?;
                let answer = selected(route, &params).await?;
                if answer["engine"]["model"] != "local-a" || priced(&answer) {
                    return Err(format!(
                        "a listed engine must come without a price: {answer}"
                    ));
                }
                self.media_slot(online_and_local(), None).await?;
                for (model, expected) in [("local-a", false), ("model-c", true)] {
                    params["pin"] = json!(key(model));
                    if priced(&selected(route, &params).await?) != expected {
                        return Err(format!(
                            "{model}: only an online engine carries its catalog price"
                        ));
                    }
                }
            }
            // A request as an app sends it for a voice message, with names to spell and its
            // own free recognizer beside the online engine that takes them.
            "select_media_local_bias_unchanged" => {
                params["requirements"] = json!({"bias":true});
                params["caller_local"] = json!([entry("caller", true)]);
                self.media_costs(&[("model-c", 100), ("caller", 0)]).await?;
                self.media_slot(vec![word_list("model-c", false)], None)
                    .await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "the caller's free engine takes no terms",
                )
                .await?;
                params["requirements"] = json!({"bias":false});
                expect(
                    route,
                    &params,
                    "caller",
                    "without bias the free engine wins",
                )
                .await?;
            }
            "select_media_local_bias_listed" => {
                params["requirements"] = json!({"bias":true});
                self.media_slot(
                    vec![word_list("model-c", false), entry("local-a", true)],
                    Some(json!([listed("local-a")])),
                )
                .await?;
                expect(
                    route,
                    &params,
                    "local-a",
                    "a listed engine without bias_limit",
                )
                .await?;
            }
            "select_media_local_bias_named" => {
                params["requirements"] = json!({"bias":true});
                let engines = || {
                    vec![
                        word_list("model-c", false),
                        entry("model-d", false),
                        entry("local-a", true),
                    ]
                };
                self.media_slot(engines(), Some(json!([]))).await?;
                params["caller_local"] = json!([entry("caller", true)]);
                for model in ["local-a", "caller"] {
                    params["pin"] = json!(key(model));
                    expect(
                        route,
                        &params,
                        model,
                        "a pin names an engine without bias_limit",
                    )
                    .await?;
                }
                params["pin"] = json!(key("model-d"));
                refused(
                    route,
                    ops::ROUTE_SELECT,
                    &params,
                    RefusalCode::PinUnavailable,
                    "a pinned online engine without bias_limit",
                )
                .await?;
                params.as_object_mut().unwrap().remove("pin");
                self.subject
                    .configure_consumer_mode(
                        SUMMARY,
                        &ConsumerMode::Ladder {
                            entries: vec![key("model-d"), key("local-a"), key("model-c")],
                        },
                    )
                    .await?;
                expect(
                    route,
                    &params,
                    "local-a",
                    "the ladder names it before the others",
                )
                .await?;
                self.media_slot(engines(), None).await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "the ladder can't name a module engine that refuses the words",
                )
                .await?;
                params["pin"] = json!(key("local-a"));
                refused(
                    route,
                    ops::ROUTE_SELECT,
                    &params,
                    RefusalCode::PinUnavailable,
                    "a pin can't use a module engine without preferred or bias_limit",
                )
                .await?;
                params["pin"] = json!(key("caller"));
                expect(
                    route,
                    &params,
                    "caller",
                    "a pin can still use the caller's engine",
                )
                .await?;
            }
            "select_media_local_bias_last" => {
                params["requirements"] = json!({"bias":true});
                self.media_slot(online_and_local(), Some(json!([]))).await?;
                expect(
                    route,
                    &params,
                    "local-a",
                    "no engine with bias_limit is declared",
                )
                .await?;
                self.media_slot(
                    vec![word_list("model-c", false), entry("local-a", true)],
                    Some(json!([])),
                )
                .await?;
                params["privacy"] = json!("local_only");
                expect(
                    route,
                    &params,
                    "local-a",
                    "privacy left no engine with bias_limit",
                )
                .await?;
                params["privacy"] = json!("remote_allowed");
                self.media_slot(vec![entry("model-c", false)], None).await?;
                refused(
                    route,
                    ops::ROUTE_SELECT,
                    &params,
                    RefusalCode::NoRoute,
                    "bias on an online engine without bias_limit",
                )
                .await?;
                self.media_slot(online_and_local(), None).await?;
                refused(
                    route,
                    ops::ROUTE_SELECT,
                    &params,
                    RefusalCode::NoRoute,
                    "the last module engine has neither preferred nor bias_limit",
                )
                .await?;
                params["caller_local"] = json!([entry("caller", true)]);
                expect(route, &params, "caller", "only the caller's engine is left").await?;
            }
            "select_media_local_bias_word_list_wins" => {
                params["requirements"] = json!({"bias":true});
                // Without bias the local engine would win by its grade.
                self.media_grades(&[("local-a", 400), ("model-c", 200)])
                    .await?;
                self.media_costs(&[("model-c", 100)]).await?;
                self.media_slot(
                    vec![word_list("model-c", false), entry("local-a", true)],
                    Some(json!([])),
                )
                .await?;
                expect(
                    route,
                    &params,
                    "model-c",
                    "an unlisted engine without bias_limit",
                )
                .await?;
                params["requirements"] = json!({});
                expect(
                    route,
                    &params,
                    "local-a",
                    "without bias the better grade wins",
                )
                .await?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
