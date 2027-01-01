//! Validated, platform-independent wire types for CortexKit module diagnostics.
//!
//! # Document boundary
//!
//! [`CheckOutput::decode`], [`FixOutput::decode`] and [`Manifest::decode`] take
//! `&[u8]` and return the decoded document or a [`DecodeError`]. Its `as_str()`
//! and `Display` expose only the first failing stage code. [`MAX_OUTPUT_BYTES`]
//! includes trailing JSON whitespace. The document types implement `Serialize`;
//! use the explicit decoders, not generic deserialization, for untrusted input.
//!
//! # Constructing and inspecting findings
//!
//! - [`FindingId`] and [`ModuleId`] provide `new(id)`, `FromStr`, `as_str()` and
//!   `Display`. Both validate the grammar and reject secret patterns.
//! - [`Evidence::new`] takes a name and an [`EvidenceValue`]. Inspect it with
//!   `name()`, `kind()` (an [`EvidenceKind`]), and `value()`; `EvidenceValue`
//!   also has `kind()`. A path value includes a [`PathCategory`].
//! - [`Fix::none`] takes `needs_stop`. [`Fix::safe`] and [`Fix::risky`] take
//!   `(&FindingId, needs_stop, Vec<String>, timeout_ms: u64)` and compute a
//!   plan. Getters are `class()` (a [`FixClass`]), `needs_stop()` and `plan()`.
//!   [`Plan::new`] takes `(&FindingId, Vec<String>, needs_stop, FixClass,
//!   timeout_ms)`; its getters are `steps()`, `digest()` and `timeout_ms()`.
//! - [`Finding::new`] takes `(FindingId, Severity, summary, Vec<Evidence>, Fix)`.
//!   Its getters are `id()`, `severity()`, `summary()`, `evidence()` and `fix()`.
//!   [`CheckOutput::new`] takes `Vec<Finding>`, read with `findings()`.
//! - A finding can also carry a longer explanation (`with_detail(text)`), commands
//!   for a person to read and type (`with_commands(Vec<String>)`; nothing runs
//!   them) and the name of a setup step (`with_setup_step(SetupStepId)`). Read
//!   them with `detail()`, `indented_detail(indent)`, `commands()` and
//!   `setup_step()`. The module helper writes them only for a caller that reads
//!   them, so a module can always set them.
//! - [`Finding::with_causes`] adds structured causes for an app to explain in
//!   the person's language. Read them with [`Finding::causes`]. The module
//!   helper writes them only for callers that ask with `causes/v1`.
//! - A [`FixOutput`] is constructed with `fixed()`, `refused(code)` or
//!   `failed(code)`, and optionally `with_evidence(Vec<Evidence>)` and
//!   `with_sentence(text)`. Its getters are `result()` (a [`FixResult`]),
//!   `code()`, `evidence()` and `sentence()`.
//! - [`is_digest`] checks digest syntax. [`plan_digest`] takes `(&FindingId,
//!   &[String], needs_stop, FixClass, timeout_ms)` and computes the bound digest.
//!
//! # Constructing and inspecting manifests
//!
//! - [`LogSource::new`] takes a glob, with getters `dir()`, `glob()` and `format()`.
//! - [`TemplateField::new`] takes a field name, with getters `name()` and `kind()`.
//!   [`field_kind`] derives the kind or returns `None` for an unlisted name.
//! - [`Template::new`] takes `(target, text, Vec<TemplateField>)` with fields
//!   already sorted by name. The id is computed by [`template_id`]. Getters
//!   are `id()`, `target()`, `text()` and `fields()`. `Template::valid_target`
//!   and `Template::valid_text` check text bounds and control characters.
//! - [`Manifest::new`] takes `(ModuleId, repository, Vec<LogSource>,
//!   Vec<Template>)` with templates already sorted by id. The digest is computed
//!   by [`templates_digest`]. Getters are `module_id()`, `repository()`, `logs()`,
//!   `templates()` and `templates_digest()`. [`Manifest::to_canonical_bytes`]
//!   produces the generator's file bytes with one final LF and checks the limit.
//!
//! [`redact_secrets`] is the shared pattern pass for report strings. It is not
//! a replacement for reviewing free text before publication.
//!
//! `store::Store` (Unix and Windows) lets a check read the SQLite store of a
//! module that isn't running, without changing it or taking its lease.
//!
//! [`build_report`] projects validated doctor results and raw log tails into
//! canonical JSON using a per-report [`ReportContext`] and [`ReportInput`].

pub mod causes;
mod evidence;
mod jcs;
mod manifest;
#[cfg(any(unix, windows))]
pub mod module;
mod output;
#[cfg(any(unix, windows))]
mod progress;
mod report;
mod run_error;
#[cfg(any(unix, windows))]
pub mod runner;
mod secrets;
#[cfg(any(unix, windows))]
pub mod store;
mod wire;

pub use evidence::{Evidence, EvidenceKind, EvidenceValue, PathCategory};
pub use manifest::{
    field_kind, template_id, templates_digest, LogSource, Manifest, Template, TemplateField,
};
pub use output::{
    is_digest, plan_digest, CheckOutput, Finding, FindingId, Fix, FixClass, FixOutput, FixResult,
    ModuleId, Plan, SetupStepId, Severity,
};
pub use report::{build_local_report, build_report, ReportContext, ReportError, ReportInput};
pub use run_error::{Crash, RunError};
pub use secrets::redact_secrets;
pub use wire::{DecodeError, MAX_OUTPUT_BYTES};

/// The published doctor cause list, in canonical JSON.
pub const CAUSES_JSON: &str = include_str!("../causes-cortexkit-doctor.json");

/// How thoroughly the doctor check callback inspects the module's stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The 10-second read-only check.
    Quick,
    /// The 30-minute read-only check, including all quick findings.
    Full,
}

/// Environment variable in which the caller lists, separated by commas, what its
/// decoder reads beyond the original documents.
#[cfg(any(unix, windows))]
const READS_VARIABLE: &str = "CORTEXKIT_DOCTOR_READS";
/// Entry of that list for `detail`, `commands` and `setup_step` in a finding.
#[cfg(any(unix, windows))]
const FINDING_EXTRAS: &str = "finding-extras/v1";
/// Entry for a finding's `causes` member in `CORTEXKIT_DOCTOR_READS`.
#[cfg(any(unix, windows))]
const CAUSES: &str = "causes/v1";
#[cfg(any(unix, windows))]
const FIX_SENTENCE: &str = "fix-sentence/v1";
#[cfg(any(unix, windows))]
const FIX_PROGRESS: &str = "fix-progress/v1";

#[cfg(any(unix, windows))]
const QUICK_CHECK_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
#[cfg(any(unix, windows))]
const FULL_CHECK_LIMIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
#[cfg(any(unix, windows))]
const CONFIRMATION_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);
