//! Plan-named read admission (`app_readers`, CONTRACT §9.19).
//!
//! Principals are strings, matched exactly against the route's attested opener,
//! just like [`crate::delivery_order::PlanSender::module`]. A present `readers`
//! list restricts the session reads in CONTRACT §9.19, the three answers about
//! one run (`run.result`, `run.tool_calls`, `run.admission`) and `send.status`;
//! absence keeps that runner's current read admission.
//!
//! [`admit`] decides who may read at all. [`sees_awaited_account`] decides
//! whether that reader may also see which account a wait is about.

use serde_json::{Map, Value};

use crate::{capabilities, ops, session_change};

pub const PLAN_READERS: &str = "readers";
pub const PLAN_READERS_FIELD: &str = "plan.readers";

/// The operations that admit whoever may read the session (CONTRACT §9.19).
/// A new operation that only reads a chat belongs here; the test below names
/// every other one, so that none is forgotten.
pub const SESSION_READS: &[&str] = &[
    ops::ROLE_DESCRIBE,
    ops::RUN_STATUS,
    ops::SESSION_HEAD,
    ops::SESSION_HISTORY,
    ops::SESSION_KEPT_PARTS,
    ops::SESSION_KEPT_PART_FILE,
    ops::SESSION_KEPT_PART_READ,
    ops::SESSION_MEDIA_READ,
    ops::SESSION_OUTLINE,
    ops::SESSION_OUTPUT_REFS,
    ops::SESSION_OUTPUT_REF_READ,
    ops::SESSION_PLAN_VIEW,
    ops::SESSION_READ,
    ops::SESSION_SUBSCRIBE,
];

/// Decode the optional list, refusing malformed entries and exact duplicates.
/// Unlike absence, `null` is malformed; an empty array is a read restriction.
pub fn plan_readers(plan: &Map<String, Value>) -> Result<Option<Vec<String>>, &'static str> {
    let Some(raw) = plan.get(PLAN_READERS) else {
        return Ok(None);
    };
    let readers: Vec<String> =
        serde_json::from_value(raw.clone()).map_err(|_| PLAN_READERS_FIELD)?;
    let unique: std::collections::BTreeSet<_> = readers.iter().collect();
    if unique.len() != readers.len() {
        return Err(PLAN_READERS_FIELD);
    }
    Ok(Some(readers))
}

/// Admission gate and shape check. Even an empty list requires `app_readers`.
/// An error means `invalid_params` naming `plan.readers`, with no writes.
pub fn check_plan<S: AsRef<str>>(
    plan: &Map<String, Value>,
    declared: &[S],
) -> Result<(), &'static str> {
    if plan.contains_key(PLAN_READERS)
        && !declared
            .iter()
            .any(|group| group.as_ref() == capabilities::APP_READERS)
    {
        return Err(PLAN_READERS_FIELD);
    }
    plan_readers(plan).map(|_| ())
}

/// Runner-owned facts that a plan cannot attest for itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadAdmission {
    /// The runner's current admission decision when `readers` is absent.
    pub current: bool,
    /// A local operator on a direct connection whose development admission
    /// still stands. A runner not admitting local operators leaves this false.
    pub local_operator: bool,
    /// The `send.status` request names this caller's own send, or one of
    /// its current plan predecessor's sends under `sender_succession`.
    pub own_send: bool,
    /// The run that `run.result`, `run.tool_calls` or `run.admission` names
    /// was opened by this caller's own send, by the sender that the runner
    /// recorded with that send. False for a run that the caller only steered,
    /// and never taken from a member of the request.
    pub opened_run: bool,
}

impl ReadAdmission {
    pub fn new(current: bool) -> Self {
        Self {
            current,
            ..Self::default()
        }
    }

    pub fn with_local_operator(mut self, admitted: bool) -> Self {
        self.local_operator = admitted;
        self
    }

    pub fn with_own_send(mut self, own_send: bool) -> Self {
        self.own_send = own_send;
        self
    }

    pub fn with_opened_run(mut self, opened_run: bool) -> Self {
        self.opened_run = opened_run;
        self
    }
}

/// May `caller` read through `op` under this session's admission policy?
///
/// `caller` is the route's attested opener, never a request field. `effective`
/// is the applied plan and `pending` the latest durably accepted refresh plan
/// ([`session_change::admission_plan`]). Reader and sender lists come from the
/// latter immediately; the implicit compaction-provider grant follows the
/// effective plan until the provider actually switches at a run boundary.
///
/// Without `readers`, returns `facts.current` for read operations: the runner
/// keeps its current admission, neither opening nor closing it. With a list,
/// an unlisted non-implicit caller returns false (`scope_owner_mismatch`, before
/// any work). Listed readers gain no writes, and `send.status` remains limited
/// to the owner and named senders reading their own or their current plan
/// predecessor's sends whenever a `readers` list is present.
///
/// `run.result`, `run.tool_calls` and `run.admission` admit the callers of
/// `session.read`, because they hold the chat's text and tool arguments, and
/// every run event carries the run id that they take. A named sender also
/// reads them for a run that its own send opened ([`ReadAdmission::opened_run`]).
///
/// The output reference operations also admit a carrier of the session's scope
/// (§9.13); that grant is the runner's to add.
///
/// Any other operation returns false: its admission is decided by its own
/// rule, not here.
pub fn admit(
    effective: &Map<String, Value>,
    pending: Option<&Map<String, Value>>,
    caller: &str,
    owner: &str,
    op: &str,
    facts: ReadAdmission,
) -> Result<bool, &'static str> {
    let read = SESSION_READS.contains(&op);
    let run_read = matches!(
        op,
        ops::RUN_RESULT | ops::RUN_TOOL_CALLS | ops::RUN_ADMISSION
    );
    let send_status = matches!(op, ops::SESSION_SEND_STATUS | ops::SEND_STATUS);
    if !read && !run_read && !send_status {
        return Ok(false);
    }
    let plan = session_change::admission_plan(effective, pending);
    let Some(readers) = plan_readers(plan)? else {
        return Ok(facts.current);
    };
    if caller == owner {
        return Ok(true);
    }
    let named_sender = || -> Result<bool, &'static str> {
        Ok(crate::delivery_order::plan_senders(plan)?
            .iter()
            .any(|sender| sender.module == caller))
    };
    if send_status {
        return Ok(facts.own_send && named_sender()?);
    }
    if run_read && facts.opened_run && named_sender()? {
        return Ok(true);
    }
    let provider = effective
        .get("compaction_item")
        .and_then(|item| item.get("provider"))
        .and_then(Value::as_str);
    if provider == Some(caller) || facts.local_operator {
        return Ok(true);
    }
    Ok(readers.iter().any(|reader| reader == caller))
}

/// May `caller` see `awaits.person.on`, the account that a wait is about?
///
/// Only the owner, the listed readers and the admitted local operator tools
/// may, with or without a `readers` list in the plan. The compaction provider,
/// a named sender and everybody whom a plan without `readers` lets read may
/// not. For them, serve [`crate::awaits::RunAwaits::without_account`] in every
/// answer and event that carries `awaits`.
///
/// This doesn't admit a read; [`admit`] does. `effective` and `pending` are
/// the same plans as there.
pub fn sees_awaited_account(
    effective: &Map<String, Value>,
    pending: Option<&Map<String, Value>>,
    caller: &str,
    owner: &str,
    facts: ReadAdmission,
) -> Result<bool, &'static str> {
    let readers = plan_readers(session_change::admission_plan(effective, pending))?;
    Ok(caller == owner
        || facts.local_operator
        || readers.is_some_and(|readers| readers.iter().any(|reader| reader == caller)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vectors() -> Value {
        serde_json::from_str(include_str!(
            "../test-vectors/llm-runner-v1/app-readers/admission.json"
        ))
        .unwrap()
    }

    #[test]
    fn shape_and_group_gate_vectors() {
        for case in vectors()["shape"].as_array().unwrap() {
            let declared: Vec<String> = serde_json::from_value(case["declared"].clone()).unwrap();
            let result = check_plan(case["plan"].as_object().unwrap(), &declared);
            assert_eq!(
                result.is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
            if result.is_err() {
                assert_eq!(result, Err(PLAN_READERS_FIELD));
            }
        }
    }

    #[test]
    fn read_admission_vectors() {
        let plan = json!({"readers":["reader-a"], "senders":[{"module":"sender-b"}],
            "compaction_item":{"provider":"active-provider"}});
        for case in vectors()["reads"].as_array().unwrap() {
            let facts = ReadAdmission::new(true)
                .with_own_send(case["own_send"] == true)
                .with_local_operator(case["local_operator"] == true);
            assert_eq!(
                admit(
                    plan.as_object().unwrap(),
                    None,
                    case["caller"].as_str().unwrap(),
                    "owner",
                    case["op"].as_str().unwrap(),
                    facts
                )
                .unwrap(),
                case["admitted"].as_bool().unwrap(),
                "{case}"
            );
        }
    }

    /// Operations that a reader of the plan gets nothing from, each with a rule
    /// of its own in the contract.
    const NOT_FOR_READERS: &[&str] = &[
        ops::HARNESS_MOVE_ABORT,
        ops::HARNESS_MOVE_EXPORT,
        ops::HARNESS_MOVE_FREEZE,
        ops::HARNESS_MOVE_IMPORT,
        ops::HARNESS_MOVE_MEDIA_PAGE,
        ops::HARNESS_MOVE_PACKAGE_PAGE,
        ops::HARNESS_MOVE_RELEASE_PACKAGE,
        ops::RUN_CANCEL,
        ops::SEALED_HISTORY_LEAVE,
        ops::SEALED_HISTORY_RELEASE_PART,
        ops::SEND_STATUS,
        ops::SESSION_ADOPT,
        ops::SESSION_BASELINE,
        ops::SESSION_CALL_INPUT_RECEIPT,
        ops::SESSION_FLUSH_PREFIX,
        ops::SESSION_FORK_ASK,
        ops::SESSION_FORK_END,
        ops::SESSION_FORK_PREPARE,
        ops::SESSION_HOLD,
        ops::SESSION_KEPT_PART_DROP,
        ops::SESSION_MODEL_CHANGE_COSTS,
        ops::SESSION_PROMOTE,
        ops::SESSION_REFRESH,
        ops::SESSION_REFRESH_POLICY,
        ops::SESSION_RELEASE,
        ops::SESSION_RETRACT,
        ops::SESSION_SEND,
        ops::SESSION_SEND_STATUS,
        ops::SESSION_STOP_ALL,
        ops::SESSION_UPLOAD_APPEND,
        ops::SESSION_UPLOAD_BEGIN,
        ops::SESSION_UPLOAD_COMMIT,
        ops::SESSION_UPLOAD_STATUS,
        ops::SESSION_USER_COMMAND,
        ops::SESSION_USER_COMMAND_STATUS,
    ];

    /// A new operation has to be put on one side or the other.
    #[test]
    fn every_operation_of_the_groups_is_a_read_or_named_as_none() {
        let plan = json!({"readers":["reader-a"]});
        let plan = plan.as_object().unwrap();
        let all = capabilities::GROUPS
            .iter()
            .flat_map(|(_, ops)| *ops)
            .chain(crate::REQUIRED_OPS);
        for op in all.copied() {
            let read = SESSION_READS.contains(&op) || RUN_READS.contains(&op);
            assert_ne!(read, NOT_FOR_READERS.contains(&op), "{op}");
            for (caller, expected) in [("reader-a", read), ("stranger", false)] {
                let facts = ReadAdmission::new(true);
                assert_eq!(
                    admit(plan, None, caller, "owner", op, facts),
                    Ok(expected),
                    "{op} {caller}"
                );
            }
        }
    }

    const RUN_READS: [&str; 3] = [ops::RUN_RESULT, ops::RUN_TOOL_CALLS, ops::RUN_ADMISSION];

    #[test]
    fn run_answers_admit_the_readers_of_the_session() {
        let plan = json!({"readers":["reader-a"], "senders":[{"module":"sender-b"}],
            "compaction_item":{"provider":"active-provider"}});
        for op in RUN_READS.into_iter().chain([ops::SESSION_READ]) {
            for (caller, expected) in [
                ("owner", true),
                ("reader-a", true),
                ("active-provider", true),
                ("sender-b", false),
                ("stranger", false),
            ] {
                assert_eq!(
                    admit(
                        plan.as_object().unwrap(),
                        None,
                        caller,
                        "owner",
                        op,
                        ReadAdmission::new(true)
                    ),
                    Ok(expected),
                    "{op} {caller}"
                );
            }
            let facts = ReadAdmission::new(false).with_local_operator(true);
            assert_eq!(
                admit(plan.as_object().unwrap(), None, "tool", "owner", op, facts),
                Ok(true),
                "{op}"
            );
        }
    }

    #[test]
    fn a_named_sender_reads_only_the_runs_its_send_opened() {
        let named = json!({"readers":[], "senders":[{"module":"sender-b"}]});
        let removed = json!({"readers":[], "senders":[]});
        let (named, removed) = (named.as_object().unwrap(), removed.as_object().unwrap());
        let opened = ReadAdmission::new(true).with_opened_run(true);
        for op in RUN_READS {
            for (pending, caller, facts, expected) in [
                (None, "sender-b", opened, true),
                // A run that it steered, or whose send it can ask about.
                (None, "sender-b", ReadAdmission::new(true), false),
                (
                    None,
                    "sender-b",
                    ReadAdmission::new(true).with_own_send(true),
                    false,
                ),
                // Only a sender that the accepted plan still names.
                (Some(removed), "sender-b", opened, false),
                (None, "stranger", opened, false),
            ] {
                assert_eq!(
                    admit(named, pending, caller, "owner", op, facts),
                    Ok(expected),
                    "{op} {caller} {facts:?}"
                );
            }
        }
        for op in [ops::SESSION_READ, ops::RUN_STATUS, ops::SESSION_SEND_STATUS] {
            assert_eq!(
                admit(named, None, "sender-b", "owner", op, opened),
                Ok(false),
                "{op}"
            );
        }
    }

    #[test]
    fn run_answers_without_a_list_keep_the_current_admission() {
        for op in RUN_READS {
            for current in [false, true] {
                assert_eq!(
                    admit(
                        &Map::new(),
                        None,
                        "anyone",
                        "owner",
                        op,
                        ReadAdmission::new(current)
                    ),
                    Ok(current),
                    "{op}"
                );
            }
        }
    }

    #[test]
    fn the_awaited_account_goes_to_owner_listed_readers_and_local_operators() {
        let listed = json!({"readers":["reader-a"], "senders":[{"module":"sender-b"}],
            "compaction_item":{"provider":"active-provider"}});
        let listed = listed.as_object().unwrap();
        let absent = Map::new();
        // Being admitted to read, or having opened the run, isn't enough.
        let facts = ReadAdmission::new(true)
            .with_own_send(true)
            .with_opened_run(true);
        for (plan, caller, expected) in [
            (listed, "owner", true),
            (listed, "reader-a", true),
            (listed, "active-provider", false),
            (listed, "sender-b", false),
            (listed, "stranger", false),
            (&absent, "owner", true),
            (&absent, "reader-a", false),
        ] {
            assert_eq!(
                sees_awaited_account(plan, None, caller, "owner", facts),
                Ok(expected),
                "{caller}"
            );
        }
        for plan in [listed, &absent] {
            let operator = ReadAdmission::default().with_local_operator(true);
            assert_eq!(
                sees_awaited_account(plan, None, "tool", "owner", operator),
                Ok(true)
            );
        }
        assert_eq!(
            sees_awaited_account(listed, Some(&absent), "reader-a", "owner", facts),
            Ok(false),
            "an accepted plan's list applies at once"
        );
        let malformed = json!({"readers":"reader-a"});
        assert_eq!(
            sees_awaited_account(
                malformed.as_object().unwrap(),
                None,
                "owner",
                "owner",
                facts
            ),
            Err(PLAN_READERS_FIELD)
        );
    }

    #[test]
    fn absent_and_empty_lists_have_different_admission() {
        let absent = Map::new();
        let empty = json!({"readers":[]});
        for current in [false, true] {
            let facts = ReadAdmission::new(current);
            assert_eq!(
                admit(&absent, None, "reader", "owner", ops::SESSION_READ, facts),
                Ok(current)
            );
            assert_eq!(
                admit(
                    empty.as_object().unwrap(),
                    None,
                    "reader",
                    "owner",
                    ops::SESSION_READ,
                    facts
                ),
                Ok(false)
            );
        }
    }

    #[test]
    fn accepted_lists_switch_now_but_the_active_provider_switches_with_model_input() {
        let old = json!({"readers":["old-reader"], "compaction_item":{"provider":"old-provider"}});
        let new = json!({"readers":["new-reader"], "compaction_item":{"provider":"new-provider"}});
        let old = old.as_object().unwrap();
        let new = new.as_object().unwrap();
        for (caller, expected) in [
            ("old-reader", false),
            ("new-reader", true),
            ("old-provider", true),
            ("new-provider", false),
        ] {
            assert_eq!(
                admit(
                    old,
                    Some(new),
                    caller,
                    "owner",
                    ops::SESSION_READ,
                    ReadAdmission::default()
                ),
                Ok(expected)
            );
        }
        assert_eq!(
            admit(
                new,
                None,
                "old-provider",
                "owner",
                ops::SESSION_READ,
                ReadAdmission::default()
            ),
            Ok(false)
        );
        assert_eq!(
            admit(
                new,
                None,
                "new-provider",
                "owner",
                ops::SESSION_READ,
                ReadAdmission::default()
            ),
            Ok(true)
        );
        let replacement = Map::new();
        assert_eq!(
            admit(
                old,
                Some(&replacement),
                "new-reader",
                "owner",
                ops::SESSION_READ,
                ReadAdmission::default()
            ),
            Ok(false)
        );
    }
}
