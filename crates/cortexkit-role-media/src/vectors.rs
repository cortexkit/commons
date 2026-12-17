//! Byte-for-byte shared vectors. Large payloads use the recipes in README.md.

pub const FILES: &[(&str, &str)] = &[
    (
        "README.md",
        include_str!("../test-vectors/media-v1/README.md"),
    ),
    (
        "attribution.json",
        include_str!("../test-vectors/media-v1/attribution.json"),
    ),
    (
        "budget-usage.json",
        include_str!("../test-vectors/media-v1/budget-usage.json"),
    ),
    (
        "budgets.json",
        include_str!("../test-vectors/media-v1/budgets.json"),
    ),
    (
        "call-usage.json",
        include_str!("../test-vectors/media-v1/call-usage.json"),
    ),
    (
        "chunks.json",
        include_str!("../test-vectors/media-v1/chunks.json"),
    ),
    (
        "describe.json",
        include_str!("../test-vectors/media-v1/describe.json"),
    ),
    (
        "gemini-live.json",
        include_str!("../test-vectors/media-v1/gemini-live.json"),
    ),
    (
        "hand-off.json",
        include_str!("../test-vectors/media-v1/hand-off.json"),
    ),
    (
        "job-shapes.json",
        include_str!("../test-vectors/media-v1/job-shapes.json"),
    ),
    (
        "kinds.json",
        include_str!("../test-vectors/media-v1/kinds.json"),
    ),
    (
        "packs.json",
        include_str!("../test-vectors/media-v1/packs.json"),
    ),
    (
        "realtime-spend-limit.json",
        include_str!("../test-vectors/media-v1/realtime-spend-limit.json"),
    ),
    (
        "realtime.json",
        include_str!("../test-vectors/media-v1/realtime.json"),
    ),
    (
        "refusals.json",
        include_str!("../test-vectors/media-v1/refusals.json"),
    ),
    (
        "spend-limit.json",
        include_str!("../test-vectors/media-v1/spend-limit.json"),
    ),
    (
        "trim-bias.json",
        include_str!("../test-vectors/media-v1/trim-bias.json"),
    ),
    (
        "usage-feed.json",
        include_str!("../test-vectors/media-v1/usage-feed.json"),
    ),
    (
        "usage.json",
        include_str!("../test-vectors/media-v1/usage.json"),
    ),
];
pub const SHA256SUMS: &str = include_str!("../test-vectors/media-v1/SHA256SUMS");

pub fn file(name: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, contents)| *contents)
}
