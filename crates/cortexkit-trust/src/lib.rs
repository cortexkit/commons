//! Verify CortexKit signing key lists against a caller-supplied root.
//! The default build does not use a filesystem, clock, network, or runtime.

mod document;
mod json;
mod lookup;
mod state;
mod successor;

#[cfg(feature = "file-store")]
mod file_store;

#[cfg(feature = "file-store")]
pub use file_store::FileStore;
pub use lookup::{HistoryEvidence, Refusal, RefusalKind};
pub use state::{Accepted, KeyListState, KeyListStore, Loaded, Reloaded, Replace, StoreError};
pub use successor::{check_successor, Change};

use std::fmt;

pub use document::{CatalogKind, KeyId, KeyState, Purpose};
use ed25519_dalek::Signature;
pub use ed25519_dalek::VerifyingKey;
use sha2::{Digest, Sha256};

pub const FORMAT: &str = "cortexkit-keys/v1";
pub const MAX_ENVELOPE_BYTES: usize = 1_048_576;
pub const MAX_DOCUMENT_BYTES: usize = 262_144;
const DOMAIN: &[u8] = b"cortexkit-keys/v1\0";

/// A root pinned by the caller, not supplied by an envelope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrustRoot {
    pub key_id: String,
    pub public_key: VerifyingKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TrustError {
    EnvelopeTooLarge,
    DocumentTooLarge,
    InvalidUtf8,
    ByteOrderMark,
    NestingLimit,
    InvalidJson,
    DuplicateMember,
    InvalidEnvelope,
    WrongRoot,
    InvalidSignatureEncoding,
    InvalidSignature,
    InvalidDocument,
    WrongFormat,
    InvalidNumber,
    InvalidIssuedAt,
    InvalidPurpose,
    InvalidKeyId,
    InvalidPublicKey,
    DuplicatePublicKey,
    RootKeyReuse,
    DuplicateIdentity,
    InvalidState,
    InvalidCutoff,
    MultipleActivePublishers,
    OlderList,
    ConflictingList,
    IssuedAtDecreased,
    KeyOmitted,
    KeyReassigned,
    StateRegressed,
    CutoffExpanded,
    LocalStateDamaged,
    Busy,
    UnexpectedSequence,
    Replay,
}

impl fmt::Display for TrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = match self {
            Self::EnvelopeTooLarge => "envelope_too_large",
            Self::DocumentTooLarge => "document_too_large",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::ByteOrderMark => "byte_order_mark",
            Self::NestingLimit => "nesting_limit",
            Self::InvalidJson => "invalid_json",
            Self::DuplicateMember => "duplicate_member",
            Self::InvalidEnvelope => "invalid_envelope",
            Self::WrongRoot => "wrong_root",
            Self::InvalidSignatureEncoding => "invalid_signature_encoding",
            Self::InvalidSignature => "invalid_signature",
            Self::InvalidDocument => "invalid_document",
            Self::WrongFormat => "wrong_format",
            Self::InvalidNumber => "invalid_number",
            Self::InvalidIssuedAt => "invalid_issued_at",
            Self::InvalidPurpose => "invalid_purpose",
            Self::InvalidKeyId => "invalid_key_id",
            Self::InvalidPublicKey => "invalid_public_key",
            Self::DuplicatePublicKey => "duplicate_public_key",
            Self::RootKeyReuse => "root_key_reuse",
            Self::DuplicateIdentity => "duplicate_identity",
            Self::InvalidState => "invalid_state",
            Self::InvalidCutoff => "invalid_cutoff",
            Self::MultipleActivePublishers => "multiple_active_publishers",
            Self::OlderList => "older_list",
            Self::ConflictingList => "conflicting_list",
            Self::IssuedAtDecreased => "issued_at_decreased",
            Self::KeyOmitted => "key_omitted",
            Self::KeyReassigned => "key_reassigned",
            Self::StateRegressed => "state_regressed",
            Self::CutoffExpanded => "cutoff_expanded",
            Self::LocalStateDamaged => "local_state_damaged",
            Self::Busy => "busy",
            Self::UnexpectedSequence => "unexpected_sequence",
            Self::Replay => "replay",
        };
        f.write_str(code)
    }
}

impl std::error::Error for TrustError {}

/// An authenticated, validated list. Only [`verify`] can construct it.
#[derive(Clone)]
pub struct VerifiedKeyList {
    root: TrustRoot,
    envelope: Vec<u8>,
    document: Vec<u8>,
    digest: [u8; 32],
    digest_hex: String,
    parsed: document::Document,
}

impl fmt::Debug for VerifiedKeyList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedKeyList")
            .field("root_id", &self.root.key_id)
            .field("seq", &self.seq())
            .field("digest", &self.digest_hex)
            .finish_non_exhaustive()
    }
}

impl VerifiedKeyList {
    pub fn root(&self) -> &TrustRoot {
        &self.root
    }
    pub fn envelope_bytes(&self) -> &[u8] {
        &self.envelope
    }
    pub fn document_bytes(&self) -> &[u8] {
        &self.document
    }
    pub fn document_digest(&self) -> &[u8; 32] {
        &self.digest
    }
    pub fn document_digest_hex(&self) -> &str {
        &self.digest_hex
    }
    pub fn seq(&self) -> u64 {
        self.parsed.seq
    }
    pub fn issued_at(&self) -> &str {
        &self.parsed.issued_at
    }
}

/// Verify the signature over the exact document text before interpreting that text.
pub fn verify(envelope_bytes: &[u8], root: &TrustRoot) -> Result<VerifiedKeyList, TrustError> {
    document::validate_key(&root.public_key)?;
    if envelope_bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(TrustError::EnvelopeTooLarge);
    }
    let [document, key_id, signature] = document::exact(
        json::parse(envelope_bytes)?,
        ["document", "key_id", "signature"],
    )
    .ok_or(TrustError::InvalidEnvelope)?
    .map(document::text);
    let [Some(document), Some(key_id), Some(signature)] = [document, key_id, signature] else {
        return Err(TrustError::InvalidEnvelope);
    };
    if document.len() > MAX_DOCUMENT_BYTES {
        return Err(TrustError::DocumentTooLarge);
    }
    if key_id != root.key_id {
        return Err(TrustError::WrongRoot);
    }
    let signature = document::decode_hex(&signature).ok_or(TrustError::InvalidSignatureEncoding)?;
    let digest = Sha256::digest(document.as_bytes()).into();
    root.public_key
        .verify_strict(&message(&digest), &Signature::from_bytes(&signature))
        .map_err(|_| TrustError::InvalidSignature)?;
    let parsed = document::parse(document.as_bytes(), root)?;
    Ok(VerifiedKeyList {
        root: root.clone(),
        envelope: envelope_bytes.to_vec(),
        document: document.into_bytes(),
        digest,
        digest_hex: hex::encode(digest),
        parsed,
    })
}

fn message(digest: &[u8; 32]) -> [u8; DOMAIN.len() + 32] {
    let mut message = [0; DOMAIN.len() + 32];
    message[..DOMAIN.len()].copy_from_slice(DOMAIN);
    message[DOMAIN.len()..].copy_from_slice(digest);
    message
}

/// Shared issuer-side validation. No entry point constructs a verified list without a signature.
#[doc(hidden)]
pub mod issuer {
    use super::*;

    pub fn validate(
        root: &TrustRoot,
        prev: Option<&VerifiedKeyList>,
        proposed: &[u8],
    ) -> Result<Vec<Change>, TrustError> {
        let parsed = document::parse(proposed, root)?;
        if let Some(prev) = prev {
            if prev.root != *root {
                return Err(TrustError::WrongRoot);
            }
            if proposed == prev.document {
                return Err(TrustError::Replay);
            }
            if parsed.seq != prev.seq() + 1 {
                return Err(TrustError::UnexpectedSequence);
            }
            successor::check(&prev.parsed, &parsed)?;
        } else if parsed.seq != 1 {
            return Err(TrustError::UnexpectedSequence);
        }
        Ok(successor::changes(prev.map(|p| &p.parsed), &parsed))
    }

    pub fn signing_input(document: &[u8]) -> [u8; DOMAIN.len() + 32] {
        message(&Sha256::digest(document).into())
    }
}
