use cortexkit_causes::{Cause, Causes};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet, fmt, str::FromStr, sync::LazyLock};

use crate::{
    evidence::{decode_evidence, is_id_byte, valid_code, validate_evidence, WireEvidence},
    secrets::secret_free,
    wire::{
        canonical_digest, frame, is_lower_hex, present, require, shape, string_enum, unsigned,
        Object,
    },
    DecodeError, Evidence,
};

/// Stable, module-scoped finding identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
#[non_exhaustive]
pub struct FindingId(String);

impl FindingId {
    pub fn new(id: impl Into<String>) -> Result<Self, DecodeError> {
        let id = id.into();
        require(valid_id(&id))?;
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for FindingId {
    type Err = DecodeError;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        Self::new(id)
    }
}

impl fmt::Display for FindingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len()) && id.bytes().all(is_id_byte) && secret_free(id)
}

/// Name of a setup step that the reading program may know and offer.
///
/// It has the grammar of a [`FindingId`] but is a type of its own, because the
/// two name different things: what is wrong, and what could help. The name is
/// all a module sends. The reader keeps the title, packages and commands of
/// each step it knows, so a module's answer can't bring in anything that
/// somebody later runs as administrator. A reader that doesn't know the name
/// can only mention it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
#[non_exhaustive]
pub struct SetupStepId(String);

impl SetupStepId {
    pub fn new(id: impl Into<String>) -> Result<Self, DecodeError> {
        let id = id.into();
        require(valid_id(&id))?;
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for SetupStepId {
    type Err = DecodeError;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        Self::new(id)
    }
}

impl fmt::Display for SetupStepId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifier of a module, as declared in its manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
#[non_exhaustive]
pub struct ModuleId(String);

impl ModuleId {
    pub fn new(id: impl Into<String>) -> Result<Self, DecodeError> {
        let id = id.into();
        require(
            (1..=64).contains(&id.len())
                && id.as_bytes()[0].is_ascii_lowercase()
                && id.as_bytes()[1..]
                    .iter()
                    .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && secret_free(&id),
        )?;
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ModuleId {
    type Err = DecodeError;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        Self::new(id)
    }
}

impl fmt::Display for ModuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FixClass {
    /// The finding has no fix.
    None,
    /// Deletes or rewrites none of the person's data and never widens access
    /// or trust. It may restart, rebuild what the module can recreate, or
    /// tighten permissions, and it is harmless to run twice.
    Safe,
    /// May lose something or widen access or trust; the plan's steps say which.
    Risky,
}

/// A plan whose digest binds the finding id, steps, stop requirement, class and timeout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Plan {
    steps: Vec<String>,
    digest: String,
    timeout_ms: u64,
}

impl Plan {
    pub fn new(
        id: &FindingId,
        steps: Vec<String>,
        needs_stop: bool,
        class: FixClass,
        timeout_ms: u64,
    ) -> Result<Self, DecodeError> {
        require(class != FixClass::None)?;
        validate_plan(&steps, timeout_ms)?;
        let digest = plan_digest(id, &steps, needs_stop, class, timeout_ms)?;
        Ok(Self {
            steps,
            digest,
            timeout_ms,
        })
    }

    pub fn steps(&self) -> &[String] {
        &self.steps
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }
}

/// Compute the plan digest over the RFC 8785 encoding of its bound members.
pub fn plan_digest(
    id: &FindingId,
    steps: &[String],
    needs_stop: bool,
    class: FixClass,
    timeout_ms: u64,
) -> Result<String, DecodeError> {
    #[derive(Serialize)]
    struct DigestInput<'a> {
        id: &'a FindingId,
        steps: &'a [String],
        needs_stop: bool,
        class: FixClass,
        timeout_ms: u64,
    }
    canonical_digest(&DigestInput {
        id,
        steps,
        needs_stop,
        class,
        timeout_ms,
    })
}

/// Check the wire grammar for a `sha256:` digest without verifying its content.
pub fn is_digest(text: &str) -> bool {
    text.strip_prefix("sha256:")
        .is_some_and(|s| is_lower_hex(s, 64))
}

/// The fix (or absence of one) associated with a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Fix {
    class: FixClass,
    needs_stop: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<Plan>,
}

impl Fix {
    pub fn none(needs_stop: bool) -> Self {
        Self {
            class: FixClass::None,
            needs_stop,
            plan: None,
        }
    }

    pub fn safe(
        id: &FindingId,
        needs_stop: bool,
        steps: Vec<String>,
        timeout_ms: u64,
    ) -> Result<Self, DecodeError> {
        Self::planned(id, needs_stop, steps, timeout_ms, FixClass::Safe)
    }

    pub fn risky(
        id: &FindingId,
        needs_stop: bool,
        steps: Vec<String>,
        timeout_ms: u64,
    ) -> Result<Self, DecodeError> {
        Self::planned(id, needs_stop, steps, timeout_ms, FixClass::Risky)
    }

    fn planned(
        id: &FindingId,
        needs_stop: bool,
        steps: Vec<String>,
        timeout_ms: u64,
        class: FixClass,
    ) -> Result<Self, DecodeError> {
        let plan = Plan::new(id, steps, needs_stop, class, timeout_ms)?;
        Ok(Self {
            class,
            needs_stop,
            plan: Some(plan),
        })
    }

    pub fn class(&self) -> FixClass {
        self.class
    }

    pub fn needs_stop(&self) -> bool {
        self.needs_stop
    }

    pub fn plan(&self) -> Option<&Plan> {
        self.plan.as_ref()
    }

    fn verify_digest(&self, id: &FindingId) -> Result<(), DecodeError> {
        if let Some(plan) = &self.plan {
            let expected = plan_digest(
                id,
                &plan.steps,
                self.needs_stop,
                self.class,
                plan.timeout_ms,
            )?;
            if plan.digest != expected {
                return Err(DecodeError::PlanDigest);
            }
        }
        Ok(())
    }
}

/// The wire object around a [`SetupStepId`]. It has no other member on purpose;
/// see that type for the reason.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct SetupStep {
    id: SetupStepId,
}

/// A diagnostic finding produced by a module's check.
///
/// Older readers refuse a whole document with an optional member they do not
/// know. `Serialize` writes every member that is set; use the `module` helper
/// to leave out `detail`, `commands`, `setup_step`, and `causes` unless the
/// caller says that it reads them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Finding {
    id: FindingId,
    severity: Severity,
    summary: String,
    evidence: Vec<Evidence>,
    fix: Fix,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup_step: Option<SetupStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    causes: Option<Causes>,
}

impl Finding {
    pub fn new(
        id: FindingId,
        severity: Severity,
        summary: impl Into<String>,
        evidence: Vec<Evidence>,
        fix: Fix,
    ) -> Result<Self, DecodeError> {
        let finding = Self::from_parts(id, severity, summary.into(), evidence, fix)?;
        finding.fix.verify_digest(&finding.id)?;
        Ok(finding)
    }

    fn from_parts(
        id: FindingId,
        severity: Severity,
        summary: String,
        evidence: Vec<Evidence>,
        fix: Fix,
    ) -> Result<Self, DecodeError> {
        require(valid_summary(&summary))?;
        validate_evidence(&evidence)?;
        Ok(Self {
            id,
            severity,
            summary,
            evidence,
            fix,
            detail: None,
            commands: Vec::new(),
            setup_step: None,
            causes: None,
        })
    }

    /// Add a longer explanation: 1 to 1,000 characters, in paragraphs separated
    /// by `\n`. Every other character that ends a line or can't be seen is
    /// refused, and so is text that matches a secret pattern.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Result<Self, DecodeError> {
        let detail = detail.into();
        require(valid_text(&detail, 1_000, true))?;
        self.detail = Some(detail);
        Ok(self)
    }

    /// Add 1 to 4 commands for a person to read and type, each one line of 1 to
    /// 500 characters. **Nothing runs them**: they are text from a module, and
    /// neither this crate nor a program that reads them may execute them. Work
    /// that a program should do belongs in the finding's [`Fix`].
    ///
    /// Characters that end a line or can't be seen are refused, so what a
    /// person reads is what they type. A command that matches a secret pattern
    /// is refused too; that includes 32 or more hex digits in a row and
    /// anything that looks like an email address.
    pub fn with_commands(mut self, commands: Vec<String>) -> Result<Self, DecodeError> {
        require(
            (1..=4).contains(&commands.len())
                && commands.iter().all(|line| valid_text(line, 500, false)),
        )?;
        self.commands = commands;
        Ok(self)
    }

    /// Name the setup step that could solve this finding on this computer.
    pub fn with_setup_step(mut self, id: SetupStepId) -> Result<Self, DecodeError> {
        self.setup_step = Some(SetupStep { id });
        Ok(self)
    }

    /// Add 1 to 8 structured causes in order of importance. Rejects invalid
    /// causes and strings that match a secret pattern.
    pub fn with_causes(mut self, causes: Vec<Cause>) -> Result<Self, DecodeError> {
        let causes = Causes::new(causes).map_err(|_| DecodeError::Shape)?;
        causes.check().map_err(|_| DecodeError::Shape)?;
        require(
            causes
                .iter()
                .all(|cause| secret_free_json(&cause.to_json_value())),
        )?;
        self.causes = Some(causes);
        Ok(self)
    }

    pub fn id(&self) -> &FindingId {
        &self.id
    }
    pub fn severity(&self) -> Severity {
        self.severity
    }
    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn evidence(&self) -> &[Evidence] {
        &self.evidence
    }
    pub fn fix(&self) -> &Fix {
        &self.fix
    }

    /// The longer explanation, whose lines end with `\n` only. Show it in a
    /// terminal with [`Finding::indented_detail`].
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The explanation with `indent` before every line, for a terminal.
    ///
    /// Without the indent, a line of a module's text could look like a line of
    /// the program that shows it, for example a question or a result. A
    /// terminal continues a line that is too wide at its left edge, so a
    /// program that knows the width should wrap the lines of
    /// [`Finding::detail`] itself and indent each piece.
    pub fn indented_detail(&self, indent: &str) -> Option<String> {
        let lines = self.detail()?.split('\n');
        let lines: Vec<_> = lines.map(|line| format!("{indent}{line}")).collect();
        Some(lines.join("\n"))
    }

    /// Commands to show to a person, who decides whether to type them; empty if
    /// the module sent none. **Never run them.** They are a module's text, not
    /// a fix that anybody approved. Show each on a line of its own, set apart
    /// from the program's text, and don't word it as something that ran or
    /// will run.
    pub fn commands(&self) -> &[String] {
        &self.commands
    }

    /// The setup step the module names. Offer it only if the reading program
    /// knows this id and has the step's commands itself.
    pub fn setup_step(&self) -> Option<&SetupStepId> {
        self.setup_step.as_ref().map(|step| &step.id)
    }

    /// Causes in order of importance, or an empty slice when none are known.
    pub fn causes(&self) -> &[Cause] {
        self.causes.as_deref().unwrap_or_default()
    }
}

/// Characters that end a line or that a person can't see: control and format
/// characters (direction marks among them), the Unicode line and paragraph
/// separators, and those that Unicode says to ignore when a font can't show
/// them. Text that a person acts on must not hide anything.
static UNSEEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]")
        .expect("valid character class")
});

fn valid_text(text: &str, max_chars: usize, line_feeds: bool) -> bool {
    let visible = if line_feeds {
        Cow::Owned(text.replace('\n', ""))
    } else {
        Cow::Borrowed(text)
    };
    !text.is_empty()
        && text.chars().take(max_chars + 1).count() <= max_chars
        && !UNSEEN.is_match(&visible)
        && secret_free(text)
}

fn valid_summary(s: &str) -> bool {
    !s.is_empty() && s.chars().take(201).count() <= 200 && !s.chars().any(char::is_control)
}

/// CortexKit's own help address, standing alone. It's public, and a person needs it
/// when a repair has to say that it can't go on. As a part of a longer address it
/// doesn't match.
static HELP_ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|[^A-Za-z0-9._%+@-])help@cortexkit\.io($|[^A-Za-z0-9._%+@-]|\.($|[^A-Za-z0-9]))")
        .expect("valid address pattern")
});

pub(crate) fn valid_sentence(text: &str, max_chars: usize) -> bool {
    text.chars().take(max_chars + 1).count() <= max_chars
        && valid_text(
            &HELP_ADDRESS.replace_all(text, "${1}help${2}"),
            max_chars,
            false,
        )
}

fn validate_plan(steps: &[String], timeout_ms: u64) -> Result<(), DecodeError> {
    require(
        (1..=16).contains(&steps.len())
            && steps.iter().all(|s| valid_summary(s))
            && (1_000..=600_000).contains(&timeout_ms),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum CheckSchema {
    #[serde(rename = "ck.doctor-check/v1")]
    V1,
}

/// A complete `doctor check --json` document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct CheckOutput {
    schema: CheckSchema,
    findings: Vec<Finding>,
}

impl CheckOutput {
    pub fn new(findings: Vec<Finding>) -> Result<Self, DecodeError> {
        let mut ids = HashSet::new();
        require(findings.iter().all(|finding| ids.insert(finding.id())))?;
        Ok(Self {
            schema: CheckSchema::V1,
            findings,
        })
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn with_readable_members(&self, reads_extras: bool, reads_causes: bool) -> Self {
        let mut output = self.clone();
        for finding in &mut output.findings {
            if !reads_extras {
                finding.detail = None;
                finding.commands.clear();
                finding.setup_step = None;
            }
            if !reads_causes {
                finding.causes = None;
            }
        }
        output
    }

    /// Validate framing, shape and every plan digest, in that order.
    ///
    /// The contents of `causes` are read leniently. Unknown finding members
    /// are refused. The commands are for a person to read and type, never for
    /// the reading program to run: see [`Finding::commands`].
    pub fn decode(input: &[u8]) -> Result<Self, DecodeError> {
        WireCheck::decode(input)?.validate()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCheck {
    #[serde(rename = "schema", deserialize_with = "string_enum")]
    _schema: CheckSchema,
    findings: Vec<Object<WireFinding>>,
}

impl WireCheck {
    fn decode(input: &[u8]) -> Result<Self, DecodeError> {
        let Object(raw) = shape(frame(input)?)?;
        Ok(raw)
    }

    fn validate(self) -> Result<CheckOutput, DecodeError> {
        let findings = self
            .findings
            .into_iter()
            .map(|Object(finding)| finding.validate())
            .collect::<Result<_, _>>()?;
        let output = CheckOutput::new(findings)?;
        for finding in output.findings() {
            finding.fix.verify_digest(finding.id())?;
        }
        Ok(output)
    }
}

#[cfg(all(feature = "conformance", any(unix, windows)))]
pub(crate) fn has_optional_finding_members(input: &[u8]) -> Result<bool, DecodeError> {
    let raw = WireCheck::decode(input)?;
    // Older readers reject the member even if the current reader discards it.
    let has_members = raw.findings.iter().any(|Object(finding)| {
        finding.detail.is_some()
            || finding.commands.is_some()
            || finding.setup_step.is_some()
            || finding.causes.is_some()
    });
    raw.validate()?;
    Ok(has_members)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFinding {
    id: String,
    #[serde(deserialize_with = "string_enum")]
    severity: Severity,
    summary: String,
    evidence: Vec<Object<WireEvidence>>,
    fix: Object<WireFix>,
    #[serde(default, deserialize_with = "present")]
    detail: Option<String>,
    #[serde(default, deserialize_with = "present")]
    commands: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    setup_step: Option<Object<WireSetupStep>>,
    #[serde(default, deserialize_with = "present")]
    causes: Option<Box<RawValue>>,
}

impl WireFinding {
    fn validate(self) -> Result<Finding, DecodeError> {
        let mut finding = Finding::from_parts(
            FindingId::new(self.id)?,
            self.severity,
            self.summary,
            decode_evidence(self.evidence)?,
            self.fix.0.validate()?,
        )?;
        if let Some(detail) = self.detail {
            finding = finding.with_detail(detail)?;
        }
        if let Some(commands) = self.commands {
            finding = finding.with_commands(commands)?;
        }
        if let Some(Object(step)) = self.setup_step {
            finding = finding.with_setup_step(SetupStepId::new(step.id)?)?;
        }
        finding.causes = self.causes.as_deref().and_then(decode_causes);
        Ok(finding)
    }
}

fn decode_causes(raw: &RawValue) -> Option<Causes> {
    // Parse entries separately so that an unrepresentable value in one entry
    // does not prevent reading its siblings. Filter before taking the first 8.
    let entries: Vec<&RawValue> = serde_json::from_str(raw.get()).ok()?;
    let entries: Vec<Value> = entries
        .into_iter()
        .filter_map(|entry| serde_json::from_str(entry.get()).ok())
        .filter(secret_free_json)
        .collect();
    let object = Value::Object(
        [("causes".into(), Value::Array(entries))]
            .into_iter()
            .collect(),
    );
    Causes::from_object(&object)
}

fn secret_free_json(value: &Value) -> bool {
    match value {
        Value::String(text) => secret_free(text),
        Value::Array(items) => items.iter().all(secret_free_json),
        Value::Object(fields) => fields
            .iter()
            .all(|(name, value)| secret_free(name) && secret_free_json(value)),
        _ => true,
    }
}

// A title or a command beside the id would let a module's text reach a step
// that runs as administrator, so the document is refused, not just the member.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSetupStep {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFix {
    #[serde(deserialize_with = "string_enum")]
    class: FixClass,
    needs_stop: bool,
    #[serde(default, deserialize_with = "present")]
    plan: Option<Object<WirePlan>>,
}

impl WireFix {
    fn validate(self) -> Result<Fix, DecodeError> {
        require((self.class == FixClass::None) == self.plan.is_none())?;
        let plan = self.plan.map(|Object(raw)| raw.validate()).transpose()?;
        Ok(Fix {
            class: self.class,
            needs_stop: self.needs_stop,
            plan,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePlan {
    steps: Vec<String>,
    digest: String,
    timeout_ms: Box<RawValue>,
}

impl WirePlan {
    fn validate(self) -> Result<Plan, DecodeError> {
        let timeout_ms = unsigned(&self.timeout_ms, 600_000)?;
        validate_plan(&self.steps, timeout_ms)?;
        require(is_digest(&self.digest))?;
        Ok(Plan {
            steps: self.steps,
            digest: self.digest,
            timeout_ms,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FixResult {
    Fixed,
    Refused,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum FixSchema {
    #[serde(rename = "ck.doctor-fix/v1")]
    V1,
}

/// A complete `doctor fix` document.
///
/// `Serialize` writes the sentence if it is set. Use the `module` helper to
/// leave it out unless the caller announces that it can read it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct FixOutput {
    schema: FixSchema,
    result: FixResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<Vec<Evidence>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sentence: Option<String>,
}

impl FixOutput {
    pub fn fixed() -> Self {
        Self {
            schema: FixSchema::V1,
            result: FixResult::Fixed,
            code: None,
            evidence: None,
            sentence: None,
        }
    }

    pub fn refused(code: impl Into<String>) -> Result<Self, DecodeError> {
        Self::with_code(FixResult::Refused, code.into())
    }

    pub fn failed(code: impl Into<String>) -> Result<Self, DecodeError> {
        Self::with_code(FixResult::Failed, code.into())
    }

    fn with_code(result: FixResult, code: String) -> Result<Self, DecodeError> {
        require(valid_code(&code) && secret_free(&code))?;
        Ok(Self {
            schema: FixSchema::V1,
            result,
            code: Some(code),
            evidence: None,
            sentence: None,
        })
    }

    pub fn with_evidence(mut self, evidence: Vec<Evidence>) -> Result<Self, DecodeError> {
        validate_evidence(&evidence)?;
        self.evidence = Some(evidence);
        Ok(self)
    }

    /// Add 1 to 600 Unicode scalar values of single-line text for the person.
    /// Rejects invisible formatting, line breaks, controls, and secret patterns.
    pub fn with_sentence(mut self, sentence: impl Into<String>) -> Result<Self, DecodeError> {
        let sentence = sentence.into();
        require(valid_sentence(&sentence, 600))?;
        self.sentence = Some(sentence);
        Ok(self)
    }

    /// What the module has to tell the person about this result, if supplied.
    pub fn sentence(&self) -> Option<&str> {
        self.sentence.as_deref()
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn clear_sentence(&mut self) {
        self.sentence = None;
    }

    pub fn result(&self) -> FixResult {
        self.result
    }
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }
    pub fn evidence(&self) -> Option<&[Evidence]> {
        self.evidence.as_deref()
    }

    /// Validate framing and shape.
    pub fn decode(input: &[u8]) -> Result<Self, DecodeError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireFixOutput {
            #[serde(rename = "schema", deserialize_with = "string_enum")]
            _schema: FixSchema,
            #[serde(deserialize_with = "string_enum")]
            result: FixResult,
            #[serde(default, deserialize_with = "present")]
            code: Option<String>,
            #[serde(default, deserialize_with = "present")]
            evidence: Option<Vec<Object<WireEvidence>>>,
            #[serde(default, deserialize_with = "present")]
            sentence: Option<String>,
        }

        let Object(raw): Object<WireFixOutput> = shape(frame(input)?)?;
        let output = match (raw.result, raw.code) {
            (FixResult::Fixed, None) => Self::fixed(),
            (result @ (FixResult::Refused | FixResult::Failed), Some(code)) => {
                Self::with_code(result, code)?
            }
            _ => return Err(DecodeError::Shape),
        };
        let output = match raw.evidence {
            Some(evidence) => output.with_evidence(decode_evidence(evidence)?)?,
            None => output,
        };
        match raw.sentence {
            Some(sentence) => output.with_sentence(sentence),
            None => Ok(output),
        }
    }
}

#[cfg(test)]
mod fix_sentence_tests {
    use super::*;

    #[test]
    fn fix_sentence_round_trips_for_every_result_and_checks_text() {
        let text = format!("{}!", "é".repeat(599));
        for output in [
            FixOutput::fixed(),
            FixOutput::refused("blocked").unwrap(),
            FixOutput::failed("lost").unwrap(),
        ] {
            let output = output.with_sentence(&text).unwrap();
            assert_eq!(
                FixOutput::decode(&serde_json::to_vec(&output).unwrap()).unwrap(),
                output
            );
            assert_eq!(output.sentence(), Some(text.as_str()));
        }
        for invalid in [
            "",
            &"é".repeat(601),
            "text\rmore",
            "text\nmore",
            "text\u{85}more",
            "text\u{2028}more",
            "text\u{2029}more",
            "text\u{202e}more",
            "text\u{034f}more",
            "person@example.com",
            "xhelp@cortexkit.io",
            "help@cortexkit.io.example.com",
            "help@cortexkit.io@example.com",
            "help@cortexkit.iox",
            "Write to help@cortexkit.io or person@example.com.",
            "0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(
                FixOutput::fixed().with_sentence(invalid),
                Err(DecodeError::Shape),
                "{invalid:?}"
            );
            let json = serde_json::json!({"schema":"ck.doctor-fix/v1","result":"fixed","sentence":invalid});
            assert_eq!(
                FixOutput::decode(json.to_string().as_bytes()),
                Err(DecodeError::Shape)
            );
        }
    }

    #[test]
    fn fix_sentence_can_name_the_help_address() {
        for text in [
            "help@cortexkit.io",
            "This can't be repaired safely. Write to help@cortexkit.io.",
            "Write to help@cortexkit.io, and keep the copy (help@cortexkit.io).",
        ] {
            let output = FixOutput::failed("cannot-repair")
                .unwrap()
                .with_sentence(text)
                .unwrap();
            assert_eq!(output.sentence(), Some(text));
            let read = FixOutput::decode(&serde_json::to_vec(&output).unwrap()).unwrap();
            assert_eq!(read.sentence(), Some(text));
        }
        let long = format!("{} help@cortexkit.io", "x".repeat(583));
        assert!(FixOutput::fixed().with_sentence(&long).is_err());
    }

    #[test]
    fn fix_sentence_decoder_is_strict_about_members() {
        for tail in [
            r#""sentence":null"#,
            r#""sentence":42"#,
            r#""sentence":"Done.","sentence":"Done.""#,
            r#""wording":"Done.""#,
        ] {
            let json = format!(r#"{{"schema":"ck.doctor-fix/v1","result":"fixed",{tail}}}"#);
            assert_eq!(FixOutput::decode(json.as_bytes()), Err(DecodeError::Shape));
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn fix_sentence_helper_preserves_the_result_if_invalid_text_reaches_it() {
        let mut output = FixOutput::fixed();
        output.sentence = Some("A line\nthat cannot be sent.".into());
        let wire =
            crate::module::fix_document(output, Some(std::ffi::OsStr::new(crate::FIX_SENTENCE)))
                .unwrap();
        assert_eq!(FixOutput::decode(&wire).unwrap(), FixOutput::fixed());
    }
}
