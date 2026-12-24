use p256::ecdsa::{signature::Verifier as _, Signature, VerifyingKey};
use sha2::{Digest, Sha256};

const RSA_SPKI_PREFIX: &[u8] = &[
    0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00,
];
const RSA_MODULUS_PREFIX: &[u8] = &[0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01, 0x00];
const RSA_EXPONENT: &[u8] = &[0x02, 0x03, 0x01, 0x00, 0x01];

/// A device key known to the machine doing the verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceKey {
    pub public_key: Vec<u8>,
    /// Timestamp of the latest registration; a removal at or after it means unpaired.
    pub registered_at_ms: u64,
    /// Timestamp of the latest removal, retained even after re-registration.
    pub removed_after: Option<u64>,
}

/// Supplies trusted bindings, not keys carried by a record or vouched for by a peer.
pub trait KeyBook {
    /// Returns trusted registration and removal history, including removed keys.
    ///
    /// Only keys that ask for the person's face, finger or password for every signature
    /// belong here. A device's key that signs without that check goes into
    /// [`tap_device`](Self::tap_device) instead: nothing in a signature shows which kind
    /// of key made it.
    fn device(&self, fingerprint: &str) -> Option<DeviceKey>;
    /// Returns a device's second key, the one that signs after a tap and without checking
    /// the person, with its history, including removed keys.
    ///
    /// A book without such keys leaves this out: the default knows none. A key that this
    /// and [`device`](Self::device) both return counts as unknown for every record.
    ///
    /// `removed_after` is the later of two removals: the key's own, and the removal or
    /// replacement of the device's first key that it was registered with. Leave out a key
    /// whose first key isn't known.
    fn tap_device(&self, fingerprint: &str) -> Option<DeviceKey> {
        let _ = fingerprint;
        None
    }
    /// Returns trusted key versions for the box, or an empty vector if unknown.
    fn computer(&self, box_id: &str) -> Vec<[u8; 32]>;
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
            // These fixed DER fields wrap a 256-byte modulus and exponent 65537.
            // The modulus must have its high bit set: only then is the leading 00
            // required to encode a positive integer in exactly 2048 bits.
            let Some(public) = key.strip_prefix(RSA_SPKI_PREFIX) else {
                return false;
            };
            public.starts_with(RSA_MODULUS_PREFIX)
                && public[RSA_MODULUS_PREFIX.len()] >= 0x80
                && public.ends_with(RSA_EXPONENT)
                && ring::signature::UnparsedPublicKey::new(
                    &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                    public,
                )
                .verify(record, signature)
                .is_ok()
        }
        _ => false,
    }
}

pub(crate) fn verify_computer(keys: &[[u8; 32]], input: &[u8], signature: &[u8]) -> bool {
    let Ok(signature) = ed25519_dalek::Signature::from_slice(signature) else {
        return false;
    };
    keys.iter()
        .filter_map(|key| ed25519_dalek::VerifyingKey::from_bytes(key).ok())
        .any(|key| key.verify_strict(input, &signature).is_ok())
}
