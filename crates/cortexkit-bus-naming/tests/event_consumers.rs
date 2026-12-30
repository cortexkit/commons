use std::time::Duration;

use cortexkit_bus_naming::{
    event_consumer_specs, flow_engine_consumer_spec, shipped_streams, validate_consumer,
    AccountNames, AckPolicy, DeliverPolicy, EVENT_CONSUMERS,
};

#[test]
fn reviewed_readers_and_basal_share_the_bootstrap_pull_configuration() {
    for account in ["box_readers", "box_second"] {
        let names = AccountNames::derive(account).unwrap();
        let specs = event_consumer_specs(&names).unwrap();
        assert_eq!(specs.len(), EVENT_CONSUMERS.len());
        let basal = flow_engine_consumer_spec(&names, "basal").unwrap();
        assert_eq!(basal.consumer.durable, "m_basal");
        assert_eq!(
            basal.consumer.filter_subjects,
            [format!("ck.{account}.event.>")]
        );
        for spec in specs.iter().chain(std::iter::once(&basal)) {
            assert!(spec.pull);
            assert_eq!(spec.ack_policy, AckPolicy::Explicit);
            assert_eq!(spec.deliver_policy, DeliverPolicy::All);
            assert_eq!(spec.ack_wait, Duration::from_secs(30));
            assert_eq!(spec.max_ack_pending, 1_000);
            assert_eq!(spec.consumer.stream, names.streams().event);
            validate_consumer(&spec.consumer, &shipped_streams(&names)).unwrap();
        }
        let reader = specs
            .iter()
            .find(|spec| spec.consumer.durable == "m_prefrontal")
            .unwrap();
        assert_eq!(
            reader.consumer.filter_subjects,
            [
                format!("ck.{account}.event.broca.>"),
                format!("ck.{account}.event.basal.flow_instance_created.v1"),
                format!("ck.{account}.event.basal.flow_instance_extended.v1"),
                format!("ck.{account}.event.basal.flow_instance_ended.v1"),
                format!("ck.{account}.event.basal.flow_instance_expired.v1"),
                format!("ck.{account}.event.basal.flow_instance_rescheduled.v1"),
                format!("ck.{account}.event.aft.late_result_ready.v1.prefrontal"),
                format!("ck.{account}.event.basal.late_result_ready.v1.prefrontal"),
                format!("ck.{account}.event.cerebellum.late_result_ready.v1.prefrontal"),
                format!("ck.{account}.event.fusiform.catalog_changed.v1"),
                format!("ck.{account}.event.basal.flow_owner_notice.v1"),
                format!("ck.{account}.event.basal.flow_owner_cards.v1"),
                format!("ck.{account}.event.basal.flow_version_changed.v1"),
                format!("ck.{account}.event.basal.flow_copy_changed.v1"),
                format!("ck.{account}.event.cingulate.card_settled.v1.prefrontal"),
                format!("ck.{account}.event.plexus.plugin_access_changed.v1"),
                format!("ck.{account}.event.plexus.plugin_skills_changed.v1"),
                format!("ck.{account}.event.thalamus-harness.turn_started.v1"),
                format!("ck.{account}.event.thalamus-harness.turn_ended.v1"),
            ]
        );
        let astrocyte = specs
            .iter()
            .find(|spec| spec.consumer.durable == "m_astrocyte")
            .unwrap();
        assert_eq!(
            astrocyte.consumer.filter_subjects,
            [
                format!("ck.{account}.event.insula.>"),
                format!("ck.{account}.event.broca.step.finished.v1"),
                format!("ck.{account}.event.thalamus-harness.step.finished.v1"),
                format!("ck.{account}.event.thalamus.step.finished.v1"),
            ]
        );
        let mc = specs
            .iter()
            .find(|spec| spec.consumer.durable == "m_magic-context")
            .unwrap();
        assert_eq!(
            mc.consumer.filter_subjects,
            [
                format!("ck.{account}.event.thalamus-harness.compaction.>"),
                format!("ck.{account}.event.thalamus.compaction.>"),
                format!("ck.{account}.event.broca.compaction.>"),
            ]
        );
        let harness = specs
            .iter()
            .find(|spec| spec.consumer.durable == "m_thalamus-harness")
            .unwrap();
        assert_eq!(
            harness.consumer.filter_subjects,
            [format!("ck.{account}.event.magic-context.compaction.>")]
        );
        let cerebellum = specs
            .iter()
            .find(|spec| spec.consumer.durable == "m_cerebellum")
            .unwrap();
        assert_eq!(
            cerebellum.consumer.filter_subjects,
            [
                format!("ck.{account}.event.thalamus-harness.turn_started.v1"),
                format!("ck.{account}.event.thalamus-harness.turn_ended.v1"),
            ]
        );
    }
}

#[test]
fn prefrontal_live_hints_cover_plugin_and_ability_access_changes() {
    use cortexkit_bus_naming::live_hint_subscriptions;
    let account = AccountNames::derive("box_hints").unwrap();
    let subscriptions = live_hint_subscriptions(&account, "prefrontal").unwrap();
    // Both owners publish one unqualified subject per change and carry the
    // agent in the body, so the exact live subjects are the whole grant.
    for subject in [
        "ck.box_hints.live.cerebellum.ability_access_changed.v1",
        "ck.box_hints.live.plexus.plugin_access_changed.v1",
    ] {
        assert!(
            subscriptions.iter().any(|actual| actual == subject),
            "{subject} missing from {subscriptions:?}"
        );
    }
    assert!(!subscriptions.iter().any(
        |actual| actual.starts_with("ck.box_hints.live.cerebellum.ability_access_changed.v1.")
    ));
}

#[test]
fn routing_live_hint_subscriptions_are_its_event_filters_only() {
    use cortexkit_bus_naming::{live_hint_subscriptions, LIVE_HINT_READERS};
    let account = AccountNames::derive("box_hints").unwrap();
    let subscriptions = live_hint_subscriptions(&account, "striatum").unwrap();
    assert!(subscriptions
        .iter()
        .any(|actual| actual == "ck.box_hints.live.insula.>"));
    assert!(!subscriptions
        .iter()
        .any(|actual| actual.contains(".step.finished.")));
    assert_eq!(subscriptions.len(), 7);
    assert!(!LIVE_HINT_READERS
        .iter()
        .any(|reader| reader.module_id == "striatum"));
}

#[test]
fn striatum_reads_insula_route_facts_and_catalog_with_no_live_hints() {
    use cortexkit_bus_naming::LIVE_HINT_READERS;
    let striatum_events = EVENT_CONSUMERS
        .iter()
        .find(|reader| reader.module_id == "striatum")
        .unwrap();
    assert_eq!(striatum_events.durable, "m_striatum");
    assert_eq!(
        striatum_events.filter_subjects,
        [
            "event.insula.>",
            "event.broca.route_fact.v1",
            "event.thalamus-harness.route_fact.v1",
            "event.colliculus.route_fact.v1",
            "event.prefrontal.route_fact.v1",
            "event.plexus.route_fact.v1",
            "event.fusiform.catalog_changed.v1",
        ]
    );
    assert!(!LIVE_HINT_READERS
        .iter()
        .any(|reader| reader.module_id == "striatum"));
}

#[test]
fn prefrontal_readers_exclude_retired_publisher_in_event_and_live_subjects() {
    use cortexkit_bus_naming::live_hint_subscriptions;

    let account = AccountNames::derive("box_rename").unwrap();
    let specs = event_consumer_specs(&account).unwrap();
    for (module, durable, suffix) in [
        ("striatum", "m_striatum", "route_fact.v1"),
        ("broca", "m_broca", "late_result_ready.v1.broca"),
        (
            "thalamus-harness",
            "m_thalamus-harness_late_results",
            "late_result_ready.v1.thalamus-harness",
        ),
        (
            "astrocyte",
            "m_astrocyte_attribution",
            "attribution_fact.v1",
        ),
        ("plexus", "m_plexus", "agent_changed.v1"),
        ("wernicke", "m_wernicke_agents", "agent_changed.v1"),
        ("colliculus", "m_colliculus_events", "board_changed.v1"),
    ] {
        let spec = specs
            .iter()
            .find(|spec| spec.consumer.durable == durable)
            .unwrap();
        let live = live_hint_subscriptions(&account, module).unwrap();
        assert!(spec
            .consumer
            .filter_subjects
            .contains(&format!("ck.box_rename.event.prefrontal.{suffix}")));
        assert!(live.contains(&format!("ck.box_rename.live.prefrontal.{suffix}")));
        assert!(
            !spec
                .consumer
                .filter_subjects
                .contains(&format!("ck.box_rename.event.prefrontal-core.{suffix}")),
            "{durable} must not read prefrontal-core.{suffix}"
        );
        assert!(
            !live.contains(&format!("ck.box_rename.live.prefrontal-core.{suffix}")),
            "{module} must not observe live hints from prefrontal-core.{suffix}"
        );
    }
}

#[test]
fn live_hint_subscriptions_preserve_event_only_readers_and_validate_modules() {
    use cortexkit_bus_naming::{live_hint_subscriptions, TokenKind};
    let account = AccountNames::derive("box_hints").unwrap();
    assert_eq!(
        live_hint_subscriptions(&account, "astrocyte").unwrap(),
        [
            "ck.box_hints.live.basal.attribution_fact.v1",
            "ck.box_hints.live.broca.run.ended.v1",
            "ck.box_hints.live.broca.run.started.v1",
            "ck.box_hints.live.broca.step.finished.v1",
            "ck.box_hints.live.colliculus.usage_recorded.v1",
            "ck.box_hints.live.entorhinal.placement_fact.v1",
            "ck.box_hints.live.fusiform.catalog_changed.v1",
            "ck.box_hints.live.fusiform.catalog_trust.v1",
            "ck.box_hints.live.insula.>",
            "ck.box_hints.live.magic-context.attribution_fact.v1",
            "ck.box_hints.live.prefrontal.attribution_fact.v1",
            "ck.box_hints.live.thalamus-harness.step.finished.v1",
            "ck.box_hints.live.thalamus-harness.turn_ended.v1",
            "ck.box_hints.live.thalamus-harness.turn_started.v1",
            "ck.box_hints.live.thalamus.step.finished.v1",
        ]
    );
    assert_eq!(
        live_hint_subscriptions(&account, "entorhinal").unwrap(),
        [
            "ck.box_hints.live.callosum.device_removed.v1",
            "ck.box_hints.live.cingulate.grant_revoke.v1.entorhinal",
        ]
    );
    for module in ["", "*", ">", "reader.module"] {
        assert_eq!(
            live_hint_subscriptions(&account, module)
                .unwrap_err()
                .kind(),
            TokenKind::ModuleId
        );
    }
}

#[test]
fn live_hint_subscriptions_are_empty_for_an_unlisted_module() {
    use cortexkit_bus_naming::live_hint_subscriptions;
    let account = AccountNames::derive("box_hints").unwrap();
    assert!(live_hint_subscriptions(&account, "unlisted")
        .unwrap()
        .is_empty());
}

#[test]
fn retired_runner_is_absent_from_reader_tables_and_permission_golden() {
    use cortexkit_bus_naming::LIVE_HINT_READERS;
    const RETIRED: &str = "thalamus-pi";
    for reader in EVENT_CONSUMERS {
        assert!(!reader.module_id.contains(RETIRED));
        assert!(!reader.durable.contains(RETIRED));
        assert!(reader.filter_subjects.iter().all(|s| !s.contains(RETIRED)));
    }
    for reader in LIVE_HINT_READERS {
        assert!(!reader.module_id.contains(RETIRED));
        assert!(reader.subjects.iter().all(|s| !s.contains(RETIRED)));
    }
    assert!(!include_str!("grants/permission_golden.txt").contains(RETIRED));
}

#[test]
fn retired_thalamus_reader_is_not_bootstrapped() {
    let account = AccountNames::derive("box_readers").unwrap();
    assert!(event_consumer_specs(&account)
        .unwrap()
        .iter()
        .all(|spec| spec.consumer.durable != "m_thalamus"));
}

#[test]
fn retired_payer_reader_is_absent() {
    assert!(EVENT_CONSUMERS
        .iter()
        .all(|reader| reader.durable != "m_astrocyte_payer"));
}

#[test]
fn table_entries_never_share_a_durable_name() {
    use std::collections::BTreeSet;
    assert!(EVENT_CONSUMERS.len() >= 2);
    let durables = EVENT_CONSUMERS
        .iter()
        .map(|entry| entry.durable)
        .collect::<BTreeSet<_>>();
    assert_eq!(durables.len(), EVENT_CONSUMERS.len());
    for entry in EVENT_CONSUMERS {
        assert_eq!(entry.durable_name().unwrap(), entry.durable);
        for other in EVENT_CONSUMERS
            .iter()
            .filter(|other| other.module_id != entry.module_id)
        {
            let base = format!("m_{}", other.module_id);
            assert_ne!(entry.durable, base);
            assert!(
                !entry.durable.starts_with(&format!("{base}_")),
                "{} names {}'s durable",
                entry.module_id,
                other.module_id
            );
        }
    }
}

#[test]
fn new_reader_rows_pin_exact_subjects_and_explicit_durable_names() {
    let expected: &[(&str, &str, &[&str])] = &[
        (
            "thalamus-harness",
            "m_thalamus-harness_late_results",
            &[
                "event.aft.late_result_ready.v1.thalamus-harness",
                "event.cerebellum.late_result_ready.v1.thalamus-harness",
                "event.basal.late_result_ready.v1.thalamus-harness",
                "event.prefrontal.late_result_ready.v1.thalamus-harness",
            ],
        ),
        (
            "astrocyte",
            "m_astrocyte_media_usage",
            &["event.colliculus.usage_recorded.v1"],
        ),
        (
            "astrocyte",
            "m_astrocyte_catalog",
            &[
                "event.fusiform.catalog_changed.v1",
                "event.fusiform.catalog_trust.v1",
            ],
        ),
        (
            "astrocyte",
            "m_astrocyte_attribution",
            &[
                "event.prefrontal.attribution_fact.v1",
                "event.magic-context.attribution_fact.v1",
                "event.entorhinal.placement_fact.v1",
                "event.basal.attribution_fact.v1",
            ],
        ),
        (
            "astrocyte",
            "m_astrocyte_runs",
            &[
                "event.broca.run.started.v1",
                "event.broca.run.ended.v1",
                "event.thalamus-harness.turn_started.v1",
                "event.thalamus-harness.turn_ended.v1",
            ],
        ),
        (
            "aft",
            "m_aft_sendstate",
            &[
                "event.thalamus-harness.send_state.v1.aft",
                "event.broca.send_state.v1.aft",
            ],
        ),
        (
            "aft",
            "m_aft_cards",
            &["event.cingulate.card_settled.v1.aft"],
        ),
        (
            "plexus",
            "m_plexus",
            &[
                "event.prefrontal.agent_changed.v1",
                "event.cingulate.card_settled.v1.plexus",
            ],
        ),
        (
            "wernicke",
            "m_wernicke_agents",
            &["event.prefrontal.agent_changed.v1"],
        ),
        (
            "colliculus",
            "m_colliculus_events",
            &[
                "event.fusiform.catalog_changed.v1",
                "event.fusiform.catalog_trust.v1",
                "event.prefrontal.board_changed.v1",
                "event.magic-context.memory_changed.v1",
                "event.thalamus-harness.turn_ended.v1",
                "event.broca.run.ended.v1",
                "event.synapse.models_changed.v1",
                "event.synapse.download_state.v1",
            ],
        ),
        (
            "occipital",
            "m_occipital",
            &[
                "event.thalamus-harness.send_state.v1.occipital",
                "event.broca.send_state.v1.occipital",
                "event.cerebellum.display_record_ready.v1",
                "event.aft.display_record_ready.v1",
                "event.fusiform.catalog_changed.v1",
            ],
        ),
        (
            "broca",
            "m_broca",
            &[
                "event.magic-context.compaction.>",
                "event.aft.late_result_ready.v1.broca",
                "event.cerebellum.late_result_ready.v1.broca",
                "event.prefrontal.late_result_ready.v1.broca",
                "event.basal.late_result_ready.v1.broca",
                "event.fusiform.catalog_changed.v1",
                "event.cingulate.card_settled.v1.broca",
            ],
        ),
        (
            "magic-context",
            "m_magic-context_runs",
            &[
                "event.thalamus-harness.turn_ended.v1",
                "event.broca.run.ended.v1",
            ],
        ),
        (
            "entorhinal",
            "m_entorhinal",
            &["event.callosum.device_removed.v1"],
        ),
        (
            "cingulate",
            "m_cingulate_revokes",
            &[
                "event.aft.grant_revoke_applied.v1.cingulate",
                "event.broca.grant_revoke_applied.v1.cingulate",
                "event.cerebellum.grant_revoke_applied.v1.cingulate",
                "event.claustrum.grant_revoke_applied.v1.cingulate",
                "event.entorhinal.grant_revoke_applied.v1.cingulate",
                "event.plexus.grant_revoke_applied.v1.cingulate",
            ],
        ),
        (
            "aft",
            "m_aft_revokes",
            &["event.cingulate.grant_revoke.v1.aft"],
        ),
        (
            "broca",
            "m_broca_revokes",
            &["event.cingulate.grant_revoke.v1.broca"],
        ),
        (
            "cerebellum",
            "m_cerebellum_revokes",
            &["event.cingulate.grant_revoke.v1.cerebellum"],
        ),
        (
            "claustrum",
            "m_claustrum_revokes",
            &["event.cingulate.grant_revoke.v1.claustrum"],
        ),
        (
            "entorhinal",
            "m_entorhinal_revokes",
            &["event.cingulate.grant_revoke.v1.entorhinal"],
        ),
        (
            "plexus",
            "m_plexus_revokes",
            &["event.cingulate.grant_revoke.v1.plexus"],
        ),
    ];
    let names = AccountNames::derive("box_readers").unwrap();
    let specs = event_consumer_specs(&names).unwrap();
    assert_eq!(EVENT_CONSUMERS.len(), 27);
    for (module, durable, filters) in expected {
        let row = EVENT_CONSUMERS
            .iter()
            .find(|row| row.durable == *durable)
            .unwrap();
        assert_eq!(row.module_id, *module);
        assert_eq!(row.filter_subjects, *filters);
        let spec = specs
            .iter()
            .find(|spec| spec.consumer.durable == *durable)
            .unwrap();
        assert_eq!(
            spec.consumer.filter_subjects,
            filters
                .iter()
                .map(|filter| format!("ck.box_readers.{filter}"))
                .collect::<Vec<_>>()
        );
    }
    for row in EVENT_CONSUMERS {
        for filter in row.filter_subjects {
            if !filter.contains(['*', '>']) {
                names
                    .parse_event_subject(&format!("ck.box_readers.{filter}"))
                    .unwrap();
            }
        }
    }
}

#[test]
fn steps_committed_is_a_versioned_live_only_hint() {
    use cortexkit_bus_naming::{live_hint_subscriptions, LIVE_HINT_READERS};
    let names = AccountNames::derive("box_hints").unwrap();
    let reader = LIVE_HINT_READERS
        .iter()
        .find(|row| row.module_id == "magic-context")
        .unwrap();
    assert_eq!(
        reader.subjects,
        [
            "event.astrocyte.steps_committed.v1",
            "event.striatum.preferences_changed.v1"
        ]
    );
    assert!(live_hint_subscriptions(&names, "magic-context")
        .unwrap()
        .contains(&"ck.box_hints.live.astrocyte.steps_committed.v1".to_owned()));
    for row in LIVE_HINT_READERS {
        for subject in row.subjects {
            names
                .parse_event_subject(&format!("ck.box_hints.{subject}"))
                .unwrap();
        }
    }
    assert!(!EVENT_CONSUMERS
        .iter()
        .filter(|row| row.module_id == "magic-context")
        .flat_map(|row| row.filter_subjects)
        .any(|subject| subject.contains("steps_committed")));
}

#[test]
fn basal_hears_that_mail_matches_changed_from_the_two_mail_sources_only() {
    use cortexkit_bus_naming::{live_hint_subscriptions, LIVE_HINT_READERS};
    let names = AccountNames::derive("box_hints").unwrap();
    let heard: Vec<_> = live_hint_subscriptions(&names, "basal")
        .unwrap()
        .into_iter()
        .filter(|subject| subject.contains(".mail_"))
        .collect();
    assert_eq!(
        heard,
        ["cerebellum", "plexus"].map(|source| {
            names
                .live_subject(source, "mail_matches_changed", 1)
                .unwrap()
        })
    );
    // Nobody else hears it, and nobody can read it from a stream.
    let others = LIVE_HINT_READERS
        .iter()
        .filter(|row| row.module_id != "basal")
        .flat_map(|row| row.subjects)
        .chain(EVENT_CONSUMERS.iter().flat_map(|row| row.filter_subjects));
    assert!(!others
        .into_iter()
        .any(|subject| subject.contains("mail_matches_changed")));
}

#[test]
fn only_the_reviewed_readers_receive_a_model_list_trust_change() {
    use cortexkit_bus_naming::{may_fetch_event_body, EVENT_CONSUMERS};
    let subject = "event.fusiform.catalog_trust.v1";
    let readers: Vec<_> = EVENT_CONSUMERS
        .iter()
        .filter(|row| row.filter_subjects.contains(&subject))
        .map(|row| row.durable)
        .collect();
    assert_eq!(readers, ["m_astrocyte_catalog", "m_colliculus_events"]);
    assert!(may_fetch_event_body("astrocyte", subject));
    assert!(may_fetch_event_body("colliculus", subject));
    assert!(!may_fetch_event_body("striatum", subject));
}

#[test]
fn prefrontal_reads_the_turns_of_other_harnesses_and_nothing_else_of_them() {
    use cortexkit_bus_naming::may_fetch_event_body;
    for turn in ["turn_started", "turn_ended"] {
        let event = format!("event.thalamus-harness.{turn}");
        assert!(may_fetch_event_body("prefrontal", &format!("{event}.v1")));
        assert!(!may_fetch_event_body("prefrontal", &format!("{event}.v2")));
        assert!(!may_fetch_event_body("striatum", &format!("{event}.v1")));
    }
    let step = "event.thalamus-harness.step.finished.v1";
    assert!(!may_fetch_event_body("prefrontal", step));
}

#[test]
fn saved_plugin_change_keeps_its_live_hint_and_only_the_exact_body_grant() {
    use cortexkit_bus_naming::{live_hint_subscriptions, may_fetch_event_body, LIVE_HINT_READERS};
    let names = AccountNames::derive("box_hints").unwrap();
    for event in ["plugin_access_changed", "plugin_skills_changed"] {
        let subject = format!("event.plexus.{event}.v1");
        let hint = names.live_subject("plexus", event, 1).unwrap();
        let live = live_hint_subscriptions(&names, "prefrontal").unwrap();
        assert_eq!(live.iter().filter(|s| **s == hint).count(), 1);
        assert!(!LIVE_HINT_READERS
            .iter()
            .any(|r| r.subjects.contains(&subject.as_str())));
        assert!(may_fetch_event_body("prefrontal", &subject));
        assert!(!may_fetch_event_body(
            "prefrontal",
            &format!("event.plexus.{event}.v2")
        ));
        assert!(!may_fetch_event_body("magic-context", &subject));
    }
    assert!(!may_fetch_event_body(
        "prefrontal",
        "event.plexus.route_fact.v1"
    ));
}

#[test]
fn preference_change_is_exact_and_live_only() {
    use cortexkit_bus_naming::{live_hint_subscriptions, may_fetch_event_body, LIVE_HINT_READERS};
    let names = AccountNames::derive("box_hints").unwrap();
    let subject = "event.striatum.preferences_changed.v1";
    let readers = LIVE_HINT_READERS
        .iter()
        .filter(|r| r.subjects.contains(&subject))
        .map(|r| r.module_id)
        .collect::<Vec<_>>();
    assert_eq!(readers, ["magic-context", "broca", "prefrontal"]);
    for module in readers {
        let live = live_hint_subscriptions(&names, module).unwrap();
        assert!(live.contains(
            &names
                .live_subject("striatum", "preferences_changed", 1)
                .unwrap()
        ));
        assert!(!may_fetch_event_body(module, subject));
    }
}

#[test]
fn event_body_fetch_is_allowed_only_to_listed_readers_of_that_event() {
    use cortexkit_bus_naming::may_fetch_event_body;
    for subject in [
        "event.broca.run.started.v1",
        "event.broca.run.ended.v1",
        "event.thalamus-harness.turn_started.v1",
        "event.thalamus-harness.turn_ended.v1",
    ] {
        assert!(may_fetch_event_body("astrocyte", subject), "{subject}");
        assert!(!may_fetch_event_body("striatum", subject), "{subject}");
    }
    // Magic Context reads run and turn ends, not starts.
    assert!(may_fetch_event_body(
        "magic-context",
        "event.broca.run.ended.v1"
    ));
    assert!(may_fetch_event_body(
        "magic-context",
        "event.thalamus-harness.turn_ended.v1"
    ));
    assert!(!may_fetch_event_body(
        "magic-context",
        "event.broca.run.started.v1"
    ));
    // `>` covers deeper subjects; reader-qualified filters match only their reader.
    assert!(may_fetch_event_body(
        "prefrontal",
        "event.broca.anything.v1"
    ));
    assert!(may_fetch_event_body(
        "prefrontal",
        "event.aft.late_result_ready.v1.prefrontal"
    ));
    assert!(!may_fetch_event_body(
        "prefrontal",
        "event.aft.late_result_ready.v1.broca"
    ));
    assert!(!may_fetch_event_body(
        "prefrontal",
        "event.aft.late_result_ready.v1"
    ));
    // Unknown modules, empty tokens and partial matches are refused.
    assert!(!may_fetch_event_body(
        "nobody",
        "event.broca.run.started.v1"
    ));
    assert!(!may_fetch_event_body(
        "astrocyte",
        "event.broca..run.started.v1"
    ));
    assert!(!may_fetch_event_body(
        "astrocyte",
        "event.broca.run.started"
    ));
    assert!(!may_fetch_event_body("astrocyte", ""));
}
