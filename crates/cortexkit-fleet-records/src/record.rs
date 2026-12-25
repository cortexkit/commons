use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{result::ResultRecord, verify::signing_envelope, Refusal, SignError};

pub(crate) const MAX_RECORD: usize = 16 * 1024;
pub(crate) const MAX_PAYLOAD: usize = 64 * 1024;
pub(crate) const MAX_SIGNED_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Kind {
    #[serde(rename = "fleet-grant/v1")]
    Grant,
    #[serde(rename = "fleet-revoke/v1")]
    Revoke,
    #[serde(rename = "fleet-setting/v1")]
    Setting,
    #[serde(rename = "fleet-record-result/v1")]
    Result,
    #[serde(rename = "fleet-deny/v1")]
    Deny,
    #[serde(rename = "fleet-deny-lift/v1")]
    DenyLift,
}

/// A parsed record, not proof that its signature or policy checks passed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
#[non_exhaustive]
pub enum Record {
    #[serde(rename = "fleet-grant/v1")]
    Grant(Grant),
    #[serde(rename = "fleet-revoke/v1")]
    Revoke(Revoke),
    #[serde(rename = "fleet-setting/v1")]
    Setting(Setting),
    #[serde(rename = "fleet-record-result/v1")]
    Result(ResultRecord),
    #[serde(rename = "fleet-deny/v1")]
    Deny(Deny),
    #[serde(rename = "fleet-deny-lift/v1")]
    DenyLift(DenyLift),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub fleet_id: String,
    pub issuer: String,
    pub computers: Computers,
    pub payload_digest: String,
    pub issued_at_ms: u64,
    pub deliver_until_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoke {
    pub id: String,
    pub fleet_id: String,
    pub issuer: String,
    pub computers: Computers,
    pub cancels: Vec<Cancel>,
    pub issued_at_ms: u64,
}

/// Forbids what its detached payload describes, on the computers it names.
///
/// It has no expiry and stays in force until a [`DenyLift`] names it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deny {
    pub id: String,
    pub fleet_id: String,
    pub issuer: String,
    pub computers: Computers,
    pub payload_digest: String,
    pub issued_at_ms: u64,
}

/// Lifts one or more denies, each of them whole. Only a device may sign it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenyLift {
    pub id: String,
    pub fleet_id: String,
    pub issuer: String,
    pub computers: Computers,
    /// 1 to 64 entries in strictly ascending order of `deny_id`.
    pub lifts: Vec<LiftedDeny>,
    /// Must not be earlier than the `issued_at_ms` of a deny it lifts, or it
    /// doesn't count for that deny.
    pub issued_at_ms: u64,
}

/// Names the one deny record that a lift ends.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiftedDeny {
    pub deny_id: String,
    /// The deny's [`Record::canonical_digest`].
    pub deny_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub id: String,
    pub fleet_id: String,
    pub issuer: String,
    pub subject: SettingSubject,
    pub value_digest: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub supersedes: Option<String>,
    pub generation: u64,
    pub issued_at_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingSubject {
    pub guard: String,
    pub key: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Computers {
    Listed(Vec<String>),
    Fleet,
}

impl Serialize for Computers {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Fleet => serializer.serialize_str("fleet"),
            Self::Listed(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Computers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Listed(Vec<String>),
            Word(String),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Listed(ids) => Ok(Self::Listed(ids)),
            Wire::Word(scope) if scope == "fleet" => Ok(Self::Fleet),
            Wire::Word(_) => Err(serde::de::Error::custom("unknown computer scope")),
        }
    }
}

impl Computers {
    fn valid(&self) -> bool {
        match self {
            Self::Listed(ids) => {
                (1..=64).contains(&ids.len())
                    && ids.iter().all(|id| machine_id(id))
                    && ids.windows(2).all(|pair| pair[0] < pair[1])
            }
            Self::Fleet => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "key", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Signer {
    Device { fingerprint: String },
    Computer { box_id: String },
}

impl Signer {
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Device { fingerprint } => hex(fingerprint, 64),
            Self::Computer { box_id } => machine_id(box_id),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Cancel {
    Grant {
        grant_id: String,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        row_key: Option<String>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        action_id: Option<String>,
    },
    Subject {
        subject: String,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        row_key: Option<String>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        action_id: Option<String>,
    },
}

impl Cancel {
    fn valid(&self) -> bool {
        match self {
            Self::Grant { grant_id, .. } => hex(grant_id, 32),
            Self::Subject { subject, .. } => subject
                .split_once(':')
                .is_some_and(|(kind, id)| !kind.is_empty() && !id.is_empty()),
        }
    }
}

pub(crate) fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

pub(crate) fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn machine_id(value: &str) -> bool {
    hex(value, 32)
}

pub(crate) fn canonical_json(bytes: &[u8]) -> bool {
    canonicalize_json(bytes).is_ok_and(|canonical| canonical == bytes)
}

fn canonicalize_json(bytes: &[u8]) -> serde_json::Result<Vec<u8>> {
    // Keep serde_json's default depth limit: the wire format allows at most 127 nested containers.
    serde_jcs::to_vec(&serde_json::from_slice::<Value>(bytes)?)
}

impl Record {
    /// Lowercase SHA-256 hex of [`Self::canonical_bytes`].
    ///
    /// This is the digest that [`crate::signing_input`] signs for a permission
    /// record and the entry to put in [`crate::list_signing_input`] for a
    /// grant, a setting or a lift.
    pub fn canonical_digest(&self) -> Result<String, Refusal> {
        Ok(crate::crypto::sha256_hex(&self.canonical_bytes()?))
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Grant(_) => Kind::Grant,
            Self::Revoke(_) => Kind::Revoke,
            Self::Setting(_) => Kind::Setting,
            Self::Result(_) => Kind::Result,
            Self::Deny(_) => Kind::Deny,
            Self::DenyLift(_) => Kind::DenyLift,
        }
    }

    /// Whether a container for this record carries a detached payload.
    pub(crate) fn has_payload(&self) -> bool {
        matches!(self, Self::Grant(_) | Self::Setting(_) | Self::Deny(_))
    }

    /// Validates the shape and emits the canonical record bytes.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Refusal> {
        self.validate()?;
        let bytes = serde_jcs::to_vec(self).map_err(|_| Refusal::RecordInvalid)?;
        if bytes.len() > MAX_RECORD {
            return Err(Refusal::RecordInvalid);
        }
        Ok(bytes)
    }

    /// Decodes a bare record, without making any claims about who signed it.
    pub fn decode(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() > MAX_RECORD {
            return Err(Refusal::RecordInvalid);
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Refusal::RecordInvalid)?;
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or(Refusal::RecordInvalid)?;
        if !matches!(
            kind,
            "fleet-grant/v1"
                | "fleet-revoke/v1"
                | "fleet-setting/v1"
                | "fleet-record-result/v1"
                | "fleet-deny/v1"
                | "fleet-deny-lift/v1"
        ) {
            return Err(if canonical_json(bytes) {
                Refusal::KindUnexpected
            } else {
                Refusal::RecordNotCanonical
            });
        }
        // Deserialize from the original bytes so duplicate typed fields are rejected.
        let record: Self = serde_json::from_slice(bytes).map_err(|_| Refusal::RecordInvalid)?;
        if record.canonical_bytes()? != bytes {
            return Err(Refusal::RecordNotCanonical);
        }
        Ok(record)
    }

    fn validate(&self) -> Result<(), Refusal> {
        let valid = match self {
            Self::Grant(grant) => {
                hex(&grant.id, 32)
                    && grant.computers.valid()
                    && hex(&grant.payload_digest, 64)
                    && grant.issued_at_ms <= MAX_SIGNED_INTEGER
                    && grant.deliver_until_ms <= MAX_SIGNED_INTEGER
                    && grant.deliver_until_ms >= grant.issued_at_ms
            }
            Self::Revoke(revoke) => {
                hex(&revoke.id, 32)
                    && revoke.computers.valid()
                    && (1..=64).contains(&revoke.cancels.len())
                    && revoke.cancels.iter().all(Cancel::valid)
                    && revoke.issued_at_ms <= MAX_SIGNED_INTEGER
            }
            Self::Setting(setting) => {
                let chain = match &setting.supersedes {
                    None => setting.generation == 1,
                    Some(id) => hex(id, 32) && id != &setting.id && setting.generation > 1,
                };
                hex(&setting.id, 32)
                    && chain
                    && hex(&setting.value_digest, 64)
                    && setting.issued_at_ms <= MAX_SIGNED_INTEGER
                    && setting.generation <= MAX_SIGNED_INTEGER
            }
            Self::Result(result) => result.valid(),
            Self::Deny(deny) => {
                hex(&deny.id, 32)
                    && deny.computers.valid()
                    && hex(&deny.payload_digest, 64)
                    && deny.issued_at_ms <= MAX_SIGNED_INTEGER
            }
            Self::DenyLift(lift) => {
                hex(&lift.id, 32)
                    && lift.computers.valid()
                    && (1..=64).contains(&lift.lifts.len())
                    && lift
                        .lifts
                        .iter()
                        .all(|entry| hex(&entry.deny_id, 32) && hex(&entry.deny_digest, 64))
                    && lift
                        .lifts
                        .windows(2)
                        .all(|pair| pair[0].deny_id < pair[1].deny_id)
                    && lift.issued_at_ms <= MAX_SIGNED_INTEGER
            }
        };
        if valid {
            Ok(())
        } else {
            Err(Refusal::RecordInvalid)
        }
    }
}

impl Revoke {
    /// Signs a computer revoke with a callback that holds the Ed25519 key.
    pub fn sign_with<E>(
        &self,
        signer: &Signer,
        sign: impl FnOnce(&[u8]) -> Result<[u8; 64], E>,
    ) -> Result<Vec<u8>, SignError<E>> {
        let record = Record::Revoke(self.clone());
        let canonical = record.canonical_bytes().map_err(SignError::Record)?;
        if !signer.valid() {
            return Err(SignError::Record(Refusal::RecordInvalid));
        }
        if !matches!(signer, Signer::Computer { .. }) {
            return Err(SignError::Record(Refusal::SignerFormRefused));
        }
        let signature = sign(&signing_envelope(&canonical, signer)).map_err(SignError::Signer)?;
        crate::verify::wrap(&canonical, Some(signer), &signature, None, None)
            .map_err(SignError::Record)
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical_json, canonicalize_json, Value};

    #[test]
    fn fleet_jcs_matches_reference_input_output_pairs() {
        macro_rules! reference {
            ($name:literal) => {{
                let input = include_bytes!(concat!(
                    "../test-vectors/fleet-records-v1/rfc8785/input/",
                    $name,
                    ".json"
                ));
                let output = include_bytes!(concat!(
                    "../test-vectors/fleet-records-v1/rfc8785/output/",
                    $name,
                    ".json"
                ));
                assert_eq!(canonicalize_json(input).unwrap().as_slice(), output, $name);
                assert!(canonical_json(output), $name);
                assert!(!canonical_json(input), $name);
            }};
        }
        reference!("arrays");
        reference!("french");
        reference!("structures");
        reference!("unicode");
        reference!("values");
        reference!("weird");
    }

    #[test]
    fn fleet_jcs_ecmascript_numbers_and_utf16_keys() {
        let input =
            b"[1.0,-0,1e21,1e-7,1e-6,1e20,9007199254740993,1152921504606846976,333333333.33333329]";
        let canonical = b"[1,0,1e+21,1e-7,0.000001,100000000000000000000,9007199254740992,1152921504606847000,333333333.3333333]";
        assert_eq!(canonicalize_json(input).unwrap(), canonical);
        assert!(canonical_json(canonical));
        assert!(!canonical_json(input));

        let utf8_order = "{\"\u{e000}\":1,\"\u{ffff}\":2,\"\u{10000}\":3,\"😀\":4}";
        let utf16_order = "{\"\u{10000}\":3,\"😀\":4,\"\u{e000}\":1,\"\u{ffff}\":2}";
        assert_eq!(
            canonicalize_json(utf8_order.as_bytes()).unwrap(),
            utf16_order.as_bytes()
        );
        assert!(!canonical_json(utf8_order.as_bytes()));
        assert!(canonical_json(utf16_order.as_bytes()));
    }

    #[test]
    fn fleet_jcs_parser_features_do_not_change_under_workspace_unification() {
        // arbitrary_precision would accept the overflowing exponent as a stored token.
        assert!(serde_json::from_str::<Value>("1e9999").is_err());
        // Float parsing must round-trip at the smallest positive IEEE 754 value.
        let value: Value = serde_json::from_str("4.9406564584124654e-324").unwrap();
        assert_eq!(value.as_f64().unwrap().to_bits(), 1);
        assert_eq!(
            canonicalize_json(b"4.9406564584124654e-324").unwrap(),
            b"5e-324"
        );
    }
}
