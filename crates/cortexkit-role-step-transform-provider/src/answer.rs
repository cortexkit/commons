//! A hook's answer, and which answers each hook and phase allows.
//!
//! `pre_user`, `post_assistant` and `post_tool` answer with operations, not
//! a new value: `prepend(text)`, `append(text)` or `replace(value)`, each
//! addressed to one of the subject's text blocks by index. The runner
//! applies them in order ([`apply_ops`]) and records each one with the
//! provider that returned it, so attribution needs no diffing (on `post_tool`
//! without its text, which a later hook may have removed). `pre_tool`
//! answers by phase: `mutate` may rewrite the input, `validate` may deny,
//! and `approve` may ask a human.
//!
//! An answer the hook does not allow is refused before anything is applied
//! or recorded ([`check_answer`]), and the runner then treats the hook as
//! unavailable for that call: the subscription's `on_unavailable` decides.

use cortexkit_role_llm_runner::{hooked_message::HookedMessage, tool_result_limit::HookedResult};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{
    grant::{is_granted, UserGrant},
    hook::Subject,
    subscription::{Hook, Op, Phase},
};

open_tagged! {
/// One operation on one of the subject's text blocks. Unknown operations
/// are preserved, but rejected before any operation is applied.
///
/// `block` indexes the subject's `blocks`, which list only its text blocks
/// in message order. An operation changes that block's text and nothing
/// else: it never adds, removes or reorders blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation, "op" {
    /// Put `text` before the block's text, in the same block. Prepends
    /// stack outward: each one lands before the text an earlier prepend
    /// added, so the last one applied ends up first.
    Prepend => "prepend" {
        block: u32,
        text: String,
        /// A short note for whoever reads the attribution.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Put `text` after the block's text, in the same block. Appends stack
    /// in order.
    Append => "append" {
        block: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Replace the block's text, as it stands at this point, with `value`.
    Replace => "replace" {
        block: u32,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Replace a tool result's structured data with `value`, or remove it when
    /// `value` is absent. It touches no block. Any JSON decodes, so that
    /// nothing is lost, but only an object is allowed ([`check_answer`]): an
    /// explicit null isn't a way to remove the data.
    ReplaceStructured => "replace_structured" {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_value"
        )]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}
}

/// An absent `value` never reaches this; an explicit null is a value.
fn present_value<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

impl Operation {
    pub fn op(&self) -> Op {
        match self {
            Self::Prepend { .. } => Op::Prepend,
            Self::Append { .. } => Op::Append,
            Self::Replace { .. } => Op::Replace,
            Self::ReplaceStructured { .. } => Op::ReplaceStructured,
            Self::Unknown { name, .. } => Op::Unknown(name.clone()),
        }
    }

    /// The text-block index of an operation on text; `None` for
    /// `replace_structured` and for an unknown operation.
    pub fn block(&self) -> Option<u32> {
        match self {
            Self::Prepend { block, .. }
            | Self::Append { block, .. }
            | Self::Replace { block, .. } => Some(*block),
            Self::ReplaceStructured { .. } | Self::Unknown { .. } => None,
        }
    }

    /// Whether this crate can apply the operation to a text block.
    fn is_on_text(&self) -> bool {
        self.block().is_some()
    }

    /// Apply the operation to one block's text.
    fn apply_to(&self, text: &mut String) {
        match self {
            Self::Prepend { text: before, .. } => text.insert_str(0, before),
            Self::Append { text: after, .. } => text.push_str(after),
            Self::Replace { value, .. } => value.clone_into(text),
            Self::ReplaceStructured { .. } | Self::Unknown { .. } => {
                unreachable!("only operations on text are applied to a block")
            }
        }
    }
}

/// What happens when an approval question expires unanswered. An unknown
/// policy makes the answer unavailable; it never authorizes execution.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum OnExpiry {
    /// The tool call is denied because its approval question expired; its
    /// result carries the reason `pre_tool_expired`.
    Deny,
    Unknown(String),
}
open_string!(OnExpiry { Deny => "deny" });

/// What the runner does with an approval that arrives after the run has moved
/// on. An unknown policy makes the answer unavailable, like [`OnExpiry`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum LateExecution {
    /// The call executes.
    Execute,
    /// Nothing executes; the human is told the answer came too late.
    NotifyOnly,
    Unknown(String),
}
open_string!(LateExecution { Execute => "execute", NotifyOnly => "notify_only" });

/// What an approve-phase hook asks the human. The elicitation role defines
/// how the ask is filed and answered; this role carries only what the hook
/// decides.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ApprovalAsk {
    /// The question, shown on the card beside the tool, its target and a
    /// short form of the final input.
    pub prompt: String,
    /// The answers offered, an enumerated list of strings, when the approval
    /// question needs more than allow and decline. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// When the question expires: an absolute time in milliseconds since the
    /// Unix epoch, not a duration.
    pub expires_at_ms: u64,
    /// What happens when it expires.
    pub on_expiry: OnExpiry,
    /// Whether the call can cause damage that cannot be undone.
    pub material_damage: bool,
    /// What an answer arriving after the run moved on does.
    pub late_execution: LateExecution,
}

impl ApprovalAsk {
    pub fn new(
        prompt: impl Into<String>,
        expires_at_ms: u64,
        on_expiry: OnExpiry,
        material_damage: bool,
        late_execution: LateExecution,
    ) -> Self {
        Self {
            prompt: prompt.into(),
            options: Vec::new(),
            expires_at_ms,
            on_expiry,
            material_damage,
            late_execution,
        }
    }

    pub fn with_options(mut self, options: Vec<String>) -> Self {
        self.options = options;
        self
    }
}

open_tagged! {
/// A hook's answer. An unknown answer is preserved, and makes the hook
/// unavailable rather than permitting an action the runner cannot understand.
#[derive(Clone, Debug, PartialEq)]
pub enum HookAnswer, "answer" {
    /// No change. Allowed for every recognized hook and phase; unknown
    /// subjects/phases remain invalid.
    Pass => "pass",
    /// Operations on the subject's text blocks, applied in order.
    /// `pre_user`, `post_assistant` and `post_tool` only.
    Ops => "ops" { ops: Vec<Operation> },
    /// The input that executes instead. `pre_tool` `mutate` only. Must be a
    /// pure function of the call and the frozen config.
    Mutate => "mutate" {
        input: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Deny the call: `text` becomes its error result, with reason
    /// `pre_tool_denied`. `pre_tool` `validate` only.
    Deny => "deny" { text: String },
    /// Ask a human before the call executes. `pre_tool` `approve` only.
    Ask => "ask" { ask: ApprovalAsk },
}
}

impl HookAnswer {
    /// The answer's name as it appears in `answer`.
    pub fn name(&self) -> &str {
        match self {
            Self::Pass => "pass",
            Self::Ops { .. } => "ops",
            Self::Mutate { .. } => "mutate",
            Self::Deny { .. } => "deny",
            Self::Ask { .. } => "ask",
            Self::Unknown { name, .. } => name,
        }
    }
}

/// Why the runner refuses an answer before applying it. Any of these makes
/// the hook unavailable for the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnswerProblem {
    /// The hook or phase does not allow this kind of answer.
    AnswerNotAllowed,
    /// An operation the session's subscription does not name.
    OpNotSubscribed,
    /// An operation the tool does not accept on its result (the tool's
    /// `result_ops` in `tool-provider/v1`).
    OpNotAcceptedByTool,
    /// An operation's `block` is not an index into the subject's `blocks`.
    BlockOutOfRange,
    /// A `replace` that no user-tier grant in the frozen plan's `user_grants`
    /// covers: on `post_tool` ([`check_post_tool_grant`]), or on `pre_user`
    /// by a provider that isn't the reduction owner either
    /// ([`check_pre_user_grant`]).
    ReplaceNotGranted,
    /// A `replace_structured` whose `value` isn't an object, which a tool
    /// result's structured data always is.
    StructuredNotObject,
    /// A `replace_structured` although the request had no `structured`.
    StructuredNotSent,
    /// More than one `replace_structured` in one answer.
    StructuredReplacedTwice,
}

impl AnswerProblem {
    pub fn name(self) -> &'static str {
        match self {
            Self::AnswerNotAllowed => "answer_not_allowed",
            Self::OpNotSubscribed => "op_not_subscribed",
            Self::OpNotAcceptedByTool => "op_not_accepted_by_tool",
            Self::BlockOutOfRange => "block_out_of_range",
            Self::ReplaceNotGranted => "replace_not_granted",
            Self::StructuredNotObject => "structured_not_object",
            Self::StructuredNotSent => "structured_not_sent",
            Self::StructuredReplacedTwice => "structured_replaced_twice",
        }
    }
}

/// Check `answer` against the hook it answers, the operations the
/// session's subscription names, on `post_tool` the operations the tool
/// accepts on its result, each operation's block index against the subject's
/// `blocks`, and a `replace_structured` against its `structured`. A tool that
/// accepts `replace` accepts `replace_structured`. `tool_result_ops` of `None` means the tool accepts
/// every operation, the default `tool-provider/v1` gives.
///
/// Run this check before applying or recording an answer, and also run
/// [`check_pre_user_grant`] on `pre_user` and [`check_post_tool_grant`] on
/// `post_tool`. Who may plan a `replace` must already have been checked at
/// admission. The apply helpers
/// receive neither authorization context: decoding or successfully applying
/// operations is not authorization.
pub fn check_answer(
    subject: &Subject,
    subscribed_ops: &[Op],
    tool_result_ops: Option<&[Op]>,
    answer: &HookAnswer,
) -> Result<(), AnswerProblem> {
    if matches!(subject, Subject::Unknown { .. })
        || matches!(subject.phase(), Some(Phase::Unknown(_)))
        || matches!(answer, HookAnswer::Unknown { .. })
        || matches!(answer, HookAnswer::Ask { ask } if matches!(ask.on_expiry, OnExpiry::Unknown(_)) || matches!(ask.late_execution, LateExecution::Unknown(_)))
    {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    let allowed = match (subject.hook(), subject.phase(), answer) {
        (_, _, HookAnswer::Pass) => true,
        (hook, _, HookAnswer::Ops { .. }) => hook.takes_ops(),
        (Hook::PreTool, Some(Phase::Mutate), HookAnswer::Mutate { .. }) => true,
        (Hook::PreTool, Some(Phase::Validate), HookAnswer::Deny { .. }) => true,
        (Hook::PreTool, Some(Phase::Approve), HookAnswer::Ask { .. }) => true,
        _ => false,
    };
    if !allowed {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    if let HookAnswer::Ops { ops } = answer {
        let blocks = subject.blocks().map_or(0, <[String]>::len);
        let mut structured_replaced = false;
        for operation in ops {
            let op = operation.op();
            if matches!(op, Op::Unknown(_)) {
                return Err(AnswerProblem::AnswerNotAllowed);
            }
            if !subscribed_ops.contains(&op) {
                return Err(AnswerProblem::OpNotSubscribed);
            }
            let accepted_as = match op {
                Op::ReplaceStructured => Op::Replace,
                op => op,
            };
            if subject.hook() == Hook::PostTool
                && tool_result_ops.is_some_and(|accepted| !accepted.contains(&accepted_as))
            {
                return Err(AnswerProblem::OpNotAcceptedByTool);
            }
            if let Operation::ReplaceStructured { value, .. } = operation {
                check_data_value(value.as_ref())?;
                if subject.structured().is_none() {
                    return Err(AnswerProblem::StructuredNotSent);
                }
                if std::mem::replace(&mut structured_replaced, true) {
                    return Err(AnswerProblem::StructuredReplacedTwice);
                }
                continue;
            }
            if operation
                .block()
                .is_none_or(|block| block as usize >= blocks)
            {
                return Err(AnswerProblem::BlockOutOfRange);
            }
        }
    }
    Ok(())
}

/// Absent removes the data; anything else must be an object.
fn check_data_value(value: Option<&Value>) -> Result<(), AnswerProblem> {
    match value {
        None | Some(Value::Object(_)) => Ok(()),
        Some(_) => Err(AnswerProblem::StructuredNotObject),
    }
}

/// Check a `pre_user` answer from `provider`: a `replace` is allowed only to
/// the session's reduction owner and to a provider with a user-tier grant for
/// `pre_user` in the plan whose hooks count for the message. Admission refuses
/// a plan that subscribes anybody else to `replace`
/// ([`crate::subscription::check_reduction`]); this check holds whatever was
/// admitted. Answers on other hooks, and answers without a `replace`, pass.
pub fn check_pre_user_grant(
    subject: &Subject,
    provider: &str,
    reduction_owner: Option<&str>,
    grants: &[UserGrant],
    answer: &HookAnswer,
) -> Result<(), AnswerProblem> {
    let (Subject::PreUser { .. }, HookAnswer::Ops { ops }) = (subject, answer) else {
        return Ok(());
    };
    let replaces = ops.iter().any(|operation| operation.op() == Op::Replace);
    if replaces
        && reduction_owner != Some(provider)
        && !is_granted(grants, provider, &Hook::PreUser, None)
    {
        return Err(AnswerProblem::ReplaceNotGranted);
    }
    Ok(())
}

/// Check a `post_tool` answer from `provider` against the user-tier grants
/// frozen in the plan's `user_grants` ([`crate::grant::plan_user_grants`]):
/// a `replace` or `replace_structured` is allowed only when a grant names the
/// provider, the `post_tool` hook and the subject's tool. Answers on other
/// hooks, and answers without either, pass this check.
pub fn check_post_tool_grant(
    subject: &Subject,
    provider: &str,
    grants: &[UserGrant],
    answer: &HookAnswer,
) -> Result<(), AnswerProblem> {
    let (Subject::PostTool { tool, .. }, HookAnswer::Ops { ops }) = (subject, answer) else {
        return Ok(());
    };
    let replaces = ops
        .iter()
        .any(|operation| matches!(operation.op(), Op::Replace | Op::ReplaceStructured));
    if replaces && !is_granted(grants, provider, &Hook::PostTool, Some(tool)) {
        return Err(AnswerProblem::ReplaceNotGranted);
    }
    Ok(())
}

/// Apply `ops` in order to a subject's text blocks and return the new
/// blocks. Each operation changes only the block it names; the number of
/// blocks never changes. An index outside `blocks` is refused, and nothing
/// is applied.
pub fn apply_ops(blocks: &[String], ops: &[Operation]) -> Result<Vec<String>, AnswerProblem> {
    if !ops.iter().all(Operation::is_on_text) {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    if ops.iter().any(|op| {
        op.block()
            .is_none_or(|block| block as usize >= blocks.len())
    }) {
        return Err(AnswerProblem::BlockOutOfRange);
    }
    let mut blocks = blocks.to_vec();
    for operation in ops {
        operation.apply_to(&mut blocks[operation.block().expect("known operation") as usize]);
    }
    Ok(blocks)
}

/// Apply `ops` to a whole message's parts, in the runner's own message
/// schema. `text_of` returns a part's text when the part is a text block and
/// `None` for every other part (images, tool calls, signed thinking). Block
/// `n` is the `n`-th text part in order; every other part is left exactly as
/// it was, and the number and order of parts never change.
pub fn apply_to_parts<P>(
    parts: &mut [P],
    mut text_of: impl FnMut(&mut P) -> Option<&mut String>,
    ops: &[Operation],
) -> Result<(), AnswerProblem> {
    let mut texts: Vec<&mut String> = parts.iter_mut().filter_map(&mut text_of).collect();
    if !ops.iter().all(Operation::is_on_text) {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    if ops
        .iter()
        .any(|op| op.block().is_none_or(|block| block as usize >= texts.len()))
    {
        return Err(AnswerProblem::BlockOutOfRange);
    }
    for operation in ops {
        operation.apply_to(texts[operation.block().expect("known operation") as usize]);
    }
    Ok(())
}

/// Apply a checked `pre_user` answer's `ops` in order to the message the runner
/// holds while the granted providers answer. A `replace` that changes the text
/// puts `provider` into the message's `changed_by` (llm-runner §11.2). Block
/// indexes count the blocks that [`HookedMessage::blocks_for_hook`] returned.
/// An operation that can't be applied is refused, and then none is.
pub fn apply_to_message<P>(
    message: &mut HookedMessage<P>,
    provider: &str,
    ops: &[Operation],
) -> Result<(), AnswerProblem> {
    if !ops.iter().all(Operation::is_on_text) {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    let blocks = message.block_count();
    if ops
        .iter()
        .any(|op| op.block().is_none_or(|block| block as usize >= blocks))
    {
        return Err(AnswerProblem::BlockOutOfRange);
    }
    for op in ops {
        match op {
            Operation::Prepend { block, text, .. } => message.prepend(*block as usize, text),
            Operation::Append { block, text, .. } => message.append(*block as usize, text),
            Operation::Replace { block, value, .. } => {
                message.replace(provider, *block as usize, value.as_str())
            }
            Operation::ReplaceStructured { .. } | Operation::Unknown { .. } => {
                unreachable!("only operations on text pass the check above")
            }
        }
        .expect("every block index was checked above");
    }
    Ok(())
}

/// Apply a checked `post_tool` answer's `ops` in order to the result the
/// runner holds for the call. The result remembers which text hooks added,
/// which its final cut keeps whole, and which is the tool's own or came
/// through a `replace`, which the cut may shorten (llm-runner §11.3.1). Block
/// indexes count the `blocks` that [`HookedResult::blocks_for_hook`] returned
/// for this hook, and a `replace_structured` needs
/// [`HookedResult::request_with_data`]. An operation that can't be applied is refused, and then
/// none is.
pub fn apply_to_result(result: &mut HookedResult, ops: &[Operation]) -> Result<(), AnswerProblem> {
    if ops.iter().any(|op| matches!(op, Operation::Unknown { .. })) {
        return Err(AnswerProblem::AnswerNotAllowed);
    }
    let blocks = result.block_count();
    for op in ops {
        if let Operation::ReplaceStructured { value, .. } = op {
            check_data_value(value.as_ref())?;
            if !result.data_given() {
                return Err(AnswerProblem::StructuredNotSent);
            }
        } else if op.block().is_none_or(|block| block as usize >= blocks) {
            return Err(AnswerProblem::BlockOutOfRange);
        }
    }
    for op in ops {
        match op {
            Operation::ReplaceStructured { value, .. } => {
                let data = value.as_ref().and_then(Value::as_object).cloned();
                result
                    .replace_structured(data)
                    .expect("the hook was sent the data, as checked above");
                Ok(())
            }
            Operation::Prepend { block, text, .. } => result.prepend(*block as usize, text),
            Operation::Append { block, text, .. } => result.append(*block as usize, text),
            Operation::Replace { block, value, .. } => {
                result.replace(*block as usize, value.as_str())
            }
            Operation::Unknown { .. } => unreachable!("unknown operations are refused above"),
        }
        .expect("every block index was checked above");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hook::HookCall, vectors};

    #[test]
    fn hook_answer_vectors_check_as_recorded() {
        let file = vectors::load("hook-answers.json");
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let answer = vectors::round_trip::<HookAnswer>(name, &case["answer"]);
            assert_eq!(answer.name(), case["answer"]["answer"].as_str().unwrap());
        }
        for case in vectors::cases(&file, "tolerated") {
            let name = case["name"].as_str().unwrap();
            serde_json::from_value::<HookAnswer>(case["answer"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for case in vectors::cases(&file, "undecodable") {
            let name = case["name"].as_str().unwrap();
            vectors::refused::<HookAnswer>(name, &case["answer"]);
        }
        for case in vectors::cases(&file, "unsupported") {
            let name = case["name"].as_str().unwrap();
            let answer = vectors::round_trip::<HookAnswer>(name, &case["answer"]);
            let subject = if matches!(answer, HookAnswer::Ask { .. }) {
                Subject::PreTool {
                    step_id: "step".into(),
                    phase: Phase::Approve,
                    tool: "tool".into(),
                    tool_call_id: "call".into(),
                    call_key: None,
                    input: Value::Null,
                }
            } else {
                Subject::PreUser {
                    blocks: vec!["text".into()],
                    mark: None,
                    delivery: None,
                    at_ms: None,
                }
            };
            assert!(
                check_answer(&subject, &[], None, &answer).is_err(),
                "{name}"
            );
        }
        for case in vectors::cases(&file, "checks") {
            let name = case["name"].as_str().unwrap();
            let call: HookCall = serde_json::from_value(case["request"].clone())
                .unwrap_or_else(|e| panic!("{name}: request: {e}"));
            let answer: HookAnswer = serde_json::from_value(case["answer"].clone())
                .unwrap_or_else(|e| panic!("{name}: answer: {e}"));
            let subscribed: Vec<Op> =
                serde_json::from_value(case["subscribed_ops"].clone()).unwrap();
            let accepted: Option<Vec<Op>> = case
                .get("tool_result_ops")
                .map(|ops| serde_json::from_value(ops.clone()).unwrap());
            let outcome = check_answer(&call.subject, &subscribed, accepted.as_deref(), &answer);
            match case["problem"].as_str() {
                None => assert_eq!(outcome, Ok(()), "{name}"),
                Some(problem) => {
                    assert_eq!(outcome.map_err(AnswerProblem::name), Err(problem), "{name}")
                }
            }
        }
    }

    fn text(value: &str) -> String {
        value.to_owned()
    }

    fn append(block: u32, text: &str) -> Operation {
        Operation::Append {
            block,
            text: text.into(),
            note: None,
        }
    }

    #[test]
    fn multi_block_subjects_and_operations_round_trip() {
        let call = HookCall::new(Subject::PostAssistant {
            step_id: "st".into(),
            blocks: vec![text("one"), text("two")],
        });
        let wire = serde_json::json!({"params": {}, "hook": "post_assistant",
            "step_id": "st", "blocks": ["one", "two"]});
        assert_eq!(vectors::round_trip::<HookCall>("call", &wire), call);
        assert_eq!(call.subject.blocks().unwrap().len(), 2);
        let answer = HookAnswer::Ops {
            ops: vec![
                Operation::Prepend {
                    block: 0,
                    text: "> ".into(),
                    note: Some("tag".into()),
                },
                append(1, "!"),
                Operation::Replace {
                    block: 1,
                    value: "2".into(),
                    note: None,
                },
            ],
        };
        let wire = serde_json::json!({"answer": "ops", "ops": [
            {"op": "prepend", "block": 0, "text": "> ", "note": "tag"},
            {"op": "append", "block": 1, "text": "!"},
            {"op": "replace", "block": 1, "value": "2"}
        ]});
        assert_eq!(vectors::round_trip::<HookAnswer>("ops", &wire), answer);
    }

    #[test]
    fn an_operation_changes_only_its_block_and_never_the_count() {
        let blocks = vec![text("alpha"), text("beta"), text("gamma")];
        let out = apply_ops(&blocks, &[append(1, "+"), append(1, "!")]).unwrap();
        assert_eq!(out, [text("alpha"), text("beta+!"), text("gamma")]);
        let out = apply_ops(
            &blocks,
            &[
                Operation::Prepend {
                    block: 2,
                    text: "a ".into(),
                    note: None,
                },
                Operation::Prepend {
                    block: 2,
                    text: "b ".into(),
                    note: None,
                },
            ],
        )
        .unwrap();
        // Prepends stack outward within the same block: the second prepend
        // lands before the first.
        assert_eq!(out, [text("alpha"), text("beta"), text("b a gamma")]);
        let replace = Operation::Replace {
            block: 0,
            value: String::new(),
            note: None,
        };
        let out = apply_ops(&blocks, std::slice::from_ref(&replace)).unwrap();
        assert_eq!(out.len(), blocks.len(), "replace keeps the block count");
        assert_eq!(out, [text(""), text("beta"), text("gamma")]);
    }

    #[test]
    fn an_out_of_range_block_is_refused_by_name_and_nothing_applies() {
        let blocks = vec![text("only")];
        let outcome = apply_ops(&blocks, &[append(0, "x"), append(1, "y")]);
        assert_eq!(
            outcome.map_err(AnswerProblem::name),
            Err("block_out_of_range")
        );
        let subject = Subject::PreUser {
            blocks,
            mark: None,
            delivery: None,
            at_ms: None,
        };
        let answer = HookAnswer::Ops {
            ops: vec![append(1, "y")],
        };
        assert_eq!(
            check_answer(&subject, &[Op::Append], None, &answer).map_err(AnswerProblem::name),
            Err("block_out_of_range")
        );
    }

    /// A text accessor for message parts shaped like
    /// `{type: "text", text: "..."}`: such a part is a text block and its
    /// `text` is returned; every other part (thinking, an image, a tool call)
    /// is not a text block and yields `None`. A runner supplies the
    /// equivalent for its own message schema.
    fn text_part(part: &mut Value) -> Option<&mut String> {
        if part.get("type")? != "text" {
            return None;
        }
        match part.get_mut("text")? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    #[test]
    fn a_block_index_counts_only_text_blocks_and_leaves_the_rest_byte_identical() {
        let original = serde_json::json!([
            {"type": "thinking", "thinking": "plan", "signature": "c2lnbmVk"},
            {"type": "text", "text": "first"},
            {"type": "image", "source": {"type": "base64", "data": "iVBORw0K"}},
            {"type": "tool_use", "id": "call_0", "name": "read", "input": {"path": "a"}},
            {"type": "text", "text": "second"},
            {"type": "text", "text": "third"}
        ]);
        let mut parts = original.as_array().unwrap().clone();
        apply_to_parts(
            &mut parts,
            text_part,
            &[
                append(1, " (edited)"),
                Operation::Prepend {
                    block: 1,
                    text: "> ".into(),
                    note: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(parts.len(), 6, "no part added or removed");
        assert_eq!(
            parts[4]["text"], "> second (edited)",
            "block 1 is the second text part"
        );
        for index in [0, 1, 2, 3, 5] {
            assert_eq!(
                serde_json::to_vec(&parts[index]).unwrap(),
                serde_json::to_vec(&original[index]).unwrap(),
                "part {index} changed"
            );
        }
        // The message has three text parts, so text-block indexes run 0 to 2.
        // An operation on block 3 is out of range: the whole call is refused,
        // and no part changes, not even block 0, which an earlier operation
        // in the same list targeted.
        let mut untouched = original.as_array().unwrap().clone();
        let outcome = apply_to_parts(&mut untouched, text_part, &[append(0, "x"), append(3, "y")]);
        assert_eq!(outcome, Err(AnswerProblem::BlockOutOfRange));
        assert_eq!(Value::Array(untouched), original);
    }

    #[test]
    fn the_approval_question_round_trips_with_absolute_expiry_and_known_policies() {
        for (on_expiry, late, late_wire) in [
            (OnExpiry::Deny, LateExecution::Execute, "execute"),
            (OnExpiry::Deny, LateExecution::NotifyOnly, "notify_only"),
        ] {
            let ask = ApprovalAsk::new("Run?", 1_790_000_723_000, on_expiry, true, late)
                .with_options(vec!["run".into(), "skip".into()]);
            let wire = serde_json::json!({"prompt": "Run?", "options": ["run", "skip"],
                "expires_at_ms": 1_790_000_723_000u64, "on_expiry": "deny",
                "material_damage": true, "late_execution": late_wire});
            assert_eq!(vectors::round_trip::<ApprovalAsk>(late_wire, &wire), ask);
        }
        let bare = ApprovalAsk::new("Run?", 5, OnExpiry::Deny, false, LateExecution::Execute);
        assert!(serde_json::to_value(&bare)
            .unwrap()
            .get("options")
            .is_none());
    }

    #[test]
    fn a_result_takes_the_same_operations_as_its_blocks() {
        let own = [text("one"), text("two")];
        let ops = [
            append(0, "+"),
            Operation::Prepend {
                block: 0,
                text: "a ".into(),
                note: None,
            },
            append(1, "-"),
            Operation::Replace {
                block: 1,
                value: "2".into(),
                note: None,
            },
            append(1, "!"),
        ];
        let reply = serde_json::json!({"content": [
            {"type": "text", "text": own[0]}, {"type": "text", "text": own[1]}]});
        let mut held = HookedResult::new(serde_json::from_value(reply).unwrap());
        apply_to_result(&mut held, &ops).unwrap();
        assert!(held.replaced());
        let sent = held.blocks_for_hook().unwrap();
        assert_eq!(sent.blocks, apply_ops(&own, &ops).unwrap());

        let before = held.clone();
        assert_eq!(
            apply_to_result(&mut held, &[append(0, "x"), append(2, "y")]),
            Err(AnswerProblem::BlockOutOfRange)
        );
        let unknown = serde_json::from_value(serde_json::json!({"op": "later"})).unwrap();
        assert_eq!(
            apply_to_result(&mut held, &[append(0, "x"), unknown]),
            Err(AnswerProblem::AnswerNotAllowed)
        );
        assert_eq!(held, before, "a refused list applies nothing");
    }

    #[test]
    fn a_message_takes_the_same_operations_as_its_blocks() {
        let parts = vec![
            serde_json::json!({"type": "text", "text": "call 555-0100"}),
            serde_json::json!({"type": "image", "source": "555-0100"}),
            serde_json::json!({"type": "text", "text": "now"}),
        ];
        let own = [text("call 555-0100"), text("now")];
        let ops = [
            Operation::Replace {
                block: 0,
                value: "call [phone]".into(),
                note: None,
            },
            append(1, "!"),
            Operation::Prepend {
                block: 1,
                text: "- ".into(),
                note: None,
            },
        ];
        let mut held = HookedMessage::new(parts.clone(), text_part, None);
        apply_to_message(&mut held, "acme-hide", &ops).unwrap();
        assert_eq!(held.blocks_for_hook(), apply_ops(&own, &ops).unwrap());
        assert_eq!(
            apply_to_message(&mut held, "acme-tags", &[append(0, "x"), append(2, "y")]),
            Err(AnswerProblem::BlockOutOfRange)
        );
        let unknown = serde_json::from_value(serde_json::json!({"op": "later"})).unwrap();
        assert_eq!(
            apply_to_message(&mut held, "acme-tags", &[append(0, "x"), unknown]),
            Err(AnswerProblem::AnswerNotAllowed)
        );
        apply_to_message(&mut held, "acme-tags", &[append(1, "?")]).unwrap();
        let finished = held.finish();
        assert_eq!(finished.changed_by, ["acme-hide"], "an append isn't named");
        assert_eq!(finished.parts[0]["text"], "call [phone]");
        assert_eq!(finished.parts[1], parts[1]);
        assert_eq!(finished.parts[2]["text"], "- now!?");
    }

    #[test]
    fn a_result_takes_a_replace_structured_only_from_a_hook_that_was_sent_the_data() {
        let reply = serde_json::json!({"content": [{"type": "text", "text": "key"}],
            "structuredContent": {"token": "key"}});
        let held = HookedResult::new(serde_json::from_value(reply).unwrap());
        let op = |value: Option<Value>| Operation::ReplaceStructured { value, note: None };
        let hidden = serde_json::json!({"token": "[hidden]"});
        let ops = [append(0, "!"), op(Some(hidden.clone()))];

        let mut unread = held.clone();
        unread.blocks_for_hook().unwrap();
        let before = unread.clone();
        let refused = apply_to_result(&mut unread, &ops);
        assert_eq!(refused, Err(AnswerProblem::StructuredNotSent));
        assert_eq!(unread, before, "a refused list applies nothing");

        let mut read = held;
        read.request_with_data().unwrap();
        for value in [Value::Null, serde_json::json!(["key"])] {
            let before = read.clone();
            let refused = apply_to_result(&mut read, &[append(0, "x"), op(Some(value))]);
            assert_eq!(refused, Err(AnswerProblem::StructuredNotObject));
            assert_eq!(read, before);
        }
        apply_to_result(&mut read, &ops).unwrap();
        let stored = read.clone().finish().result.structured_content;
        assert_eq!(stored.as_ref(), hidden.as_object());
        apply_to_result(&mut read, &[op(None)]).unwrap();
        assert_eq!(read.finish().result.structured_content, None);
        // It isn't an operation on text.
        assert_eq!(
            apply_ops(&[text("key")], &[op(None)]),
            Err(AnswerProblem::AnswerNotAllowed)
        );
        let mut message = HookedMessage::new(vec![text("key")], |t| Some(t), None);
        assert_eq!(
            apply_to_message(&mut message, "acme-hide", &[op(None)]),
            Err(AnswerProblem::AnswerNotAllowed)
        );
    }

    #[test]
    fn a_pre_user_replace_needs_a_user_grant_or_the_reduction_owner() {
        let subject = Subject::PreUser {
            blocks: vec![text("call 555-0100")],
            mark: None,
            delivery: None,
            at_ms: None,
        };
        let replace = HookAnswer::Ops {
            ops: vec![Operation::Replace {
                block: 0,
                value: "call [phone]".into(),
                note: None,
            }],
        };
        let check = |provider: &str, owner: Option<&str>, grants: &[UserGrant], answer| {
            check_pre_user_grant(&subject, provider, owner, grants, answer)
        };
        let granted = [UserGrant::pre_user("acme-hide")];
        let on_results = [UserGrant::post_tool("acme-hide", vec!["read".into()])];
        let refused = Err(AnswerProblem::ReplaceNotGranted);
        assert_eq!(check("acme-hide", None, &granted, &replace), Ok(()));
        assert_eq!(check("acme-tags", None, &granted, &replace), refused);
        assert_eq!(check("acme-hide", None, &on_results, &replace), refused);
        assert_eq!(check("fold", Some("fold"), &[], &replace), Ok(()));
        assert_eq!(check("fold", None, &[], &replace), refused);
        let append_only = HookAnswer::Ops {
            ops: vec![append(0, "x")],
        };
        assert_eq!(check("acme-tags", None, &[], &append_only), Ok(()));
        let other = Subject::PostAssistant {
            step_id: "st".into(),
            blocks: vec![text("x")],
        };
        assert_eq!(
            check_pre_user_grant(&other, "acme-tags", None, &[], &replace),
            Ok(())
        );
    }

    #[test]
    fn a_post_tool_replace_needs_a_user_grant() {
        let subject = Subject::post_tool("st", "read", "call_1", vec![text("long output")], false);
        let replace = HookAnswer::Ops {
            ops: vec![Operation::Replace {
                block: 0,
                value: "short".into(),
                note: None,
            }],
        };
        let grants = [UserGrant::post_tool("acme-trim", vec!["read".into()])];
        assert_eq!(
            check_post_tool_grant(&subject, "acme-trim", &grants, &replace),
            Ok(())
        );
        assert_eq!(
            check_post_tool_grant(&subject, "acme-tags", &grants, &replace)
                .map_err(AnswerProblem::name),
            Err("replace_not_granted")
        );
        assert_eq!(
            check_post_tool_grant(&subject, "acme-trim", &[], &replace),
            Err(AnswerProblem::ReplaceNotGranted)
        );
        let data = HookAnswer::Ops {
            ops: vec![Operation::ReplaceStructured {
                value: None,
                note: None,
            }],
        };
        assert_eq!(
            check_post_tool_grant(&subject, "acme-trim", &grants, &data),
            Ok(())
        );
        assert_eq!(
            check_post_tool_grant(&subject, "acme-trim", &[], &data),
            Err(AnswerProblem::ReplaceNotGranted)
        );
        let append_only = HookAnswer::Ops {
            ops: vec![append(0, "x")],
        };
        assert_eq!(
            check_post_tool_grant(&subject, "acme-tags", &[], &append_only),
            Ok(())
        );
    }
}
