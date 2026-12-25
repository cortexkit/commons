//! Verification and pure evaluation for signed fleet permission records.
#![forbid(unsafe_code)]

mod crypto;
mod evaluate;
mod keys;
mod record;
pub mod result;
mod verify;

#[cfg(feature = "test-vectors")]
pub mod vectors;

pub use crypto::{fingerprint, DeviceKey, KeyBook};
pub use evaluate::{
    denies_in_force, effective, select_setting, EffectiveSet, GrantFacts, RemovalFacts, RowFacts,
    SettingSelection,
};
pub use keys::{bucket_key, result_key, setting_subject_key, KeyError};
pub use record::{
    Cancel, Computers, Deny, DenyLift, Grant, Kind, LiftedDeny, Record, Revoke, Setting,
    SettingSubject, Signer,
};
pub use verify::{
    encode_container, encode_list_container, list_signing_input, signing_input, verify,
    verify_list, verify_tapped, Context, Refusal, SignError, Verified, MAX_CONTAINER_BYTES,
    MAX_DIGESTS,
};
