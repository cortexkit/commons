//! Error codes a tool provider answers with, carried as the body of an
//! `ERROR` frame (`subc_protocol::ErrorBody`).
//!
//! Codes are open strings on the wire: a consumer that meets a code it does
//! not know treats it as a terminal refusal of that one request.

use serde_json::{json, Value};
use subc_protocol::ErrorBody;

/// The request body is malformed. `detail.field` names the offending field,
/// for example `call_key`.
pub const INVALID_REQUEST: &str = "invalid_request";

/// A fork call cannot run without observable changes or asking the person.
/// Detail: `{tool, reason}`; `not_read_only` means the tool is unmarked.
pub const FORK_CALL_REFUSED: &str = "fork_call_refused";

/// Refuse a fork call without running it or raising an approval card.
pub fn fork_call_refused(tool: &str, reason: &str) -> ErrorBody {
    ErrorBody::new(FORK_CALL_REFUSED, "this tool call cannot run on a fork")
        .with_detail(json!({"tool": tool, "reason": reason}))
}

/// A call to a tool that is disabled. `detail.tool` names it. A call to a
/// tool disabled after the session froze its catalog gets this code, saying
/// it was disabled since the session started.
pub const TOOL_DISABLED: &str = "tool_disabled";

/// The provider can no longer honour the call's pinned `schema_digest`.
/// Detail: `{tool, expected, current}`. Permanent for the session; never
/// re-dispatched.
pub const TOOL_SCHEMA_CHANGED: &str = "tool_schema_changed";

/// The provider can no longer honour the call's pinned semantics version.
/// Detail: `{tool, expected, current}`. Handled exactly like
/// [`TOOL_SCHEMA_CHANGED`].
pub const TOOL_SEMANTICS_CHANGED: &str = "tool_semantics_changed";

/// The provider's current major differs from the call's pinned major (or the
/// major mapped from a shipped legacy pin). The runner never re-dispatches the call.
pub const TOOL_MAJOR_CHANGED: &str = "tool_major_changed";

/// `expected` is the call's original pin; `current` is the provider's current `tp2` pin.
pub fn tool_major_changed(tool: &str, expected: &str, current: &str) -> ErrorBody {
    ErrorBody::new(TOOL_MAJOR_CHANGED, "this tool changed incompatibly")
        .with_detail(json!({"tool": tool, "expected": expected, "current": current}))
}

/// The tool cannot run. Detail: `{tool, reason}`, where `reason` is
/// `retired` (permanent for the session) or `under_review` (this call only).
/// Never re-dispatched.
pub const TOOL_UNAVAILABLE: &str = "tool_unavailable";

/// A tool a provider restart withdrew (a lost OS permission, say) was called.
/// Refuses that call only; never re-dispatched.
pub const CAPABILITY_NOT_ADMITTED: &str = "capability_not_admitted";

/// A call to a tool the provider does not serve at all.
pub const UNKNOWN_TOOL: &str = "unknown_tool";

/// The provider does not declare the command. Detail: `{command}`.
pub const UNKNOWN_USER_COMMAND: &str = "unknown_user_command";

/// Only session routes with neither a run ID nor a flow ID may invoke commands.
pub const USER_COMMAND_NOT_ADMITTED: &str = "user_command_not_admitted";

/// An `unknown_user_command` refusal naming the requested command.
pub fn unknown_user_command(command: &str) -> ErrorBody {
    ErrorBody::new(
        UNKNOWN_USER_COMMAND,
        format!("no user command named {command}"),
    )
    .with_detail(json!({"command": command}))
}

/// A call to a tool in a call mode the tool does not serve: `serves_call_mode`
/// returned false for the route's bind mode, including an `Unknown` mode.
/// Detail: `{tool, mode}`, with the mode's wire spelling. Terminal; never
/// re-dispatched.
pub const CALL_MODE_UNSUPPORTED: &str = "call_mode_unsupported";

/// A `tool.withdraw` caller may not withdraw the call it addressed: the call
/// is under a different scope than the route's stamp. A route error, never a
/// withdraw answer; terminal for the caller.
pub const WITHDRAW_NOT_PERMITTED: &str = "withdraw_not_permitted";

/// Withdrawal is accepted but the provider cannot yet confirm the call stopped.
/// Callers learn this retryable code before providers emit it.
pub const WITHDRAW_PENDING: &str = "withdraw_pending";

/// A retryable withdrawal refusal. A known finished or absent call must use its
/// existing definitive answer instead. The hint is a delay, not a deadline.
pub fn withdraw_pending(retry_after_ms: Option<u64>) -> ErrorBody {
    let error = ErrorBody::new(WITHDRAW_PENDING, "withdrawal is not yet confirmed");
    match retry_after_ms {
        Some(ms) => error.with_detail(json!({"retry_after_ms": ms})),
        None => error,
    }
}

/// Clamp a pending withdrawal's delay hint (or the caller's own backoff).
pub fn withdraw_retry_delay_ms(error: &ErrorBody, backoff_ms: u64) -> u64 {
    error
        .detail
        .as_ref()
        .and_then(|detail| detail.get("retry_after_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(backoff_ms)
        .clamp(1_000, 60_000)
}

/// The scope's owner withdrew without `arguments.carrier`, and it holds no
/// call of its own under that key. A route error; terminal.
pub const WITHDRAW_CARRIER_REQUIRED: &str = "withdraw_carrier_required";

/// A caller other than the scope's owner named a carrier other than itself.
/// A route error; terminal.
pub const WITHDRAW_CARRIER_MISMATCH: &str = "withdraw_carrier_mismatch";

/// `arguments.scope` differs from the route's stamped scope. A route error;
/// terminal.
pub const WITHDRAW_SCOPE_MISMATCH: &str = "withdraw_scope_mismatch";

/// A tool call, or a role request other than the read-only `role.describe`,
/// `tool.catalog` and `tool.views`, arrived on a route whose bind didn't
/// declare `tool-provider/v1` in its role versions (§1.1). A bind that
/// declared another version of the role, such as `v2`, gets this refusal too.
/// Detail: `{role, declared}`, where `declared` is the version the bind
/// declared for this role, or null when it declared none. Terminal for the
/// request; the caller opens a route that declares the role. A provider uses
/// it only once every consumer that sends it this role's requests declares
/// the role.
pub const TOOL_ROLE_NOT_DECLARED: &str = "tool_role_not_declared";

/// A `tool_role_not_declared` refusal. `declared` is the bind's declared
/// version for this role, if any.
pub fn tool_role_not_declared(declared: Option<&str>) -> ErrorBody {
    ErrorBody::new(
        TOOL_ROLE_NOT_DECLARED,
        "this route did not declare tool-provider/v1; open a route that declares it",
    )
    .with_detail(json!({ "role": crate::ROLE, "declared": declared }))
}

/// subc's route refusal while the target module reloads. Transient.
pub const MODULE_RELOADING: &str = subc_protocol::error_codes::MODULE_RELOADING;

/// subc's route refusal while the scope's owner has not yet synced the scope
/// after a daemon restart. Transient.
pub const SCOPE_NOT_SYNCED: &str = "scope_not_synced";

/// Whether a route error on a role request is transient, so the caller
/// retries the same request: `withdraw_pending`, `scope_not_synced`, or any code subc itself
/// retries (`module_reloading`, `module_warming`, `target_unavailable`,
/// `module_timeout`). Every other code is terminal for that request.
///
/// It's for `tool.withdraw` and for opening a route, where a repeat does no harm. It proves nothing
/// about a `tool.call` that was already sent: a provider can write the same code after it
/// started. Only an error that the service itself wrote (`daemon_origin` of the client
/// library) with `module_reloading`, `unknown_channel` or `stale_route_epoch`, or a trusted
/// `route_busy`, proves that the call never reached the provider.
pub fn is_transient(code: &str) -> bool {
    code == WITHDRAW_PENDING
        || code == SCOPE_NOT_SYNCED
        || subc_protocol::error_codes::is_retryable_route_open(code)
}

/// An `unknown_tool` refusal for `tool`.
pub fn unknown_tool(tool: &str) -> ErrorBody {
    ErrorBody::new(UNKNOWN_TOOL, format!("no tool named {tool}"))
        .with_detail(json!({ "tool": tool }))
}

/// An `invalid_request` error naming `field`.
pub fn invalid_request(field: &str, message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(INVALID_REQUEST, message).with_detail(json!({ "field": field }))
}

/// The field an `invalid_request` error names, or `None` for any other error.
pub fn invalid_request_field(error: &ErrorBody) -> Option<&str> {
    if error.code != INVALID_REQUEST {
        return None;
    }
    detail_str(error, "field")
}

/// A `tool_disabled` refusal for `tool`.
pub fn tool_disabled(tool: &str) -> ErrorBody {
    ErrorBody::new(
        TOOL_DISABLED,
        format!("{tool} is disabled since this session started"),
    )
    .with_detail(json!({ "tool": tool }))
}

/// The tool a `tool_disabled` refusal names, or `None` for any other error.
pub fn disabled_tool(error: &ErrorBody) -> Option<&str> {
    if error.code != TOOL_DISABLED {
        return None;
    }
    detail_str(error, "tool")
}

fn detail_str<'a>(error: &'a ErrorBody, key: &str) -> Option<&'a str> {
    error
        .detail
        .as_ref()
        .and_then(|d| d.get(key))
        .and_then(Value::as_str)
}
