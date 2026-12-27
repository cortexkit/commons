//! The answer to "Verify it's you" on a paired device.

use std::collections::BTreeMap;

use crate::{canonical, is_canonical, members, ApprovalKey};

/// What the device showed. The caller computes the digest from its own text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question<'a> {
    /// A question to one device. `summary_sha256` is `sha256:<64 hex>` of the exact text.
    Device { summary_sha256: &'a str },
    /// A question that every device may answer.
    AnyDevice { summary_sha256: &'a str },
    /// A question with a full page to read. `review_digest` is 64 hex digits.
    Review {
        scope: Scope,
        review_digest: &'a str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Any,
    Device,
}

/// What the caller asked for, and of whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked<'a> {
    pub question: Question<'a>,
    /// This computer's static public key, 64 lowercase hex digits.
    pub computer: &'a str,
    /// The device whose key is given to [`verify`], and its pairing.
    pub device_fingerprint: &'a str,
    pub pairing_id: &'a str,
    pub request_id: &'a str,
    /// The time from the notice. Whether it has passed is for the caller to check.
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Approve,
    Decline,
}

/// The first check that an answer fails, in the order in which they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// Not an object with exactly the members of this question, all strings.
    Members,
    /// A member has another value than what was asked.
    Value,
    /// Not the canonical form.
    Canonical,
    /// The key didn't sign these bytes.
    Signature,
}

impl Answer {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Decline => "decline",
        }
    }
}

impl Asked<'_> {
    /// The bytes that the device signs for this answer.
    pub fn statement(&self, answer: Answer) -> Vec<u8> {
        canonical(&self.members(answer))
    }

    fn members(&self, answer: Answer) -> BTreeMap<&'static str, String> {
        let (version, digest, scope) = match self.question {
            Question::Device { summary_sha256 } => (
                "cortexkit-operator-presence-v1",
                ("summary_sha256", summary_sha256),
                None,
            ),
            Question::AnyDevice { summary_sha256 } => (
                "cortexkit-operator-presence-any-v1",
                ("summary_sha256", summary_sha256),
                None,
            ),
            Question::Review {
                scope,
                review_digest,
            } => (
                "cortexkit-operator-presence-review-v1",
                ("review_digest", review_digest),
                Some(match scope {
                    Scope::Any => "any",
                    Scope::Device => "device",
                }),
            ),
        };
        let mut members = BTreeMap::from([
            ("answer", answer.as_str().to_owned()),
            ("computer", self.computer.to_owned()),
            ("device_fingerprint", self.device_fingerprint.to_owned()),
            ("expires_at_ms", self.expires_at_ms.to_string()),
            ("pairing_id", self.pairing_id.to_owned()),
            ("request_id", self.request_id.to_owned()),
            ("v", version.to_owned()),
            (digest.0, digest.1.to_owned()),
        ]);
        if let Some(scope) = scope {
            members.insert("scope", scope.to_owned());
        }
        members
    }
}

/// Check a signed answer, a "yes" or a "no". `key` is the one that counts for the device
/// and pairing in `asked`.
pub fn verify(
    statement: &[u8],
    signature: &[u8],
    key: &ApprovalKey,
    asked: &Asked<'_>,
) -> Result<Answer, Refusal> {
    let yes = asked.members(Answer::Approve);
    let names: Vec<&str> = yes.keys().copied().collect();
    let read = members(statement, &names).ok_or(Refusal::Members)?;
    let answer = [Answer::Approve, Answer::Decline]
        .into_iter()
        .find(|answer| read["answer"] == answer.as_str())
        .ok_or(Refusal::Value)?;
    if yes
        .iter()
        .any(|(name, value)| *name != "answer" && read[*name] != *value)
    {
        return Err(Refusal::Value);
    }
    if !is_canonical(statement, &read) {
        return Err(Refusal::Canonical);
    }
    if !key.verifies(statement, signature) {
        return Err(Refusal::Signature);
    }
    Ok(answer)
}
