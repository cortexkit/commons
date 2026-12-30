use super::*;
use cortexkit_role_routing_conformance::wire::{
    capabilities, engine_measurements as measurements, select_engine as engine,
    select_media as media,
};

impl FakeRoute {
    pub(super) fn select_media_route(
        &self,
        state: &mut State,
        params: &Value,
    ) -> Result<Value, Refusal> {
        let mut params = params.clone();
        if self.fault("select_media_refuses_llm") {
            params["requirements"] = json!({});
        }
        if self.fault("select_media_metric_limit") {
            params["requirements"] = json!({});
        }
        if self.fault("select_media_unlisted_kind") {
            params["kind"] = json!("transcribe");
        }
        if self.fault("select_media_image") {
            params["requirements"] = json!({});
        }
        let mut request = media::parse_select_media_request(
            &params,
            capabilities::KNOWN,
            &["transcribe", "image", "video", "synthesize"],
        )?;
        if self.fault("select_media_privacy") {
            request.privacy = engine::Privacy::RemoteAllowed;
        }
        if !state.consumers.iter().any(|c| c.id == request.consumer)
            && !state.declarations.contains_key(&request.consumer)
        {
            return Err(Refusal::unknown_consumer(&request.consumer));
        }
        if self.principal() != cortexkit_role_routing_conformance::fixture::CONSUMER {
            return Err(Refusal::consumer_not_owned(&request.consumer));
        }
        if self.fault("select_media_requirements") {
            request.requirements.engine = engine::EngineRequirements::new();
        }
        let mut candidates: Vec<engine::EngineCandidate<measurements::EvalScore, u64>> = state
            .engine
            .modules
            .iter()
            .map(|(module, engine)| engine::EngineCandidate::new(module, engine.clone()))
            .collect();
        candidates.extend(
            request
                .caller_local
                .iter()
                .flatten()
                .enumerate()
                .map(|(index, engine)| {
                    engine::EngineCandidate::caller_local(index, engine.clone())
                }),
        );
        let key = |engine: &engine::Engine| format!("{}/{}", engine.provider, engine.model);
        let default_facts = cortexkit_role_routing_conformance::MediaRouteFacts::new();
        let defaults = state
            .declarations
            .get(&request.consumer)
            .map(|(_, defaults)| defaults);
        let pin = request.pin.as_ref().or_else(|| {
            self.stamp.project_id.as_ref().and_then(|project| {
                state
                    .project_pins
                    .get(&(project.clone(), request.consumer.clone()))
            })
        });
        // A module model pin cannot be redirected to an in-process copy.
        let module_pin = pin.is_some_and(|pin| {
            state
                .engine
                .modules
                .iter()
                .any(|(_, e)| e.kind == request.kind && key(e) == *pin)
        });
        // The place of a listed engine that isn't in a pause, for a router with the group.
        let list_place = |candidate: &engine::EngineCandidate<measurements::EvalScore, u64>| {
            if !self.media_preferred_control
                || (self.fault("select_media_preferred_first") && request.caller_local.is_some())
            {
                return None;
            }
            let paused = state
                .cooldowns
                .get(&key(&candidate.engine))
                .is_some_and(|until| *until > now_ms());
            let place = state.engine.preferred.iter().position(|(module, entry)| {
                candidate.selected.module.as_ref() == Some(module) && entry.names(&candidate.engine)
            });
            if self.fault("select_media_preferred_order") {
                return place.filter(|_| !paused).map(|_| 0);
            }
            place.filter(|_| !paused || self.fault("select_media_preferred_paused"))
        };
        let billed_to_nobody =
            |candidate: &engine::EngineCandidate<measurements::EvalScore, u64>| {
                self.media_preferred_control
                    && candidate.engine.local
                    && !candidate.selected.caller_local
            };
        let unfiltered_bias = if self.media_preferred_control {
            request.request_without_bias()
        } else {
            request.engine_request()
        };
        let unmet = |facts: &cortexkit_role_routing_conformance::MediaRouteFacts| {
            let wanted = &request.requirements;
            let ratio = wanted.aspect_ratio.as_ref();
            let exact = self.fault("select_media_video");
            [
                (
                    "aspect_ratio",
                    ratio.is_none_or(|ratio| facts.aspect_ratios.contains(ratio)),
                ),
                (
                    "audio",
                    wanted
                        .audio
                        .is_none_or(|audio| facts.audio == Some(audio) || (!audio && !exact)),
                ),
                (
                    "output_duration_ms",
                    wanted
                        .output_duration_ms
                        .is_none_or(|n| facts.max_output_duration_ms.is_some_and(|max| n <= max)),
                ),
            ]
            .into_iter()
            .filter_map(|(member, met)| (!met).then_some(member))
            .collect::<Vec<_>>()
        };
        let pin_unmet = pin
            .filter(|pin| candidates.iter().any(|c| key(&c.engine) == **pin))
            .and_then(|pin| state.selection_facts.media.get(pin))
            .map(unmet)
            .filter(|unmet| !unmet.is_empty() && !self.fault("select_media_unmet"));
        candidates.retain(|candidate| {
            let is_listed = list_place(candidate).is_some();
            let e = &candidate.engine;
            let route = key(e);
            let facts = state
                .selection_facts
                .media
                .get(&route)
                .unwrap_or(&default_facts);
            e.kind == request.kind
                && (engine::meets_requirements(e, &unfiltered_bias.requirements)
                    || (is_listed && self.fault("select_media_preferred_filters")))
                && (request.privacy == engine::Privacy::RemoteAllowed || e.local)
                && (e.local
                    || !state
                        .cooldowns
                        .get(&route)
                        .is_some_and(|until| *until > now_ms()))
                && unmet(facts).is_empty()
                && (self.fault("select_media_policy")
                    || (request
                        .exclude
                        .as_ref()
                        .is_none_or(|keys| !keys.contains(&route))
                        && request
                            .exclude_providers
                            .as_ref()
                            .is_none_or(|keys| !keys.contains(&e.provider))
                        && request
                            .eligible_routes
                            .as_ref()
                            .is_none_or(|routes| routes.iter().any(|r| r.route_key() == route))
                        && !facts.not_for.contains(&request.consumer)))
                && (self.fault("select_media_pin")
                    || (is_listed && self.fault("select_media_preferred_policy"))
                    || pin.is_none_or(|pin| {
                        route == *pin && (!module_pin || !candidate.selected.caller_local)
                    }))
        });
        let mut engine_request = unfiltered_bias;
        if let Some(limit) = &request.requirements.metric_limit {
            engine_request.requirements.metric = Some(limit.metric.clone());
            measurements::apply_evaluations(
                &engine_request,
                &mut candidates,
                &state.engine.evaluations,
            );
            candidates.retain(|c| limit.admits(c.accuracy.map(|s| s.get())));
        }
        let ladder = if self.fault("select_media_ladder") {
            None
        } else {
            state
                .ladders
                .get(&request.consumer)
                .or_else(|| defaults.and_then(|d| d.ladder.as_ref()))
        };
        if self.media_preferred_control {
            use media::LocalBiasPolicy;

            let bias = &request.requirements.engine;
            // The defect leaves a named engine alone, which has its own check.
            if self.fault("select_media_local_bias_last")
                && pin.is_none()
                && ladder.is_none()
                && candidates.iter().all(|c| c.engine.bias_limit.is_none())
            {
                candidates.retain(|_| bias.bias != Some(true));
            }
            media::retain_for_bias_with_local_policy(
                bias,
                &mut candidates,
                |c| &c.engine,
                |c| {
                    if list_place(c).is_some() && !self.fault("select_media_local_bias_listed") {
                        return LocalBiasPolicy::Listed;
                    }
                    let route = key(&c.engine);
                    let named = pin == Some(&route)
                        || ladder.is_some_and(|entries| entries.contains(&route));
                    if c.selected.caller_local
                        || c.selected.module.as_ref().is_some_and(|module| {
                            state
                                .engine
                                .modules_that_take_words_locally
                                .contains(module)
                        })
                        || (named && self.fault("select_media_local_bias_named_without_preferred"))
                        || (!named && self.fault("select_media_local_bias_last_without_preferred"))
                    {
                        LocalBiasPolicy::MayDropTerms {
                            named: (named && !self.fault("select_media_local_bias_named"))
                                || (c.selected.caller_local
                                    && self.fault("select_media_local_bias_unchanged"))
                                || (!c.selected.caller_local
                                    && state.engine.preferred.iter().all(|(module, entry)| {
                                        c.selected.module.as_ref() != Some(module)
                                            || !entry.names(&c.engine)
                                    })
                                    && self.fault("select_media_local_bias_word_list_wins")),
                        }
                    } else {
                        LocalBiasPolicy::CannotDropTerms
                    }
                },
            );
        }
        engine_request.requirements.metric = request.requirements.engine.metric.clone();
        measurements::apply_evaluations(
            &engine_request,
            &mut candidates,
            &state.engine.evaluations,
        );
        if self.fault("select_media_ranking") {
            for candidate in &mut candidates {
                candidate.accuracy = None;
            }
        }
        for candidate in &mut candidates {
            candidate.cost = state
                .engine
                .facts
                .iter()
                .find(|f| {
                    f.kind == request.kind
                        && f.provider == candidate.engine.provider
                        && f.model == candidate.engine.model
                })
                .and_then(|f| f.cost);
            if billed_to_nobody(candidate) {
                candidate.cost = self.fault("select_media_local_unlisted").then_some(0);
            }
        }
        let highest = candidates
            .iter()
            .filter_map(|c| state.selection_facts.media.get(&key(&c.engine))?.grade)
            .max();
        let level = request
            .requirements
            .iq
            .or_else(|| defaults.and_then(|d| d.iq));
        if pin.is_none() && !self.fault("select_media_demand") {
            if let Some(level) = level {
                candidates.retain(|c| {
                    if list_place(c).is_some() && !self.fault("select_media_preferred_below_level")
                    {
                        return true;
                    }
                    let grade = state
                        .selection_facts
                        .media
                        .get(&key(&c.engine))
                        .and_then(|f| f.grade);
                    if self.fault("select_media_ungraded_level") && grade.is_none() {
                        return false;
                    }
                    self.fault("select_media_ungraded_below_level")
                        || grade.zip(highest).is_none_or(|(grade, highest)| {
                            (grade as u128) * 100 >= (highest as u128) * u128::from(level)
                        })
                });
            }
        }
        candidates.sort_by(|a, b| {
            let facts = |c: &engine::EngineCandidate<measurements::EvalScore, u64>| {
                state
                    .selection_facts
                    .media
                    .get(&key(&c.engine))
                    .and_then(|f| f.grade)
            };
            let ladder_pos = |c: &engine::EngineCandidate<measurements::EvalScore, u64>| {
                ladder
                    .and_then(|entries| entries.iter().position(|entry| entry == &key(&c.engine)))
                    .unwrap_or(usize::MAX)
            };
            let cost = |c: &engine::EngineCandidate<measurements::EvalScore, u64>| {
                (c.cost.is_none(), c.cost)
            };
            let unlisted = |c| list_place(c).unwrap_or(usize::MAX);
            ladder_pos(a)
                .cmp(&ladder_pos(b))
                .then_with(|| unlisted(a).cmp(&unlisted(b)))
                .then_with(|| {
                    if level.is_some() && !self.fault("select_media_demand") {
                        let unknown = |candidate| {
                            !self.fault("select_media_ungraded_cost_first")
                                && facts(candidate).is_none()
                        };
                        unknown(a)
                            .cmp(&unknown(b))
                            .then_with(|| cost(a).cmp(&cost(b)))
                    } else {
                        facts(b).cmp(&facts(a))
                    }
                })
                .then_with(|| facts(b).cmp(&facts(a)))
                .then_with(|| b.accuracy.cmp(&a.accuracy))
                .then_with(|| cost(a).cmp(&cost(b)))
                .then_with(|| {
                    (
                        &a.selected.module,
                        &a.engine.provider,
                        &a.engine.model,
                        a.selected.index,
                    )
                        .cmp(&(
                            &b.selected.module,
                            &b.engine.provider,
                            &b.engine.model,
                            b.selected.index,
                        ))
                })
        });
        let candidate = candidates.first().ok_or_else(|| {
            if let Some(pin) = pin {
                let mut refusal =
                    Refusal::pin_unavailable(pin, PinUnavailableReason::NotAvailable, None);
                if let Some(unmet) = &pin_unmet {
                    refusal.detail.insert("unmet".into(), json!(unmet));
                }
                refusal
            } else {
                Refusal::no_route(NoRouteReason::AllInadequate, None)
            }
        })?;
        let selected = candidate.selected.clone();
        let mut answer = media::SelectMediaAnswer::new(
            state.next("media-decision"),
            now_ms() + engine::DECISION_TTL_MS,
            selected,
        );
        answer.price = state
            .selection_facts
            .media
            .get(&key(&candidate.engine))
            .and_then(|f| f.price.clone());
        if billed_to_nobody(candidate) && !self.fault("select_media_local_price") {
            answer.price = None;
        }
        // A real router computes rates as f64, so an integral rate goes out as
        // `2.0`, not `2`. Emit rates the same way so a check that compares the
        // integer spelling fails here first.
        if let Some(price) = &mut answer.price {
            for unit in price.rates.values_mut() {
                unit.rate = serde_json::Number::from_f64(unit.rate.as_f64().unwrap()).unwrap();
            }
        }
        if request.kind == engine::Kind::Synthesize {
            if let Some(price) = &mut answer.price {
                let count = if self.fault("select_media_input_characters") {
                    request.requirements.engine.input_bytes
                } else {
                    request
                        .requirements
                        .input_characters
                        .or(request.requirements.engine.input_bytes)
                };
                if let Some((count, rate)) = count.zip(price.rate("input.per_character")) {
                    price.estimated_task_usd =
                        serde_json::Number::from_f64(count as f64 * rate.rate.as_f64().unwrap());
                }
            }
        }
        if self.fault("select_media_price") {
            answer.price = None;
        }
        if self.fault("select_media_answer") {
            answer.expires_at_ms += 60_000;
        }
        if !self.fault("select_media_report_admission") {
            state
                .engine
                .decision_kinds
                .insert(answer.decision_id.clone(), request.kind);
            state.engine.decisions.insert(
                answer.decision_id.clone(),
                (
                    self.principal().into(),
                    engine::SelectEngineAnswer::new(
                        &answer.decision_id,
                        answer.expires_at_ms,
                        answer.engine.clone(),
                    ),
                ),
            );
        }
        to_value(answer)
    }
}
