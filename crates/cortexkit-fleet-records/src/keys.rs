use std::fmt;

use crate::{crypto::sha256_hex, record::hex, Record, SettingSubject};

/// A bucket key could not be built because its input had a malformed ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum KeyError {
    InvalidId,
    InvalidMachineId,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => f.write_str("record ID must be 32 lowercase hex characters"),
            Self::InvalidMachineId => f.write_str("machine ID must be 32 lowercase hex characters"),
        }
    }
}

impl std::error::Error for KeyError {}

/// Returns the storage key for a record, independent of who signed it.
pub fn bucket_key(record: &Record) -> Result<String, KeyError> {
    Ok(match record {
        Record::Grant(grant) => format!("grant.{}", checked_id(&grant.id)?),
        Record::Revoke(revoke) => format!("revoke.{}", checked_id(&revoke.id)?),
        Record::Setting(setting) => {
            checked_id(&setting.id)?;
            format!("setting.{}", setting_subject_key(&setting.subject))
        }
        Record::Deny(deny) => format!("deny.{}", checked_id(&deny.id)?),
        Record::DenyLift(lift) => format!("lift.{}", checked_id(&lift.id)?),
        Record::Result(result) => return result_key(&result.record_id, &result.machine_id),
    })
}

/// Returns the first 32 lowercase hex digits of SHA-256 of the JCS subject.
pub fn setting_subject_key(subject: &SettingSubject) -> String {
    let canonical = serde_jcs::to_vec(subject).expect("setting subjects are JSON-serializable");
    sha256_hex(&canonical)[..32].to_owned()
}

/// Returns the storage key for a result about a record on one machine.
pub fn result_key(id: &str, machine_id: &str) -> Result<String, KeyError> {
    let id = checked_id(id)?;
    if !hex(machine_id, 32) {
        return Err(KeyError::InvalidMachineId);
    }
    Ok(format!("{id}.{machine_id}"))
}

fn checked_id(id: &str) -> Result<&str, KeyError> {
    hex(id, 32).then_some(id).ok_or(KeyError::InvalidId)
}
