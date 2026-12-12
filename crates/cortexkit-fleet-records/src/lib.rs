//! Verification and pure evaluation for signed fleet permission records.
#![forbid(unsafe_code)]

mod crypto;
mod evaluate;
mod record;
pub mod result;
mod verify;

#[cfg(feature = "test-vectors")]
pub mod vectors;

pub use crypto::{fingerprint, DeviceKey, KeyBook};
pub use evaluate::{
    effective, select_setting, EffectiveSet, GrantFacts, RemovalFacts, RowFacts, SettingSelection,
};
pub use record::{Cancel, Computers, Grant, Kind, Record, Revoke, Setting, SettingSubject, Signer};
pub use verify::{encode_container, verify, Context, Refusal, SignError, Verified};
