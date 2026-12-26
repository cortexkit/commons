use cortexkit_bus_naming::{
    generate_permission_golden, validate_permission_file, AccountNames, GrantError, Principal,
    PINNED_GOLDEN_FIXTURE,
};

const CHECKED_IN_GOLDEN: &str = include_str!("grants/permission_golden.txt");

#[test]
fn permission_golden_is_unconditional_and_host_independent() {
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    assert_eq!(document.render(), CHECKED_IN_GOLDEN);

    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    validate_permission_file(CHECKED_IN_GOLDEN, &account).unwrap();
}

#[test]
fn generator_refuses_invalid_account_before_emitting_permissions() {
    let mut fixture = PINNED_GOLDEN_FIXTURE;
    fixture.account = "box_a-b";
    let error = generate_permission_golden(fixture).expect_err("invalid account must not emit");
    assert!(matches!(error, GrantError::Naming(_)));
    assert!(error.to_string().contains("box_a-b"));
}

#[test]
fn permission_model_is_allow_only_and_expands_all_streams() {
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let rendered = document.render();

    assert!(rendered.lines().any(|line| line.starts_with("allow ")));
    assert!(!rendered.lines().any(|line| line.starts_with("deny ")));
    // async-nats 0.50 starts a KV watch by publishing to the bare CREATE subject;
    // allowing only the suffixed form causes the server to reject that exact publish.
    assert!(rendered.contains(
        "allow participant publish $JS.API.CONSUMER.CREATE.KV_CK_BOX_GOLDENFIXTURE_CENSUS\n"
    ));
    for stream in account.streams().all() {
        assert!(rendered
            .split_whitespace()
            .any(|field| { field.split('.').any(|token| token == stream) }));
    }

    let account_subject_prefix = format!("ck.{}.", account.account());
    let activity_subject = account.event_subject("subc", "activity", 1).unwrap();
    for entry in document
        .allows()
        .iter()
        .filter(|entry| entry.principal == Principal::Bus)
    {
        if entry.subject.starts_with(&account_subject_prefix) {
            assert!(
                entry.subject == account.sentinel_ping()
                    || entry.subject == activity_subject
                    || entry.subject == account.fedsend_dead_binding(),
                "the bus management identity may publish diagnostics but not workloads"
            );
        }
    }
}

#[test]
fn census_watches_get_only_unnamed_consumer_create() {
    use cortexkit_bus_naming::Operation;
    use std::collections::BTreeSet;

    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let stream = &account.buckets().census_stream;
    let bare = format!("$JS.API.CONSUMER.CREATE.{stream}");
    let named = format!("{bare}.>");
    let durable = format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.>");
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    let readers = document
        .allows()
        .iter()
        .map(|entry| entry.principal)
        .filter(|principal| !matches!(principal, Principal::Bus | Principal::System))
        .collect::<BTreeSet<_>>();

    for principal in readers {
        let create = document
            .allows()
            .iter()
            .filter(|entry| {
                entry.principal == principal
                    && entry.operation == Operation::Publish
                    && [&bare, &named, &durable]
                        .iter()
                        .any(|pattern| subjects_overlap(&entry.subject, pattern))
            })
            .map(|entry| entry.subject.as_str())
            .collect::<Vec<_>>();
        assert_eq!(create, [bare.as_str()], "{}", principal.as_str());
    }
}

#[test]
fn forbidden_permission_shapes_fail_the_build_validator() {
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();

    let with_partial_wildcard = format!(
        "{CHECKED_IN_GOLDEN}allow bus publish $JS.API.STREAM.INFO.CK_BOX_GOLDENFIXTURE_*\n"
    );
    let partial_error = validate_permission_file(&with_partial_wildcard, &account)
        .expect_err("partial-token wildcard must fail");
    assert!(partial_error.to_string().contains("whole subject token"));

    let with_deny =
        format!("{CHECKED_IN_GOLDEN}deny participant publish ck.box_goldenfixture.sentinel.ping\n");
    let deny_error =
        validate_permission_file(&with_deny, &account).expect_err("deny entry must fail");
    assert!(deny_error
        .to_string()
        .contains("deny entries are forbidden"));
}

#[test]
fn permission_validator_accepts_declared_module_principals_and_rejects_unknown() {
    use cortexkit_bus_naming::{EVENT_CONSUMERS, LIVE_HINT_READERS, MODULE_BUCKETS};

    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let validate = |principal: &str| {
        let document =
            format!("{CHECKED_IN_GOLDEN}allow {principal} publish ck.box_goldenfixture.example\n");
        validate_permission_file(&document, &account)
    };
    // A principal that only owns or reads a bucket, with no event durable, must
    // be accepted: the validator may not derive its principals from the event
    // table alone. Entorhinal was the last such principal until it gained an
    // event durable, so this runs only while the tables still hold one. The
    // loop below still validates every bucket principal either way.
    if let Some(bucket_only) = MODULE_BUCKETS
        .iter()
        .flat_map(|bucket| std::iter::once(bucket.owner).chain(bucket.readers.iter().copied()))
        .find(|module| {
            !EVENT_CONSUMERS
                .iter()
                .any(|entry| entry.module_id == *module)
        })
    {
        validate(bucket_only).expect("bucket-only principal must be accepted");
    }
    validate("occipital").expect("the views reader and event consumer must be accepted");

    for module in MODULE_BUCKETS
        .iter()
        .flat_map(|bucket| std::iter::once(bucket.owner).chain(bucket.readers.iter().copied()))
        .chain(LIVE_HINT_READERS.iter().map(|reader| reader.module_id))
        .chain(EVENT_CONSUMERS.iter().map(|reader| reader.module_id))
    {
        validate(module).unwrap_or_else(|error| panic!("{module}: {error}"));
    }
    for module in ["thalamus", "prefrontal-core", "unknown-test-module"] {
        let error = validate(module).expect_err("unlisted principal must be refused");
        assert!(error.to_string().contains("unknown principal"));
    }
}

#[test]
fn golden_names_bound_and_refused_fixture_identities() {
    for literal in [
        "box_goldenfixture",
        "ckbus",
        "agent_gold_a",
        "agent_gold_b",
        "room_gold_bound",
        "room_gold_unbound",
        "basal",
        "other",
        "prefrontal",
    ] {
        assert!(CHECKED_IN_GOLDEN.contains(literal), "missing {literal}");
    }
    assert!(CHECKED_IN_GOLDEN.contains("workload-publish"));
    assert!(CHECKED_IN_GOLDEN.contains("unbound-room"));
}

/// NATS subject matching: `*` matches one token, a final `>` one or more.
fn subject_matches(pattern: &str, subject: &str) -> bool {
    let pattern = pattern.split('.').collect::<Vec<_>>();
    let subject = subject.split('.').collect::<Vec<_>>();
    for (index, token) in pattern.iter().enumerate() {
        match *token {
            ">" => return subject.len() > index,
            "*" if index < subject.len() => {}
            literal if subject.get(index) == Some(&literal) => {}
            _ => return false,
        }
    }
    pattern.len() == subject.len()
}

#[test]
fn basal_broad_filter_includes_its_card_settled_event_without_a_table_row() {
    use cortexkit_bus_naming::{flow_engine_consumer_spec, EVENT_CONSUMERS};
    let account = AccountNames::derive("box_readers").unwrap();
    let basal = flow_engine_consumer_spec(&account, "basal").unwrap();
    assert_eq!(basal.consumer.durable, "m_basal");
    assert_eq!(basal.consumer.filter_subjects, ["ck.box_readers.event.>"]);
    assert!(subject_matches(
        &basal.consumer.filter_subjects[0],
        "ck.box_readers.event.cingulate.card_settled.v1.basal"
    ));
    assert!(!EVENT_CONSUMERS.iter().any(|row| row.module_id == "basal"));
}

fn allowed(
    allows: &[cortexkit_bus_naming::AllowEntry],
    principal: Principal,
    operation: cortexkit_bus_naming::Operation,
    subject: &str,
) -> bool {
    allows.iter().any(|entry| {
        entry.principal == principal
            && entry.operation == operation
            && subject_matches(&entry.subject, subject)
    })
}

#[test]
fn every_expected_refusal_is_actually_refused_by_the_allows() {
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    for refusal in document.refused() {
        assert!(
            !allowed(
                document.allows(),
                refusal.principal,
                refusal.operation,
                &refusal.subject
            ),
            "{} may {} {} ({}), which the golden says is refused",
            refusal.principal.as_str(),
            refusal.operation.as_str(),
            refusal.subject,
            refusal.reason
        );
    }
}

#[test]
fn participants_read_any_agent_durable_but_publish_no_workload() {
    use cortexkit_bus_naming::{participant_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows =
        participant_permissions(&account, "ckhost", "ckhost", &["room_gold_bound"]).unwrap();

    for agent in ["agent_gold_a", "agent_gold_b", "agent_never_seen"] {
        let consumer = AccountNames::consumer_name(agent).unwrap();
        for stream in account.streams().agent_streams() {
            for subject in [
                format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.{consumer}"),
                format!("$JS.API.CONSUMER.INFO.{stream}.{consumer}"),
                format!("$JS.ACK.{stream}.{consumer}.1.2.3.4.5"),
            ] {
                assert!(
                    allowed(
                        &allows,
                        Principal::Participant,
                        Operation::Publish,
                        &subject
                    ),
                    "participant cannot {subject}"
                );
            }
        }
    }

    // The only account subjects a participant may publish are the dead-letter
    // record, its own module's events and its bound room's posts.
    let account_prefix = format!("ck.{}.", account.account());
    let published = allows
        .iter()
        .filter(|entry| entry.operation == Operation::Publish)
        .filter(|entry| entry.subject.starts_with(&account_prefix))
        .map(|entry| entry.subject.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        published,
        vec![
            account.effect_dead(),
            account.event_publish_grant("ckhost").unwrap(),
            account.room_post("room_gold_bound").unwrap()
        ]
    );
}

/// The delivery authority's grant is a participant's plus exactly: publish on
/// the workload bindings and delivery dead letters, plus pull, ack, consumer
/// info and stream info on its own ROOM, INBOX and CORE_WORK durables.
#[test]
fn the_delivery_authority_adds_only_workload_bindings_and_its_module_durables() {
    use cortexkit_bus_naming::{delivery_authority_permissions, participant_permissions};
    use std::collections::BTreeSet;
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let participant = participant_permissions(&account, "ckcore", "ckcore", &["room_gold_bound"])
        .unwrap()
        .into_iter()
        .map(|entry| (entry.operation, entry.subject))
        .collect::<BTreeSet<_>>();
    let authority =
        delivery_authority_permissions(&account, "ckcore", "ckcore", &["room_gold_bound"]).unwrap();
    assert!(authority
        .iter()
        .all(|entry| entry.principal == Principal::DeliveryAuthority));
    let authority = authority
        .into_iter()
        .map(|entry| (entry.operation, entry.subject))
        .collect::<BTreeSet<_>>();

    assert!(participant.is_subset(&authority));
    let extra = authority
        .difference(&participant)
        .map(|(operation, subject)| {
            assert_eq!(operation.as_str(), "publish");
            subject.clone()
        })
        .collect::<BTreeSet<_>>();
    let (wake, peer, effect, room) = (
        account.wake_binding(),
        account.peer_binding(),
        account.effect_binding(),
        account.room_binding(),
    );
    let room_stream = &account.streams().room;
    let (ack, info, next, stream_info) = (
        format!("$JS.ACK.{room_stream}.m_ckcore.>"),
        format!("$JS.API.CONSUMER.INFO.{room_stream}.m_ckcore"),
        format!("$JS.API.CONSUMER.MSG.NEXT.{room_stream}.m_ckcore"),
        format!("$JS.API.STREAM.INFO.{room_stream}"),
    );
    let mut expected = BTreeSet::from([
        ack,
        info,
        next,
        stream_info,
        effect,
        peer,
        room,
        wake,
        account.delivery_dead(),
    ]);
    expected.extend(account.inbox_bindings());
    expected.extend(account.core_work_bindings());
    for stream in [&account.streams().inbox, &account.streams().core_work] {
        expected.extend([
            format!("$JS.ACK.{stream}.m_ckcore.>"),
            format!("$JS.API.CONSUMER.INFO.{stream}.m_ckcore"),
            format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_ckcore"),
            format!("$JS.API.STREAM.INFO.{stream}"),
        ]);
    }
    assert_eq!(extra, expected);
}

#[test]
fn agent_streams_are_wake_peer_and_effect_only() {
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let streams = account.streams();
    assert_eq!(
        streams.agent_streams(),
        [
            streams.wake.as_str(),
            streams.peer.as_str(),
            streams.effect.as_str()
        ]
    );

    // The bus lists and purges agent durables on exactly those streams.
    let bus = cortexkit_bus_naming::bus_permissions(&account, "ckbus").unwrap();
    for stream in streams.all() {
        for verb in ["CONSUMER.NAMES", "STREAM.PURGE"] {
            let subject = format!("$JS.API.{verb}.{stream}");
            let granted = bus.iter().any(|entry| entry.subject == subject);
            assert_eq!(
                granted,
                streams.agent_streams().contains(&stream),
                "{subject}"
            );
        }
    }
}

/// Whether some subject can match both patterns. A refused row may itself carry
/// a wildcard (a named consumer create ends in its filter, `ck.{acct}.event.>`),
/// so an allow entry counts as matching it when the two patterns share any
/// subject, not only when the allow matches the row's literal text.
fn subjects_overlap(left: &str, right: &str) -> bool {
    fn overlap(left: &[&str], right: &[&str]) -> bool {
        match (left.first(), right.first()) {
            (None, None) => true,
            (None, Some(_)) | (Some(_), None) => false,
            (Some(&">"), Some(_)) | (Some(_), Some(&">")) => true,
            (Some(l), Some(r)) if l == r || *l == "*" || *r == "*" => {
                overlap(&left[1..], &right[1..])
            }
            _ => false,
        }
    }
    overlap(
        &left.split('.').collect::<Vec<_>>(),
        &right.split('.').collect::<Vec<_>>(),
    )
}

/// The flow engine may create only unnamed (ephemeral) consumers on the event
/// stream and may delete none. A golden diff alone would not prove that: a
/// widened grant regenerates into a golden that matches its generator. So this
/// asserts the property itself, that no flow-engine allow entry overlaps any
/// flow-engine refused row.
#[test]
fn flow_engine_cannot_name_a_durable() {
    use cortexkit_bus_naming::Operation;
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let stream = &account.streams().event;
    let refused = document
        .refused()
        .iter()
        .filter(|row| row.principal == Principal::FlowEngine)
        .collect::<Vec<_>>();

    // The refused rows for durable create, named create and consumer delete
    // must be in the golden; without them the overlap check below would pass
    // over nothing.
    let event_binding = account.event_binding();
    for expected in [
        format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.m_other"),
        format!("$JS.API.CONSUMER.CREATE.{stream}.m_basal.{event_binding}"),
        format!("$JS.API.CONSUMER.DELETE.{stream}.m_other"),
        format!("$JS.API.CONSUMER.DELETE.{stream}.m_basal"),
    ] {
        assert!(
            refused
                .iter()
                .any(|row| row.operation == Operation::Publish && row.subject == expected),
            "the golden lacks the refused flow-engine row {expected}"
        );
    }

    assert_no_allow_overlaps(&document, &refused);
}

/// Fails when any allow entry of a refused row's own principal and operation
/// shares a subject with that row.
fn assert_no_allow_overlaps(
    document: &cortexkit_bus_naming::PermissionDocument,
    refused: &[&cortexkit_bus_naming::RefusedEntry],
) {
    for row in refused {
        for allow in document
            .allows()
            .iter()
            .filter(|allow| allow.principal == row.principal && allow.operation == row.operation)
        {
            assert!(
                !subjects_overlap(&allow.subject, &row.subject),
                "{} allow {} {} matches the refused row {} ({})",
                allow.principal.as_str(),
                allow.operation.as_str(),
                allow.subject,
                row.subject,
                row.reason
            );
        }
    }
}

/// The ROOM module durable `m_prefrontal` is the delivery authority's
/// alone, and only that one durable: no participant reads it, the delivery
/// authority reads no other ROOM consumer and creates or deletes none, and the
/// flow engine does not touch ROOM. As with the flow engine, a golden diff
/// would not catch a widened grant, so this asserts that no allow entry
/// overlaps any refused row on the ROOM stream or its subjects.
#[test]
fn only_the_delivery_authority_reads_the_room_durable_and_only_its_own() {
    use cortexkit_bus_naming::Operation;
    let document = generate_permission_golden(PINNED_GOLDEN_FIXTURE).unwrap();
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let stream = &account.streams().room;
    let room_prefix = format!("ck.{}.room.", account.account());
    let touches_room = |subject: &str| {
        subject.starts_with(&room_prefix) || subject.split('.').any(|token| token == stream)
    };
    let refused = document
        .refused()
        .iter()
        .filter(|row| touches_room(&row.subject))
        .collect::<Vec<_>>();

    let binding = account.room_binding();
    for (principal, expected) in [
        (
            Principal::Participant,
            format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_prefrontal"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_other"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_ckbus"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.CREATE.{stream}"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.CREATE.{stream}.m_prefrontal.{binding}"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.m_prefrontal"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.DELETE.{stream}.m_prefrontal"),
        ),
        (
            Principal::DeliveryAuthority,
            format!("$JS.API.CONSUMER.DELETE.{stream}.m_other"),
        ),
        (
            Principal::FlowEngine,
            format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_prefrontal"),
        ),
        (
            Principal::FlowEngine,
            format!("$JS.API.STREAM.INFO.{stream}"),
        ),
        (
            Principal::FlowEngine,
            account.room_post(PINNED_GOLDEN_FIXTURE.bound_room).unwrap(),
        ),
    ] {
        assert!(
            refused.iter().any(|row| row.principal == principal
                && row.operation == Operation::Publish
                && row.subject == expected),
            "the golden lacks the refused {} row {expected}",
            principal.as_str()
        );
    }

    assert_no_allow_overlaps(&document, &refused);

    // The positive half: the delivery authority does hold its own durable and
    // the ROOM binding, so the refusals above are not passing over a grant that
    // was never made.
    for subject in [
        format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_prefrontal"),
        format!("$JS.API.CONSUMER.INFO.{stream}.m_prefrontal"),
        format!("$JS.ACK.{stream}.m_prefrontal.1.2.3.4.5"),
        format!("$JS.API.STREAM.INFO.{stream}"),
        account
            .room_post(PINNED_GOLDEN_FIXTURE.unbound_room)
            .unwrap(),
    ] {
        assert!(
            allowed(
                document.allows(),
                Principal::DeliveryAuthority,
                Operation::Publish,
                &subject
            ),
            "delivery authority cannot {subject}"
        );
    }
}

#[test]
fn flow_engine_reads_its_own_durable_and_replays_through_ephemeral_consumers_only() {
    use cortexkit_bus_naming::{flow_engine_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows = flow_engine_permissions(&account, "UBASALKEY", "basal").unwrap();
    assert!(allows
        .iter()
        .all(|entry| entry.principal == Principal::FlowEngine));
    let stream = &account.streams().event;
    let may = |operation: Operation, subject: &str| {
        allowed(&allows, Principal::FlowEngine, operation, subject)
    };

    for subject in [
        format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_basal"),
        format!("$JS.API.CONSUMER.INFO.{stream}.m_basal"),
        format!("$JS.ACK.{stream}.m_basal.1.2.3.4.5"),
        format!("$JS.API.STREAM.INFO.{stream}"),
        format!("$JS.API.CONSUMER.CREATE.{stream}"),
        format!("$JS.API.CONSUMER.INFO.{stream}.server_named_ephemeral"),
        format!("$JS.FC.{stream}.server_named_ephemeral.1.2"),
        account.effect_dead(),
        account
            .event_subject("basal", "flow_instance_created", 1)
            .unwrap(),
    ] {
        assert!(
            may(Operation::Publish, &subject),
            "flow engine cannot {subject}"
        );
    }
    assert!(may(Operation::Subscribe, "_INBOX.UBASALKEY.reply"));

    for subject in [
        format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.m_other"),
        format!("$JS.ACK.{stream}.m_other.1.2.3.4.5"),
        format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.m_basal"),
        format!("$JS.API.CONSUMER.CREATE.{stream}.m_basal"),
        format!("$JS.API.CONSUMER.DELETE.{stream}"),
        account
            .event_subject("other", "pull_request_review", 1)
            .unwrap(),
    ] {
        assert!(
            !may(Operation::Publish, &subject),
            "flow engine may {subject}"
        );
    }

    // No consumer delete on the event stream in any form: the flow engine
    // creates its ephemeral consumers with a short inactivity threshold, so
    // the server removes abandoned ones (see `flow_engine_permissions`).
    let delete_prefix = format!("$JS.API.CONSUMER.DELETE.{stream}");
    assert!(!allows
        .iter()
        .any(|entry| entry.subject.starts_with(&delete_prefix)));

    // The only account subjects the flow engine publishes are the dead-letter
    // record and its own module events.
    let account_prefix = format!("ck.{}.", account.account());
    let published = allows
        .iter()
        .filter(|entry| entry.operation == Operation::Publish)
        .filter(|entry| entry.subject.starts_with(&account_prefix))
        .map(|entry| entry.subject.clone())
        .collect::<Vec<_>>();
    let mut expected = vec![
        account.effect_dead(),
        account.event_publish_grant("basal").unwrap(),
    ];
    expected.sort();
    let mut published = published;
    published.sort();
    assert_eq!(published, expected);

    assert!(flow_engine_permissions(&account, "UBASALKEY", "basal.>").is_err());
    assert!(flow_engine_permissions(&account, "UBASAL.>", "basal").is_err());
}

#[test]
fn participants_publish_only_their_own_module_events() {
    use cortexkit_bus_naming::{participant_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows = participant_permissions(&account, "ckgithub", "github", &[]).unwrap();
    let own = account
        .event_subject("github", "pull_request_review", 2)
        .unwrap();
    let foreign = account
        .event_subject("discord", "pull_request_review", 2)
        .unwrap();
    assert!(allowed(
        &allows,
        Principal::Participant,
        Operation::Publish,
        &own
    ));
    assert!(!allowed(
        &allows,
        Principal::Participant,
        Operation::Publish,
        &foreign
    ));
    assert!(participant_permissions(&account, "ckgithub", "git.hub", &[]).is_err());

    let allows = participant_permissions(&account, "ckcallosum", "callosum", &[]).unwrap();
    assert!(allowed(
        &allows,
        Principal::Participant,
        Operation::Publish,
        "ck.box_goldenfixture.event.callosum.device_removed.v1"
    ));
}

#[test]
fn the_bus_creates_module_durables_on_the_event_stream() {
    use cortexkit_bus_naming::{bus_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows = bus_permissions(&account, "ckbus").unwrap();
    let stream = &account.streams().event;
    let durable = AccountNames::module_consumer_name("basal").unwrap();
    for subject in [
        format!("$JS.API.STREAM.CREATE.{stream}"),
        format!("$JS.API.STREAM.UPDATE.{stream}"),
        format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.{durable}"),
        format!(
            "$JS.API.CONSUMER.CREATE.{stream}.{durable}.{}",
            account.event_binding()
        ),
        format!("$JS.API.CONSUMER.INFO.{stream}.{durable}"),
    ] {
        assert!(
            allowed(&allows, Principal::Bus, Operation::Publish, &subject),
            "bus cannot {subject}"
        );
    }
}

#[test]
fn bus_activity_mirror_publish_grant_is_exact() {
    use cortexkit_bus_naming::{bus_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows = bus_permissions(&account, "ckbus").unwrap();
    let activity = account.event_subject("subc", "activity", 1).unwrap();
    let subc_publishes = allows
        .iter()
        .filter(|entry| {
            entry.principal == Principal::Bus
                && entry.operation == Operation::Publish
                && entry
                    .subject
                    .starts_with(&format!("ck.{}.event.subc.", account.account()))
        })
        .map(|entry| entry.subject.as_str())
        .collect::<Vec<_>>();

    assert_eq!(subc_publishes, [activity.as_str()]);
}

#[test]
fn system_user_can_look_up_account_claims_and_read_only_its_own_replies() {
    use cortexkit_bus_naming::{system_permissions, Operation};
    let allows = system_permissions("cksys").unwrap();
    let has = |operation: Operation, subject: &str| {
        allows
            .iter()
            .any(|entry| entry.operation == operation && entry.subject == subject)
    };
    assert!(has(Operation::Publish, "$SYS.REQ.ACCOUNT.*.CLAIMS.LOOKUP"));
    assert!(has(Operation::Publish, "$SYS.REQ.CLAIMS.LIST"));
    assert!(has(Operation::Subscribe, "_INBOX.cksys.>"));
    // Replies are scoped to the system user's own inbox, never every inbox.
    assert!(!has(Operation::Subscribe, "_INBOX.>"));
    assert!(system_permissions("cksys.>").is_err());
}

#[test]
fn system_user_can_read_leaf_connections_but_not_subscribe_to_requests() {
    use cortexkit_bus_naming::{system_permissions, Operation};
    let entries = system_permissions("cksys").unwrap();
    for server in ["server_a", "server_b"] {
        let subject = format!("$SYS.REQ.SERVER.{server}.LEAFZ");
        assert!(allowed(
            &entries,
            Principal::System,
            Operation::Publish,
            &subject
        ));
        assert!(!allowed(
            &entries,
            Principal::System,
            Operation::Subscribe,
            &subject
        ));
    }
    for subject in [
        "$SYS.REQ.SERVER.server_a.VARZ",
        "$SYS.REQ.SERVER.server_a.CONNZ",
    ] {
        assert!(!allowed(
            &entries,
            Principal::System,
            Operation::Publish,
            subject
        ));
    }
}

#[test]
fn non_table_modules_keep_the_exact_participant_grant() {
    use cortexkit_bus_naming::{participant_permissions, Operation};
    let account = AccountNames::derive(PINNED_GOLDEN_FIXTURE.account).unwrap();
    let allows = participant_permissions(&account, "ckbus", "ckbus", &["room_gold_bound"]).unwrap();
    let rendered = allows
        .iter()
        .map(|entry| {
            format!(
                "allow participant {} {}",
                entry.operation.as_str(),
                entry.subject
            )
        })
        .collect::<Vec<_>>();
    let expected = CHECKED_IN_GOLDEN
        .lines()
        .filter(|line| line.starts_with("allow participant "))
        .collect::<Vec<_>>();
    assert_eq!(rendered, expected);
    assert!(!allowed(
        &allows,
        Principal::Participant,
        Operation::Publish,
        &format!(
            "$JS.API.CONSUMER.MSG.NEXT.{}.m_ckbus",
            account.streams().event
        )
    ));
}

#[test]
fn event_consumer_grants_and_federation_publishes_are_exact() {
    use cortexkit_bus_naming::{participant_permissions, AllowEntry, Operation, EVENT_CONSUMERS};
    use std::collections::BTreeSet;
    let account = AccountNames::derive("box_readers").unwrap();
    for module_id in [
        "prefrontal",
        "astrocyte",
        "striatum",
        "thalamus-harness",
        "thalamus",
        "broca",
        "magic-context",
        "occipital",
        "cerebellum",
        "aft",
        "plexus",
        "wernicke",
        "colliculus",
        "entorhinal",
    ] {
        let baseline = participant_permissions(&account, "UPFC", "ordinary", &[])
            .unwrap()
            .into_iter()
            .map(|mut entry| {
                if entry.subject == "ck.box_readers.event.ordinary.>" {
                    entry.subject = format!("ck.box_readers.event.{module_id}.>");
                }
                entry
            })
            .collect::<BTreeSet<_>>();
        let actual = participant_permissions(&account, "UPFC", module_id, &[])
            .unwrap()
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert!(baseline.is_subset(&actual));
        let extra = actual
            .difference(&baseline)
            .cloned()
            .collect::<BTreeSet<_>>();
        let expected = EVENT_CONSUMERS
            .iter()
            .filter(|reader| reader.module_id == module_id)
            .flat_map(|reader| {
                [
                    format!(
                        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.{}",
                        reader.durable
                    ),
                    format!("$JS.ACK.CK_BOX_READERS_EVENT.{}.>", reader.durable),
                    format!(
                        "$JS.API.CONSUMER.INFO.CK_BOX_READERS_EVENT.{}",
                        reader.durable
                    ),
                ]
            })
            .chain(
                ["peer", "wake"]
                    .into_iter()
                    .filter(|_| module_id == "prefrontal")
                    .map(|family| format!("ck.box_readers.fedsend.*.{family}.>")),
            )
            .map(|subject| AllowEntry {
                principal: Principal::Participant,
                operation: Operation::Publish,
                subject,
            })
            .chain(
                [
                    "ck.box_readers.event.broca.run.started.v1",
                    "ck.box_readers.event.broca.run.paused.v1",
                    "ck.box_readers.event.broca.run.ended.v1",
                    "ck.box_readers.event.cingulate.card_settled.v1.cerebellum",
                ]
                .into_iter()
                .filter(|_| module_id == "cerebellum")
                .map(|subject| AllowEntry {
                    principal: Principal::Participant,
                    operation: Operation::Subscribe,
                    subject: subject.to_owned(),
                }),
            )
            .collect::<BTreeSet<_>>();
        assert_eq!(extra, expected);
        assert!(allowed(
            &actual.into_iter().collect::<Vec<_>>(),
            Principal::Participant,
            Operation::Subscribe,
            "_INBOX.UPFC.reply"
        ));
    }
}

fn assert_event_reader_refused(subjects: &[String]) {
    use cortexkit_bus_naming::{
        delivery_authority_permissions, participant_permissions, Operation,
    };
    let account = AccountNames::derive("box_readers").unwrap();
    for (principal, allows) in [
        (
            Principal::Participant,
            participant_permissions(&account, "UPFC", "prefrontal", &[]).unwrap(),
        ),
        (
            Principal::DeliveryAuthority,
            delivery_authority_permissions(&account, "UPFC", "prefrontal", &[]).unwrap(),
        ),
        (
            Principal::Participant,
            participant_permissions(&account, "UASTRO", "astrocyte", &[]).unwrap(),
        ),
    ] {
        for subject in subjects {
            assert!(
                !allowed(&allows, principal, Operation::Publish, subject),
                "{} may publish {subject}",
                principal.as_str()
            );
        }
    }
}

#[test]
fn event_consumer_cannot_create_consumers() {
    let stream = "CK_BOX_READERS_EVENT";
    assert_event_reader_refused(&[
        format!("$JS.API.CONSUMER.CREATE.{stream}"),
        format!("$JS.API.CONSUMER.CREATE.{stream}.ephemeral"),
        format!("$JS.API.CONSUMER.CREATE.{stream}.m_prefrontal.ck.box_readers.event.broca.>"),
        format!("$JS.API.CONSUMER.DURABLE.CREATE.{stream}.m_prefrontal"),
    ]);
}

#[test]
fn event_consumer_cannot_pull_basal() {
    assert_event_reader_refused(&[
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.m_basal".to_owned(),
        "$JS.ACK.CK_BOX_READERS_EVENT.m_basal.1.2.3.4.5".to_owned(),
        "$JS.API.CONSUMER.INFO.CK_BOX_READERS_EVENT.m_basal".to_owned(),
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.server_ephemeral".to_owned(),
    ]);
}

#[test]
fn event_consumer_cannot_delete_purge_or_directly_read_events() {
    let stream = "CK_BOX_READERS_EVENT";
    assert_event_reader_refused(&[
        format!("$JS.API.CONSUMER.DELETE.{stream}.m_prefrontal"),
        format!("$JS.API.CONSUMER.DELETE.{stream}.m_astrocyte"),
        format!("$JS.API.STREAM.PURGE.{stream}"),
        format!("$JS.API.STREAM.DELETE.{stream}"),
        format!("$JS.API.STREAM.MSG.GET.{stream}"),
        format!("$JS.API.DIRECT.GET.{stream}"),
        format!("$JS.API.DIRECT.GET.{stream}.ck.box_readers.event.broca.run.started.v1"),
    ]);
}

#[test]
fn astrocyte_reads_only_its_own_event_durable_and_publishes_only_its_own_events() {
    use cortexkit_bus_naming::{participant_permissions, Operation};
    let account = AccountNames::derive("box_readers").unwrap();
    let allows = participant_permissions(&account, "UASTRO", "astrocyte", &[]).unwrap();
    for subject in [
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.m_astrocyte",
        "$JS.API.CONSUMER.INFO.CK_BOX_READERS_EVENT.m_astrocyte",
        "$JS.ACK.CK_BOX_READERS_EVENT.m_astrocyte.1.2.3.4.5",
        "ck.box_readers.event.astrocyte.quota_sampled.v1",
    ] {
        assert!(
            allowed(&allows, Principal::Participant, Operation::Publish, subject),
            "astrocyte cannot {subject}"
        );
    }
    for subject in [
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.m_prefrontal",
        "$JS.API.CONSUMER.INFO.CK_BOX_READERS_EVENT.m_prefrontal",
        "$JS.ACK.CK_BOX_READERS_EVENT.m_prefrontal.1.2.3.4.5",
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.m_basal",
        "ck.box_readers.event.insula.quota_sampled.v1",
    ] {
        assert!(
            !allowed(&allows, Principal::Participant, Operation::Publish, subject),
            "astrocyte may publish {subject}"
        );
    }
    assert!(!allowed(
        &allows,
        Principal::Participant,
        Operation::Subscribe,
        "ck.box_readers.event.insula.quota_sampled.v1"
    ));
    assert!(allowed(
        &allows,
        Principal::Participant,
        Operation::Subscribe,
        "_INBOX.UASTRO.reply"
    ));
}

#[test]
fn event_consumer_reads_but_cannot_publish_broca_events() {
    use cortexkit_bus_naming::{participant_permissions, Operation};
    assert_event_reader_refused(&[
        "ck.box_readers.event.broca.run.v1".to_owned(),
        "ck.box_readers.event.broca.run.started.v1".to_owned(),
        "ck.box_readers.event.broca.run.progress.v1".to_owned(),
    ]);
    let account = AccountNames::derive("box_readers").unwrap();
    let allows = participant_permissions(&account, "UPFC", "prefrontal", &[]).unwrap();
    for subject in [
        "$JS.API.CONSUMER.MSG.NEXT.CK_BOX_READERS_EVENT.m_prefrontal",
        "$JS.API.CONSUMER.INFO.CK_BOX_READERS_EVENT.m_prefrontal",
        "$JS.ACK.CK_BOX_READERS_EVENT.m_prefrontal.1.2.3.4.5",
        "ck.box_readers.event.prefrontal.run.started.v1",
    ] {
        assert!(
            allowed(&allows, Principal::Participant, Operation::Publish, subject),
            "reader cannot {subject}"
        );
    }
    for subject in [
        "ck.box_readers.event.broca.run.started.v1",
        "_INBOX.someone_else.reply",
        "ck.box_readers.event.basal.flow_instance_created.v1",
        "ck.box_readers.event.basal.>",
    ] {
        assert!(!allowed(
            &allows,
            Principal::Participant,
            Operation::Subscribe,
            subject
        ));
    }
}

#[test]
fn rescheduled_flows_are_read_through_core_durable_not_direct_subscriptions() {
    use cortexkit_bus_naming::{
        event_consumer_specs, flow_engine_permissions, participant_permissions, Operation,
    };

    let account = AccountNames::derive("box_readers").unwrap();
    let subject = account
        .event_subject("basal", "flow_instance_rescheduled", 1)
        .unwrap();
    let reader = event_consumer_specs(&account)
        .unwrap()
        .into_iter()
        .find(|spec| spec.consumer.durable == "m_prefrontal")
        .unwrap();
    assert!(reader.consumer.filter_subjects.contains(&subject));

    let core = participant_permissions(&account, "UPFC", "prefrontal", &[]).unwrap();
    assert!(!allowed(
        &core,
        Principal::Participant,
        Operation::Subscribe,
        &subject
    ));
    let basal = flow_engine_permissions(&account, "UBASALKEY", "basal").unwrap();
    assert!(allowed(
        &basal,
        Principal::FlowEngine,
        Operation::Publish,
        &subject
    ));
}
