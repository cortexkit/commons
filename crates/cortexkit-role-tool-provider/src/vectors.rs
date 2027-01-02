//! Shared `tool-provider/v1` vectors, compiled in with `test-vectors`.
//!
//! The files live in this crate's `test-vectors/tool-provider-v1/` directory
//! and ship in its package. Consumers can enable this feature to test against
//! the same bytes as the wire crate and conformance suite.

/// Exact bus notice subjects, message ids and compact payloads for held results.
pub mod late_result_ready {
    pub const DIR: &str = "late-result-ready-v1";

    /// Every fixture and its README, in checksum-manifest order.
    pub const FILES: &[(&str, &str)] = &[
        (
            "README.md",
            include_str!("../test-vectors/late-result-ready-v1/README.md"),
        ),
        (
            "ok/subject.txt",
            include_str!("../test-vectors/late-result-ready-v1/ok/subject.txt"),
        ),
        (
            "ok/nats-msg-id.txt",
            include_str!("../test-vectors/late-result-ready-v1/ok/nats-msg-id.txt"),
        ),
        (
            "ok/payload.json",
            include_str!("../test-vectors/late-result-ready-v1/ok/payload.json"),
        ),
        (
            "error/subject.txt",
            include_str!("../test-vectors/late-result-ready-v1/error/subject.txt"),
        ),
        (
            "error/nats-msg-id.txt",
            include_str!("../test-vectors/late-result-ready-v1/error/nats-msg-id.txt"),
        ),
        (
            "error/payload.json",
            include_str!("../test-vectors/late-result-ready-v1/error/payload.json"),
        ),
        (
            "unknown/subject.txt",
            include_str!("../test-vectors/late-result-ready-v1/unknown/subject.txt"),
        ),
        (
            "unknown/nats-msg-id.txt",
            include_str!("../test-vectors/late-result-ready-v1/unknown/nats-msg-id.txt"),
        ),
        (
            "unknown/payload.json",
            include_str!("../test-vectors/late-result-ready-v1/unknown/payload.json"),
        ),
    ];

    /// SHA-256 pins for every member of [`FILES`].
    pub const SHA256SUMS: &str = include_str!("../test-vectors/late-result-ready-v1/SHA256SUMS");
}

/// The vectors' directory name, inside `test-vectors/`.
pub const DIR: &str = "tool-provider-v1";

/// Frozen execution modes, custody decisions and dependency refusals.
pub const REPLY_CUSTODY_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/reply-custody.json");

/// Opt-in yield requests, answers and a yielded held reply.
pub const CALL_YIELD_JSON: &str = include_str!("../test-vectors/tool-provider-v1/call-yield.json");
/// Releasing a held call under `held-release/v1`: the bind gate, requests,
/// answers and an accepted release's late entry.
pub const HELD_RELEASE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/held-release.json");
/// Bound session stops, body-address refusals, and bounded open reply items.
pub const STOP_SESSION_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/stop-session.json");

/// The `call-key.json` vector cases.
pub const CALL_KEY_JSON: &str = include_str!("../test-vectors/tool-provider-v1/call-key.json");
/// A tool call's model step position, including malformed positions.
pub const CALL_IMAGE_TYPES_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/call-image-types.json");
pub const CALL_STEP_JSON: &str = include_str!("../test-vectors/tool-provider-v1/call-step.json");
/// The `call-keepalive.json` body, recognition and deadline cases.
pub const CALL_KEEPALIVE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/call-keepalive.json");
/// The `call-modes.json` vector cases.
pub const CALL_MODES_JSON: &str = include_str!("../test-vectors/tool-provider-v1/call-modes.json");
/// The `catalog-answers.json` vector cases.
pub const CATALOG_ANSWERS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-answers.json");
/// The removed filter's `catalog-capabilities.json` vector cases.
#[deprecated(
    note = "the catalog capability filter was removed from the contract; this item goes at the next minor release"
)]
pub const CATALOG_CAPABILITIES_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-capabilities.json");
/// The optional model selector's valid and malformed shapes.
pub const CATALOG_MODEL_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-model.json");

/// The optional tool list's accepted and refused requests, including
/// `params.tools_missing: "omit"` selections and their omitted names.
pub const CATALOG_TOOLS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-tools.json");
/// Removal notice requests, replies and tolerant reader examples.
pub const CATALOG_REMOVED_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-removed.json");
/// Accepted and refused requests to narrow a tool list to direct tools.
pub const CATALOG_DIRECT_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-direct.json");
/// Full, digest-only, and refused catalog requests naming a text override.
pub const CATALOG_TEXT_OVERRIDE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-text-override.json");

/// Shared capability display information and grouping examples.
pub const CAPABILITY_INFO_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/capability-info.json");
/// Accepted and refused capability guides on catalog answers.
pub const CAPABILITY_GUIDES_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/capability-guides.json");

/// Opt-in notice-template requests, answers and provider-bound refusals.
pub const CATALOG_NOTICE_TEMPLATES_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-notice-templates.json");
/// The `catalog-requests.json` vector cases.
pub const CATALOG_REQUESTS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-requests.json");
/// The `catalog-schemas.json` vector cases.
pub const CATALOG_SCHEMAS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/catalog-schemas.json");
/// The `composition-digest.json` vector cases.
pub const COMPOSITION_DIGEST_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/composition-digest.json");
/// The `tool-result-v1.json` vector cases.
pub const TOOL_RESULT_V1_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/tool-result-v1.json");
/// The `emits-events.json` vector cases.
pub const EMITS_EVENTS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/emits-events.json");
/// The `held-reply-v1.json` vector cases.
pub const HELD_REPLY_V1_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/held-reply-v1.json");
/// Non-terminal held updates, malformed entries, and their route-bind gate.
pub const HELD_UPDATE_V1_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/held-update-v1.json");
/// The `late-results.json` vector cases.
pub const LATE_RESULTS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/late-results.json");
/// The `reply-deadline.json` vector cases.
pub const REPLY_DEADLINE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/reply-deadline.json");
/// The `role-describe.json` vector cases.
pub const ROLE_DESCRIBE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/role-describe.json");
/// The `schema-digest.json` vector cases.
pub const SCHEMA_DIGEST_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/schema-digest.json");
/// The `schema-pin.json` vector cases.
pub const SCHEMA_PIN_JSON: &str = include_str!("../test-vectors/tool-provider-v1/schema-pin.json");
/// The `model-visible-size.json` measure, legacy-body and limit-boundary cases.
pub const MODEL_VISIBLE_SIZE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/model-visible-size.json");
/// The `withdraw-requests.json` vector cases.
pub const WITHDRAW_REQUESTS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/withdraw-requests.json");
/// The `withdraw-answers.json` vector cases.
pub const WITHDRAW_ANSWERS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/withdraw-answers.json");
/// A reply body as the bare answer object, and a refusal body with its
/// other fields inside `detail`.
pub const REPLY_SHAPE_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/reply-shape.json");
/// Person-only command declarations, calls, replies, scope table and late entries.
pub const USER_COMMANDS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/user-commands.json");
/// Served-preset lists in catalog answers: absent and present catalogs with
/// their bytes and digests, valid lists, and lists `check_presets` refuses.
pub const PRESETS_JSON: &str = include_str!("../test-vectors/tool-provider-v1/presets.json");
/// The optional rich UI stamp on a system-text answer: stamped and unstamped
/// answers, valid stamps, and stamps a decoder refuses naming the field.
pub const RICH_UI_STAMP_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/rich-ui-stamp.json");
/// Schema-pinned view manifests, unknown pins and malformed requests/replies.
pub const VIEWS_JSON: &str = include_str!("../test-vectors/tool-provider-v1/views.json");
/// Paired wake markers, including forward-compatible reads and writer refusals.
pub const VIEW_HALVES_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/view-halves.json");
/// Refetched views compared with a kept view: same, newer template, stale
/// revision, and the conflicts `ViewManifest::compare_with_kept` reports.
pub const VIEW_REVISIONS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/view-revisions.json");
/// Pinned tool definitions that match, mismatch, or are absent on legacy views.
pub const VIEW_TOOLS_JSON: &str = include_str!("../test-vectors/tool-provider-v1/view-tools.json");
/// Summary words and named read declarations, including reader and writer refusals.
pub const VIEW_SUMMARY_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/view-summary.json");
/// Mixed tool and notice views, bucket keys and invalid notice entries.
pub const NOTICE_VIEWS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/notice-views.json");
/// Versioned tool catalogs, pin admission and refusal examples, and a pinned view tool.
pub const TOOL_VERSIONS_JSON: &str =
    include_str!("../test-vectors/tool-provider-v1/tool-versions.json");
/// The vectors' `README.md`.
pub const README: &str = include_str!("../test-vectors/tool-provider-v1/README.md");

/// Every vector file as `(file name, contents)`, in `SHA256SUMS` order.
pub const FILES: &[(&str, &str)] = &[
    (
        "fork-calls.json",
        include_str!("../test-vectors/tool-provider-v1/fork-calls.json"),
    ),
    (
        "withdraw-pending.json",
        include_str!("../test-vectors/tool-provider-v1/withdraw-pending.json"),
    ),
    ("stop-session.json", STOP_SESSION_JSON),
    ("call-yield.json", CALL_YIELD_JSON),
    ("held-release.json", HELD_RELEASE_JSON),
    (
        "reference-slots.json",
        include_str!("../test-vectors/tool-provider-v1/reference-slots.json"),
    ),
    ("call-key.json", CALL_KEY_JSON),
    ("call-image-types.json", CALL_IMAGE_TYPES_JSON),
    ("call-step.json", CALL_STEP_JSON),
    ("call-keepalive.json", CALL_KEEPALIVE_JSON),
    ("call-modes.json", CALL_MODES_JSON),
    ("catalog-answers.json", CATALOG_ANSWERS_JSON),
    ("capability-info.json", CAPABILITY_INFO_JSON),
    ("capability-guides.json", CAPABILITY_GUIDES_JSON),
    (
        "catalog-capabilities.json",
        include_str!("../test-vectors/tool-provider-v1/catalog-capabilities.json"),
    ),
    ("catalog-model.json", CATALOG_MODEL_JSON),
    (
        "catalog-notice-templates.json",
        CATALOG_NOTICE_TEMPLATES_JSON,
    ),
    ("catalog-removed.json", CATALOG_REMOVED_JSON),
    ("catalog-requests.json", CATALOG_REQUESTS_JSON),
    ("catalog-tools.json", CATALOG_TOOLS_JSON),
    ("catalog-direct.json", CATALOG_DIRECT_JSON),
    ("catalog-text-override.json", CATALOG_TEXT_OVERRIDE_JSON),
    ("catalog-schemas.json", CATALOG_SCHEMAS_JSON),
    ("composition-digest.json", COMPOSITION_DIGEST_JSON),
    ("tool-result-v1.json", TOOL_RESULT_V1_JSON),
    ("emits-events.json", EMITS_EVENTS_JSON),
    ("held-reply-v1.json", HELD_REPLY_V1_JSON),
    ("held-update-v1.json", HELD_UPDATE_V1_JSON),
    ("late-results.json", LATE_RESULTS_JSON),
    ("reply-deadline.json", REPLY_DEADLINE_JSON),
    ("role-describe.json", ROLE_DESCRIBE_JSON),
    ("schema-digest.json", SCHEMA_DIGEST_JSON),
    ("schema-pin.json", SCHEMA_PIN_JSON),
    ("withdraw-answers.json", WITHDRAW_ANSWERS_JSON),
    ("withdraw-requests.json", WITHDRAW_REQUESTS_JSON),
    ("user-commands.json", USER_COMMANDS_JSON),
    ("reply-shape.json", REPLY_SHAPE_JSON),
    ("presets.json", PRESETS_JSON),
    ("rich-ui-stamp.json", RICH_UI_STAMP_JSON),
    ("views.json", VIEWS_JSON),
    ("view-halves.json", VIEW_HALVES_JSON),
    ("view-revisions.json", VIEW_REVISIONS_JSON),
    ("view-tools.json", VIEW_TOOLS_JSON),
    ("notice-views.json", NOTICE_VIEWS_JSON),
    ("model-visible-size.json", MODEL_VISIBLE_SIZE_JSON),
    ("README.md", README),
    ("reply-custody.json", REPLY_CUSTODY_JSON),
    ("tool-versions.json", TOOL_VERSIONS_JSON),
    ("view-summary.json", VIEW_SUMMARY_JSON),
];

/// `sha256sum` output for every file in [`FILES`].
pub const SHA256SUMS: &str = include_str!("../test-vectors/tool-provider-v1/SHA256SUMS");

/// The contents of the vector file `name`, if it is one of [`FILES`].
pub fn file(name: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, contents)| *contents)
}

#[cfg(test)]
pub(crate) fn load(name: &str) -> serde_json::Value {
    let text = file(name).unwrap_or_else(|| panic!("unknown tool-provider vector: {name}"));
    serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("invalid tool-provider vector {name}: {e}"))
}
