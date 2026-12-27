use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use sha2::{Digest, Sha256};

const P256_LEN: usize = 65;
const RSA_SPKI_LEN: usize = 294;
const RSA_SIGNATURE_LEN: usize = 256;

/// Two P-256 numbers of 32 bytes, each perhaps with a sign byte, as a DER sequence.
const P256_SIGNATURE_MAX: usize = 72;

/// Everything before the PKCS#1 key in the SPKI of an RSA key of 2,048 bits: the lengths,
/// `rsaEncryption` with its NULL, and no unused bits. Such a key has only one DER form.
const RSA_SPKI_PREFIX: &[u8] = &[
    0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00,
];
/// The PKCS#1 key up to the modulus, whose first bit is set.
const RSA_MODULUS_PREFIX: &[u8] = &[0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01, 0x00];
/// 65537.
const RSA_EXPONENT: &[u8] = &[0x02, 0x03, 0x01, 0x00, 0x01];

/// A public key whose signature can approve something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalKey {
    kind: KeyKind,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyKind {
    /// The 65-byte uncompressed SEC1 point. It signs with ECDSA and SHA-256, in DER.
    P256,
    /// The 294-byte SPKI, 2,048 bits with the exponent 65537, as Windows Hello has it.
    /// It signs with RSASSA-PKCS1-v1_5 and SHA-256, in 256 bytes.
    Rsa2048,
}

impl ApprovalKey {
    /// `None` for every other form of a key, also of the same key.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let kind = match bytes.len() {
            P256_LEN if bytes[0] == 0x04 && VerifyingKey::from_sec1_bytes(bytes).is_ok() => {
                KeyKind::P256
            }
            RSA_SPKI_LEN => {
                let modulus = bytes
                    .strip_prefix(RSA_SPKI_PREFIX)?
                    .strip_prefix(RSA_MODULUS_PREFIX)?
                    .strip_suffix(RSA_EXPONENT)?;
                if modulus[0] & 0x80 == 0 {
                    return None;
                }
                KeyKind::Rsa2048
            }
            _ => return None,
        };
        Some(Self {
            kind,
            bytes: bytes.to_vec(),
        })
    }

    pub fn kind(&self) -> KeyKind {
        self.kind
    }

    /// The bytes that [`Self::parse`] took.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The SHA-256 of the key's bytes in 64 lowercase hex digits. It's the
    /// `local_key_fingerprint` of a statement.
    pub fn fingerprint(&self) -> String {
        Sha256::digest(&self.bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Whether this key signed exactly these bytes.
    pub fn verifies(&self, statement: &[u8], signature: &[u8]) -> bool {
        match self.kind {
            KeyKind::P256 => {
                signature.len() <= P256_SIGNATURE_MAX
                    && VerifyingKey::from_sec1_bytes(&self.bytes).is_ok_and(|key| {
                        Signature::from_der(signature)
                            .is_ok_and(|signature| key.verify(statement, &signature).is_ok())
                    })
            }
            KeyKind::Rsa2048 => {
                signature.len() == RSA_SIGNATURE_LEN
                    && ring::signature::UnparsedPublicKey::new(
                        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                        &self.bytes[RSA_SPKI_PREFIX.len()..],
                    )
                    .verify(statement, signature)
                    .is_ok()
            }
        }
    }
}
