use p256::ecdsa::{signature::Verifier as _, Signature, VerifyingKey};
use rsa::{
    pkcs8::{DecodePublicKey, EncodePublicKey},
    traits::PublicKeyParts,
    BigUint, Pkcs1v15Sign, RsaPublicKey,
};
use sha2::{Digest, Sha256};

/// A device key currently registered on the machine doing the verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceKey {
    pub public_key: Vec<u8>,
    pub registered_at_ms: u64,
}

/// Supplies trusted bindings, not keys carried by a record or vouched for by a peer.
pub trait KeyBook {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey>;
    fn computer(&self, box_id: &str) -> Option<[u8; 32]>;
}

/// Lowercase SHA-256 hex of the exact registered key bytes.
pub fn fingerprint(key: &[u8]) -> String {
    sha256_hex(key)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn verify_device(key: &[u8], record: &[u8], signature: &[u8]) -> bool {
    match key.len() {
        65 if key[0] == 4 => {
            let (Ok(key), Ok(signature)) = (
                VerifyingKey::from_sec1_bytes(key),
                Signature::from_der(signature),
            ) else {
                return false;
            };
            key.verify(record, &signature).is_ok()
        }
        294 if signature.len() == 256 => {
            let Ok(public) = RsaPublicKey::from_public_key_der(key) else {
                return false;
            };
            public.n().bits() == 2048
                && *public.e() == BigUint::from(65537u32)
                && public
                    .to_public_key_der()
                    .is_ok_and(|der| der.as_bytes() == key)
                && public
                    .verify(
                        Pkcs1v15Sign::new::<Sha256>(),
                        &Sha256::digest(record),
                        signature,
                    )
                    .is_ok()
        }
        _ => false,
    }
}

pub(crate) fn verify_computer(key: &[u8; 32], record: &[u8], signature: &[u8]) -> bool {
    let (Ok(key), Ok(signature)) = (
        ed25519_dalek::VerifyingKey::from_bytes(key),
        ed25519_dalek::Signature::from_slice(signature),
    ) else {
        return false;
    };
    key.verify_strict(record, &signature).is_ok()
}
