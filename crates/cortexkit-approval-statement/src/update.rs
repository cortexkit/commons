//! One approval to update one or more paired computers.

use serde_json::{json, Map, Value};

use crate::{decimal, ApprovalKey};

pub use crate::settings::CLOCK_SKEW_MS;

/// The `v` of an update statement.
pub const VERSION: &str = "ck-update-consent/v1";
const MAX_COMPUTERS: usize = 32;
const MAX_AGE_MS: u64 = 10 * 60 * 1_000;

/// The plan a paired device approves for one computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    computer: String,
    pairing_id: String,
    plan_digest: String,
}

impl Computer {
    /// `None` unless both `computer` (the static public key) and `plan_digest` are
    /// 64 lowercase hex digits. The digest has no prefix.
    pub fn new(
        computer: impl Into<String>,
        pairing_id: impl Into<String>,
        plan_digest: impl Into<String>,
    ) -> Option<Self> {
        let computer = computer.into();
        let plan_digest = plan_digest.into();
        if !hex_64(&computer) || !hex_64(&plan_digest) {
            return None;
        }
        Some(Self {
            computer,
            pairing_id: pairing_id.into(),
            plan_digest,
        })
    }

    pub fn computer(&self) -> &str {
        &self.computer
    }

    pub fn pairing_id(&self) -> &str {
        &self.pairing_id
    }

    pub fn plan_digest(&self) -> &str {
        &self.plan_digest
    }

    fn parse(value: Value) -> Option<Self> {
        let Value::Object(mut row) = value else {
            return None;
        };
        let computer = take_text(&mut row, "computer")?;
        let pairing_id = take_text(&mut row, "pairing_id")?;
        let plan_digest = take_text(&mut row, "plan_digest")?;
        if !row.is_empty() {
            return None;
        }
        Self::new(computer, pairing_id, plan_digest)
    }
}

/// The contents of an update statement. The named device is a claim until verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    computers: Vec<Computer>,
    device_fingerprint: String,
    issued_at_ms: u64,
}

impl Statement {
    /// Sort the rows by computer. `None` unless there are 1 to 32 distinct computers.
    pub fn new(
        mut computers: Vec<Computer>,
        device_fingerprint: impl Into<String>,
        issued_at_ms: u64,
    ) -> Option<Self> {
        if !valid_count(computers.len()) {
            return None;
        }
        computers.sort_unstable_by(|a, b| a.computer.cmp(&b.computer));
        if has_duplicates(&computers) {
            return None;
        }
        Some(Self {
            computers,
            device_fingerprint: device_fingerprint.into(),
            issued_at_ms,
        })
    }

    pub fn computers(&self) -> &[Computer] {
        &self.computers
    }

    pub fn device_fingerprint(&self) -> &str {
        &self.device_fingerprint
    }

    pub fn issued_at_ms(&self) -> u64 {
        self.issued_at_ms
    }

    /// `None` unless these are exactly the canonical bytes of an update statement.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut fields: Map<String, Value> = serde_json::from_slice(bytes).ok()?;
        // Check the encoding before taking the fields. Re-encoding also detects
        // duplicate JSON members, which the map itself cannot retain.
        if serde_jcs::to_vec(&fields).ok()? != bytes {
            return None;
        }
        let Value::Array(computers) = fields.remove("computers")? else {
            return None;
        };
        if !valid_count(computers.len()) {
            return None;
        }
        let computers = computers
            .into_iter()
            .map(Computer::parse)
            .collect::<Option<Vec<_>>>()?;
        if computers
            .windows(2)
            .any(|pair| pair[0].computer > pair[1].computer)
        {
            return None;
        }
        if has_duplicates(&computers) {
            return None;
        }
        let device_fingerprint = take_text(&mut fields, "device_fingerprint")?;
        let issued_at_ms = decimal(&take_text(&mut fields, "issued_at_ms")?)?;
        if take_text(&mut fields, "v")? != VERSION || !fields.is_empty() {
            return None;
        }
        Some(Self {
            computers,
            device_fingerprint,
            issued_at_ms,
        })
    }

    /// The bytes that the device signs.
    pub fn to_bytes(&self) -> Vec<u8> {
        let computers: Vec<_> = self
            .computers
            .iter()
            .map(|row| {
                json!({
                    "computer": row.computer,
                    "pairing_id": row.pairing_id,
                    "plan_digest": row.plan_digest,
                })
            })
            .collect();
        serde_jcs::to_vec(&json!({
            "computers": computers,
            "device_fingerprint": self.device_fingerprint,
            "issued_at_ms": self.issued_at_ms.to_string(),
            "v": VERSION,
        }))
        .expect("an update statement always has a canonical form")
    }
}

fn take_text(fields: &mut Map<String, Value>, name: &str) -> Option<String> {
    match fields.remove(name)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn hex_64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_count(count: usize) -> bool {
    (1..=MAX_COMPUTERS).contains(&count)
}

// The rows must already be sorted so that any equal keys are adjacent.
fn has_duplicates(computers: &[Computer]) -> bool {
    computers
        .windows(2)
        .any(|pair| pair[0].computer == pair[1].computer)
}

/// What the receiving computer expects, from its own plan and list of approvers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Asked<'a> {
    /// This computer's static public key, 64 lowercase hex digits.
    pub computer: &'a str,
    pub pairing_id: &'a str,
    pub plan_digest: &'a str,
    pub device_fingerprint: &'a str,
    /// Unix milliseconds. Use `None` only for the identical, already accepted
    /// statement, with the accepted plan digest rather than a new plan.
    pub now_ms: Option<u64>,
}

impl<'a> Asked<'a> {
    pub fn new(
        computer: &'a str,
        pairing_id: &'a str,
        plan_digest: &'a str,
        device_fingerprint: &'a str,
        now_ms: Option<u64>,
    ) -> Self {
        Self {
            computer,
            pairing_id,
            plan_digest,
            device_fingerprint,
            now_ms,
        }
    }
}

/// What the signing device approved for the receiving computer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Approval {
    pub plan_digest: String,
    pub device_fingerprint: String,
    pub issued_at_ms: u64,
}

/// The first check that an update approval fails, in the order in which they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// Wrong statement form, signature, or signing device.
    BadApproval,
    /// No row for this computer, or the row names a different pairing.
    WrongRow,
    /// The statement was signed too long ago or too far ahead.
    ApprovalExpired,
    /// This computer's plan is not the one the device signed.
    PlanStale,
}

impl Refusal {
    /// The refusal code to return to the caller of the update operation.
    pub const fn code(self) -> &'static str {
        match self {
            Self::BadApproval | Self::WrongRow => "bad_approval",
            Self::ApprovalExpired => "approval_expired",
            Self::PlanStale => "plan_stale",
        }
    }
}

/// Check the statement and signature, this computer's row, the time, then the plan.
/// `key` must be the caller's trusted approval key for the device and pairing in
/// `asked`; the statement's device name is not itself proof of that identity.
pub fn verify_approval(
    statement: &[u8],
    signature: &[u8],
    asked: &Asked<'_>,
    key: &ApprovalKey,
) -> Result<Approval, Refusal> {
    let read = Statement::parse(statement).ok_or(Refusal::BadApproval)?;
    if !key.verifies(statement, signature) || read.device_fingerprint != asked.device_fingerprint {
        return Err(Refusal::BadApproval);
    }
    let row = read
        .computers
        .iter()
        .find(|row| row.computer == asked.computer && row.pairing_id == asked.pairing_id)
        .ok_or(Refusal::WrongRow)?;
    if let Some(now) = asked.now_ms {
        let earliest = now.saturating_sub(MAX_AGE_MS + CLOCK_SKEW_MS);
        let latest = now.saturating_add(CLOCK_SKEW_MS);
        if !(earliest..=latest).contains(&read.issued_at_ms) {
            return Err(Refusal::ApprovalExpired);
        }
    }
    if row.plan_digest != asked.plan_digest {
        return Err(Refusal::PlanStale);
    }
    Ok(Approval {
        plan_digest: row.plan_digest.clone(),
        device_fingerprint: read.device_fingerprint,
        issued_at_ms: read.issued_at_ms,
    })
}
