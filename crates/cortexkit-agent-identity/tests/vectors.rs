use cortexkit_agent_identity::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{value::RawValue, Value};
use sha2::{Digest, Sha256};

const PROJECT: &str = include_str!("../test-vectors/memory-context-v1/context-project.json");
const PROJECT_NO_DOCUMENT: &str =
    include_str!("../test-vectors/memory-context-v1/context-project-no-document.json");
const SESSION: &str = include_str!("../test-vectors/memory-context-v1/context-session.json");
const POPULATED: &str =
    include_str!("../test-vectors/memory-context-v1/context-session-populated.json");
const PROJECT_PACK_UNSET: &str =
    include_str!("../test-vectors/memory-context-v1/context-project-pack-unset.json");
const PROJECT_PACK_CERTIFIED: &str =
    include_str!("../test-vectors/memory-context-v1/context-project-pack-set-certified.json");
const PROJECT_PACK_THIRD_PARTY: &str =
    include_str!("../test-vectors/memory-context-v1/context-project-pack-set-third-party.json");
const PACK_UNSET: &str = include_str!("../test-vectors/memory-pack-v1/project-pack-unset.json");
const PACK_MISSING: &str =
    include_str!("../test-vectors/memory-pack-v1/project-pack-set-missing.json");
const PACK_LOCAL: &str = include_str!("../test-vectors/memory-pack-v1/project-pack-set-local.json");
const PACK_BLOCKED: &str =
    include_str!("../test-vectors/memory-pack-v1/project-pack-set-blocked.json");
const AGENT_PART: &str = include_str!("../test-vectors/memory-pack-v1/agent-part-via-persona.json");
const NO_PROJECT: &str = include_str!("../test-vectors/memory-pack-v1/no-project.json");
const PACK_CERTIFIED: &str =
    include_str!("../test-vectors/memory-pack-v1/project-pack-v1.4-certified.json");
const PACK_THIRD_PARTY: &str =
    include_str!("../test-vectors/memory-pack-v1/project-pack-v1.4-third-party.json");
const PACK_UNRESOLVED: &str =
    include_str!("../test-vectors/memory-pack-v1/project-pack-v1.4-unresolved.json");
const WHERE: &str = include_str!("../test-vectors/agent-sessions-v1/where.json");
const MANY: &str = include_str!("../test-vectors/agent-sessions-v1/where-many.json");
const SOURCE: &str = include_str!("../test-vectors/agent-sessions-v1/where-moving-source.json");
const RECEIVER: &str = include_str!("../test-vectors/agent-sessions-v1/where-moving-receiver.json");
const SHARING_OFF: &str = include_str!("../test-vectors/agent-sessions-v1/where-sharing-off.json");
const RESOLVE: &str = include_str!("../test-vectors/agent-identity-reads-v1/agent-resolve.json");
const RESOLVE_MERGED: &str =
    include_str!("../test-vectors/agent-identity-reads-v1/agent-resolve-merged.json");
const AGENT_LIST: &str =
    include_str!("../test-vectors/agent-identity-reads-v1/agent-list-include-gone.json");
const HUB_MOVE_STATUS: &str = include_str!("../test-vectors/hub-move-v1/move-status.json");
const FOR_REF: &str = include_str!("../test-vectors/agent-sessions-v1/session-for-ref.json");
const FOR_RUNNER: &str = include_str!("../test-vectors/agent-sessions-v1/session-for-runner.json");
const FOR_HARNESS: &str =
    include_str!("../test-vectors/agent-sessions-v1/session-for-harness.json");
const LOOKUPS: &str = include_str!("../test-vectors/agent-sessions-v1/session-lookup-cases.json");
const FLEET: &str = include_str!("../test-vectors/agent-identity-reads-v1/fleet-identity.json");
const WHERE_BOX: &str =
    include_str!("../test-vectors/agent-identity-reads-v1/where-holder-box.json");
const WHERE_BOX_UNKNOWN: &str =
    include_str!("../test-vectors/agent-identity-reads-v1/where-box-unknown.json");
const MANY_BOX: &str =
    include_str!("../test-vectors/agent-identity-reads-v1/where-many-holder-box.json");
const DELEGATED: &str = include_str!("../test-vectors/agent-sessions-v1/sessions-delegated.json");
const HEAD_RUNNERS: &str =
    include_str!("../test-vectors/agent-sessions-v1/sessions-head-runners.json");
const HELD_ON: &str = include_str!("../test-vectors/agent-sessions-v1/sessions-held-on.json");
const OPEN: &str = include_str!("../test-vectors/agent-sessions-v1/sessions-open.json");
const OPEN_ROLES: &str = include_str!("../test-vectors/agent-sessions-v1/sessions-open-roles.json");
const WATCH: &str = include_str!("../test-vectors/agent-sessions-v1/sessions-watch.json");
const WATCH_ROLES: &str =
    include_str!("../test-vectors/agent-sessions-v1/sessions-watch-roles.json");

#[derive(Deserialize)]
struct Record<'a> {
    op: Option<String>,
    request: Value,
    #[serde(borrow)]
    reply: &'a RawValue,
}

// Sort explicitly: a downstream serde_json feature may enable insertion-order maps.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut pairs: Vec<_> = map.into_iter().collect();
            pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(pairs.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        value => value,
    }
}

fn check_reply<T: DeserializeOwned + Serialize>(raw: &str) -> Outcome<T> {
    let reply: Outcome<T> = serde_json::from_str(raw).unwrap();
    let encoded = serde_json::to_string(&sorted(serde_json::to_value(&reply).unwrap())).unwrap();
    assert_eq!(encoded.as_bytes(), raw.as_bytes());
    reply
}

fn sample<P: DeserializeOwned + Serialize, T: DeserializeOwned + Serialize>(
    bytes: &str,
    index: usize,
    method: &str,
) -> Outcome<T> {
    let records: Vec<Record<'_>> = serde_json::from_str(bytes).unwrap();
    let record = &records[index];
    if let Some(op) = &record.op {
        assert_eq!(op, method);
        let params: P = serde_json::from_value(record.request.clone()).unwrap();
        assert_eq!(serde_json::to_value(params).unwrap(), record.request);
    } else {
        let request: Request<P> = serde_json::from_value(record.request.clone()).unwrap();
        assert_eq!(request.method, method);
        assert_eq!(serde_json::to_value(request).unwrap(), record.request);
    }
    check_reply(record.reply.get())
}

fn success<T>(reply: Outcome<T>) -> T {
    match reply {
        Outcome::Success(reply) => reply.result,
        _ => panic!("expected success"),
    }
}

fn moving(reply: &AgentWhere) -> &AgentMoving {
    match &reply.moving {
        Presence::Present(value) => value,
        _ => panic!("expected moving"),
    }
}

fn project(index: usize) -> ContextProjectReply {
    success(sample::<ContextProjectParams, _>(
        PROJECT,
        index,
        "context.project",
    ))
}

fn session(bytes: &str, index: usize) -> ContextSessionReply {
    let reply: ContextSessionReply = success(sample::<ContextSessionParams, _>(
        bytes,
        index,
        "context.session",
    ));
    assert_eq!(reply.agent.status, AgentStatus::Live);
    assert!(reply.agent.gone.is_none());
    assert!(reply.agent.merged_into.is_none());
    assert_eq!(reply.agent.generation, reply.stamp.generation);
    reply
}

fn whereabouts(bytes: &str, index: usize) -> AgentWhere {
    success(sample::<AgentWhereParams, _>(bytes, index, "agent.where"))
}

#[test]
fn project_before_document() {
    let reply = project(0);
    assert_eq!(reply.via, Via::Root);
    assert_eq!(reply.document, Presence::Present(None));
    assert_eq!(reply.domain.as_deref(), Some("@example/software"));
}

#[test]
fn project_without_document_member() {
    project_sample(PROJECT_NO_DOCUMENT);
}

#[test]
fn project_with_document() {
    let reply = project(1);
    let Presence::Present(Some(document)) = reply.document else {
        panic!("expected a document object");
    };
    assert_eq!(document.revision, 2);
    assert_eq!(document.charter_bytes, 17);
    assert_eq!(document.document_bytes, 16);
    assert!(reply.members_digest.is_some());
}

#[test]
fn project_without_workspace() {
    let reply = project(2);
    assert_eq!(reply.project_id.as_deref(), Some("agentless"));
    assert!(reply.workspace_id.is_none());
    assert!(reply.domain.is_none());
    assert!(reply.members_digest.is_none());
}

#[test]
fn project_implicit() {
    let reply = project(3);
    assert_eq!(reply.via, Via::Implicit);
    assert!(reply.project_id.is_none());
}

#[test]
fn project_worktree() {
    let reply = project(4);
    assert_eq!(reply.via, Via::Worktree);
    assert!(matches!(
        reply.document,
        Presence::Present(Some(document)) if document.revision == 2
    ));
}

#[test]
fn session_pin_without_status() {
    let reply = session(SESSION, 0);
    assert_eq!(reply.pins.len(), 1);
    assert_eq!(reply.pins[0].kind, PinKind::MemoryProfile);
    assert!(reply.pins[0].status.is_none());
}

#[test]
fn session_without_pins() {
    let reply = session(SESSION, 1);
    assert!(reply.pins.is_empty());
    assert!(reply.catalog_generations.is_empty());
    assert_eq!(reply.whereabouts.status, WhereStatus::Unclaimed);
}

#[test]
fn session_revoked_pin() {
    let reply = session(SESSION, 2);
    let status = reply.pins[0].status.as_ref().unwrap();
    assert_eq!(status.state, PinStatusState::Revoked);
    assert!(status.blocked);
}

#[test]
fn session_populated() {
    let reply = session(POPULATED, 0);
    assert_eq!(reply.catalog_generations.len(), 2);
    assert_eq!(
        reply.catalog_generations[0].state,
        CatalogGenerationState::Active
    );
    assert_eq!(
        reply.catalog_generations[1].state,
        CatalogGenerationState::Ready
    );
    let location = reply.whereabouts;
    assert_eq!(location.holder_name.as_deref(), Some("Juniper laptop"));
    assert_eq!(location.status, WhereStatus::HeldElsewhere);
    assert_eq!(location.cut_id.as_deref(), Some("cut-context-remote"));
    assert_eq!(location.read_at_ms, Some(700));
    assert_eq!(moving(&location).side, MoveSide::Source);
    assert_eq!(moving(&location).step, MoveStep::Releasing);
    assert!(moving(&location).waiting_ms.is_missing());
}

#[test]
fn session_retired_refusal() {
    match sample::<ContextSessionParams, ContextSessionReply>(POPULATED, 1, "context.session") {
        Outcome::Refusal(error) => {
            assert_eq!(error.code, RefusalCode::new("gone"));
            let gone: AgentGone = serde_json::from_value(error.detail.unwrap()).unwrap();
            assert_eq!(gone.reason, GoneReason::Deleted);
            assert_eq!(gone.at, 10);
            assert!(gone.into_agent_id.is_missing());
        }
        _ => panic!("expected refusal"),
    }
}

#[test]
fn memory_pack_unset() {
    let reply = session(PACK_UNSET, 0);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Unset { .. })
    ));
}

#[test]
fn memory_pack_archive_missing() {
    let reply = session(PACK_MISSING, 0);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set {
            local: false,
            status: None,
            ..
        })
    ));
}

#[test]
fn memory_pack_archive_local() {
    let reply = session(PACK_LOCAL, 0);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set {
            local: true,
            status: None,
            ..
        })
    ));
}

#[test]
fn memory_pack_archive_blocked() {
    let reply = session(PACK_BLOCKED, 0);
    let Presence::Present(ProjectPack::Set {
        local: true,
        status: Some(status),
        ..
    }) = reply.project_pack
    else {
        panic!("expected a local pack with registry status");
    };
    assert_eq!(status.state, ProjectPackStatusState::Revoked);
    assert!(status.blocked);
}

#[test]
fn memory_pack_agent_part_via_persona() {
    let reply = session(AGENT_PART, 0);
    assert_eq!(reply.pins[0].kind, PinKind::MemoryProfile);
    assert_eq!(
        reply.pins[0].role,
        Presence::Present(MemoryProfileRole::Agent)
    );
    assert_eq!(reply.pins[1].kind, PinKind::Persona);
    assert!(reply.pins[1].role.is_missing());
}

#[test]
fn memory_pack_no_project() {
    let reply = session(NO_PROJECT, 0);
    assert!(reply.project_pack.is_missing());
}

#[test]
fn context_project_without_pack_member() {
    assert!(project(0).project_pack.is_missing());
}

#[test]
fn context_project_pack_unset() {
    let reply = project_sample(PROJECT_PACK_UNSET);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Unset { .. })
    ));
}

#[test]
fn context_project_pack_set_certified() {
    let reply = project_sample(PROJECT_PACK_CERTIFIED);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set { .. })
    ));
}

#[test]
fn context_project_pack_set_third_party() {
    let reply = project_sample(PROJECT_PACK_THIRD_PARTY);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set {
            local: true,
            dependencies: Some(dependencies),
            ..
        }) if dependencies.is_empty()
    ));
}

fn project_sample(bytes: &str) -> ContextProjectReply {
    success(sample::<ContextProjectParams, _>(
        bytes,
        0,
        "context.project",
    ))
}

#[test]
fn memory_pack_v1_4_certified() {
    session(PACK_CERTIFIED, 0);
}

#[test]
fn memory_pack_v1_4_third_party() {
    let reply = session(PACK_THIRD_PARTY, 0);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set {
            dependencies: Some(dependencies),
            ..
        }) if dependencies.is_empty()
    ));
}

#[test]
fn memory_pack_v1_4_unresolved() {
    let reply = session(PACK_UNRESOLVED, 0);
    assert!(matches!(
        reply.project_pack,
        Presence::Present(ProjectPack::Set {
            dependencies: None,
            status: None,
            ..
        })
    ));
}

#[test]
fn where_unclaimed() {
    let reply = whereabouts(WHERE, 0);
    assert_eq!(reply.status, WhereStatus::Unclaimed);
    assert!(!reply.known);
    assert!(reply.stale);
}

#[test]
fn where_held_here() {
    let reply = whereabouts(WHERE, 1);
    assert!(reply.holder_box.is_none());
    assert_eq!(reply.status, WhereStatus::HeldHere);
    assert_eq!(reply.holder_name.as_deref(), Some("This machine"));
}

#[test]
fn where_box_single_and_flattened() {
    let reply: AgentWhereReply = whereabouts(WHERE_BOX, 0);
    assert_eq!(
        reply.holder_box.as_deref(),
        Some("abababababababababababababababab")
    );
    let unknown: AgentWhereReply = whereabouts(WHERE_BOX_UNKNOWN, 0);
    assert_eq!(unknown.holder_box, None);
    let many: AgentWhereManyReply = success(sample::<AgentWhereManyParams, _>(
        MANY_BOX,
        0,
        "agent.where_many",
    ));
    assert_eq!(many.agents[0].whereabouts.holder_box, reply.holder_box);
    assert_eq!(many.agents[1].whereabouts.holder_box, None);
}

#[test]
fn box_id_format_check() {
    assert!(is_valid_box_id("0123456789abcdef0123456789abcdef"));
    for invalid in [
        "",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "0123456789abcdef0123456789abcdeF",
        "0123456789abcdef0123456789abcdeg",
        "é123456789abcdef0123456789abcde",
    ] {
        assert!(!is_valid_box_id(invalid), "{invalid}");
    }
}

#[test]
fn session_list_vectors_round_trip() {
    for (name, bytes, expected_count) in [
        ("sessions-delegated.json", DELEGATED, 1),
        ("sessions-head-runners.json", HEAD_RUNNERS, 2),
        ("sessions-held-on.json", HELD_ON, 1),
        ("sessions-open-roles.json", OPEN_ROLES, 1),
        ("sessions-open.json", OPEN, 2),
        ("sessions-watch-roles.json", WATCH_ROLES, 0),
        ("sessions-watch.json", WATCH, 0),
    ] {
        let records: Vec<Value> = serde_json::from_str(bytes).unwrap();
        let mut count = 0;
        for (index, record) in records.iter().enumerate() {
            let request_json = &record["request"];
            let method = record["op"]
                .as_str()
                .unwrap_or_else(|| request_json["method"].as_str().expect("record method"));
            if method != "agent.sessions" {
                continue;
            }
            let row = index + 1;
            let request: Request<AgentSessionsParams> =
                serde_json::from_value(request_json.clone())
                    .unwrap_or_else(|err| panic!("{name} record {row} request: {err}"));
            assert_eq!(
                serde_json::to_value(request).unwrap(),
                *request_json,
                "{name} record {row} request"
            );
            let reply_json = &record["reply"];
            let reply: Outcome<AgentSessionsReply> = serde_json::from_value(reply_json.clone())
                .unwrap_or_else(|err| panic!("{name} record {row} reply: {err}"));
            assert_eq!(
                serde_json::to_value(reply).unwrap(),
                *reply_json,
                "{name} record {row} reply"
            );
            count += 1;
        }
        assert_eq!(count, expected_count, "{name} session list record count");
    }
}

#[test]
fn agent_list_vectors_round_trip() {
    let records: Vec<Record<'_>> = serde_json::from_str(AGENT_LIST).unwrap();
    assert_eq!(records.len(), 8);

    for (index, (live, gone, cursor)) in [
        (2, 2, Some("agent_0000000000000704")),
        (4, 0, Some("agent_0000000000000708")),
        (1, 0, None),
        (4, 0, Some("agent_0000000000000706")),
    ]
    .into_iter()
    .enumerate()
    {
        let page = success(sample::<AgentListParams, AgentListReply>(
            AGENT_LIST,
            index,
            "agent.list",
        ));
        assert_eq!(page.agents.len(), live);
        assert_eq!(page.gone.len(), gone);
        assert_eq!(
            page.next_cursor,
            cursor.map_or_else(Presence::missing, |id| Presence::new(id.to_owned())),
        );
        if index == 0 {
            assert_eq!(page.agents[0].role, FleetAgentRole::Assistant);
            assert_eq!(page.gone[0].gone.reason, GoneReason::Deleted);
            assert!(page.gone[0].gone.into_agent_id.is_missing());
            assert_eq!(page.gone[1].gone.reason, GoneReason::Merged);
            assert_eq!(
                page.gone[1].gone.into_agent_id,
                Presence::new("agent_0000000000000705".to_owned()),
            );
        }
    }

    for index in 4..7 {
        read_refusal::<AgentListParams, AgentListReply>(
            AGENT_LIST,
            index,
            "agent.list",
            RefusalCode::new("invalid_cursor"),
        );
    }
    read_refusal::<AgentListParams, AgentListReply>(
        AGENT_LIST,
        7,
        "agent.list",
        RefusalCode::InvalidRequest,
    );
}

#[test]
fn hub_move_status_vectors_round_trip() {
    let records: Vec<Record<'_>> = serde_json::from_str(HUB_MOVE_STATUS).unwrap();
    assert_eq!(records.len(), 8);

    for (index, record) in records.iter().enumerate() {
        assert_eq!(record.op.as_deref(), Some("hub.move_status"));
        let reply = check_reply::<HubMoveStatusReply>(record.reply.get());
        let (state, held, deadline) = match index {
            0 => (HubMoveState::Installed, true, Presence::new(1_800_700)),
            1 | 7 => (HubMoveState::Installed, false, Presence::missing()),
            2 => (HubMoveState::Seeding, true, Presence::missing()),
            3 => (HubMoveState::Fenced, true, Presence::missing()),
            4 => (HubMoveState::BackfillIncomplete, false, Presence::missing()),
            5 => {
                assert_eq!(record.request, serde_json::json!({"unknown": true}));
                let Outcome::Refusal(refusal) = reply else {
                    panic!("expected invalid_params refusal");
                };
                assert_eq!(refusal.code, RefusalCode::InvalidParams);
                continue;
            }
            6 => (HubMoveState::JoinPending, true, Presence::missing()),
            _ => unreachable!(),
        };
        assert_eq!(record.request, serde_json::json!({}));
        let status = success(reply);
        assert_eq!(status.state, state);
        assert_eq!(status.moves_held, held);
        assert_eq!(status.hold_until_ms, deadline);
        assert_eq!(
            status.installed_hub_id,
            (index != 7).then(|| "1".repeat(64))
        );
    }
}

#[test]
fn delegated_session_vectors() {
    let sessions: AgentSessionsReply = success(sample::<AgentSessionsParams, _>(
        DELEGATED,
        0,
        "agent.sessions",
    ));
    assert_eq!(sessions.sessions[0].role, Some(SessionRole::Delegated));
    let by_ref: AgentSessionForRefReply = success(sample::<AgentSessionForRefParams, _>(
        DELEGATED,
        1,
        "agent.session_for_ref",
    ));
    let by_runner: AgentSessionForRunnerReply = success(sample::<AgentSessionForRunnerParams, _>(
        DELEGATED,
        2,
        "agent.session_for_runner",
    ));
    let by_harness: AgentSessionForHarnessReply = success(
        sample::<AgentSessionForHarnessParams, _>(DELEGATED, 3, "agent.session_for_harness"),
    );
    assert_eq!(by_ref.role, Some(SessionRole::Delegated));
    assert_eq!(by_runner.role, Some(SessionRole::Delegated));
    assert_eq!(by_harness.role, Some(SessionRole::Delegated));
    let head: AgentSessionForHarnessReply = success(sample::<AgentSessionForHarnessParams, _>(
        FOR_HARNESS,
        1,
        "agent.session_for_harness",
    ));
    assert_eq!(head.role, None);
    assert!(serde_json::from_str::<SessionRole>("\"other\"").is_err());
    assert!(serde_json::from_str::<SessionRole>("\"head\"").is_err());
}

#[test]
fn where_held_elsewhere() {
    let reply = whereabouts(WHERE, 2);
    assert_eq!(reply.status, WhereStatus::HeldElsewhere);
    assert_eq!(reply.holder_name.as_deref(), Some("Other machine"));
}

#[test]
fn where_unknown_refusal() {
    match sample::<AgentWhereParams, AgentWhere>(WHERE, 3, "agent.where") {
        Outcome::Refusal(error) => assert_eq!(error.code, RefusalCode::new("unknown_agent")),
        _ => panic!("expected refusal"),
    }
}

#[test]
fn where_sharing_off() {
    let reply = whereabouts(SHARING_OFF, 0);
    assert!(reply.known);
    assert!(!reply.stale);
    assert_eq!(reply.status, WhereStatus::Unclaimed);
    assert_eq!(reply.epoch, 0);
    assert!(reply.read_at_ms.is_none());
    assert!(reply.holder.is_none());
}

#[test]
fn where_moving_source() {
    let reply = whereabouts(SOURCE, 0);
    let movement = moving(&reply);
    assert_eq!(movement.side, MoveSide::Source);
    assert_eq!(movement.step, MoveStep::Published);
    assert_eq!(movement.status, Presence::new(MoveStatus::WaitingForTarget));
    assert_eq!(movement.waiting_since_ms, Presence::new(650));
    assert_eq!(movement.waiting_ms, Presence::new(50));
    assert!(reply.cut_id.is_none());
}

#[test]
fn where_moving_receiver() {
    let reply = whereabouts(RECEIVER, 0);
    assert_eq!(moving(&reply).side, MoveSide::Receiver);
    assert_eq!(moving(&reply).step, MoveStep::Claimed);
    assert_eq!(reply.cut_id.as_deref(), Some("cut-moving-agent"));
    assert!(moving(&reply).waiting_ms.is_missing());
    assert!(moving(&reply).status.is_missing());
}

#[test]
fn where_many_preserves_order_skips_unknown() {
    let reply: AgentWhereManyReply = success(sample::<AgentWhereManyParams, _>(
        MANY,
        0,
        "agent.where_many",
    ));
    assert_eq!(reply.agents.len(), 2);
    assert_eq!(reply.agents[0].agent_id, "agent_0000000000000107");
    assert_eq!(reply.agents[1].agent_id, "agent_0000000000000106");
    assert_eq!(
        reply.agents[0].whereabouts.status,
        WhereStatus::HeldElsewhere
    );
    assert_eq!(reply.agents[1].whereabouts.status, WhereStatus::HeldHere);
}

#[test]
fn resolve_live_head() {
    let reply = resolution(0);
    assert_eq!(reply.agent.agent_id, "agent_0000000000000001");
    assert_eq!(reply.agent.status, AgentStatus::Live);
    assert!(reply.agent.gone.is_none());
    assert!(reply.agent.merged_into.is_none());
}

#[test]
fn resolve_live_hire() {
    let reply = resolution(1);
    assert_eq!(reply.agent.agent_id, "agent_0000000000000005");
    assert_eq!(reply.agent.status, AgentStatus::Live);
    assert!(reply.agent.gone.is_none());
    assert!(reply.agent.merged_into.is_none());
}

#[test]
fn resolve_retired_success() {
    let reply = resolution(2);
    assert_eq!(reply.agent.status, AgentStatus::Retired);
    assert!(reply.agent.merged_into.is_none());
    let gone = reply.agent.gone.unwrap();
    assert_eq!(gone.at, 10);
    assert_eq!(gone.reason, GoneReason::Deleted);
    assert!(gone.into_agent_id.is_missing());
}

#[test]
fn resolve_unknown_success() {
    let reply = resolution(3);
    assert_eq!(reply.agent.agent_id, "agent_ffffffffffffffff");
    assert_eq!(reply.agent.status, AgentStatus::Unknown);
    assert!(reply.agent.gone.is_none());
    assert!(reply.agent.merged_into.is_none());
}

#[test]
fn resolve_merged_success() {
    let reply = resolution_from(RESOLVE_MERGED, 0, 5);
    assert_eq!(reply.agent.agent_id, "agent_0000000000000601");
    assert_eq!(reply.agent.status, AgentStatus::Merged);
    assert_eq!(
        reply.agent.merged_into.as_deref(),
        Some("agent_0000000000000602")
    );
    let gone = reply.agent.gone.unwrap();
    assert_eq!(gone.at, 700);
    assert_eq!(gone.reason, GoneReason::Merged);
    assert_eq!(
        gone.into_agent_id,
        Presence::Present("agent_0000000000000602".to_owned())
    );
}

#[test]
fn resolve_merge_survivor_is_live() {
    let reply = resolution_from(RESOLVE_MERGED, 1, 5);
    assert_eq!(reply.agent.agent_id, "agent_0000000000000602");
    assert_eq!(reply.agent.status, AgentStatus::Live);
    assert!(reply.agent.gone.is_none());
    assert!(reply.agent.merged_into.is_none());
}

fn resolution(index: usize) -> AgentResolveReply {
    resolution_from(RESOLVE, index, 7)
}

fn resolution_from(source: &str, index: usize, generation: i64) -> AgentResolveReply {
    let reply: AgentResolveReply = success(sample::<AgentResolveParams, _>(
        source,
        index,
        "agent.resolve",
    ));
    let encoded = serde_json::to_value(&reply).unwrap();
    let mut keys: Vec<_> = encoded
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "agent_id",
            "generation",
            "gone",
            "incarnation",
            "merged_into",
            "status"
        ]
    );
    assert_eq!(reply.agent.generation, generation);
    assert_eq!(reply.incarnation, "0123456789abcdef");
    reply
}

// Malformed handler requests are fixture data, not valid typed params to round-trip.
fn resolve_refusal(index: usize) -> Value {
    let records: Vec<Record<'_>> = serde_json::from_str(RESOLVE).unwrap();
    let record = &records[index];
    assert_eq!(record.op.as_deref(), Some("agent.resolve"));
    match check_reply::<AgentResolveReply>(record.reply.get()) {
        Outcome::Refusal(error) => {
            assert_eq!(error.code, RefusalCode::InvalidRequest);
            assert!(error.detail.is_none());
        }
        _ => panic!("expected invalid_request refusal"),
    }
    record.request.clone()
}

#[test]
fn resolve_missing_agent_id_refusal() {
    let request = resolve_refusal(4);
    assert_eq!(request, serde_json::json!({}));
    assert!(serde_json::from_value::<AgentResolveParams>(request).is_err());
}

#[test]
fn resolve_non_string_agent_id_refusal() {
    let request = resolve_refusal(5);
    assert_eq!(request, serde_json::json!({"agent_id":42}));
    assert!(serde_json::from_value::<AgentResolveParams>(request).is_err());
}

#[test]
fn resolve_extra_param_refusal() {
    let request = resolve_refusal(6);
    assert_eq!(
        request,
        serde_json::json!({"agent_id":"agent_0000000000000001", "unknown":true})
    );
}

macro_rules! read_sample {
    ($name:ident, $bytes:ident, $index:expr, $method:literal, $params:ty, $reply:ty) => {
        #[test]
        fn $name() {
            success(sample::<$params, $reply>($bytes, $index, $method));
        }
    };
}

fn read_refusal<P: DeserializeOwned + Serialize, T: DeserializeOwned + Serialize>(
    bytes: &str,
    index: usize,
    method: &str,
    code: RefusalCode,
) {
    let records: Vec<Record<'_>> = serde_json::from_str(bytes).unwrap();
    let record = &records[index];
    let params = if let Some(op) = &record.op {
        assert_eq!(op, method);
        record.request.clone()
    } else {
        assert_eq!(record.request["method"], method);
        record.request["params"].clone()
    };
    if code == RefusalCode::InvalidRequest {
        assert!(serde_json::from_value::<P>(params).is_err());
    } else {
        let decoded: P = serde_json::from_value(params.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), params);
    }
    let Outcome::Refusal(refusal) = check_reply::<T>(record.reply.get()) else {
        panic!("expected {code:?} refusal");
    };
    assert_eq!(refusal.code, code);
    assert!(refusal.detail.is_none());
}

macro_rules! read_refusal_sample {
    ($name:ident, $bytes:ident, $index:expr, $method:literal, $params:ty, $reply:ty, $code:ident) => {
        #[test]
        fn $name() {
            read_refusal::<$params, $reply>($bytes, $index, $method, RefusalCode::$code);
        }
    };
}

read_sample!(
    ref_pi,
    FOR_REF,
    0,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_sample!(
    ref_opencode,
    FOR_REF,
    1,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_sample!(
    ref_legacy_null_root,
    FOR_REF,
    2,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_sample!(
    ref_broca_runner,
    FOR_REF,
    3,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_refusal_sample!(
    ref_not_found,
    FOR_REF,
    4,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply,
    NotFound
);
read_sample!(
    harness_with_runner,
    FOR_HARNESS,
    0,
    "agent.session_for_harness",
    AgentSessionForHarnessParams,
    AgentSessionForHarnessReply
);
read_sample!(
    harness_null_runner_head,
    FOR_HARNESS,
    1,
    "agent.session_for_harness",
    AgentSessionForHarnessParams,
    AgentSessionForHarnessReply
);
read_sample!(
    harness_remote_ended,
    FOR_HARNESS,
    2,
    "agent.session_for_harness",
    AgentSessionForHarnessParams,
    AgentSessionForHarnessReply
);
read_refusal_sample!(
    harness_not_found,
    FOR_HARNESS,
    3,
    "agent.session_for_harness",
    AgentSessionForHarnessParams,
    AgentSessionForHarnessReply,
    NotFound
);
read_refusal_sample!(
    harness_malformed_request,
    FOR_HARNESS,
    4,
    "agent.session_for_harness",
    AgentSessionForHarnessParams,
    AgentSessionForHarnessReply,
    InvalidRequest
);
read_sample!(
    runner_live_network_history,
    FOR_RUNNER,
    0,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply
);
read_sample!(
    runner_ended_empty_history,
    FOR_RUNNER,
    1,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply
);
read_refusal_sample!(
    runner_not_found,
    FOR_RUNNER,
    2,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    NotFound
);
read_refusal_sample!(
    runner_runnerless_not_found,
    FOR_RUNNER,
    3,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    NotFound
);
read_sample!(
    fleet_full,
    FLEET,
    0,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_sample!(
    fleet_unchanged,
    FLEET,
    1,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_refusal_sample!(
    fleet_extra_invalid_request,
    FLEET,
    2,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply,
    InvalidRequest
);

read_sample!(
    lookup_ref_held_on,
    LOOKUPS,
    0,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_sample!(
    lookup_ref_rootless_runnerless,
    LOOKUPS,
    1,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply
);
read_refusal_sample!(
    lookup_ref_not_found,
    LOOKUPS,
    2,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply,
    NotFound
);
read_refusal_sample!(
    lookup_ref_missing_invalid_request,
    LOOKUPS,
    3,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply,
    InvalidRequest
);
read_refusal_sample!(
    lookup_ref_numeric_invalid_request,
    LOOKUPS,
    4,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply,
    InvalidRequest
);
read_refusal_sample!(
    lookup_ref_extra_invalid_request,
    LOOKUPS,
    5,
    "agent.session_for_ref",
    AgentSessionForRefParams,
    AgentSessionForRefReply,
    InvalidRequest
);
read_sample!(
    lookup_runner_held_on,
    LOOKUPS,
    6,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply
);
read_sample!(
    lookup_runner_rootless_open,
    LOOKUPS,
    7,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply
);
read_refusal_sample!(
    lookup_runner_not_found,
    LOOKUPS,
    8,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    NotFound
);
read_refusal_sample!(
    lookup_runner_missing_invalid_request,
    LOOKUPS,
    9,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    InvalidRequest
);
read_refusal_sample!(
    lookup_runner_numeric_invalid_request,
    LOOKUPS,
    10,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    InvalidRequest
);
read_refusal_sample!(
    lookup_runner_session_id_invalid_request,
    LOOKUPS,
    11,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    InvalidRequest
);
read_refusal_sample!(
    lookup_runner_runnerless_not_found,
    LOOKUPS,
    12,
    "agent.session_for_runner",
    AgentSessionForRunnerParams,
    AgentSessionForRunnerReply,
    NotFound
);
read_sample!(
    lookup_fleet_full,
    LOOKUPS,
    13,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_sample!(
    lookup_fleet_unchanged,
    LOOKUPS,
    14,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_sample!(
    lookup_fleet_stale_token,
    LOOKUPS,
    15,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_refusal_sample!(
    lookup_fleet_extra_invalid_request,
    LOOKUPS,
    16,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply,
    InvalidRequest
);
read_sample!(
    lookup_fleet_numeric_token,
    LOOKUPS,
    17,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);
read_sample!(
    lookup_fleet_bad_string_token,
    LOOKUPS,
    18,
    "agent.fleet_identity",
    AgentFleetIdentityParams,
    AgentFleetIdentityReply
);

#[test]
fn vector_checksums() {
    let sets: [(&str, &[(&str, &str)]); 5] = [
        (
            include_str!("../test-vectors/agent-identity-reads-v1/SHA256SUMS"),
            &[
                ("agent-resolve-merged.json", RESOLVE_MERGED),
                ("agent-resolve.json", RESOLVE),
                ("fleet-identity.json", FLEET),
                ("where-box-unknown.json", WHERE_BOX_UNKNOWN),
                ("where-holder-box.json", WHERE_BOX),
                ("where-many-holder-box.json", MANY_BOX),
                ("agent-list-include-gone.json", AGENT_LIST),
            ],
        ),
        (
            include_str!("../test-vectors/hub-move-v1/SHA256SUMS"),
            &[("move-status.json", HUB_MOVE_STATUS)],
        ),
        (
            include_str!("../test-vectors/memory-context-v1/SHA256SUMS"),
            &[
                ("context-project-no-document.json", PROJECT_NO_DOCUMENT),
                (
                    "context-project-pack-set-certified.json",
                    PROJECT_PACK_CERTIFIED,
                ),
                (
                    "context-project-pack-set-third-party.json",
                    PROJECT_PACK_THIRD_PARTY,
                ),
                ("context-project-pack-unset.json", PROJECT_PACK_UNSET),
                ("context-project.json", PROJECT),
                ("context-session-populated.json", POPULATED),
                ("context-session.json", SESSION),
            ],
        ),
        (
            include_str!("../test-vectors/memory-pack-v1/SHA256SUMS"),
            &[
                ("agent-part-via-persona.json", AGENT_PART),
                ("no-project.json", NO_PROJECT),
                ("project-pack-set-blocked.json", PACK_BLOCKED),
                ("project-pack-set-local.json", PACK_LOCAL),
                ("project-pack-set-missing.json", PACK_MISSING),
                ("project-pack-unset.json", PACK_UNSET),
                ("project-pack-v1.4-certified.json", PACK_CERTIFIED),
                ("project-pack-v1.4-third-party.json", PACK_THIRD_PARTY),
                ("project-pack-v1.4-unresolved.json", PACK_UNRESOLVED),
            ],
        ),
        (
            include_str!("../test-vectors/agent-sessions-v1/SHA256SUMS"),
            &[
                ("session-for-harness.json", FOR_HARNESS),
                ("session-for-ref.json", FOR_REF),
                ("session-for-runner.json", FOR_RUNNER),
                ("session-lookup-cases.json", LOOKUPS),
                ("sessions-delegated.json", DELEGATED),
                ("sessions-head-runners.json", HEAD_RUNNERS),
                ("sessions-held-on.json", HELD_ON),
                ("sessions-open-roles.json", OPEN_ROLES),
                ("sessions-open.json", OPEN),
                ("sessions-watch-roles.json", WATCH_ROLES),
                ("sessions-watch.json", WATCH),
                ("where-many.json", MANY),
                ("where-moving-receiver.json", RECEIVER),
                ("where-moving-source.json", SOURCE),
                ("where-sharing-off.json", SHARING_OFF),
                ("where.json", WHERE),
            ],
        ),
    ];
    for (manifest, files) in sets {
        let expected = files
            .iter()
            .map(|(name, bytes)| format!("{:x}  {name}\n", Sha256::digest(bytes.as_bytes())))
            .collect::<String>();
        assert_eq!(manifest, expected);
    }
}
