//! Byte-for-byte fixtures for cross-language implementations of the wire contract.

pub const DIR: &str = "fleet-records-v1";
pub const VECTORS_JSON: &str = include_str!("../test-vectors/fleet-records-v1/vectors.json");
pub const README: &str = include_str!("../test-vectors/fleet-records-v1/README.md");
pub const SHA256SUMS: &str = include_str!("../test-vectors/fleet-records-v1/SHA256SUMS");
pub const FILES: &[(&str, &str)] = &[("vectors.json", VECTORS_JSON), ("README.md", README)];
