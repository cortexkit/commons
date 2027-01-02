//! The `llm-runner/v1` test vectors, compiled in.
//!
//! The files live in this crate's `test-vectors/` and ship in
//! its package. With the `test-vectors` feature this module is public, so a
//! runner or consumer that depends on this crate by version checks exactly
//! the bytes this crate's own tests check, without a checkout of this
//! repository. [`SHA256SUMS`] pins every file's bytes; [`README`] describes
//! each file's cases and the tests that read them.

/// Sealed-history references, moves, closed rows and refusals.
pub mod sealed_history {
    pub const DIR: &str = "sealed-history-v1";

    macro_rules! files {
        ($($name:literal),+ $(,)?) => {
            &[$(($name, include_str!(concat!("../test-vectors/sealed-history-v1/", $name)))),+]
        };
    }

    /// Every sample and its README, in checksum-manifest order.
    pub const FILES: &[(&str, &str)] = files![
        "README.md",
        "bad-border-back.json",
        "bad-border-mid.json",
        "bad-earlier-position.json",
        "bad-gap.json",
        "bad-incarnation.json",
        "bad-removed.json",
        "bad-tag-back.json",
        "describe-member-formats.json",
        "describe-member.json",
        "export-answer.json",
        "export-empty-package.jsonl",
        "export-package-compaction.jsonl",
        "export-package.jsonl",
        "export-request.json",
        "freeze-does-not-fit.json",
        "freeze-draining.json",
        "freeze-fits.json",
        "freeze-formats.json",
        "freeze-no-seal.json",
        "freeze-request.json",
        "freeze-sealing.json",
        "freeze-too-large.json",
        "head-seal-blocked.json",
        "head-sealed-formats.json",
        "history-closed.json",
        "history-display-request.json",
        "history-request.json",
        "import-answer-no-list.json",
        "import-answer.json",
        "import-request.json",
        "leave-answer.json",
        "leave-request.json",
        "parts-grown.json",
        "parts.json",
        "read-at-border.json",
        "read-closed-file.json",
        "read-closed.json",
        "read-live.json",
        "read-request.json",
        "refusals.json",
        "release-part-answer.json",
        "release-part-replay.json",
        "release-part-request.json",
        "tag-read-closed.json",
    ];

    pub const SHA256SUMS: &str = include_str!("../test-vectors/sealed-history-v1/SHA256SUMS");
}

/// A move package whose entries carry facts, and the facts a decoder refuses.
pub mod harness_move_facts {
    pub const DIR: &str = "harness-move-facts-v1";

    /// Every sample and its README, in checksum-manifest order.
    pub const FILES: &[(&str, &str)] = &[
        (
            "README.md",
            include_str!("../test-vectors/harness-move-facts-v1/README.md"),
        ),
        (
            "package.jsonl",
            include_str!("../test-vectors/harness-move-facts-v1/package.jsonl"),
        ),
        (
            "refusals.json",
            include_str!("../test-vectors/harness-move-facts-v1/refusals.json"),
        ),
    ];

    pub const SHA256SUMS: &str = include_str!("../test-vectors/harness-move-facts-v1/SHA256SUMS");
}

/// Exact send-state notice bodies, subjects, headers and message ids.
pub mod send_state {
    pub const DIR: &str = "send-state-v1";

    /// Every sample and its README, in checksum-manifest order.
    pub const FILES: &[(&str, &str)] = &[
        (
            "01-sender-a-pending.json",
            include_str!("../test-vectors/send-state-v1/01-sender-a-pending.json"),
        ),
        (
            "02-sender-a-active.json",
            include_str!("../test-vectors/send-state-v1/02-sender-a-active.json"),
        ),
        (
            "03-sender-a-superseded.json",
            include_str!("../test-vectors/send-state-v1/03-sender-a-superseded.json"),
        ),
        (
            "04-sender-a-expired.json",
            include_str!("../test-vectors/send-state-v1/04-sender-a-expired.json"),
        ),
        (
            "05-sender-b-pending.json",
            include_str!("../test-vectors/send-state-v1/05-sender-b-pending.json"),
        ),
        (
            "06-sender-b-active.json",
            include_str!("../test-vectors/send-state-v1/06-sender-b-active.json"),
        ),
        (
            "07-sender-b-paused.json",
            include_str!("../test-vectors/send-state-v1/07-sender-b-paused.json"),
        ),
        (
            "08-sender-b-finished.json",
            include_str!("../test-vectors/send-state-v1/08-sender-b-finished.json"),
        ),
        (
            "09-sender-b-same-key-as-a.json",
            include_str!("../test-vectors/send-state-v1/09-sender-b-same-key-as-a.json"),
        ),
        (
            "README.md",
            include_str!("../test-vectors/send-state-v1/README.md"),
        ),
    ];

    /// SHA-256 pins for every member of [`FILES`].
    pub const SHA256SUMS: &str = include_str!("../test-vectors/send-state-v1/SHA256SUMS");
}

/// Folder and file names of saved tool outputs, the note that names a file, and
/// the text a file holds.
pub mod saved_output {
    pub const DIR: &str = "saved-output-v1";

    /// Every sample and its README, in checksum-manifest order.
    pub const FILES: &[(&str, &str)] = &[
        (
            "README.md",
            include_str!("../test-vectors/saved-output-v1/README.md"),
        ),
        (
            "names.json",
            include_str!("../test-vectors/saved-output-v1/names.json"),
        ),
        (
            "notes.json",
            include_str!("../test-vectors/saved-output-v1/notes.json"),
        ),
        (
            "texts.json",
            include_str!("../test-vectors/saved-output-v1/texts.json"),
        ),
    ];

    /// SHA-256 pins for every member of [`FILES`].
    pub const SHA256SUMS: &str = include_str!("../test-vectors/saved-output-v1/SHA256SUMS");
}

/// The vectors' directory name, inside `test-vectors/`.
pub const DIR: &str = "llm-runner-v1";

/// Restart discovery, degraded head, terminal reason and recovery samples.
pub const RESTART_SURVIVAL_JSON: &str =
    include_str!("../test-vectors/llm-runner-v1/restart-survival.json");

/// Person-steer triggers, gated sender declarations and durable yielded identity.
pub const CALL_YIELD_JSON: &str = include_str!("../test-vectors/llm-runner-v1/call-yield.json");
/// Urgent-owner plan and send admission, including precise refusal fields.
pub const NOTICE_YIELD_JSON: &str = include_str!("../test-vectors/llm-runner-v1/notice-yield.json");
/// Session-wide stop addressing and durable replay reply shape.
pub const STOP_ALL_JSON: &str = include_str!("../test-vectors/llm-runner-v1/stop-all.json");
/// Atomic queued-send promotion requests and all four decisions.
pub const SEND_PROMOTE_JSON: &str = include_str!("../test-vectors/llm-runner-v1/send-promote.json");
pub const SELECTED_TURN_JSON: &str =
    include_str!("../test-vectors/llm-runner-v1/selected-turn.json");
/// Billing-owner comparisons and run errors for parent-billed sessions.
pub const BILLING_OWNER_JSON: &str =
    include_str!("../test-vectors/llm-runner-v1/billing-owner.json");

/// Every vector file as `(file name, contents)`, in the order
/// [`SHA256SUMS`] lists them.
pub const FILES: &[(&str, &str)] = &[
    (
        "session-outline.json",
        include_str!("../test-vectors/llm-runner-v1/session-outline.json"),
    ),
    (
        "pool-reset.json",
        include_str!("../test-vectors/llm-runner-v1/pool-reset.json"),
    ),
    (
        "wait-for-account.json",
        include_str!("../test-vectors/llm-runner-v1/wait-for-account.json"),
    ),
    (
        "catalog-withdrawn.json",
        include_str!("../test-vectors/llm-runner-v1/catalog-withdrawn.json"),
    ),
    (
        "tool-result-model-payload.json",
        include_str!("../test-vectors/llm-runner-v1/tool-result-model-payload.json"),
    ),
    (
        "session-held-elsewhere.json",
        include_str!("../test-vectors/llm-runner-v1/session-held-elsewhere.json"),
    ),
    (
        "session-hold.json",
        include_str!("../test-vectors/llm-runner-v1/session-hold.json"),
    ),
    (
        "fork-tools.json",
        include_str!("../test-vectors/llm-runner-v1/fork-tools.json"),
    ),
    (
        "tool-routes.json",
        include_str!("../test-vectors/llm-runner-v1/tool-routes.json"),
    ),
    (
        "display-host-codes.json",
        include_str!("../test-vectors/llm-runner-v1/display-host-codes.json"),
    ),
    (
        "display-host-parts.json",
        include_str!("../test-vectors/llm-runner-v1/display-host-parts.json"),
    ),
    (
        "display-synthetic-host-codes.json",
        include_str!("../test-vectors/llm-runner-v1/display-synthetic-host-codes.json"),
    ),
    (
        "host-start.json",
        include_str!("../test-vectors/llm-runner-v1/host-start.json"),
    ),
    (
        "message-marks-retry.json",
        include_str!("../test-vectors/llm-runner-v1/message-marks-retry.json"),
    ),
    (
        "message-marks-named.json",
        include_str!("../test-vectors/llm-runner-v1/message-marks-named.json"),
    ),
    (
        "cache-policy.json",
        include_str!("../test-vectors/llm-runner-v1/cache-policy.json"),
    ),
    ("restart-survival.json", RESTART_SURVIVAL_JSON),
    ("stop-all.json", STOP_ALL_JSON),
    ("send-promote.json", SEND_PROMOTE_JSON),
    ("selected-turn.json", SELECTED_TURN_JSON),
    (
        "call-input-receipt.json",
        include_str!("../test-vectors/llm-runner-v1/call-input-receipt.json"),
    ),
    (
        "call-input-receipt-describe.json",
        include_str!("../test-vectors/llm-runner-v1/call-input-receipt-describe.json"),
    ),
    ("call-yield.json", CALL_YIELD_JSON),
    ("notice-yield.json", NOTICE_YIELD_JSON),
    (
        "fork-answer.json",
        include_str!("../test-vectors/llm-runner-v1/fork-answer.json"),
    ),
    (
        "result-rides.json",
        include_str!("../test-vectors/llm-runner-v1/result-rides.json"),
    ),
    (
        "sender-succession.json",
        include_str!("../test-vectors/llm-runner-v1/sender-succession.json"),
    ),
    (
        "read-display-facts.json",
        include_str!("../test-vectors/llm-runner-v1/read-display-facts.json"),
    ),
    (
        "joined-sends.json",
        include_str!("../test-vectors/llm-runner-v1/joined-sends.json"),
    ),
    (
        "changed-by.json",
        include_str!("../test-vectors/llm-runner-v1/changed-by.json"),
    ),
    (
        "hooks-at-acceptance.json",
        include_str!("../test-vectors/llm-runner-v1/hooks-at-acceptance.json"),
    ),
    (
        "app-readers/admission.json",
        include_str!("../test-vectors/llm-runner-v1/app-readers/admission.json"),
    ),
    (
        "app-readers/README.md",
        include_str!("../test-vectors/llm-runner-v1/app-readers/README.md"),
    ),
    (
        "display-tool-times.json",
        include_str!("../test-vectors/llm-runner-v1/display-tool-times.json"),
    ),
    (
        "tool-upfront/valid.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/valid.json"),
    ),
    (
        "tool-upfront/undeclared.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/undeclared.json"),
    ),
    (
        "tool-upfront/empty.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/empty.json"),
    ),
    (
        "tool-upfront/duplicate.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/duplicate.json"),
    ),
    (
        "tool-upfront/non-string.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/non-string.json"),
    ),
    (
        "tool-upfront/non-array.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/non-array.json"),
    ),
    (
        "tool-upfront/stale.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/stale.json"),
    ),
    (
        "tool-upfront/without-upfront.json",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/without-upfront.json"),
    ),
    (
        "tool-upfront/README.md",
        include_str!("../test-vectors/llm-runner-v1/tool-upfront/README.md"),
    ),
    (
        "pi-1.3.0-1.4.0.jsonl",
        include_str!("../test-vectors/llm-runner-v1/pi-1.3.0-1.4.0.jsonl"),
    ),
    (
        "pi-session.json",
        include_str!("../test-vectors/llm-runner-v1/pi-session.json"),
    ),
    (
        "display-pi.json",
        include_str!("../test-vectors/llm-runner-v1/display-pi.json"),
    ),
    (
        "README-pi.md",
        include_str!("../test-vectors/llm-runner-v1/README-pi.md"),
    ),
    (
        "display-gemini-steps.json",
        include_str!("../test-vectors/llm-runner-v1/display-gemini-steps.json"),
    ),
    (
        "README-gemini-steps.md",
        include_str!("../test-vectors/llm-runner-v1/README-gemini-steps.md"),
    ),
    (
        "refresh-relaunch-required.json",
        include_str!("../test-vectors/llm-runner-v1/refresh-relaunch-required.json"),
    ),
    (
        "rich-ui-stamp.json",
        include_str!("../test-vectors/llm-runner-v1/rich-ui-stamp.json"),
    ),
    (
        "finish-reason.json",
        include_str!("../test-vectors/llm-runner-v1/finish-reason.json"),
    ),
    (
        "head-last-run-error.json",
        include_str!("../test-vectors/llm-runner-v1/head-last-run-error.json"),
    ),
    (
        "kept-parts.json",
        include_str!("../test-vectors/llm-runner-v1/kept-parts.json"),
    ),
    (
        "head-backup.json",
        include_str!("../test-vectors/llm-runner-v1/head-backup.json"),
    ),
    (
        "head-fallback.json",
        include_str!("../test-vectors/llm-runner-v1/head-fallback.json"),
    ),
    (
        "head-last-run-spend-limit.json",
        include_str!("../test-vectors/llm-runner-v1/head-last-run-spend-limit.json"),
    ),
    (
        "archive-prunes-reasoning.json",
        include_str!("../test-vectors/llm-runner-v1/archive-prunes-reasoning.json"),
    ),
    (
        "reasoning-pruned.json",
        include_str!("../test-vectors/llm-runner-v1/reasoning-pruned.json"),
    ),
    (
        "reasoning-pruned-profiles.json",
        include_str!("../test-vectors/llm-runner-v1/reasoning-pruned-profiles.json"),
    ),
    (
        "call-identity.json",
        include_str!("../test-vectors/llm-runner-v1/call-identity.json"),
    ),
    (
        "call-outcomes.json",
        include_str!("../test-vectors/llm-runner-v1/call-outcomes.json"),
    ),
    (
        "retention-floor.json",
        include_str!("../test-vectors/llm-runner-v1/retention-floor.json"),
    ),
    (
        "log-read-watermark.json",
        include_str!("../test-vectors/llm-runner-v1/log-read-watermark.json"),
    ),
    (
        "session-retention.json",
        include_str!("../test-vectors/llm-runner-v1/session-retention.json"),
    ),
    (
        "step-events.json",
        include_str!("../test-vectors/llm-runner-v1/step-events.json"),
    ),
    (
        "system-text-default.json",
        include_str!("../test-vectors/llm-runner-v1/system-text-default.json"),
    ),
    (
        "tag-read.json",
        include_str!("../test-vectors/llm-runner-v1/tag-read.json"),
    ),
    (
        "head-incarnation.json",
        include_str!("../test-vectors/llm-runner-v1/head-incarnation.json"),
    ),
    (
        "plan-compaction-preset.json",
        include_str!("../test-vectors/llm-runner-v1/plan-compaction-preset.json"),
    ),
    (
        "head-sender.json",
        include_str!("../test-vectors/llm-runner-v1/head-sender.json"),
    ),
    (
        "head-session-usage-bounds.json",
        include_str!("../test-vectors/llm-runner-v1/head-session-usage-bounds.json"),
    ),
    (
        "head-session-usage.json",
        include_str!("../test-vectors/llm-runner-v1/head-session-usage.json"),
    ),
    (
        "output-refs.json",
        include_str!("../test-vectors/llm-runner-v1/output-refs.json"),
    ),
    (
        "attachments.json",
        include_str!("../test-vectors/llm-runner-v1/attachments.json"),
    ),
    (
        "read-descriptors.json",
        include_str!("../test-vectors/llm-runner-v1/read-descriptors.json"),
    ),
    (
        "user-commands.json",
        include_str!("../test-vectors/llm-runner-v1/user-commands.json"),
    ),
    (
        "admit-optional-text-refused.json",
        include_str!("../test-vectors/llm-runner-v1/admit-optional-text-refused.json"),
    ),
    (
        "admit-optional-text-timeout.json",
        include_str!("../test-vectors/llm-runner-v1/admit-optional-text-timeout.json"),
    ),
    (
        "admit-optional-text-unknown-provider.json",
        include_str!("../test-vectors/llm-runner-v1/admit-optional-text-unknown-provider.json"),
    ),
    (
        "adopt-describe.json",
        include_str!("../test-vectors/llm-runner-v1/adopt-describe.json"),
    ),
    (
        "adopt.json",
        include_str!("../test-vectors/llm-runner-v1/adopt.json"),
    ),
    (
        "baseline.json",
        include_str!("../test-vectors/llm-runner-v1/baseline.json"),
    ),
    (
        "context-ceiling.json",
        include_str!("../test-vectors/llm-runner-v1/context-ceiling.json"),
    ),
    (
        "delivery-order-describe.json",
        include_str!("../test-vectors/llm-runner-v1/delivery-order-describe.json"),
    ),
    (
        "delivery-order-modes-describe.json",
        include_str!("../test-vectors/llm-runner-v1/delivery-order-modes-describe.json"),
    ),
    (
        "delivery-order.json",
        include_str!("../test-vectors/llm-runner-v1/delivery-order.json"),
    ),
    (
        "directives/200-byte-note.json",
        include_str!("../test-vectors/llm-runner-v1/directives/200-byte-note.json"),
    ),
    (
        "directives/bad-duration.json",
        include_str!("../test-vectors/llm-runner-v1/directives/bad-duration.json"),
    ),
    (
        "directives/bad-note.json",
        include_str!("../test-vectors/llm-runner-v1/directives/bad-note.json"),
    ),
    (
        "directives/empty-note.json",
        include_str!("../test-vectors/llm-runner-v1/directives/empty-note.json"),
    ),
    (
        "directives/empty.json",
        include_str!("../test-vectors/llm-runner-v1/directives/empty.json"),
    ),
    (
        "directives/fenced.json",
        include_str!("../test-vectors/llm-runner-v1/directives/fenced.json"),
    ),
    (
        "directives/in.json",
        include_str!("../test-vectors/llm-runner-v1/directives/in.json"),
    ),
    (
        "directives/malformed.json",
        include_str!("../test-vectors/llm-runner-v1/directives/malformed.json"),
    ),
    (
        "directives/max-hours.json",
        include_str!("../test-vectors/llm-runner-v1/directives/max-hours.json"),
    ),
    (
        "directives/mid-text.json",
        include_str!("../test-vectors/llm-runner-v1/directives/mid-text.json"),
    ),
    (
        "directives/note.json",
        include_str!("../test-vectors/llm-runner-v1/directives/note.json"),
    ),
    (
        "directives/off.json",
        include_str!("../test-vectors/llm-runner-v1/directives/off.json"),
    ),
    (
        "directives/parts.json",
        include_str!("../test-vectors/llm-runner-v1/directives/parts.json"),
    ),
    (
        "directives/too-long.json",
        include_str!("../test-vectors/llm-runner-v1/directives/too-long.json"),
    ),
    (
        "directives/unclosed-fence.json",
        include_str!("../test-vectors/llm-runner-v1/directives/unclosed-fence.json"),
    ),
    (
        "directives/whitespace.json",
        include_str!("../test-vectors/llm-runner-v1/directives/whitespace.json"),
    ),
    (
        "directives/wire.json",
        include_str!("../test-vectors/llm-runner-v1/directives/wire.json"),
    ),
    (
        "errors.json",
        include_str!("../test-vectors/llm-runner-v1/errors.json"),
    ),
    (
        "head.json",
        include_str!("../test-vectors/llm-runner-v1/head.json"),
    ),
    (
        "history.json",
        include_str!("../test-vectors/llm-runner-v1/history.json"),
    ),
    (
        "host-interrupted.json",
        include_str!("../test-vectors/llm-runner-v1/host-interrupted.json"),
    ),
    (
        "input-token-cap-describe.json",
        include_str!("../test-vectors/llm-runner-v1/input-token-cap-describe.json"),
    ),
    (
        "input-token-cap-results.json",
        include_str!("../test-vectors/llm-runner-v1/input-token-cap-results.json"),
    ),
    (
        "input-token-cap.json",
        include_str!("../test-vectors/llm-runner-v1/input-token-cap.json"),
    ),
    (
        "interrupt-reasons.json",
        include_str!("../test-vectors/llm-runner-v1/interrupt-reasons.json"),
    ),
    (
        "plans.json",
        include_str!("../test-vectors/llm-runner-v1/plans.json"),
    ),
    (
        "read-pages.json",
        include_str!("../test-vectors/llm-runner-v1/read-pages.json"),
    ),
    (
        "read-renumbering-switch.json",
        include_str!("../test-vectors/llm-runner-v1/read-renumbering-switch.json"),
    ),
    (
        "read-requests.json",
        include_str!("../test-vectors/llm-runner-v1/read-requests.json"),
    ),
    (
        "refuse-later-plan-after-planless-first-episode.json",
        include_str!(
            "../test-vectors/llm-runner-v1/refuse-later-plan-after-planless-first-episode.json"
        ),
    ),
    (
        "refuse-later-send-with-different-plan.json",
        include_str!("../test-vectors/llm-runner-v1/refuse-later-send-with-different-plan.json"),
    ),
    (
        "refuse-tool-name-collision.json",
        include_str!("../test-vectors/llm-runner-v1/refuse-tool-name-collision.json"),
    ),
    (
        "reply-envelope.json",
        include_str!("../test-vectors/llm-runner-v1/reply-envelope.json"),
    ),
    (
        "reply-too-large.json",
        include_str!("../test-vectors/llm-runner-v1/reply-too-large.json"),
    ),
    (
        "role-describe-serves.json",
        include_str!("../test-vectors/llm-runner-v1/role-describe-serves.json"),
    ),
    (
        "role-describe.json",
        include_str!("../test-vectors/llm-runner-v1/role-describe.json"),
    ),
    (
        "run-cancel-describe.json",
        include_str!("../test-vectors/llm-runner-v1/run-cancel-describe.json"),
    ),
    (
        "run-cancel.json",
        include_str!("../test-vectors/llm-runner-v1/run-cancel.json"),
    ),
    (
        "run-parameters-describe.json",
        include_str!("../test-vectors/llm-runner-v1/run-parameters-describe.json"),
    ),
    (
        "run-parameters.json",
        include_str!("../test-vectors/llm-runner-v1/run-parameters.json"),
    ),
    (
        "run-result.json",
        include_str!("../test-vectors/llm-runner-v1/run-result.json"),
    ),
    (
        "run-tool-calls-describe.json",
        include_str!("../test-vectors/llm-runner-v1/run-tool-calls-describe.json"),
    ),
    (
        "run-tool-calls.json",
        include_str!("../test-vectors/llm-runner-v1/run-tool-calls.json"),
    ),
    (
        "run_status.usage_disjoint_input.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_disjoint_input.json"),
    ),
    (
        "run_status.usage_model_switch.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_model_switch.json"),
    ),
    (
        "run_status.usage_plain.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_plain.json"),
    ),
    (
        "run_status.usage_reasoning.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_reasoning.json"),
    ),
    (
        "run_status.usage_stopped.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_stopped.json"),
    ),
    (
        "run_status.usage_unreported_step.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.usage_unreported_step.json"),
    ),
    (
        "send-notice-keep.json",
        include_str!("../test-vectors/llm-runner-v1/send-notice-keep.json"),
    ),
    (
        "send-status-describe.json",
        include_str!("../test-vectors/llm-runner-v1/send-status-describe.json"),
    ),
    (
        "send-status.json",
        include_str!("../test-vectors/llm-runner-v1/send-status.json"),
    ),
    (
        "send.json",
        include_str!("../test-vectors/llm-runner-v1/send.json"),
    ),
    (
        "serializer-anthropic-messages.json",
        include_str!("../test-vectors/llm-runner-v1/serializer-anthropic-messages.json"),
    ),
    (
        "session-change.json",
        include_str!("../test-vectors/llm-runner-v1/session-change.json"),
    ),
    (
        "session-ref-v1.json",
        include_str!("../test-vectors/llm-runner-v1/session-ref-v1.json"),
    ),
    (
        "session-ref.json",
        include_str!("../test-vectors/llm-runner-v1/session-ref.json"),
    ),
    (
        "structured-output-describe.json",
        include_str!("../test-vectors/llm-runner-v1/structured-output-describe.json"),
    ),
    (
        "structured-output-results.json",
        include_str!("../test-vectors/llm-runner-v1/structured-output-results.json"),
    ),
    (
        "structured-output.json",
        include_str!("../test-vectors/llm-runner-v1/structured-output.json"),
    ),
    (
        "subscribe.json",
        include_str!("../test-vectors/llm-runner-v1/subscribe.json"),
    ),
    (
        "display-anthropic-messages.json",
        include_str!("../test-vectors/llm-runner-v1/display-anthropic-messages.json"),
    ),
    (
        "display-opencode-aisdk.json",
        include_str!("../test-vectors/llm-runner-v1/display-opencode-aisdk.json"),
    ),
    (
        "display-requests.json",
        include_str!("../test-vectors/llm-runner-v1/display-requests.json"),
    ),
    (
        "live-events.json",
        include_str!("../test-vectors/llm-runner-v1/live-events.json"),
    ),
    (
        "run_status.held.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.held.json"),
    ),
    (
        "run_status.held_after_late.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.held_after_late.json"),
    ),
    (
        "run_status.held_absent.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.held_absent.json"),
    ),
    (
        "turn-system-rendering.json",
        include_str!("../test-vectors/llm-runner-v1/turn-system-rendering.json"),
    ),
    (
        "mid-run-model.json",
        include_str!("../test-vectors/llm-runner-v1/mid-run-model.json"),
    ),
    (
        "turn-end-stamp.json",
        include_str!("../test-vectors/llm-runner-v1/turn-end-stamp.json"),
    ),
    (
        "turn-end-word.json",
        include_str!("../test-vectors/llm-runner-v1/turn-end-word.json"),
    ),
    (
        "README.md",
        include_str!("../test-vectors/llm-runner-v1/README.md"),
    ),
    (
        "opencode-v2-rows-2.0.26.json",
        include_str!("../test-vectors/llm-runner-v1/opencode-v2-rows-2.0.26.json"),
    ),
    (
        "opencode-v2-rows-2.2.3.json",
        include_str!("../test-vectors/llm-runner-v1/opencode-v2-rows-2.2.3.json"),
    ),
    (
        "opencode-v2-session.json",
        include_str!("../test-vectors/llm-runner-v1/opencode-v2-session.json"),
    ),
    (
        "display-opencode-v2.json",
        include_str!("../test-vectors/llm-runner-v1/display-opencode-v2.json"),
    ),
    (
        "extract-opencode-v2.py",
        include_str!("../test-vectors/llm-runner-v1/extract-opencode-v2.py"),
    ),
    (
        "README-opencode-v2.md",
        include_str!("../test-vectors/llm-runner-v1/README-opencode-v2.md"),
    ),
    (
        "opencode-v2-reinjection-rows-2.0.26.json",
        include_str!("../test-vectors/llm-runner-v1/opencode-v2-reinjection-rows-2.0.26.json"),
    ),
    (
        "opencode-v2-reinjection-rows-2.2.3.json",
        include_str!("../test-vectors/llm-runner-v1/opencode-v2-reinjection-rows-2.2.3.json"),
    ),
    (
        "served-bytes.json",
        include_str!("../test-vectors/llm-runner-v1/served-bytes.json"),
    ),
    (
        "display-unprojected.json",
        include_str!("../test-vectors/llm-runner-v1/display-unprojected.json"),
    ),
    (
        "run_status.account_limit.json",
        include_str!("../test-vectors/llm-runner-v1/run_status.account_limit.json"),
    ),
    (
        "spending-placement-changed.json",
        include_str!("../test-vectors/llm-runner-v1/spending-placement-changed.json"),
    ),
    (
        "run-awaits.json",
        include_str!("../test-vectors/llm-runner-v1/run-awaits.json"),
    ),
    (
        "run-status-step.json",
        include_str!("../test-vectors/llm-runner-v1/run-status-step.json"),
    ),
    (
        "spend-limit-pause.json",
        include_str!("../test-vectors/llm-runner-v1/spend-limit-pause.json"),
    ),
    (
        "on-spend-limit.json",
        include_str!("../test-vectors/llm-runner-v1/on-spend-limit.json"),
    ),
    (
        "other-key-at-limit.json",
        include_str!("../test-vectors/llm-runner-v1/other-key-at-limit.json"),
    ),
    (
        "follows-folder.json",
        include_str!("../test-vectors/llm-runner-v1/follows-folder.json"),
    ),
    ("billing-owner.json", BILLING_OWNER_JSON),
    (
        "spend-check-wait.json",
        include_str!("../test-vectors/llm-runner-v1/spend-check-wait.json"),
    ),
    (
        "spending-unsettled.json",
        include_str!("../test-vectors/llm-runner-v1/spending-unsettled.json"),
    ),
    (
        "persistent-reasoning.json",
        include_str!("../test-vectors/llm-runner-v1/persistent-reasoning.json"),
    ),
    (
        "steer-frame-claude-code-v1/README.md",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/README.md"),
    ),
    (
        "steer-frame-claude-code-v1/head.txt",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/head.txt"),
    ),
    (
        "steer-frame-claude-code-v1/steer-1/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-1/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-1/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-1/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-2/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-2/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-2/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-2/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-3/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-3/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-3/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-3/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-4/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-4/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-4/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-4/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-5/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-5/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-5/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-5/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-6/read-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-6/read-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/steer-6/stored-message.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/steer-6/stored-message.json"
        ),
    ),
    (
        "steer-frame-claude-code-v1/tail.txt",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v1/tail.txt"),
    ),
    (
        "steer-frame-claude-code-v2/README.md",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/README.md"),
    ),
    (
        "steer-frame-claude-code-v2/two-frames-read.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/two-frames-read.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/two-frames-display.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/two-frames-display.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/one-frame-read.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/one-frame-read.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/one-frame-display.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/one-frame-display.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/bad-tail-candidates.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/bad-tail-candidates.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/bad-tail-read.json",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/bad-tail-read.json"),
    ),
    (
        "steer-frame-claude-code-v2/bad-tail-display.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/bad-tail-display.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/refused-read.json",
        include_str!("../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/refused-read.json"),
    ),
    (
        "steer-frame-claude-code-v2/compaction-entry.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/compaction-entry.json"
        ),
    ),
    (
        "steer-frame-claude-code-v2/compaction-gates.json",
        include_str!(
            "../test-vectors/llm-runner-v1/steer-frame-claude-code-v2/compaction-gates.json"
        ),
    ),
    (
        "reply-method.json",
        include_str!("../test-vectors/llm-runner-v1/reply-method.json"),
    ),
    (
        "send-receipts.json",
        include_str!("../test-vectors/llm-runner-v1/send-receipts.json"),
    ),
    (
        "gemini-steps-tool-media/README.md",
        include_str!("../test-vectors/llm-runner-v1/gemini-steps-tool-media/README.md"),
    ),
    (
        "gemini-steps-tool-media/two-pictures-inline.json",
        include_str!(
            "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-inline.json"
        ),
    ),
    (
        "gemini-steps-tool-media/two-pictures-media-refs.json",
        include_str!(
            "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-media-refs.json"
        ),
    ),
    (
        "gemini-steps-tool-media/two-pictures-display.json",
        include_str!(
            "../test-vectors/llm-runner-v1/gemini-steps-tool-media/two-pictures-display.json"
        ),
    ),
    (
        "gemini-steps-tool-media/error-with-picture.json",
        include_str!(
            "../test-vectors/llm-runner-v1/gemini-steps-tool-media/error-with-picture.json"
        ),
    ),
    (
        "gemini-steps-tool-media/without-parts.json",
        include_str!("../test-vectors/llm-runner-v1/gemini-steps-tool-media/without-parts.json"),
    ),
];

/// `sha256sum` output over [`FILES`]: one `<hex>  <name>` line per file.
pub const SHA256SUMS: &str = include_str!("../test-vectors/llm-runner-v1/SHA256SUMS");

/// The vectors' `README.md`.
pub const README: &str = include_str!("../test-vectors/llm-runner-v1/README.md");

/// The contents of the vector file `name`, if it is one of [`FILES`].
pub fn file(name: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, contents)| *contents)
}

/// Test helpers over the vectors, for this crate's own tests.
#[cfg(test)]
pub(crate) use test_support::*;

#[cfg(test)]
mod test_support {
    use serde::{de::DeserializeOwned, Serialize};
    use serde_json::Value;

    use super::file;

    /// The vector file `name`, decoded.
    pub fn load(name: &str) -> Value {
        let text = file(name).unwrap_or_else(|| panic!("{name} is not listed in FILES"));
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// Re-encode a typed object inside an unchanged upstream fixture envelope.
    /// Compare actual bytes, including field order and indentation, rather than
    /// normalizing through `Value`, which would hide order and whitespace changes.
    pub fn exact_object_round_trip<T>(name: &str, marker: &str, indent: usize) -> T
    where
        T: DeserializeOwned + Serialize,
    {
        let bytes = file(name)
            .unwrap_or_else(|| panic!("{name} is not listed in FILES"))
            .to_owned();
        let start = bytes.find(marker).unwrap() + marker.len();
        let mut stream = serde_json::Deserializer::from_str(&bytes[start..]).into_iter::<Value>();
        stream.next().unwrap().unwrap();
        let end = start + stream.byte_offset();
        let decoded: T = serde_json::from_str(&bytes[start..end]).unwrap();
        let encoded = serde_json::to_string_pretty(&decoded)
            .unwrap()
            .replace('\n', &format!("\n{}", " ".repeat(indent)));
        let mut rebuilt = bytes.clone();
        rebuilt.replace_range(start..end, &encoded);
        assert_eq!(rebuilt.as_bytes(), bytes.as_bytes(), "{name}: bytes differ");
        decoded
    }

    /// The array at `key`, panicking with the key's name if it is missing or
    /// not an array.
    pub fn cases<'a>(file: &'a Value, key: &str) -> &'a Vec<Value> {
        file[key]
            .as_array()
            .unwrap_or_else(|| panic!("vector key {key} is not an array"))
    }

    /// Decode `json` as `T`, then check that encoding it gives back exactly
    /// `json` and that decoding the encoding gives the same value. Canonical
    /// vectors carry no unknown fields, so a field the type drops or renames
    /// shows up here.
    pub fn round_trip<T>(name: &str, json: &Value) -> T
    where
        T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug,
    {
        let decoded: T = serde_json::from_value(json.clone())
            .unwrap_or_else(|e| panic!("{name}: does not decode: {e}"));
        let encoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(&encoded, json, "{name}: encoding differs from the vector");
        let again: T = serde_json::from_value(encoded).unwrap();
        assert_eq!(again, decoded, "{name}: second decode differs");
        decoded
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use sha2::{Digest, Sha256};

    use super::*;

    fn dir() -> String {
        format!("{}/test-vectors/{DIR}", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn call_outcomes_round_trip_and_agree_across_surfaces() {
        use crate::{
            display::{DisplayPage, DisplayPart},
            live::{self, LiveEvent},
            read::{ReadPage, ReadRequest, ToolTime},
        };

        let file = load("call-outcomes.json");
        let request: ReadRequest = round_trip("read request", &file["read_request"]);
        assert!(request.include_display_facts);
        let before: ReadPage = round_trip("read before results", &file["read_before_results"]);
        let shown: DisplayPage =
            round_trip("display before results", &file["display_before_results"]);
        let after: ReadPage = round_trip("read after results", &file["read_after_results"]);
        let event = |name| match round_trip::<LiveEvent>(name, &file[name]) {
            LiveEvent::ToolFinished(event) => event,
            other => panic!("expected a tool_finished event, got {other:?}"),
        };
        let first = event("first_finished");
        let second = event("second_finished");
        assert_eq!(first.outcome, live::tool_outcomes::OK);
        assert_eq!(second.outcome, live::tool_outcomes::ERROR);
        assert_eq!(before.messages.len(), 1);
        assert_eq!(shown.messages.len(), 1);
        assert_eq!(after.messages.len(), 2);
        let time_facts =
            |time: &ToolTime| (time.finished_at, time.outcome.clone(), time.output_bytes);
        for (index, event) in [first, second].iter().enumerate() {
            let expected = (
                event.finished_at,
                Some(event.outcome.clone()),
                Some(event.output_bytes),
            );
            let time = &before.messages[0].tool_times[index];
            let DisplayPart::ToolCall(call) = &shown.messages[0].row.parts[index] else {
                panic!("expected a tool call");
            };
            assert_eq!(before.messages[0].mid, event.mid);
            assert_eq!(shown.messages[0].mid, event.mid);
            assert_eq!(time.tool_call_id, event.tool_call_id);
            assert_eq!(call.tool_call_id, event.tool_call_id);
            let interim = if index == 0 {
                expected.clone()
            } else {
                (None, None, None)
            };
            assert_eq!(time_facts(time), interim);
            assert_eq!(
                (call.finished_at, call.outcome.clone(), call.output_bytes),
                interim
            );
            assert_eq!(time_facts(&after.messages[0].tool_times[index]), expected);
            let content = after.messages[1].message["content"][index]["content"]
                .as_str()
                .unwrap();
            assert_eq!(event.output_bytes, content.len() as u64);
        }
        let unanswered = &file["unanswered"];
        let time: ToolTime = round_trip("unanswered time", &unanswered["tool_time"]);
        let DisplayPart::ToolCall(part) = round_trip("unanswered part", &unanswered["part"]) else {
            panic!("expected a tool call");
        };
        let LiveEvent::ToolFinished(event) = round_trip("unanswered event", &unanswered["event"])
        else {
            panic!("expected a tool_finished event");
        };
        let expected = (
            event.finished_at,
            Some(live::tool_outcomes::CANCELLED.to_owned()),
            Some(0),
        );
        assert_eq!(event.outcome, live::tool_outcomes::CANCELLED);
        assert_eq!(event.output_bytes, 0);
        assert_eq!(time_facts(&time), expected);
        assert_eq!(
            (part.finished_at, part.outcome, part.output_bytes),
            expected
        );
        assert_eq!(time.unanswered.as_deref(), Some("cancelled"));
        assert_eq!(part.unanswered, time.unanswered);
    }

    #[test]
    fn persistent_reasoning_send_modes_round_trip() {
        use crate::send::{ReasoningMode, SendRequest};

        let file = load("persistent-reasoning.json");
        for (name, mode) in [
            ("send", None),
            ("persistent", Some(ReasoningMode::Persistent)),
            ("future", Some(ReasoningMode::Other("future-mode".into()))),
        ] {
            let request: SendRequest = round_trip(name, &file[name]);
            assert_eq!(request.reasoning_mode, mode);
            assert!(!request.runner_params.contains_key("reasoning_mode"));
        }
        let send = SendRequest::new("Check later.", "ordinary");
        assert_eq!(serde_json::to_value(send).unwrap(), file["send"]);
        let send = SendRequest::new("Check later.", "persistent")
            .with_reasoning_mode(ReasoningMode::Persistent);
        assert_eq!(serde_json::to_value(send).unwrap(), file["persistent"]);
    }

    #[test]
    fn persistent_reasoning_checks_effort_tools_and_model_support() {
        use crate::{errors, send::SendRequest};
        let file = load("persistent-reasoning.json");
        for (name, effort, declared, supported, disabled, refusal) in [
            ("send", true, false, false, false, None),
            ("persistent", false, true, true, false, None),
            ("with_tools_disabled", false, true, true, false, None),
            (
                "with_tools_disabled",
                false,
                true,
                true,
                true,
                Some("invalid_params"),
            ),
            (
                "with_effort",
                true,
                true,
                true,
                false,
                Some("invalid_params"),
            ),
            (
                "persistent",
                false,
                false,
                true,
                false,
                Some("unsupported_mode"),
            ),
            (
                "persistent",
                false,
                true,
                false,
                false,
                Some("unsupported_mode"),
            ),
            (
                "future",
                false,
                true,
                true,
                false,
                Some("unsupported_future_mode"),
            ),
        ] {
            let request: SendRequest = round_trip(name, &file[name]);
            let result = request.check_reasoning_mode(effort, declared, supported, disabled);
            if let Some(refusal) = refusal {
                let problem = result.unwrap_err();
                assert_eq!(problem.code(), file[refusal]["code"], "{name}");
                assert_eq!(problem.detail(), file[refusal]["detail"], "{name}");
            } else {
                assert_eq!(result, Ok(()), "{name}");
            }
        }
        assert!(errors::CODES.contains(&errors::REASONING_MODE_UNSUPPORTED));
        assert!(!errors::is_retryable(errors::REASONING_MODE_UNSUPPORTED));
        assert!(!errors::is_wait(errors::REASONING_MODE_UNSUPPORTED));
    }

    #[test]
    fn persistent_reasoning_describe_requires_session_send() {
        use crate::{
            capabilities,
            describe::{check_describe, DescribeProblem},
            ops,
        };

        let file = load("persistent-reasoning.json");
        let mut describe = file["describe"].clone();
        assert_eq!(capabilities::PERSISTENT_REASONING, "persistent_reasoning");
        assert!(check_describe(&describe)
            .unwrap()
            .declares(capabilities::PERSISTENT_REASONING));
        describe["majors"][0]["ops"].as_array_mut().unwrap().pop();
        assert_eq!(
            check_describe(&describe),
            Err(vec![DescribeProblem::GroupIncomplete {
                capability: capabilities::PERSISTENT_REASONING,
                op: ops::SESSION_SEND,
            }])
        );
    }

    #[test]
    fn persistent_reasoning_deadline_error_round_trips() {
        use crate::{
            errors::provider_codes,
            run::{states, RunResult},
        };

        let file = load("persistent-reasoning.json");
        let result: RunResult = round_trip("deadline_result", &file["deadline_result"]);
        assert_eq!(result.state, states::ERROR);
        let error = result.error.unwrap();
        assert_eq!(error.class, "permanent");
        assert_eq!(error.provider_code, provider_codes::REASONING_DEADLINE);
        assert!(provider_codes::CODES.contains(&provider_codes::REASONING_DEADLINE));
    }

    #[test]
    fn a_missing_folder_reads_the_same_from_a_direct_and_a_queued_send() {
        use crate::{
            capabilities,
            describe::check_describe,
            errors::{self, WorkdirMissingDetail},
            run::RunResult,
            send::{SendReply, SendState, REASON_START_REFUSED},
        };

        let file = load("follows-folder.json");
        assert!(check_describe(&file["describe"])
            .unwrap()
            .declares(capabilities::FOLLOWS_FOLDER));

        let refused = &file["refused_send"];
        assert_eq!(refused["code"], errors::INVALID_PARAMS);
        let direct = WorkdirMissingDetail::read(&refused["detail"]).unwrap();
        assert_eq!(direct, WorkdirMissingDetail::new("/example/orchard-2027"));
        assert_eq!(serde_json::to_value(&direct).unwrap(), refused["detail"]);

        let sent: SendReply = round_trip("refused queued send", &file["send_status"]);
        assert_eq!(sent.send_state(), SendState::NotDelivered);
        assert_eq!(sent.reason.as_deref(), Some(REASON_START_REFUSED));
        let result: RunResult = round_trip("its run", &file["run_result"]);
        assert_eq!(sent.run_id.as_deref(), Some(result.run_id.as_str()));
        let error = result.error.unwrap();
        assert_eq!(error.class, "permanent");
        assert_eq!(error.provider_code, errors::INVALID_PARAMS);
        assert!(errors::provider_codes::CODES.contains(&errors::INVALID_PARAMS));
        assert_eq!(
            WorkdirMissingDetail::read(error.detail.as_ref().unwrap()),
            Some(direct)
        );
        assert_eq!(
            result.awaits,
            Some(errors::ending_awaits(&error, 1900000060000))
        );

        // A runner from before the group names no folder.
        let old = &file["refused_send_without_the_group"]["detail"];
        assert_eq!(WorkdirMissingDetail::read(old).unwrap().path, None);
        // The same code about another parameter is something else.
        let model = serde_json::json!({"field": "plan.model", "reason": "unsupported_model"});
        assert_eq!(WorkdirMissingDetail::read(&model), None);
    }

    #[test]
    fn billing_owner_vectors() {
        use crate::{
            capabilities,
            describe::check_describe,
            errors,
            send::{
                SendReply, SendState, REASON_BILLING_OWNER_CHANGED, REASON_SCOPE_PARENT_PENDING,
            },
            BillingOwner,
        };

        let file = load("billing-owner.json");
        assert!(check_describe(&file["describe"])
            .unwrap()
            .declares(capabilities::BILLING_OWNER));
        assert!(capabilities::GROUPS.contains(&(capabilities::BILLING_OWNER, &[])));
        for row in file["comparisons"].as_array().unwrap() {
            let stored: Option<BillingOwner> = if row["stored"].is_null() {
                None
            } else {
                Some(round_trip("stored billing owner", &row["stored"]))
            };
            let stamp = &row["now"];
            let now = BillingOwner::from_stamp(
                stamp["agent_id"].as_str(),
                stamp["on_behalf_of_agent"].as_str(),
                stamp["project_id"].as_str(),
                stamp["billed_to_parent"].as_bool().unwrap_or_default(),
            );
            assert_eq!(
                BillingOwner::stays(stored.as_ref(), &now, row["ran_before"].as_bool().unwrap()),
                row["stays"].as_bool().unwrap(),
                "{}",
                row["name"]
            );
        }
        for (row, code, class) in [
            (
                &file["run_errors"][0],
                errors::BILLING_OWNER_CHANGED,
                "permanent",
            ),
            (
                &file["run_errors"][1],
                errors::SCOPE_PARENT_PENDING,
                "transient",
            ),
        ] {
            assert_eq!(row["provider_code"], code);
            assert_eq!(row["class"], class);
            assert!(errors::CODES.contains(&code));
            assert!(errors::provider_codes::CODES.contains(&code));
            assert_eq!(row["retryable"], errors::is_retryable(code));
            assert!(!errors::is_wait(code));
        }
        let sent: SendReply = round_trip("undelivered send", &file["send_status"]);
        assert_eq!(sent.send_state(), SendState::NotDelivered);
        assert_eq!(sent.reason.as_deref(), Some(REASON_BILLING_OWNER_CHANGED));
        let sent: SendReply = round_trip("timed-out send", &file["pending_send_status"]);
        assert_eq!(sent.send_state(), SendState::NotDelivered);
        assert_eq!(sent.reason.as_deref(), Some(REASON_SCOPE_PARENT_PENDING));
    }

    #[test]
    fn the_event_at_the_end_of_the_first_reading_round_trips() {
        use crate::subscribe::{kinds, SubscribeEvent, HISTORY_INTAKE_ENDED};

        let file = load("follows-folder.json");
        let event: SubscribeEvent = round_trip("intake ended", &file["intake_ended_event"]);
        assert_eq!(event.kind, kinds::CONTROL);
        assert!(event.cursor.is_some(), "a durable event has a position");
        assert_eq!(event.body["runner_event"], HISTORY_INTAKE_ENDED);
    }

    #[test]
    fn spend_check_wait_samples_agree_across_surfaces() {
        use crate::{
            awaits::AwaitParty,
            capabilities,
            describe::{check_describe, DescribeProblem},
            errors,
            read::HeadMeta,
            run::{RunReason, RunResult, RunStatus},
            send::{SendReply, SendState, REASON_SPEND_CHECK_UNAVAILABLE},
        };

        let file = load("spend-check-wait.json");
        let describe = &file["describe"];
        let group = capabilities::SPEND_CHECK_WAIT;
        assert!(check_describe(describe).unwrap().declares(group));
        for &op in capabilities::group_ops(group).unwrap() {
            let mut missing = describe.clone();
            missing["majors"][0]["ops"]
                .as_array_mut()
                .unwrap()
                .retain(|value| value != op);
            assert_eq!(
                check_describe(&missing),
                Err(vec![DescribeProblem::GroupIncomplete {
                    capability: group,
                    op
                }])
            );
        }

        let paused: RunStatus = round_trip("spending check pause", &file["paused"]);
        let snapshot: HeadMeta = round_trip("head during spending check pause", &file["head"]);
        assert_eq!(paused.state, "paused");
        assert_eq!(paused.reason, Some(RunReason::SpendCheck));
        assert_eq!(snapshot.last_run_state.unwrap().awaits, paused.awaits);
        let awaits = paused.awaits.unwrap();
        assert_eq!(awaits.reason, Some(RunReason::SpendCheck));
        assert_eq!(awaits.party, AwaitParty::Runner);
        assert_eq!(awaits.deadline_ms, None);

        let bounded: RunStatus = round_trip("refuse policy pause", &file["paused_with_refuse"]);
        let pending: SendReply = round_trip("pending send", &file["pending_send"]);
        assert_eq!(pending.send_state(), SendState::Pending);
        assert_eq!(bounded.awaits, pending.send_awaits);
        let wait = pending.send_awaits.unwrap();
        assert_eq!(wait.deadline_ms, Some(wait.since_ms + 60_000));

        let ended: SendReply = round_trip("not delivered", &file["send_status"]);
        let result: RunResult = round_trip("ended run", &file["run_result"]);
        assert_eq!(ended.send_state(), SendState::NotDelivered);
        assert_eq!(
            ended.reason.as_deref(),
            Some(REASON_SPEND_CHECK_UNAVAILABLE)
        );
        assert_eq!(ended.run_id.as_deref(), Some(result.run_id.as_str()));
        let error = result.error.unwrap();
        assert_eq!(error.provider_code, errors::SPEND_CHECK_UNAVAILABLE);
        assert!(errors::CODES.contains(&errors::SPEND_CHECK_UNAVAILABLE));
        assert!(errors::provider_codes::CODES.contains(&errors::SPEND_CHECK_UNAVAILABLE));
        assert!(errors::is_retryable(&error.provider_code));
        assert!(!errors::is_wait(&error.provider_code));
        assert_eq!(errors::expected_party(&error), AwaitParty::Caller);
        assert_eq!(
            result.awaits,
            Some(errors::ending_awaits(&error, 1900000060000))
        );
        assert_eq!(
            file["fork_refusal"]["code"],
            errors::SPEND_CHECK_UNAVAILABLE
        );
    }

    #[test]
    fn spending_unsettled_samples_agree_across_surfaces() {
        use crate::{
            awaits::AwaitParty,
            capabilities,
            describe::check_describe,
            errors,
            read::HeadMeta,
            run::{RunReason, RunResult, RunStatus},
            send::{SendReply, SendState, REASON_SPENDING_UNSETTLED},
        };

        let file = load("spending-unsettled.json");
        let mut describe = file["describe"].clone();
        assert!(check_describe(&describe)
            .unwrap()
            .declares(capabilities::SPENDING_UNSETTLED));
        describe["capabilities"] = serde_json::json!([capabilities::SPENDING_UNSETTLED]);
        assert!(check_describe(&describe).is_err());

        let paused: RunStatus = round_trip("spending pause", &file["paused"]);
        let head: HeadMeta = round_trip("head during spending pause", &file["head"]);
        let pending: SendReply = round_trip("pending send", &file["pending_send"]);
        assert_eq!(paused.state, "paused");
        assert_eq!(paused.reason, Some(RunReason::SpendingUnsettled));
        assert_eq!(pending.send_state(), SendState::Pending);
        assert_eq!(paused.awaits, pending.send_awaits);
        assert_eq!(paused.awaits, head.last_run_state.unwrap().awaits);
        let wait = paused.awaits.unwrap();
        assert_eq!(wait.reason, Some(RunReason::SpendingUnsettled));
        assert_eq!(wait.party, AwaitParty::Runner);
        assert_eq!(wait.deadline_ms, Some(wait.since_ms + 30_000));

        let ended: SendReply = round_trip("not delivered", &file["send_status"]);
        let result: RunResult = round_trip("ended run", &file["run_result"]);
        assert_eq!(ended.send_state(), SendState::NotDelivered);
        assert_eq!(ended.reason.as_deref(), Some(REASON_SPENDING_UNSETTLED));
        assert_eq!(ended.run_id.as_deref(), Some(result.run_id.as_str()));
        let error = result.error.unwrap();
        assert_eq!(error.provider_code, errors::SPENDING_UNSETTLED);
        assert!(errors::CODES.contains(&errors::SPENDING_UNSETTLED));
        assert!(errors::provider_codes::CODES.contains(&errors::SPENDING_UNSETTLED));
        assert!(errors::is_retryable(&error.provider_code));
        assert!(!errors::is_wait(&error.provider_code));
        assert_eq!(
            result.awaits,
            Some(errors::ending_awaits(&error, wait.deadline_ms.unwrap()))
        );
    }

    #[test]
    fn on_spend_limit_samples_agree_across_surfaces() {
        use crate::{
            capabilities,
            describe::{check_describe, DescribeProblem, RoleDescribe},
            errors, ops,
            run::{states as run_states, RunResult},
            send::{
                states as send_states, Delivery, OnSpendLimit, SendReply, SendRequest, SendState,
                ON_SPEND_LIMIT_FIELD, REASON_SPEND_LIMIT_REACHED,
            },
        };
        use cortexkit_role_budget::SpendLimitReached;
        use serde_json::json;

        let file = load("on-spend-limit.json");

        // Describe declares the group alone, with no discovery metadata and
        // no prerequisite groups, and check_describe requires session.send.
        let describe_value = &file["describe"];
        let checked = check_describe(describe_value).expect("describe with on_spend_limit passes");
        assert!(checked.declares(capabilities::ON_SPEND_LIMIT));
        assert_eq!(capabilities::ON_SPEND_LIMIT, "on_spend_limit");
        assert_eq!(ON_SPEND_LIMIT_FIELD, capabilities::ON_SPEND_LIMIT);
        assert_eq!(
            capabilities::group_ops(capabilities::ON_SPEND_LIMIT),
            Some(&[ops::SESSION_SEND][..])
        );
        assert_eq!(
            checked,
            serde_json::from_value::<RoleDescribe>(describe_value.clone()).unwrap()
        );
        let mut missing_send = describe_value.clone();
        missing_send["majors"][0]["ops"] = json!([ops::ROLE_DESCRIBE, ops::SESSION_BASELINE]);
        assert_eq!(
            check_describe(&missing_send),
            Err(vec![DescribeProblem::GroupIncomplete {
                capability: capabilities::ON_SPEND_LIMIT,
                op: ops::SESSION_SEND,
            }])
        );

        // A send carrying "refuse", built and decoded, omits nothing else.
        let send_value = &file["send"];
        let request: SendRequest = round_trip("send with refuse", send_value);
        assert_eq!(request.on_spend_limit, Some(OnSpendLimit::Refuse));
        assert_eq!(request.on_spend_limit(), OnSpendLimit::Refuse);
        assert!(!request.runner_params.contains_key(ON_SPEND_LIMIT_FIELD));
        assert_eq!(
            SendRequest::new(request.prompt_text(), &request.send_id)
                .with_delivery(Delivery::Queue)
                .with_on_spend_limit(OnSpendLimit::Refuse),
            request
        );
        let absent: SendRequest =
            serde_json::from_value(json!({"prompt":"p","send_id":"s"})).unwrap();
        assert_eq!(
            serde_json::to_value(&absent).unwrap(),
            json!({"prompt":"p","send_id":"s"})
        );

        // The refusal carries budget/v1's SpendLimitReached detail unchanged.
        let refusal = &file["refusal"];
        assert_eq!(refusal["code"], errors::SPEND_LIMIT_REACHED);
        assert!(errors::CODES.contains(&errors::SPEND_LIMIT_REACHED));
        assert!(
            errors::provider_codes::CODES.contains(&errors::provider_codes::SPEND_LIMIT_REACHED)
        );
        assert!(!errors::is_retryable(errors::SPEND_LIMIT_REACHED));
        assert!(!errors::is_account_wait(errors::SPEND_LIMIT_REACHED));
        assert!(!errors::is_wait(errors::SPEND_LIMIT_REACHED));
        let limit_detail: SpendLimitReached =
            round_trip("spend_limit_reached detail", &refusal["detail"]);

        // The session.send_status not_delivered answer and the run's error end
        // agree on the code and detail, with no delivery receipt and no cause.
        let send_status: SendReply = round_trip("send_status not_delivered", &file["send_status"]);
        assert_eq!(send_status.send_state(), SendState::NotDelivered);
        assert_eq!(
            send_status.reason.as_deref(),
            Some(REASON_SPEND_LIMIT_REACHED)
        );
        assert_eq!(REASON_SPEND_LIMIT_REACHED, errors::SPEND_LIMIT_REACHED);
        assert!(send_status.delivered.is_none());
        assert_eq!(
            SendReply::new(send_states::NOT_DELIVERED)
                .with_run_id(send_status.run_id.as_deref().unwrap())
                .with_reason(REASON_SPEND_LIMIT_REACHED),
            send_status
        );

        let result: RunResult = round_trip("run.result error", &file["run_result"]);
        assert_eq!(result.state, run_states::ERROR);
        assert_eq!(result.run_id, send_status.run_id.clone().unwrap());
        assert!(result.spend_limit.is_none());
        assert!(result.detail.is_none());
        let error = result
            .error
            .as_ref()
            .expect("run ended error with a RunError");
        assert_eq!(
            error.provider_code,
            errors::provider_codes::SPEND_LIMIT_REACHED
        );
        assert_eq!(error.cause, None);
        let run_detail: SpendLimitReached = round_trip(
            "run error detail",
            error.detail.as_ref().expect("run error carries detail"),
        );
        assert_eq!(run_detail, limit_detail);
        assert_eq!(run_detail.limit.id.as_deref(), Some("example-project"));
    }

    #[test]
    fn other_key_at_limit_describes_and_relays_exhaustion() {
        use crate::{
            capabilities, describe::check_describe, errors, run::RunResult, send::SendReply,
        };
        use cortexkit_role_budget::SpendLimitReached;

        let sample = load("other-key-at-limit.json");
        let declared = check_describe(&sample["describe"]).unwrap();
        assert!(declared.declares(capabilities::OTHER_KEY_AT_LIMIT));
        assert!(declared.declares(capabilities::DECISION_ACCOUNTS_ONLY));
        assert_eq!(
            capabilities::group_ops(capabilities::OTHER_KEY_AT_LIMIT),
            Some(&[][..])
        );
        assert_eq!(
            capabilities::group_ops(capabilities::DECISION_ACCOUNTS_ONLY),
            Some(&[][..])
        );
        assert_eq!(sample["refusal"]["code"], errors::SPEND_LIMIT_REACHED);
        let refusal: SpendLimitReached =
            round_trip("spending refusal", &sample["refusal"]["detail"]);
        let receipt: SendReply = round_trip("send receipt", &sample["send_status"]);
        let result: RunResult = round_trip("run error", &sample["run_result"]);
        for value in [
            receipt.detail.unwrap(),
            result.error.unwrap().detail.unwrap(),
        ] {
            assert_eq!(
                serde_json::from_value::<SpendLimitReached>(value).unwrap(),
                refusal
            );
        }
        assert!(refusal.keys_exhausted);
        let route: Vec<&str> = sample["consumer_capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(
            errors::spend_limit_detail_for_route(refusal.clone(), &route),
            refusal
        );
        let legacy = errors::spend_limit_detail_for_route(refusal.clone(), &[]);
        assert_eq!(legacy.limit, refusal.limit);
        assert!(!legacy.keys_exhausted);
        assert!(!errors::spend_limit_detail_for_route(legacy, &route).keys_exhausted);
    }

    #[test]
    fn spend_limit_pause_agrees_across_run_surfaces() {
        use crate::{
            live::{run_reasons, LiveEvent, RunEnded},
            run::{states, RunReason, RunResult, RunStatus},
        };
        use cortexkit_role_budget::{Period, Scope, SpendLimit, SpendLimitReached};
        use serde_json::{json, to_value, Value};

        let vectors: Value = serde_json::from_str(file("spend-limit-pause.json").unwrap()).unwrap();
        let detail = SpendLimitReached::new(
            SpendLimit::new(
                Scope::Project,
                Period::Day,
                200_000_000,
                199_000_000,
                1_900_000_300_000,
            )
            .with_id("example-project"),
        )
        .with_card_id("example-card");
        let status = RunStatus::new(states::PAUSED)
            .with_reason(RunReason::SpendLimit)
            .with_spend_limit(detail.clone());
        let result = RunResult::new("example-run", states::PAUSED)
            .with_reason(run_reasons::SPEND_LIMIT)
            .with_spend_limit(detail.clone());
        let paused = LiveEvent::RunPaused(
            RunEnded::new("example-run", run_reasons::SPEND_LIMIT).with_spend_limit(detail),
        );

        assert_eq!(to_value(&status).unwrap(), vectors["status"]);
        assert_eq!(to_value(&result).unwrap(), vectors["result"]);
        assert_eq!(to_value(&paused).unwrap(), vectors["event"]);
        let mut future = vectors.clone();
        for surface in ["status", "result", "event"] {
            future[surface]["future"] = json!(true);
            future[surface]["spend_limit"]["future"] = json!(true);
        }
        assert_eq!(
            serde_json::from_value::<RunStatus>(future["status"].clone()).unwrap(),
            status
        );
        assert_eq!(
            serde_json::from_value::<RunResult>(future["result"].clone()).unwrap(),
            result
        );
        assert_eq!(LiveEvent::decode_strict(&future["event"]).unwrap(), paused);

        let other: RunStatus =
            serde_json::from_value(json!({"state":"paused", "reason":"future_pause"})).unwrap();
        assert_eq!(
            other.reason,
            Some(RunReason::Unknown("future_pause".into()))
        );
        assert!(other.spend_limit.is_none());
        assert!(to_value(other).unwrap().get("spend_limit").is_none());
    }

    #[test]
    fn turn_system_rendering_vectors_preserve_order_placement_and_authority() {
        use serde_json::Value;

        fn legal_anthropic_boundary(before: &[Value], after: &[Value]) -> bool {
            let mut pending_tools = BTreeSet::new();
            for message in before {
                if let Some(blocks) = message["content"].as_array() {
                    for block in blocks {
                        match block["type"].as_str().unwrap() {
                            "tool_use" | "server_tool_use" => {
                                pending_tools.insert(block["id"].as_str().unwrap());
                            }
                            kind if kind == "tool_result" || kind.ends_with("_tool_result") => {
                                pending_tools.remove(block["tool_use_id"].as_str().unwrap());
                            }
                            _ => {}
                        }
                    }
                }
            }
            let follows_user_or_server_result = before.last().is_some_and(|message| {
                message["role"] == "user"
                    || (message["role"] == "assistant"
                        && message["content"]
                            .as_array()
                            .and_then(|blocks| blocks.last())
                            .and_then(|block| block["type"].as_str())
                            .is_some_and(|kind| kind.ends_with("_tool_result")))
            });
            pending_tools.is_empty()
                && follows_user_or_server_result
                && after
                    .first()
                    .is_none_or(|message| message["role"] == "assistant")
        }

        let vectors = load("turn-system-rendering.json");
        let cases = cases(&vectors, "cases");
        assert_eq!(cases.len(), 6);
        let mut ids = BTreeSet::new();
        let mut held = 0;
        for case in cases {
            let id = case["id"].as_str().unwrap();
            assert!(ids.insert(id), "duplicate case: {id}");
            let protocol = case["route"]["protocol"].as_str().unwrap();
            let supported = case["route"]["turn_system_supported"].as_bool().unwrap();
            let text = case["rendered_text"].as_str().unwrap();
            let attempts = case["attempts"].as_array().unwrap();
            assert!(!attempts.is_empty(), "{id}");
            for attempt in attempts {
                let conversation = attempt["conversation"].as_array().unwrap();
                let index = attempt["insertion_index"].as_u64().unwrap() as usize;
                assert!(index <= conversation.len(), "{id}");
                let expected = &attempt["expect"];
                if expected["outcome"] == "delivered" {
                    assert_eq!(index, conversation.len(), "{id}: delivery must append");
                }
                if expected["outcome"] == "not_possible_at_this_boundary" {
                    held += 1;
                    assert_eq!(protocol, "anthropic_messages", "{id}");
                    assert!(supported, "{id}");
                    assert!(
                        !legal_anthropic_boundary(&conversation[..index], &conversation[index..]),
                        "{id}: the held boundary must be illegal"
                    );
                    assert_eq!(expected["send_state"], "pending", "{id}");
                    assert!(expected["request"].is_null(), "{id}");
                    continue;
                }

                let request = &expected["request"];
                let key = match protocol {
                    "openai_responses" => "input",
                    "anthropic_messages" => "messages",
                    "gemini" => "contents",
                    _ => panic!("{id}: unknown protocol"),
                };
                let messages = request[key].as_array().unwrap();
                assert_eq!(messages.len(), conversation.len() + 1, "{id}");
                let mut without_entry = messages.clone();
                let entry = without_entry.remove(index);
                assert_eq!(&without_entry, conversation, "{id}: conversation order");
                assert!(request.get("instructions").is_none(), "{id}");
                if supported {
                    assert_eq!(expected["outcome"], "delivered", "{id}");
                    assert_eq!(expected["authority"], "system", "{id}");
                    assert_eq!(expected["delivered_as"]["mode"], "turn_system", "{id}");
                    if protocol == "openai_responses" {
                        assert_eq!(entry["role"], "developer", "{id}");
                        assert_eq!(entry["content"][0]["type"], "input_text", "{id}");
                        assert_eq!(entry["content"][0]["text"], text, "{id}");
                    } else {
                        assert_eq!(protocol, "anthropic_messages", "{id}");
                        assert_eq!(entry["role"], "system", "{id}");
                        assert_eq!(entry["content"], text, "{id}");
                        for (position, message) in messages.iter().enumerate() {
                            if message["role"] == "system" {
                                assert!(
                                    legal_anthropic_boundary(
                                        &messages[..position],
                                        &messages[position + 1..]
                                    ),
                                    "{id}: illegal native system position"
                                );
                            }
                        }
                    }
                } else {
                    assert_eq!(expected["authority"], "user", "{id}");
                    assert_eq!(entry["role"], "user", "{id}");
                    assert!(
                        messages.iter().all(|message| {
                            message["role"] != "system" && message["role"] != "developer"
                        }),
                        "{id}: unsupported route must not elevate authority"
                    );
                    let rendered = if protocol == "gemini" {
                        entry["parts"][0]["text"].as_str().unwrap()
                    } else {
                        entry["content"].as_str().unwrap()
                    };
                    assert_eq!(
                        rendered,
                        format!("<context-note>{text}</context-note>"),
                        "{id}"
                    );
                    if let Some(stored) = case.get("stored_entry") {
                        assert_eq!(expected["outcome"], "replayed", "{id}");
                        assert_eq!(stored["role"], "system", "{id}");
                        assert_eq!(stored["text"], text, "{id}");
                        assert_eq!(expected["delivered_as"], stored["delivered_as"], "{id}");
                        assert_eq!(expected["stored_entry_unchanged"], true, "{id}");
                    } else {
                        assert_eq!(expected["outcome"], "delivered", "{id}");
                        assert_eq!(expected["delivered_as"]["mode"], "steer", "{id}");
                    }
                }
            }
        }
        assert_eq!(held, 2);
    }

    /// The compiled-in bytes are exactly the files on disk, and every file
    /// in the directory is listed, so a new file cannot ship unread.
    #[test]
    fn every_vector_file_on_disk_is_listed_with_its_bytes() {
        let dir = dir();
        fn collect(dir: &std::path::Path, prefix: &str, names: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
                if entry.file_type().unwrap().is_dir() {
                    collect(&entry.path(), &format!("{name}/"), names);
                } else if entry.file_name() != "SHA256SUMS" {
                    names.push(name);
                }
            }
        }
        let mut on_disk = Vec::new();
        collect(std::path::Path::new(&dir), "", &mut on_disk);
        on_disk.sort();
        let mut listed: Vec<String> = FILES.iter().map(|(name, _)| name.to_string()).collect();
        listed.sort();
        assert_eq!(on_disk, listed);
        for (name, contents) in FILES {
            let bytes = std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
            assert_eq!(*contents, bytes, "{name}");
            assert_eq!(file(name), Some(*contents));
        }
        assert_eq!(file("no-such-file.json"), None);
        assert_eq!(Some(README), file("README.md"));
        let sums = std::fs::read_to_string(format!("{dir}/SHA256SUMS")).unwrap();
        assert_eq!(SHA256SUMS, sums);
    }

    /// `SHA256SUMS` names every file once, in `FILES` order, with the
    /// SHA-256 of its bytes.
    #[test]
    fn files_match_sha256sums() {
        let names: Vec<&str> = SHA256SUMS
            .lines()
            .map(|line| line.split_once("  ").expect("sha256sum line").1)
            .collect();
        let in_order: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, in_order, "SHA256SUMS lists FILES in order");
        let checksums: BTreeMap<&str, &str> = SHA256SUMS
            .lines()
            .map(|line| {
                let (digest, name) = line.split_once("  ").unwrap();
                (name, digest)
            })
            .collect();
        assert_eq!(
            checksums.keys().copied().collect::<BTreeSet<_>>(),
            in_order.iter().copied().collect::<BTreeSet<_>>()
        );
        for (name, contents) in FILES {
            assert_eq!(
                format!("{:x}", Sha256::digest(contents.as_bytes())),
                checksums[name],
                "{name}: SHA-256 mismatch"
            );
        }
    }
}
