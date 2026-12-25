//! Byte-for-byte fixtures for cross-language implementations of the wire contract.

pub const DIR: &str = "fleet-records-v1";
pub const VECTORS_JSON: &str = include_str!("../test-vectors/fleet-records-v1/vectors.json");
/// Cases for one device signature over a list of digests.
pub const LIST_VECTORS_JSON: &str =
    include_str!("../test-vectors/fleet-records-v1/list-vectors.json");
/// Cases for denies, their lifts and the denies that stay in force.
pub const DENY_VECTORS_JSON: &str =
    include_str!("../test-vectors/fleet-records-v1/deny-vectors.json");
/// Cases for grants signed by a tap, with both key lists and the function to call.
pub const TAP_VECTORS_JSON: &str =
    include_str!("../test-vectors/fleet-records-v1/tap-vectors.json");
/// Cases for records that are dated ahead, at the limit of each kind.
pub const AHEAD_VECTORS_JSON: &str =
    include_str!("../test-vectors/fleet-records-v1/ahead-vectors.json");
pub const README: &str = include_str!("../test-vectors/fleet-records-v1/README.md");
pub const SHA256SUMS: &str = include_str!("../test-vectors/fleet-records-v1/SHA256SUMS");

macro_rules! reference_file {
    ($path:literal) => {
        (
            concat!("rfc8785/", $path),
            include_str!(concat!("../test-vectors/fleet-records-v1/rfc8785/", $path)),
        )
    };
}

pub const FILES: &[(&str, &str)] = &[
    ("vectors.json", VECTORS_JSON),
    ("list-vectors.json", LIST_VECTORS_JSON),
    ("deny-vectors.json", DENY_VECTORS_JSON),
    ("tap-vectors.json", TAP_VECTORS_JSON),
    ("ahead-vectors.json", AHEAD_VECTORS_JSON),
    ("README.md", README),
    reference_file!("LICENSE"),
    reference_file!("LICENSE-APACHE-2.0"),
    reference_file!("input/arrays.json"),
    reference_file!("output/arrays.json"),
    reference_file!("input/french.json"),
    reference_file!("output/french.json"),
    reference_file!("input/structures.json"),
    reference_file!("output/structures.json"),
    reference_file!("input/unicode.json"),
    reference_file!("output/unicode.json"),
    reference_file!("input/values.json"),
    reference_file!("output/values.json"),
    reference_file!("input/weird.json"),
    reference_file!("output/weird.json"),
];
