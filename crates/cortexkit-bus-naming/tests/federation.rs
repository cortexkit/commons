use std::collections::BTreeSet;
use std::time::Duration;

use cortexkit_bus_naming::federation::*;
use cortexkit_bus_naming::{
    box_account_denies, bus_permissions, delivery_authority_permissions, federation_consumer_specs,
    flow_engine_permissions, participant_permissions, shipped_streams, system_permissions,
    validate_consumer, validate_streams, AccountNames, ConsumerSpec, DiscardPolicy, LimitError,
    Operation, StorageType, StreamKind, StreamSpec, TokenKind, EVENT_CONSUMERS, GIB, HOUR,
    LIVE_HINT_READERS, MIB, MODULE_BUCKETS,
};
use serde_json::{json, Value};

const SAMPLE_BOX: &str = "0123456789abcdef0123456789abcdef";
// This synthetic key pin is only used in fixtures and tests.
const SAMPLE_HUB_KEY_PIN: &str = "0f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a6978";
const OTHER_HUB_NAME: &str = "98badcfe10325476";

fn sample_box() -> BoxId {
    BoxId::parse(SAMPLE_BOX).unwrap()
}

fn sample_hub() -> HubName {
    HubName::from_key_pin(SAMPLE_HUB_KEY_PIN).unwrap()
}

#[test]
fn consumer_limits_match_stream_families() {
    use cortexkit_bus_naming::CENSUS_MAX_CONSUMERS;

    for hub in [HubKind::SelfHosted, HubKind::Hosted] {
        for spec in hub_streams(&sample_box(), &sample_hub(), hub) {
            assert_eq!(spec.stream.max_consumers, Some(256), "{}", spec.stream.name);
        }
    }

    let account = AccountNames::derive("box_limits").unwrap();
    for spec in shipped_streams(&account)
        .into_iter()
        .chain([fedout_stream()])
    {
        assert_eq!(spec.max_consumers, None, "{}", spec.name);
    }

    for bucket in MODULE_BUCKETS {
        assert_eq!(
            bucket.max_consumers(),
            32,
            "{}/{}",
            bucket.owner,
            bucket.name
        );
    }
    assert_eq!(CENSUS_MAX_CONSUMERS, 128);
}

#[test]
fn federation_hub_name_validates_the_short_name_and_entire_pin() {
    let short = "0f1e2d3c4b5a6978";
    let parsed: HubName = short.parse().unwrap();
    assert_eq!(parsed.as_str(), short);
    assert_eq!(parsed.to_string(), short);
    let pin = format!("{short}{}", "9".repeat(48));
    assert_eq!(HubName::from_key_pin(&pin), Ok(parsed));

    for value in [
        "",
        "0f1e2d3c4b5a697",
        "0f1e2d3c4b5a69780",
        "0F1e2d3c4b5a6978",
        "0g1e2d3c4b5a6978",
        "0f1e2d3c4b5a697>",
        "0f1e2d3c4b5a697 ",
        "é1e2d3c4b5a6978",
        SAMPLE_HUB_KEY_PIN,
    ] {
        assert_eq!(HubName::parse(value), Err(InvalidHubName), "{value:?}");
    }

    for value in [
        short.to_owned(),
        "0".repeat(63),
        "0".repeat(65),
        format!("{short}{}F", "0".repeat(47)),
        format!("{short}{}g", "0".repeat(47)),
        format!("{short}{}\n", "0".repeat(47)),
        format!("{short}{}é", "0".repeat(46)),
        format!("0x{}", "0".repeat(62)),
    ] {
        assert_eq!(
            HubName::from_key_pin(&value),
            Err(InvalidHubName),
            "{value:?}"
        );
    }
}

#[test]
fn federation_names_and_module_prefixes_are_exact() {
    let box_id = sample_box();
    assert_eq!(
        hub_inbox_stream_name(&box_id, &sample_hub()),
        "HUB_INBOX_0123456789abcdef0123456789abcdef_0f1e2d3c4b5a6978"
    );
    assert_eq!(
        inbox_stream_name(&box_id),
        "INBOX_0123456789abcdef0123456789abcdef"
    );
    assert_eq!(
        deliver_prefix(&box_id),
        "ckdel.0123456789abcdef0123456789abcdef"
    );
    assert_eq!(
        module_deliver_prefix(&box_id, "example-module").unwrap(),
        "ckdel.0123456789abcdef0123456789abcdef.example-module"
    );
    for module in ["", "other.module", "*", ">", "module "] {
        assert!(
            module_deliver_prefix(&box_id, module).is_err(),
            "{module:?}"
        );
    }
}

#[test]
fn federation_hub_streams_keep_their_bounds_and_do_not_enter_local_rows() {
    let box_id = sample_box();
    let hub_name = sample_hub();
    let local = shipped_streams(&AccountNames::derive("box_example").unwrap());
    for hub in [HubKind::SelfHosted, HubKind::Hosted] {
        let specs = hub_streams(&box_id, &hub_name, hub);
        let streams: Vec<_> = specs.iter().map(|spec| spec.stream.clone()).collect();
        validate_streams(&streams).unwrap();
        assert_eq!(specs.len(), 16);
        assert!(specs.contains(&hub_inbox_stream(&box_id, &hub_name)));
        assert!(specs.contains(&hub_memory_stream()));
        assert!(specs.contains(&vault_shared_logins_bucket(hub).backing_stream));
        assert!(specs.ends_with(&[
            vault_manifest_active_bucket(hub).backing_stream,
            vault_recovery_key_bucket(hub).backing_stream,
            vault_synced_items_bucket(hub).backing_stream,
            spend_totals_bucket(hub).backing_stream,
            fleet_records_bucket(hub).backing_stream,
            fleet_record_results_bucket(hub).backing_stream,
            if hub == HubKind::Hosted {
                hosted_plexus_events_stream()
            } else {
                hub_plexus_events_stream()
            },
            plexus_watches_bucket(hub).backing_stream,
            engram_deletions_bucket(hub).backing_stream,
        ]));
        for spec in &specs {
            assert!(!local
                .iter()
                .any(|row| row.name == spec.stream.name || row.kind == spec.stream.kind));
            assert!(!spec.stream.work_queue);
        }
    }
    assert_eq!(local.len(), 11);
    assert!(!local.iter().any(|row| matches!(
        row.kind,
        StreamKind::HubInbox
            | StreamKind::HubIdlog
            | StreamKind::HubRooms
            | StreamKind::HubMemory
            | StreamKind::HubMemoryBox
            | StreamKind::HubMemoryFile
            | StreamKind::KvResidence
            | StreamKind::KvVaultSharedLogins
            | StreamKind::KvVaultManifestActive
            | StreamKind::KvVaultRecoveryKey
            | StreamKind::KvVaultSyncedItems
            | StreamKind::KvSpendTotals
            | StreamKind::KvFleetRecords
            | StreamKind::KvFleetRecordResults
            | StreamKind::HubPlexusEvents
            | StreamKind::KvPlexusWatches
            | StreamKind::KvEngramDeletions
            | StreamKind::ObjCuts
            | StreamKind::Fedout
    )));

    let inbox = hub_inbox_stream(&box_id, &hub_name).stream;
    assert_eq!(inbox.max_age, HOUR * 24 * 7);
    assert_eq!(inbox.discard, DiscardPolicy::New);
    assert_eq!(inbox.subjects.len(), 4);
    let idlog = hub_idlog_stream();
    assert_eq!(idlog.stream.subjects, ["ck.fleet.idlog"]);
    assert_eq!(idlog.stream.max_age, Duration::ZERO);
    assert_eq!(idlog.stream.max_bytes, 0);
    assert!(idlog.allow_direct);

    for (hub, replicas) in [(HubKind::SelfHosted, 1), (HubKind::Hosted, 3)] {
        for (kv, bucket, stream_name, max_message_size, max_bytes, allow_rollup_hdrs) in [
            (
                residence_bucket(hub),
                "residence",
                "KV_residence",
                16 * 1024,
                64 * MIB,
                false,
            ),
            (
                vault_shared_logins_bucket(hub),
                "vault-shared-logins",
                "KV_vault-shared-logins",
                262_144,
                64 * MIB,
                false,
            ),
            (
                vault_manifest_active_bucket(hub),
                "vault-manifest-active",
                "KV_vault-manifest-active",
                16 * 1024,
                16 * MIB,
                false,
            ),
            (
                vault_recovery_key_bucket(hub),
                "vault-recovery-key",
                "KV_vault-recovery-key",
                4 * 1024,
                MIB,
                false,
            ),
            (
                vault_synced_items_bucket(hub),
                "vault-synced-items",
                "KV_vault-synced-items",
                262_144,
                64 * MIB,
                false,
            ),
            (
                spend_totals_bucket(hub),
                "astrocyte-spend-totals",
                "KV_astrocyte-spend-totals",
                64 * 1024,
                MIB,
                false,
            ),
            (
                fleet_records_bucket(hub),
                "fleet-records",
                "KV_fleet-records",
                128 * 1024,
                256 * MIB,
                false,
            ),
            (
                fleet_record_results_bucket(hub),
                "fleet-record-results",
                "KV_fleet-record-results",
                8 * 1024,
                64 * MIB,
                false,
            ),
            (
                plexus_watches_bucket(hub),
                "plexus-watches",
                "KV_plexus-watches",
                65_536,
                64 * MIB,
                false,
            ),
            (
                engram_deletions_bucket(hub),
                "engram-deletions",
                "KV_engram-deletions",
                1024,
                64 * MIB,
                false,
            ),
        ] {
            assert_eq!(kv.bucket, bucket);
            assert_eq!(kv.history, 1);
            // Only a deletion may never be overwritten; every other record changes.
            assert_eq!(
                kv.backing_stream.discard_new_per_subject,
                bucket == "engram-deletions"
            );
            assert_eq!(kv.backing_stream.replicas, Some(replicas));
            let stream = kv.backing_stream.stream;
            assert_eq!(stream.name, stream_name);
            assert_eq!(stream.subjects, [format!("$KV.{bucket}.>")]);
            assert_eq!(stream.storage, StorageType::File);
            assert_eq!(stream.max_msgs_per_subject, Some(1));
            assert_eq!(stream.max_message_size, Some(max_message_size));
            assert_eq!(stream.max_bytes, max_bytes);
            assert_eq!(stream.max_age, Duration::ZERO);
            assert_eq!(stream.discard, DiscardPolicy::New);
            assert_eq!(
                kv.backing_stream.allow_rollup_hdrs, allow_rollup_hdrs,
                "{bucket}"
            );
            assert!(kv.backing_stream.allow_direct);
            assert!(kv.backing_stream.deny_delete);
        }
    }
    let cuts = cuts_object_store();
    assert_eq!(cuts.stream.max_bytes, 4 * GIB);
    assert_eq!(cuts.stream.max_age, HOUR * 24 * 7);
    assert_eq!(cuts.stream.discard, DiscardPolicy::New);
    assert!(!cuts.allow_rollup_hdrs);
    assert!(cuts.allow_direct);
}

#[test]
fn federation_vault_streams_reject_overlapping_subjects() {
    let hub = HubKind::SelfHosted;
    let logins = vault_shared_logins_bucket(hub).backing_stream.stream;
    let mut manifests = vault_manifest_active_bucket(hub).backing_stream.stream;
    manifests.subjects.clone_from(&logins.subjects);
    assert!(matches!(
        validate_streams(&[logins, manifests]),
        Err(LimitError::OverlappingStreamFilters { left_stream, right_stream, .. })
            if left_stream == VAULT_SHARED_LOGINS_STREAM && right_stream == VAULT_MANIFEST_ACTIVE_STREAM
    ));
}

fn subject_matches(pattern: &str, subject: &str) -> bool {
    let pattern: Vec<_> = pattern.split('.').collect();
    let subject: Vec<_> = subject.split('.').collect();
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
fn federation_streams_route_local_and_inbound_publishes_to_distinct_bindings() {
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    let origin = BoxId::parse("fedcba9876543210fedcba9876543210").unwrap();
    let streams = shipped_streams(&account);
    let routes = [
        (
            StreamKind::Room,
            "room",
            account.room_post("room_a").unwrap(),
            &[&["room_a", "post"][..]][..],
        ),
        (
            StreamKind::Wake,
            "wake",
            account.wake_fire("agent_a").unwrap(),
            &[&["agent_a", "handoff"][..]][..],
        ),
        (
            StreamKind::Peer,
            "peer",
            account.peer_delivery("agent_a", "session_a").unwrap(),
            &[&["agent_a", "handoff"][..], &["custody"][..]][..],
        ),
    ];
    for (kind, family, local, destinations) in routes {
        let stream = streams.iter().find(|stream| stream.kind == kind).unwrap();
        let matching_bindings = |subject: &str| {
            stream
                .subjects
                .iter()
                .enumerate()
                .filter_map(|(index, binding)| subject_matches(binding, subject).then_some(index))
                .collect::<Vec<_>>()
        };
        assert_eq!(matching_bindings(&local), [0], "{local}");
        for (index, dest) in destinations.iter().enumerate() {
            let inbound = account.inbound_federated(&origin, family, dest).unwrap();
            assert_eq!(matching_bindings(&inbound), [index + 1], "{inbound}");
        }
    }
}

#[test]
fn federation_leaf_grants_scope_inbox_apis_to_issuing_hub() {
    let box_id = sample_box();
    for (hub_name, own, other) in [
        (sample_hub(), "0f1e2d3c4b5a6978", OTHER_HUB_NAME),
        (
            HubName::parse(OTHER_HUB_NAME).unwrap(),
            OTHER_HUB_NAME,
            "0f1e2d3c4b5a6978",
        ),
    ] {
        let grant = leaf_user_grant(&box_id, &hub_name);
        let stream = format!("HUB_INBOX_{SAMPLE_BOX}_{own}");
        let inbox_entries: Vec<_> = grant
            .publish
            .iter()
            .filter(|subject| subject.contains("HUB_INBOX_"))
            .cloned()
            .collect();
        assert_eq!(
            inbox_entries,
            [
                format!("$JS.ACK.{stream}.>"),
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}"),
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}.>"),
                format!("$JS.hub.API.CONSUMER.INFO.{stream}.>"),
                format!("$JS.hub.API.CONSUMER.DELETE.{stream}.>"),
                format!("$JS.hub.API.STREAM.INFO.{stream}"),
                format!("$JS.hub.API.STREAM.PURGE.{stream}"),
            ]
        );
        assert!(
            grant
                .publish
                .iter()
                .chain(&grant.subscribe)
                .all(|subject| !subject.contains(other)),
            "grant for {own} names hub {other}"
        );
    }
}

#[test]
fn federation_leaf_grant_is_unique_scoped_and_has_no_effect_subject() {
    let hub_name = sample_hub();
    for box_text in [SAMPLE_BOX, "fedcba9876543210fedcba9876543210"] {
        let box_id = BoxId::parse(box_text).unwrap();
        let grant = leaf_user_grant(&box_id, &hub_name);
        assert_eq!(grant.publish.len(), 147);
        assert_eq!(grant.subscribe.len(), 5);
        let inbox_suffix = format!("{box_text}_{hub_name}");
        for entries in [&grant.publish, &grant.subscribe] {
            assert_eq!(entries.iter().collect::<BTreeSet<_>>().len(), entries.len());
            assert!(entries
                .iter()
                .all(|subject| !subject.split('.').any(|token| token == "effect")));
            for subject in entries {
                for token in subject.split('.') {
                    if let Some(suffix) = token.strip_prefix("HUB_INBOX_") {
                        assert_eq!(suffix, inbox_suffix, "{subject}");
                    } else if let Some(suffix) = token.strip_prefix("INBOX_") {
                        assert_eq!(suffix, box_text, "{subject}");
                    }
                }
            }
        }
        let may_publish = |subject: &str| {
            grant
                .publish
                .iter()
                .any(|pattern| subject_matches(pattern, subject))
        };
        let foreign = if box_text == SAMPLE_BOX {
            "fedcba9876543210fedcba9876543210"
        } else {
            SAMPLE_BOX
        };
        for stream in [
            format!("HUB_INBOX_{foreign}_{hub_name}"),
            format!("HUB_INBOX_{box_id}_{OTHER_HUB_NAME}"),
            format!("HUB_INBOX_{box_id}"),
            format!("INBOX_{foreign}"),
        ] {
            for suffix in [
                "CONSUMER.CREATE",
                "CONSUMER.INFO",
                "CONSUMER.DELETE",
                "CONSUMER.RESET",
                "STREAM.INFO",
                "STREAM.MSG.GET",
                "STREAM.PURGE",
                "STREAM.DELETE",
            ] {
                for tail in ["", ".consumer", ".consumer.filter"] {
                    assert!(!may_publish(&format!(
                        "$JS.hub.API.{suffix}.{stream}{tail}"
                    )));
                }
            }
        }
        for target in [box_text, foreign] {
            assert!(!may_publish(&format!("ck.{target}.effect.intent")));
            assert!(may_publish(&format!("ck.{target}.room.post")));
        }
        for stream in [
            HUB_IDLOG_STREAM,
            HUB_ROOMS_STREAM,
            HUB_MEMORY_STREAM,
            RESIDENCE_STREAM,
            CUTS_STREAM,
            VAULT_SHARED_LOGINS_STREAM,
            VAULT_MANIFEST_ACTIVE_STREAM,
            VAULT_RECOVERY_KEY_STREAM,
            VAULT_SYNCED_ITEMS_STREAM,
            HUB_PLEXUS_EVENTS_STREAM,
            PLEXUS_WATCHES_STREAM,
            ENGRAM_DELETIONS_STREAM,
        ] {
            assert!(may_publish(&format!(
                "$JS.hub.API.CONSUMER.CREATE.{stream}"
            )));
            assert!(!may_publish(&format!("$JS.hub.API.STREAM.CREATE.{stream}")));
            assert!(!may_publish(&format!("$JS.hub.API.STREAM.DELETE.{stream}")));
            assert!(!may_publish(&format!("$JS.hub.API.STREAM.PURGE.{stream}")));
        }
        assert!(!may_publish("$KV.residence.key"));
        assert!(!may_publish("$JS.hub.API.$KV.other.key"));
        let shared_logins = "$JS.hub.API.$KV.vault-shared-logins";
        assert!(may_publish(&format!("{shared_logins}.{box_id}.{foreign}")));
        assert!(!may_publish(&format!("{shared_logins}.{foreign}.{box_id}")));
        assert!(!may_publish(&format!(
            "$KV.vault-shared-logins.{box_id}.{foreign}"
        )));
        assert!(!may_publish(&format!(
            "$KV.vault-shared-logins.{foreign}.{box_id}"
        )));
        for bucket in ["vault-manifest-active", "vault-recovery-key"] {
            let key = format!("$KV.{bucket}.{foreign}");
            let prefix = format!("$JS.hub.API.$KV.{bucket}");
            assert!(may_publish(&format!("{prefix}.{box_id}")));
            assert!(!may_publish(&format!("{prefix}.{foreign}")));
            assert!(!may_publish(&format!("{prefix}.{box_id}.extra")));
            assert!(!may_publish(&format!("$KV.{bucket}.{box_id}")));
            assert!(may_publish(&format!(
                "$JS.hub.API.DIRECT.GET.KV_{bucket}.{key}"
            )));
            assert!(!may_publish(&format!(
                "$JS.hub.API.STREAM.MSG.GET.KV_{bucket}"
            )));
        }
        let synced_items = "$JS.hub.API.$KV.vault-synced-items";
        assert!(may_publish(&format!("{synced_items}.{box_id}.key")));
        assert!(may_publish(&format!("{synced_items}.{box_id}.{foreign}")));
        assert!(!may_publish(&format!("{synced_items}.{foreign}.key")));
        assert!(!may_publish(&format!("{synced_items}.{foreign}.{box_id}")));
        assert!(!may_publish(&format!("{synced_items}.{box_id}")));
        assert!(!may_publish(&format!(
            "{synced_items}.{box_id}.{foreign}.extra"
        )));
        assert!(!may_publish(&format!(
            "$KV.vault-synced-items.{box_id}.key"
        )));
        assert!(may_publish(&format!(
            "$JS.hub.API.DIRECT.GET.KV_vault-synced-items.$KV.vault-synced-items.{foreign}.{box_id}"
        )));
        assert!(!may_publish(
            "$JS.hub.API.STREAM.MSG.GET.KV_vault-synced-items"
        ));
        assert!(!may_publish("$O.other.C.chunk"));
        for (sender, receiver) in [(box_text, foreign), (foreign, box_text)] {
            let own = sender == box_text;
            let file = format!("{sender}.{receiver}.0123456789abcdef");
            for kind in ["C", "M"] {
                assert_eq!(may_publish(&format!("$O.cuts.{kind}.{file}")), own);
            }
            for releaser in [box_text, foreign] {
                assert_eq!(
                    may_publish(&format!("hubcuts.release.{releaser}.{file}")),
                    releaser == box_text
                );
            }
        }
        assert!(may_publish("ck.fleet.room.room_a"));
        assert!(may_publish("ck.fleet.memory.project.pj-example"));
        assert!(!may_publish("ck.fleet.memory.project"));
        assert!(!may_publish("ck.fleet.memory.project.pj-example.extra"));
        for suffix in [
            "STREAM.INFO.HUB_MEMORY",
            "STREAM.MSG.GET.HUB_MEMORY",
            "DIRECT.GET.HUB_MEMORY",
            "DIRECT.GET.HUB_MEMORY.ck.fleet.memory.project.pj-example",
            "CONSUMER.CREATE.HUB_MEMORY",
            "CONSUMER.INFO.HUB_MEMORY.example",
        ] {
            assert!(may_publish(&format!("$JS.hub.API.{suffix}")), "{suffix}");
        }
        assert!(!may_publish("$JS.hub.API.STREAM.MSG.DELETE.HUB_MEMORY"));
        for subject in ["fedout.frame", "fedout.box.peer.agent.handoff"] {
            assert!(!may_publish(subject));
            assert!(!grant
                .subscribe
                .iter()
                .any(|pattern| subject_matches(pattern, subject)));
        }
        for subject in [
            format!("ck.{foreign}.peer.agent.handoff"),
            format!("ckdel.{foreign}.prefrontal.reply"),
        ] {
            assert!(!grant
                .subscribe
                .iter()
                .any(|pattern| subject_matches(pattern, &subject)));
        }
    }
}

fn base_stream_json(stream: &StreamSpec) -> Value {
    let mut document = json!({
        "kind": match stream.kind {
            StreamKind::Room => "room",
            StreamKind::Wake => "wake",
            StreamKind::Peer => "peer",
            StreamKind::Fedsend => "fedsend",
            StreamKind::FedsendDead => "fedsend_dead",
            StreamKind::Fedout => "fedout",
            StreamKind::HubInbox => "hub_inbox",
            StreamKind::HubIdlog => "hub_idlog",
            StreamKind::HubRooms => "hub_rooms",
            StreamKind::HubMemory => "hub_memory",
            StreamKind::HubMemoryBox => "hub_memory_box",
            StreamKind::HubMemoryFile => "hub_memory_file",
            StreamKind::KvResidence => "kv_residence",
            StreamKind::KvVaultSharedLogins => "kv_vault_shared_logins",
            StreamKind::KvVaultManifestActive => "kv_vault_manifest_active",
            StreamKind::KvVaultRecoveryKey => "kv_vault_recovery_key",
            StreamKind::KvVaultSyncedItems => "kv_vault_synced_items",
            StreamKind::KvSpendTotals => "kv_spend_totals",
            StreamKind::KvFleetRecords => "kv_fleet_records",
            StreamKind::KvFleetRecordResults => "kv_fleet_record_results",
            StreamKind::HubPlexusEvents => "hub_plexus_events",
            StreamKind::KvPlexusWatches => "kv_plexus_watches",
            StreamKind::KvEngramDeletions => "kv_engram_deletions",
            StreamKind::ObjCuts => "obj_cuts",
            _ => panic!("not a hub stream"),
        },
        "name": stream.name,
        "subjects": stream.subjects,
        "storage": match stream.storage { StorageType::File => "file", _ => panic!("unknown storage") },
        "max_age_seconds": stream.max_age.as_secs(),
        "max_bytes": stream.max_bytes,
        "discard": match stream.discard { DiscardPolicy::Old => "old", DiscardPolicy::New => "new" },
        "work_queue": stream.work_queue,
        "max_msgs_per_subject": stream.max_msgs_per_subject,
        "max_message_size": stream.max_message_size,
        "duplicate_window_seconds": stream.duplicate_window.map(|duration| duration.as_secs()),
    });
    if let Some(max_consumers) = stream.max_consumers {
        document["max_consumers"] = json!(max_consumers);
    }
    document
}

fn stream_json(spec: &HubStreamSpec) -> Value {
    let mut document = base_stream_json(&spec.stream);
    let object = document.as_object_mut().unwrap();
    object.insert("replicas".into(), json!(spec.replicas));
    object.insert("allow_rollup_hdrs".into(), json!(spec.allow_rollup_hdrs));
    object.insert("allow_direct".into(), json!(spec.allow_direct));
    // Named only where it's on, so that the other streams' samples stay as they are.
    if spec.discard_new_per_subject {
        object.insert("discard_new_per_subject".into(), json!(true));
    }
    object.insert("deny_delete".into(), json!(spec.deny_delete));
    document
}

fn bucket_json(bucket: KvBucketSpec) -> Value {
    json!({
        "bucket": bucket.bucket,
        "history": bucket.history,
        "backing_stream": stream_json(&bucket.backing_stream),
    })
}

#[test]
fn federation_hub_files_are_named_by_the_computers_they_belong_to() {
    let sender = BoxId::parse(&"a".repeat(32)).unwrap();
    let receiver = BoxId::parse(&"b".repeat(32)).unwrap();
    let other = BoxId::parse(&"c".repeat(32)).unwrap();
    let id = "Zm9v_-YmFyMTIzNDU2Nzg5";
    let file = HubFile::new(sender.clone(), receiver.clone(), id).unwrap();
    assert_eq!(
        file.content_subject(),
        format!("$O.cuts.C.{sender}.{receiver}.{id}")
    );
    assert_eq!(
        file.description_subject(),
        format!("$O.cuts.M.{sender}.{receiver}.{id}")
    );
    for releaser in [&sender, &receiver] {
        let subject = file.release_subject(releaser).unwrap();
        assert_eq!(
            subject,
            format!("hubcuts.release.{releaser}.{sender}.{receiver}.{id}")
        );
        assert!(subject_matches(CUTS_RELEASE_SUBJECT, &subject));
        assert_eq!(
            HubFile::parse_release(&subject).unwrap(),
            (file.clone(), releaser.clone())
        );
    }
    assert!(file.release_subject(&other).is_err());
    for subject in [
        format!("hubcuts.release.{other}.{sender}.{receiver}.{id}"),
        format!("hubcuts.release.{sender}.{sender}.{receiver}"),
        format!("hubcuts.release.{sender}.{sender}.{receiver}.{id}.more"),
        format!("hubcuts.release.{sender}.{sender}.{receiver}.>"),
        format!("hubcuts.release.{sender}.{sender}.*.{id}"),
        format!("hubcuts.release.{sender}.{sender}..{id}"),
        format!("hubcuts.released.{sender}.{sender}.{receiver}.{id}"),
        format!("$O.cuts.C.{sender}.{receiver}.{id}"),
        "hubcuts.release".to_owned(),
    ] {
        assert!(HubFile::parse_release(&subject).is_err(), "{subject}");
    }
    for bad in [
        "short",
        "*",
        ">",
        "0123456789abcde",
        "0123456789.abcdef",
        "0123456789 abcdef",
    ]
    .map(str::to_owned)
    .into_iter()
    .chain(["x".repeat(65)])
    {
        assert!(
            HubFile::new(sender.clone(), receiver.clone(), &bad).is_err(),
            "{bad}"
        );
    }
    for good in ["0".repeat(16), "x".repeat(64)] {
        assert!(HubFile::new(sender.clone(), receiver.clone(), &good).is_ok());
    }
}

/// A consumer's name is random. Whoever knows it can delete that consumer, so no
/// grant may let anyone list names or hear the advisories that carry them.
#[test]
fn federation_no_grant_reveals_another_readers_consumer_name() {
    let box_id = sample_box();
    let leaf = leaf_user_grant(&box_id, &sample_hub());
    let mut grants = vec![("a computer".to_owned(), leaf.publish, leaf.subscribe)];
    for module in HUB_MODULES {
        let grant = hub_module_grant(&box_id, module).unwrap();
        grants.push((module.to_owned(), grant.publish, grant.subscribe));
    }
    for (who, publish, subscribe) in grants {
        for spec in hub_streams(&box_id, &sample_hub(), HubKind::SelfHosted)
            .into_iter()
            .chain([cuts_object_store()])
        {
            let stream = spec.stream.name;
            for subject in [
                format!("$JS.hub.API.CONSUMER.NAMES.{stream}"),
                format!("$JS.hub.API.CONSUMER.LIST.{stream}"),
                format!("$JS.API.CONSUMER.NAMES.{stream}"),
                format!("$JS.API.CONSUMER.LIST.{stream}"),
            ] {
                assert!(
                    !publish.iter().any(|p| subject_matches(p, &subject)),
                    "{who}: {subject}"
                );
            }
            for subject in [
                format!("$JS.EVENT.ADVISORY.CONSUMER.CREATED.{stream}.name"),
                format!("$JS.EVENT.ADVISORY.CONSUMER.DELETED.{stream}.name"),
                format!("$JS.EVENT.METRIC.CONSUMER.ACK.{stream}.name"),
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}.name"),
                format!("$JS.API.CONSUMER.CREATE.{stream}.name"),
            ] {
                assert!(
                    !subscribe.iter().any(|p| subject_matches(p, &subject)),
                    "{who}: {subject}"
                );
            }
        }
    }
}

#[test]
fn federation_golden_matches_bytes() {
    let box_id = sample_box();
    let hub_name = sample_hub();
    let grant = leaf_user_grant(&box_id, &hub_name);
    let document = json!({
        "box_id": box_id.as_str(),
        "domain": HUB_DOMAIN,
        "api_prefix": HUB_API_PREFIX,
        "families": FEDERATED_FAMILIES,
        "names": {
            "inbox_stream": inbox_stream_name(&box_id),
            "deliver_prefix": deliver_prefix(&box_id),
            "module_deliver_prefix": module_deliver_prefix(&box_id, "example-module").unwrap(),
            "cuts_bucket": CUTS_BUCKET,
            "hub_room": hub_room_subject("room_a").unwrap(),
            "hub_memory": hub_memory_subject(MEMORY_KIND_PROJECT, "pj-example").unwrap(),
        },
        "grant": { "publish": grant.publish, "subscribe": grant.subscribe },
        "streams": {
            "hub_inbox": stream_json(&hub_inbox_stream(&box_id, &hub_name)),
            "hub_idlog": stream_json(&hub_idlog_stream()),
            "hub_rooms": stream_json(&hub_rooms_stream()),
            "hub_memory": stream_json(&hub_memory_stream()),
            "hub_memory_box": stream_json(&hub_memory_box_streams()[0]),
            "hub_memory_file": stream_json(&hub_memory_box_streams()[1]),
            "residence_self_hosted": bucket_json(residence_bucket(HubKind::SelfHosted)),
            "residence_hosted": bucket_json(residence_bucket(HubKind::Hosted)),
            "cuts": stream_json(&cuts_object_store()),
            "vault_shared_logins_self_hosted": bucket_json(vault_shared_logins_bucket(HubKind::SelfHosted)),
            "vault_shared_logins_hosted": bucket_json(vault_shared_logins_bucket(HubKind::Hosted)),
            "vault_manifest_active_self_hosted": bucket_json(vault_manifest_active_bucket(HubKind::SelfHosted)),
            "vault_manifest_active_hosted": bucket_json(vault_manifest_active_bucket(HubKind::Hosted)),
            "vault_recovery_key_self_hosted": bucket_json(vault_recovery_key_bucket(HubKind::SelfHosted)),
            "vault_recovery_key_hosted": bucket_json(vault_recovery_key_bucket(HubKind::Hosted)),
            "vault_synced_items_self_hosted": bucket_json(vault_synced_items_bucket(HubKind::SelfHosted)),
            "vault_synced_items_hosted": bucket_json(vault_synced_items_bucket(HubKind::Hosted)),
            "spend_totals_self_hosted": bucket_json(spend_totals_bucket(HubKind::SelfHosted)),
            "spend_totals_hosted": bucket_json(spend_totals_bucket(HubKind::Hosted)),
            "fleet_records_self_hosted": bucket_json(fleet_records_bucket(HubKind::SelfHosted)),
            "fleet_records_hosted": bucket_json(fleet_records_bucket(HubKind::Hosted)),
            "fleet_record_results_self_hosted": bucket_json(fleet_record_results_bucket(HubKind::SelfHosted)),
            "fleet_record_results_hosted": bucket_json(fleet_record_results_bucket(HubKind::Hosted)),
            "hub_plexus_events": stream_json(&hub_plexus_events_stream()),
            "hub_plexus_events_hosted": stream_json(&hosted_plexus_events_stream()),
            "plexus_watches_self_hosted": bucket_json(plexus_watches_bucket(HubKind::SelfHosted)),
            "plexus_watches_hosted": bucket_json(plexus_watches_bucket(HubKind::Hosted)),
            "engram_deletions_self_hosted": bucket_json(engram_deletions_bucket(HubKind::SelfHosted)),
            "engram_deletions_hosted": bucket_json(engram_deletions_bucket(HubKind::Hosted)),
        },
    });
    // A hub that is set up from this file alone needs every stream in it.
    let listed = document["streams"].to_string();
    for hub in [HubKind::SelfHosted, HubKind::Hosted] {
        for spec in hub_streams(&box_id, &hub_name, hub) {
            let name = format!("\"name\":\"{}\"", spec.stream.name);
            assert!(listed.contains(&name), "{name} isn't in hub.json");
        }
    }
    assert_golden(
        "hub.json",
        &document,
        include_str!("../test-vectors/federation/hub.json"),
    );
}

#[test]
fn federation_hub_module_golden_matches_bytes() {
    let box_id = sample_box();
    let mut grants = serde_json::Map::new();
    for module in HUB_MODULES {
        assert!(is_hub_module(module));
        let grant = hub_module_grant(&box_id, module).unwrap();
        grants.insert(
            module.into(),
            json!({
                "publish": grant.publish,
                "subscribe": grant.subscribe,
                "denies": grant.denies.iter().map(|entry| json!({
                    "operation": entry.operation.as_str(), "subject": entry.subject,
                })).collect::<Vec<_>>(),
            }),
        );
    }
    assert_golden(
        "hub-module-grants.json",
        &json!({ "box_id": box_id.as_str(), "grants": grants }),
        include_str!("../test-vectors/federation/hub-module-grants.json"),
    );
}

#[test]
fn federation_hub_module_refuses_other_ids() {
    let box_id = sample_box();
    for module in ["example-module", "Prefrontal", "prefrontal.core", "", "*"] {
        assert!(!is_hub_module(module), "{module:?}");
        assert_eq!(hub_module_grant(&box_id, module), None, "{module:?}");
    }
}

#[test]
fn federation_only_identity_log_module_can_read_residence_from_the_leader() {
    let box_id = sample_box();
    let subject = "$JS.hub.API.STREAM.MSG.GET.KV_residence";
    let grant = hub_module_grant(&box_id, "entorhinal").unwrap();
    assert!(grant.publish.iter().any(|allow| allow == subject));

    for module in HUB_MODULES {
        if module != "entorhinal" {
            let grant = hub_module_grant(&box_id, module).unwrap();
            assert!(
                !grant
                    .publish
                    .iter()
                    .any(|allow| subject_matches(allow, subject)),
                "{module} can publish to {subject}"
            );
        }
    }
}

#[test]
fn federation_hub_modules_can_reply_to_ordered_consumer_flow_control() {
    let box_id = sample_box();
    for (module, subject) in [
        ("magic-context", "$JS.FC.HUB_MEMORY.*.*"),
        ("prefrontal", "$JS.FC.HUB_ROOMS.*.*"),
    ] {
        let grant = hub_module_grant(&box_id, module).unwrap();
        assert!(
            grant.publish.iter().any(|allow| allow == subject),
            "{module}: missing {subject}"
        );
    }
}

#[test]
fn federation_hub_refuses_retired_module_id() {
    let box_id = sample_box();
    assert!(!is_hub_module("prefrontal-core"));
    assert_eq!(hub_module_grant(&box_id, "prefrontal-core"), None);
}

fn assert_golden(name: &str, document: &Value, expected: &str) {
    let actual = format!("{}\n", serde_json::to_string_pretty(document).unwrap());
    if std::env::var_os("UPDATE_FEDERATION_GOLDENS").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-vectors/federation")
            .join(name);
        std::fs::write(path, actual).unwrap();
    } else {
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn federation_handoff_names_validate_families_and_destination_tokens() {
    let box_id = sample_box();
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    for family in ["room", "wake", "peer", "sync"] {
        assert_eq!(
            account
                .fedsend(&box_id, family, &["agent_a", "handoff"])
                .unwrap(),
            format!("ck.box_{SAMPLE_BOX}.fedsend.{SAMPLE_BOX}.{family}.agent_a.handoff")
        );
        assert_eq!(
            account
                .inbound_federated(&box_id, family, &["agent_a", "handoff"])
                .unwrap(),
            format!("ck.box_{SAMPLE_BOX}.{family}.fed.{SAMPLE_BOX}.agent_a.handoff")
        );
    }
    assert_eq!(
        account
            .inbound_federated(&box_id, "peer", &["custody"])
            .unwrap(),
        format!("ck.box_{SAMPLE_BOX}.peer.fed.{SAMPLE_BOX}.custody")
    );
    for family in ["", "effect", "Peer", "peer.*", ">"] {
        assert!(account.fedsend(&box_id, family, &["custody"]).is_err());
        assert!(account
            .inbound_federated(&box_id, family, &["custody"])
            .is_err());
    }
    for tokens in [
        vec![],
        vec![""],
        vec!["*"],
        vec![">"],
        vec!["agent.a"],
        vec!["agent a"],
        vec!["Agent"],
        vec!["agent_a", "handoff.>"],
    ] {
        assert!(
            account.fedsend(&box_id, "peer", &tokens).is_err(),
            "{tokens:?}"
        );
        assert!(
            account.inbound_federated(&box_id, "peer", &tokens).is_err(),
            "{tokens:?}"
        );
    }
    assert_eq!(hub_room_subject("room_a").unwrap(), "ck.fleet.room.room_a");
    assert!(BoxId::parse("fleet").is_err());
    for room in ["", "room.a", "*", ">", "Room", "room "] {
        assert!(hub_room_subject(room).is_err());
    }
}

#[test]
fn federation_memory_subject_validates_kind_and_owner() {
    for (kind, owner, expected) in [
        (
            MEMORY_KIND_PROJECT,
            "pj-example",
            "ck.fleet.memory.project.pj-example",
        ),
        (
            MEMORY_KIND_WORKSPACE,
            "ws_example",
            "ck.fleet.memory.workspace.ws_example",
        ),
        (MEMORY_KIND_GLOBAL, "all", "ck.fleet.memory.global.all"),
        (
            MEMORY_KIND_OBSERVATION,
            "all",
            "ck.fleet.memory.observation.all",
        ),
        (
            MEMORY_KIND_PRIMER,
            "pj-example",
            "ck.fleet.memory.primer.pj-example",
        ),
        (
            MEMORY_KIND_AGENT,
            "agent_0123456789abcdef",
            "ck.fleet.memory.agent.agent_0123456789abcdef",
        ),
    ] {
        assert_eq!(hub_memory_subject(kind, owner).unwrap(), expected);
    }
    for kind in ["", "fed", "Project", "projects", "project.extra", "*", ">"] {
        let error = hub_memory_subject(kind, "pj-example").unwrap_err();
        assert_eq!(error.kind(), TokenKind::MemoryKind);
        assert_eq!(error.token(), kind);
    }
    for kind in [
        MEMORY_KIND_PROJECT,
        MEMORY_KIND_WORKSPACE,
        MEMORY_KIND_PRIMER,
        MEMORY_KIND_AGENT,
    ] {
        for owner in ["", "fed", "owner.extra", "WithCaps", "owner ", "*", ">"] {
            let error = hub_memory_subject(kind, owner).unwrap_err();
            assert_eq!(error.kind(), TokenKind::MemoryOwner);
            assert_eq!(error.token(), owner);
        }
    }
    for kind in [MEMORY_KIND_GLOBAL, MEMORY_KIND_OBSERVATION] {
        let error = hub_memory_subject(kind, "pj-example").unwrap_err();
        assert_eq!(error.kind(), TokenKind::MemoryOwner);
        assert_eq!(error.token(), "pj-example");
    }
}

#[test]
fn federation_memory_stream_preserves_history_and_matches_hub_placement() {
    let memory = hub_memory_stream();
    assert_eq!(memory.stream.kind, StreamKind::HubMemory);
    assert_eq!(memory.stream.name, "HUB_MEMORY");
    assert_eq!(memory.stream.subjects, ["ck.fleet.memory.*.*"]);
    assert_eq!(memory.stream.max_age, Duration::ZERO);
    assert_eq!(memory.stream.max_bytes, 1_073_741_824);
    assert_eq!(memory.stream.discard, DiscardPolicy::New);
    assert_eq!(memory.stream.max_message_size, Some(65_536));
    assert_eq!(memory.stream.max_msgs_per_subject, None);

    let rooms = hub_rooms_stream();
    assert_eq!(memory.stream.storage, rooms.stream.storage);
    assert_eq!(memory.stream.work_queue, rooms.stream.work_queue);
    assert_eq!(
        memory.stream.duplicate_window,
        rooms.stream.duplicate_window
    );
    assert_eq!(memory.replicas, rooms.replicas);
    assert_eq!(memory.allow_direct, rooms.allow_direct);
    assert_eq!(memory.allow_rollup_hdrs, rooms.allow_rollup_hdrs);
    assert_eq!(memory.deny_delete, rooms.deny_delete);
}

#[test]
fn federation_small_memory_stores_never_drop_and_are_no_part_of_an_existing_hub() {
    let [mailbox, file] = hub_memory_box_streams();
    assert_eq!(mailbox.stream.name, "HUB_MEMORY_BOX");
    assert_eq!(mailbox.stream.subjects, ["ck.fleet.membox.*"]);
    assert_eq!(mailbox.stream.max_bytes, 8 * 1024 * 1024);
    assert_eq!(mailbox.stream.max_msgs_per_subject, None);
    assert_eq!(mailbox.stream.max_message_size, Some(192 * 1024));
    assert_eq!(file.stream.name, "HUB_MEMORY_FILE");
    assert_eq!(file.stream.subjects, ["ck.fleet.memfile.>"]);
    assert_eq!(file.stream.max_bytes, 128 * 1024 * 1024);
    assert_eq!(file.stream.max_msgs_per_subject, Some(1));
    assert_eq!(file.stream.max_message_size, Some(512 * 1024));
    for spec in [&mailbox, &file] {
        assert_eq!(spec.stream.discard, DiscardPolicy::New);
        assert_eq!(spec.stream.max_age, Duration::ZERO);
        assert!(spec.allow_direct);
        assert!(!spec.discard_new_per_subject);
        for hub in [HubKind::SelfHosted, HubKind::Hosted] {
            assert!(!hub_streams(&sample_box(), &sample_hub(), hub).contains(spec));
        }
    }
    let mut all = vec![mailbox.stream, file.stream];
    all.extend(
        hub_streams(&sample_box(), &sample_hub(), HubKind::SelfHosted)
            .into_iter()
            .map(|spec| spec.stream),
    );
    validate_streams(&all).unwrap();
}

#[test]
fn federation_a_computer_sends_memories_and_reads_the_mailbox_only_as_itself() {
    let own = sample_box();
    let other = BoxId::parse("ffffffffffffffffffffffffffffffff").unwrap();
    let module = hub_module_grant(&own, "magic-context").unwrap();
    let leaf = leaf_user_grant(&own, &sample_hub());
    for publish in [&module.publish, &leaf.publish] {
        let may = |subject: &str| publish.iter().any(|allow| subject_matches(allow, subject));
        let reader = |box_id: &BoxId| hub_memory_box_consumer_name(box_id);
        assert!(may(&hub_memory_box_subject(&own)));
        assert!(!may(&hub_memory_box_subject(&other)));
        for (subject, allowed) in [
            ("ck.fleet.memfile.head".to_owned(), true),
            (hub_memory_file_part_subject("f1", 3).unwrap(), true),
            ("$JS.hub.API.STREAM.PURGE.HUB_MEMORY_BOX".into(), true),
            ("$JS.hub.API.STREAM.PURGE.HUB_MEMORY_FILE".into(), true),
            ("$JS.hub.API.STREAM.PURGE.HUB_MEMORY".into(), false),
            ("$JS.hub.API.STREAM.UPDATE.HUB_MEMORY".into(), false),
            ("$JS.hub.API.STREAM.DELETE.HUB_MEMORY_FILE".into(), false),
            (
                format!(
                    "$JS.hub.API.CONSUMER.CREATE.HUB_MEMORY_BOX.{}",
                    reader(&own)
                ),
                true,
            ),
            (
                format!(
                    "$JS.hub.API.CONSUMER.CREATE.HUB_MEMORY_BOX.{}",
                    reader(&other)
                ),
                false,
            ),
            (
                format!(
                    "$JS.hub.API.CONSUMER.DELETE.HUB_MEMORY_BOX.{}",
                    reader(&own)
                ),
                true,
            ),
            (
                format!(
                    "$JS.hub.API.CONSUMER.DELETE.HUB_MEMORY_BOX.{}",
                    reader(&other)
                ),
                false,
            ),
            (
                format!("$JS.ACK.HUB_MEMORY_BOX.{}.1.2.3.4.5", reader(&own)),
                true,
            ),
            (
                format!("$JS.ACK.HUB_MEMORY_BOX.{}.1.2.3.4.5", reader(&other)),
                false,
            ),
            ("$JS.hub.API.CONSUMER.CREATE.HUB_MEMORY_FILE".into(), false),
        ] {
            assert_eq!(may(&subject), allowed, "{subject}");
        }
    }
    assert!(hub_memory_file_part_subject("a.b", 1).is_err());
    assert!(hub_memory_file_parts_filter("*").is_err());
}

#[test]
fn federation_plexus_events_stream_suppresses_repeats_for_a_day_and_keeps_a_month() {
    let events = hub_plexus_events_stream();
    assert_eq!(events.stream.kind, StreamKind::HubPlexusEvents);
    assert_eq!(events.stream.name, "HUB_PLEXUS_EVENTS");
    assert_eq!(events.stream.subjects, ["ck.fleet.plexus.events.>"]);
    assert_eq!(
        events.stream.duplicate_window,
        Some(Duration::from_secs(24 * 60 * 60))
    );
    assert_eq!(
        events.stream.max_age,
        Duration::from_secs(30 * 24 * 60 * 60)
    );
    assert_eq!(events.stream.max_message_size, Some(1_048_576));
    // A feed, not history: the oldest events give way to new ones.
    assert_eq!(events.stream.discard, DiscardPolicy::Old);
    assert_eq!(events.stream.max_bytes, 1_073_741_824);
    assert_eq!(events.stream.max_msgs_per_subject, None);
    assert_eq!(events.stream.storage, StorageType::File);
    assert!(!events.stream.work_queue);
    assert_eq!(events.stream.max_consumers, Some(256));
    assert_eq!(events.replicas, None);
    assert!(!events.allow_direct);
    assert!(!events.allow_rollup_hdrs);
    assert!(!events.deny_delete);
}

/// The same request makes a reader and changes one that exists, and a
/// confirmation counts for whoever's name it carries. So on a shared stream a
/// computer uses its own names only, and names that the hub picked.
#[test]
fn federation_no_computer_uses_another_ones_reader_name() {
    let own = sample_box();
    let other = BoxId::parse("fedcba9876543210fedcba9876543210").unwrap();
    let named = |box_id: &BoxId| {
        [
            (HUB_ROOMS_STREAM, hub_rooms_consumer_name(box_id)),
            (HUB_ROOMS_STREAM, hub_rooms_repair_consumer_name(box_id)),
            (
                HUB_PLEXUS_EVENTS_STREAM,
                hub_plexus_events_consumer_name(box_id),
            ),
        ]
    };
    let leaf = leaf_user_grant(&own, &sample_hub()).publish;
    let users: Vec<(&str, Vec<String>)> = std::iter::once(("leaf", leaf))
        .chain(HUB_MODULES.map(|module| (module, hub_module_grant(&own, module).unwrap().publish)))
        .collect();
    let ack = |reader: &str| format!("$JS.ACK.{reader}.1.2.3.1700000000000000000.0");
    for (user, publish) in &users {
        let may = |subject: &str| {
            publish
                .iter()
                .any(|pattern| subject_matches(pattern, subject))
        };
        for (stream, name) in named(&other) {
            for verb in [
                "CREATE",
                "DURABLE.CREATE",
                "DELETE",
                "PAUSE",
                "RESET",
                "UNPIN",
                "MSG.NEXT",
                "LEADER.STEPDOWN",
            ] {
                for tail in ["", ".ck.fleet.any", ".ck.fleet.room.>"] {
                    let subject = format!("$JS.hub.API.CONSUMER.{verb}.{stream}.{name}{tail}");
                    assert!(!may(&subject), "{user}: {subject}");
                }
            }
            let subject = ack(&format!("{stream}.{name}"));
            assert!(!may(&subject), "{user}: {subject}");
            // Nor with words of its own where the numbers belong.
            for (own_stream, own_name) in named(&own) {
                let subject = ack(&format!("{stream}.{name}.{own_stream}.{own_name}"));
                assert!(!may(&subject), "{user}: {subject}");
            }
        }
        // No list of the readers, so nobody learns the names that the hub picked.
        for stream in [
            HUB_ROOMS_STREAM,
            HUB_MEMORY_STREAM,
            HUB_PLEXUS_EVENTS_STREAM,
        ] {
            for verb in ["NAMES", "LIST"] {
                assert!(
                    !may(&format!("$JS.hub.API.CONSUMER.{verb}.{stream}")),
                    "{user}"
                );
            }
        }
    }
    for (stream, name) in named(&own) {
        let module = if stream == HUB_ROOMS_STREAM {
            "prefrontal"
        } else {
            "plexus"
        };
        for (user, publish) in users
            .iter()
            .filter(|(user, _)| ["leaf", module].contains(user))
        {
            let mut needed = vec![
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}.{name}"),
                format!("$JS.hub.API.CONSUMER.CREATE.{stream}.{name}.ck.fleet.any.>"),
                format!("$JS.hub.API.CONSUMER.INFO.{stream}.{name}"),
            ];
            needed.push(ack(&format!("{stream}.{name}")));
            for subject in needed {
                assert!(
                    publish
                        .iter()
                        .any(|pattern| subject_matches(pattern, &subject)),
                    "{user}: {subject}"
                );
            }
        }
    }
}

// Subjects a reader or writer of the Service Connections event stream or watch
// bucket would use on the hub.
const PLEXUS_PROBES: [&str; 15] = [
    "ck.fleet.plexus.events.github.push",
    "$JS.hub.API.STREAM.INFO.HUB_PLEXUS_EVENTS",
    "$JS.hub.API.DIRECT.GET.HUB_PLEXUS_EVENTS",
    "$JS.hub.API.CONSUMER.CREATE.HUB_PLEXUS_EVENTS",
    "$JS.hub.API.CONSUMER.CREATE.HUB_PLEXUS_EVENTS.plexus-github-0123456789abcdef0123456789abcdef.ck.fleet.plexus.events.github.>",
    "$JS.hub.API.CONSUMER.INFO.HUB_PLEXUS_EVENTS.reader",
    "$JS.ACK.HUB_PLEXUS_EVENTS.plexus-github-0123456789abcdef0123456789abcdef.1.2.3.1700000000000000000.0",
    "$JS.FC.HUB_PLEXUS_EVENTS.reader.reply",
    "$JS.hub.API.$KV.plexus-watches.github.repo",
    "$JS.hub.API.STREAM.INFO.KV_plexus-watches",
    "$JS.hub.API.DIRECT.GET.KV_plexus-watches",
    "$JS.hub.API.DIRECT.GET.KV_plexus-watches.$KV.plexus-watches.github.repo",
    "$JS.hub.API.CONSUMER.CREATE.KV_plexus-watches",
    "$JS.hub.API.CONSUMER.INFO.KV_plexus-watches.watch",
    "$JS.FC.KV_plexus-watches.watch.reply",
];

#[test]
fn federation_plexus_alone_gets_its_event_stream_and_watch_bucket() {
    let box_id = sample_box();
    let grant = hub_module_grant(&box_id, "plexus").unwrap();
    let own: Vec<_> = grant
        .publish
        .iter()
        .filter(|subject| {
            ["HUB_PLEXUS_EVENTS", "plexus.events", "plexus-watches"]
                .iter()
                .any(|name| subject.contains(name))
        })
        .map(String::as_str)
        .collect();
    let mut expected = Vec::new();
    let reader = format!("HUB_PLEXUS_EVENTS.plexus-github-{SAMPLE_BOX}");
    for stream in ["HUB_PLEXUS_EVENTS", "KV_plexus-watches"] {
        for api in [
            "STREAM.INFO.{}",
            "DIRECT.GET.{}",
            "DIRECT.GET.{}.>",
            "CONSUMER.CREATE.{}",
            "CONSUMER.INFO.{}.>",
        ] {
            expected.push(format!("$JS.hub.API.{}", api.replace("{}", stream)));
        }
        if stream == "HUB_PLEXUS_EVENTS" {
            expected.push(format!("$JS.hub.API.CONSUMER.CREATE.{reader}.>"));
            expected.push(format!("$JS.hub.API.CONSUMER.CREATE.{reader}"));
        }
    }
    expected.extend(
        [
            "ck.fleet.plexus.events.>",
            "$JS.FC.HUB_PLEXUS_EVENTS.*.*",
            "$JS.hub.API.$KV.plexus-watches.>",
            "$JS.FC.KV_plexus-watches.*.*",
        ]
        .map(str::to_owned),
    );
    expected.push(format!("$JS.ACK.{reader}.>"));
    assert_eq!(own, expected);
    assert_eq!(
        grant.subscribe,
        [format!("ckdel.{SAMPLE_BOX}.plexus.>")],
        "plexus reads only through its own delivery prefix"
    );
    let may_publish = |subject: &str| {
        grant
            .publish
            .iter()
            .any(|pattern| subject_matches(pattern, subject))
    };
    for subject in PLEXUS_PROBES {
        assert!(may_publish(subject), "plexus: missing {subject}");
    }
    for subject in [
        "$JS.hub.API.CONSUMER.DELETE.HUB_PLEXUS_EVENTS.reader",
        "$JS.hub.API.STREAM.MSG.GET.HUB_PLEXUS_EVENTS",
        "$JS.hub.API.STREAM.MSG.DELETE.HUB_PLEXUS_EVENTS",
        "$JS.hub.API.STREAM.PURGE.HUB_PLEXUS_EVENTS",
        "$JS.hub.API.STREAM.PURGE.KV_plexus-watches",
        "$KV.plexus-watches.github.repo",
    ] {
        assert!(!may_publish(subject), "plexus: unexpected {subject}");
    }

    for module in HUB_MODULES.into_iter().filter(|module| *module != "plexus") {
        let grant = hub_module_grant(&box_id, module).unwrap();
        for allow in grant.publish.iter().chain(&grant.subscribe) {
            for name in ["HUB_PLEXUS_EVENTS", "plexus.events", "plexus-watches"] {
                assert!(!allow.contains(name), "{module}: unexpected {allow}");
            }
            for subject in PLEXUS_PROBES {
                assert!(
                    !subject_matches(allow, subject),
                    "{module}: {allow} allows {subject}"
                );
            }
        }
    }
    for module in ["magic-context", "claustrum"] {
        assert!(HUB_MODULES.contains(&module), "{module} has a hub grant");
    }
    // A module without a hub grant gets none of these subjects either.
    assert!(!is_hub_module("basal"));
    assert_eq!(hub_module_grant(&box_id, "basal"), None);
}

#[test]
fn federation_reserved_address_token_cannot_be_a_local_room_or_agent() {
    use cortexkit_bus_naming::{validate_token, TokenKind};
    let account = AccountNames::derive("box_reserved").unwrap();
    for kind in [TokenKind::RoomId, TokenKind::AgentId] {
        let error = validate_token(kind, "fed").unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(error.token(), "fed");
        assert!(error.reason().contains("reserved"));
    }
    assert!(account.room_post("fed").is_err());
    assert!(account.room_subscription("fed").is_err());
    assert!(account.wake_fire("fed").is_err());
    assert!(account.peer_delivery("fed", "session_a").is_err());
    assert!(account.peer_filter("fed").is_err());
    assert!(account.peer_subscription("fed").is_err());
    assert!(AccountNames::consumer_name("fed").is_err());
    assert!(account.peer_delivery("agent_a", "fed").is_ok());
    assert!(account
        .fedsend(&sample_box(), "peer", &["fed", "handoff"])
        .is_ok());
    assert!(validate_token(TokenKind::ModuleId, "fed").is_ok());
    assert!(validate_token(TokenKind::RoomId, "fed_room").is_ok());
    assert!(validate_token(TokenKind::AgentId, "fed_agent").is_ok());
}

#[test]
fn federation_handoff_limits_protect_stored_frames_and_bound_shared_rooms() {
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    let streams = shipped_streams(&account);
    validate_streams(&streams).unwrap();
    for kind in [
        StreamKind::Room,
        StreamKind::Wake,
        StreamKind::Peer,
        StreamKind::Fedsend,
        StreamKind::FedsendDead,
    ] {
        let stream = streams.iter().find(|stream| stream.kind == kind).unwrap();
        assert_eq!(stream.max_age, Duration::from_secs(604_800));
        assert_eq!(stream.discard, DiscardPolicy::New);
        assert_eq!(stream.storage, StorageType::File);
        assert!(!stream.work_queue);
        if matches!(kind, StreamKind::Fedsend | StreamKind::FedsendDead) {
            assert_eq!(stream.max_message_size, Some(1_048_576));
            assert_eq!(stream.max_bytes, 0);
        } else {
            assert_eq!(stream.max_bytes, 1_073_741_824);
            assert_eq!(stream.max_message_size, None);
        }
    }
    let outbound = fedout_stream();
    assert_eq!(outbound.name, "FEDOUT");
    assert_eq!(outbound.subjects, ["fedout.>"]);
    assert_eq!(outbound.max_age, Duration::from_secs(604_800));
    assert_eq!(outbound.max_message_size, Some(1_048_576));
    assert_eq!(outbound.discard, DiscardPolicy::New);
    assert_eq!(outbound.storage, StorageType::File);
    let rooms = hub_rooms_stream();
    assert_eq!(rooms.stream.name, "HUB_ROOMS");
    assert_eq!(rooms.stream.subjects, ["ck.fleet.room.>"]);
    assert_eq!(rooms.stream.max_msgs_per_subject, Some(100_000));
    assert_eq!(rooms.stream.max_message_size, Some(262_144));
    assert_eq!(rooms.stream.max_age, Duration::ZERO);
    assert_eq!(rooms.stream.max_bytes, 0);
    assert_eq!(rooms.stream.discard, DiscardPolicy::Old);
    assert!(rooms.allow_direct);
}

#[test]
fn federation_module_readers_are_separate_and_can_defer_for_the_whole_retention() {
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    let streams = shipped_streams(&account);
    let specs = federation_consumer_specs(&account, "prefrontal").unwrap();
    assert_eq!(specs.len(), 2);
    let expected = [
        (
            account.streams().peer.clone(),
            vec![
                format!("ck.box_{SAMPLE_BOX}.peer.fed.*.*.handoff"),
                format!("ck.box_{SAMPLE_BOX}.peer.fed.*.custody"),
            ],
        ),
        (
            account.streams().wake.clone(),
            vec![format!("ck.box_{SAMPLE_BOX}.wake.fed.*.*.handoff")],
        ),
    ];
    for (spec, (stream, filters)) in specs.iter().zip(expected) {
        assert_eq!(spec.consumer.durable, "m_prefrontal");
        assert_eq!(spec.consumer.stream, stream);
        assert_eq!(spec.consumer.filter_subjects, filters);
        assert_eq!(spec.max_deliver, -1);
        assert!(spec.pull);
        assert_eq!(spec.ack_policy, cortexkit_bus_naming::AckPolicy::Explicit);
        validate_consumer(&spec.consumer, &streams).unwrap();

        let mut retired = spec.consumer.clone();
        retired.durable = "m_prefrontal-core".into();
        assert!(matches!(
            validate_consumer(&retired, &streams),
            Err(LimitError::InvalidDurableOwner { durable, .. }) if durable == retired.durable
        ));
    }
    assert!(federation_consumer_specs(&account, "prefrontal-core").is_err());
    assert!(federation_consumer_specs(&account, "example-module").is_err());
    for stream in [
        &account.streams().peer,
        &account.streams().wake,
        &account.streams().effect,
    ] {
        let consumer = ConsumerSpec {
            durable: "m_other".into(),
            stream: stream.clone(),
            filter_subjects: vec![],
        };
        assert!(validate_consumer(&consumer, &streams).is_err());
    }
}

#[test]
fn federation_box_users_cannot_forge_origins_and_only_bus_publishes_dead_frames() {
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    let denies = box_account_denies(&account);
    assert_eq!(denies.len(), 1);
    assert_eq!(denies[0].operation, Operation::Publish);
    assert_eq!(denies[0].subject, format!("ck.box_{SAMPLE_BOX}.*.fed.>"));
    let mut users = vec![
        bus_permissions(&account, "UBUS").unwrap(),
        system_permissions("USYSTEM").unwrap(),
        flow_engine_permissions(&account, "UFLOW", "basal").unwrap(),
    ];
    let modules =
        EVENT_CONSUMERS
            .iter()
            .map(|entry| entry.module_id)
            .chain(LIVE_HINT_READERS.iter().map(|entry| entry.module_id))
            .chain(MODULE_BUCKETS.iter().flat_map(|bucket| {
                std::iter::once(bucket.owner).chain(bucket.readers.iter().copied())
            }))
            .chain(["prefrontal-core", "prefrontal", "example-module"])
            .collect::<BTreeSet<_>>();
    for module in modules {
        let grants = participant_permissions(&account, "UMODULE", module, &[]).unwrap();
        for family in ["peer", "wake", "room", "sync"] {
            let subject = account
                .fedsend(&sample_box(), family, &["agent_a", "handoff"])
                .unwrap();
            assert_eq!(
                grants
                    .iter()
                    .any(|entry| entry.operation == Operation::Publish
                        && subject_matches(&entry.subject, &subject)),
                module == "prefrontal" && ["peer", "wake"].contains(&family),
                "{module} {family}"
            );
        }
        users.push(grants);
    }
    for module in ["prefrontal-core", "prefrontal"] {
        let grants = delivery_authority_permissions(&account, "UAUTHORITY", module, &[]).unwrap();
        for family in ["peer", "wake"] {
            let subject = account
                .fedsend(&sample_box(), family, &["custody"])
                .unwrap();
            assert_eq!(
                grants
                    .iter()
                    .any(|entry| entry.operation == Operation::Publish
                        && subject_matches(&entry.subject, &subject)),
                module == "prefrontal",
                "{module} {family}"
            );
        }
        users.push(grants);
    }
    for (index, grants) in users.iter().enumerate() {
        for family in ["room", "wake", "peer", "sync", "future_family"] {
            let subject = format!("ck.box_{SAMPLE_BOX}.{family}.fed.{SAMPLE_BOX}.agent_a.handoff");
            // NATS evaluates explicit denies first, even if a future grant is broader.
            let may_publish = !denies.iter().any(|entry| {
                entry.operation == Operation::Publish && subject_matches(&entry.subject, &subject)
            }) && grants.iter().any(|entry| {
                entry.operation == Operation::Publish && subject_matches(&entry.subject, &subject)
            });
            assert!(!may_publish, "user {index}: {subject}");
        }
        let dead = format!("ck.box_{SAMPLE_BOX}.fedsend_dead.unknown.peer.agent_a.handoff");
        assert_eq!(
            grants
                .iter()
                .any(|entry| entry.operation == Operation::Publish
                    && subject_matches(&entry.subject, &dead)),
            index == 0
        );
    }
    assert!(!subject_matches(
        &denies[0].subject,
        &account.peer_delivery("agent_a", "session_a").unwrap()
    ));
    assert!(!subject_matches(
        &denies[0].subject,
        &account
            .fedsend(&sample_box(), "peer", &["custody"])
            .unwrap()
    ));
}

#[test]
fn federation_local_golden_matches_bytes() {
    let box_id = sample_box();
    let account = AccountNames::from_roster_host_id(SAMPLE_BOX).unwrap();
    let specs = shipped_streams(&account);
    let streams = specs
        .iter()
        .filter(|stream| {
            matches!(
                stream.kind,
                StreamKind::Room
                    | StreamKind::Wake
                    | StreamKind::Peer
                    | StreamKind::Fedsend
                    | StreamKind::FedsendDead
            )
        })
        .map(base_stream_json)
        .collect::<Vec<_>>();
    let readers = federation_consumer_specs(&account, "prefrontal")
        .unwrap()
        .iter()
        .map(|spec| {
            json!({
                "durable": spec.consumer.durable,
                "stream": spec.consumer.stream,
                "filter_subjects": spec.consumer.filter_subjects,
                "pull": spec.pull,
                "ack_policy": "explicit",
                "deliver_policy": "all",
                "ack_wait_seconds": spec.ack_wait.as_secs(),
                "max_deliver": spec.max_deliver,
                "max_ack_pending": spec.max_ack_pending,
            })
        })
        .collect::<Vec<_>>();
    let grants = delivery_authority_permissions(&account, "UAUTHORITY", "prefrontal", &[])
        .unwrap()
        .into_iter()
        .filter(|entry| entry.subject.contains(".fedsend."))
        .map(|entry| entry.subject)
        .collect::<Vec<_>>();
    let names = [
        ("peer_handoff", "peer", vec!["agent_a", "handoff"]),
        ("wake_handoff", "wake", vec!["agent_a", "handoff"]),
        ("peer_custody", "peer", vec!["custody"]),
        ("room", "room", vec!["room_a", "post"]),
        ("sync", "sync", vec!["state"]),
    ]
    .into_iter()
    .map(|(name, family, dest)| {
        (
            name.to_owned(),
            json!({
                "outbound": account.fedsend(&box_id, family, &dest).unwrap(),
                "inbound": account.inbound_federated(&box_id, family, &dest).unwrap(),
            }),
        )
    })
    .collect::<serde_json::Map<_, _>>();
    let document = json!({
        "account": account.account(),
        "box_id": box_id.as_str(),
        "subjects": names,
        "box_streams": streams,
        "federation_account_stream": base_stream_json(&fedout_stream()),
        "readers": { "prefrontal": readers },
        "fedsend_publish": { "prefrontal": grants },
        "bus_only_publish": account.fedsend_dead_binding(),
        "all_box_users_deny": box_account_denies(&account).iter().map(|entry| json!({
            "operation": entry.operation.as_str(), "subject": entry.subject,
        })).collect::<Vec<_>>(),
    });
    assert_golden(
        "local.json",
        &document,
        include_str!("../test-vectors/federation/local.json"),
    );
}
