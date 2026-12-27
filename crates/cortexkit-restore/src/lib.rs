//! Shared forms for bringing a computer's data back onto another computer.
//!
//! A backup service keeps the run and the person's one confirmation, a command
//! line tool performs the steps, and each module's own program takes its data
//! over. This crate is the one place that knows the documents and lines they
//! exchange. It touches no database and runs nothing by itself:
//!
//! - [`manifest`]: the `restore` member of a module's `release-manifest.json`.
//! - [`folder`]: `restore.json` in a handoff folder, checked paths and digests,
//!   and the `restored.json` lifecycle at the module's first start.
//! - [`call`]: the arguments of a module's `restore` subcommand.
//! - [`answer`]: progress and answer lines on standard output, throttled
//!   progress with an injectable clock, and the reader used by the caller.
//! - [`run`]: `restore.run`, `restore.active` and `restore.here`.
//! - [`plan`]: the canonical RFC 8785 restore plan and its deletion checks.
//!
//! ---
//!
#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod path_rule;

pub mod answer;
pub mod call;
pub mod causes;
pub mod folder;
pub mod manifest;
pub mod plan;
pub mod run;
mod what;
pub use path_rule::check_relative_path;
pub use what::What;

pub(crate) fn is_lower_hex_64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// SHA-256 hex helper shared by documents and plans.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex_lower(&Sha256::digest(bytes))
}
