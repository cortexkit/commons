use std::fmt;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::{
    crypto,
    record::{canonical_json, MAX_PAYLOAD, MAX_RECORD},
    Computers, KeyBook, Kind, Record, Signer,
};

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
const MAX_PAYLOAD_TEXT: usize = (MAX_PAYLOAD * 4).div_ceil(3);
const MAX_CONTAINER: usize = MAX_RECORD + MAX_PAYLOAD_TEXT + 1_024;
const MAX_SIGNATURE_TEXT: usize = 512;
pub(crate) const CLOCK_SKEW_MS: u64 = 5 * 60 * 1_000;

macro_rules! refusals {
    ($($name:ident => $code:literal),+ $(,)?) => {
        /// A stable wire refusal code, in typed form.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[non_exhaustive]
        pub enum Refusal {
            $(#[serde(rename = $code)] $name),+
        }

        impl Refusal {
            pub const fn code(self) -> &'static str {
                match self { $(Self::$name => $code),+ }
            }
        }
    };
}

refusals! {
    RecordInvalid => "record_invalid",
    RecordNotCanonical => "record_not_canonical",
    KindUnexpected => "kind_unexpected",
    FleetMismatch => "fleet_mismatch",
    NotAddressed => "not_addressed",
    FleetScopeRefused => "fleet_scope_refused",
    SignerFormRefused => "signer_form_refused",
    SignerUnknown => "signer_unknown",
    SignerRemoved => "signer_removed",
    SignatureInvalid => "signature_invalid",
    IssuedInFuture => "issued_in_future",
    WindowTooLong => "window_too_long",
    Expired => "expired",
    PayloadMissing => "payload_missing",
    PayloadNotCanonical => "payload_not_canonical",
    PayloadDigestMismatch => "payload_digest_mismatch",
    ResultMismatch => "result_mismatch",
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Refusal {}

/// Distinguishes an invalid record from a failure inside the caller's signer.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SignError<E> {
    Record(Refusal),
    Signer(E),
}

impl<E: fmt::Display> fmt::Display for SignError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(refusal) => refusal.fmt(f),
            Self::Signer(error) => write!(f, "computer signer failed: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for SignError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Record(refusal) => Some(refusal),
            Self::Signer(error) => Some(error),
        }
    }
}

/// Receiver-supplied policy and trusted keys for grant, revoke, and setting records.
pub struct Context<'a> {
    pub expected_kinds: &'a [Kind],
    pub fleet_id: &'a str,
    pub machine_id: &'a str,
    pub now_ms: u64,
    pub keys: &'a dyn KeyBook,
    pub first_apply: bool,
}

/// The verified record, signer and detached bytes. The guard still checks the payload schema.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Verified {
    pub record: Record,
    pub signer: Signer,
    pub payload: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Container<'a> {
    #[serde(borrow)]
    record: &'a RawValue,
    #[serde(default, deserialize_with = "present_signer")]
    signer: Option<Signer>,
    signature: String,
    #[serde(default, deserialize_with = "crate::record::present")]
    payload: Option<String>,
}

fn present_signer<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Signer>, D::Error> {
    Signer::deserialize(d).map(Some)
}

pub(crate) struct Decoded<'a> {
    pub record: Record,
    pub bytes: &'a [u8],
    pub signer: Option<Signer>,
    pub signature: Vec<u8>,
    pub payload: Option<Vec<u8>>,
}

impl<'a> Decoded<'a> {
    pub fn from_bytes(container: &'a [u8]) -> Result<Self, Refusal> {
        if container.len() > MAX_CONTAINER {
            return Err(Refusal::RecordInvalid);
        }
        let Container {
            record,
            signer,
            signature,
            payload,
        } = serde_json::from_slice(container).map_err(|_| Refusal::RecordInvalid)?;
        if signer.as_ref().is_some_and(|signer| !signer.valid())
            || signature.len() > MAX_SIGNATURE_TEXT
            || payload
                .as_ref()
                .is_some_and(|text| text.len() > MAX_PAYLOAD_TEXT)
        {
            return Err(Refusal::RecordInvalid);
        }
        let bytes = record.get().as_bytes();
        let signature = decode_base64(&signature)?;
        let payload = payload.as_deref().map(decode_base64).transpose()?;
        let record = Record::decode(bytes)?;
        if (signer.is_none() != matches!(record, Record::Result(_)))
            || (payload.is_some() && !matches!(record, Record::Grant(_) | Record::Setting(_)))
        {
            return Err(Refusal::RecordInvalid);
        }
        Ok(Self {
            record,
            bytes,
            signer,
            signature,
            payload,
        })
    }
}

fn decode_base64(text: &str) -> Result<Vec<u8>, Refusal> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| Refusal::RecordInvalid)
}

/// Builds the RFC 8785 signing input for a grant, revoke or setting.
///
/// Pass a decoded or otherwise validated record and a well-formed signer.
/// Computer results use [`crate::result::sign`] instead.
pub fn signing_input(record: &Record, signer: &Signer) -> Vec<u8> {
    let canonical = serde_jcs::to_vec(record).expect("records are JSON-serializable");
    signing_envelope(&canonical, signer)
}

pub(crate) fn signing_envelope(canonical_record: &[u8], signer: &Signer) -> Vec<u8> {
    #[derive(Serialize)]
    struct SigningEnvelope<'a> {
        kind: &'static str,
        record_digest: String,
        signer: &'a Signer,
    }
    serde_jcs::to_vec(&SigningEnvelope {
        kind: "fleet-signature/v1",
        record_digest: crypto::sha256_hex(canonical_record),
        signer,
    })
    .expect("signing envelopes are JSON-serializable")
}

/// Packages an externally signed grant, revoke or setting. Does not verify the signature.
pub fn encode_container(
    record: &Record,
    signer: &Signer,
    signature: &[u8],
    payload: Option<&[u8]>,
) -> Result<Vec<u8>, Refusal> {
    if matches!(record, Record::Result(_))
        || !signer.valid()
        || payload.is_some_and(|bytes| bytes.len() > MAX_PAYLOAD)
        || (payload.is_some() && !matches!(record, Record::Grant(_) | Record::Setting(_)))
    {
        return Err(Refusal::RecordInvalid);
    }
    wrap(&record.canonical_bytes()?, Some(signer), signature, payload)
}

pub(crate) fn wrap(
    canonical: &[u8],
    signer: Option<&Signer>,
    signature: &[u8],
    payload: Option<&[u8]>,
) -> Result<Vec<u8>, Refusal> {
    if signature.len() > MAX_SIGNATURE_TEXT / 4 * 3 {
        return Err(Refusal::RecordInvalid);
    }
    #[derive(Serialize)]
    struct Wire<'a> {
        record: &'a RawValue,
        #[serde(skip_serializing_if = "Option::is_none")]
        signer: Option<&'a Signer>,
        signature: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        payload: Option<String>,
    }
    let record = serde_json::from_slice(canonical).map_err(|_| Refusal::RecordInvalid)?;
    serde_json::to_vec(&Wire {
        record,
        signer,
        signature: URL_SAFE_NO_PAD.encode(signature),
        payload: payload.map(|bytes| URL_SAFE_NO_PAD.encode(bytes)),
    })
    .map_err(|_| Refusal::RecordInvalid)
}

/// Verifies a signed container in refusal order. No guard payload fields are interpreted.
pub fn verify(container: &[u8], context: &Context<'_>) -> Result<Verified, Refusal> {
    let Decoded {
        record,
        bytes,
        signer,
        signature,
        payload,
    } = Decoded::from_bytes(container)?;
    if !context.expected_kinds.contains(&record.kind()) {
        return Err(Refusal::KindUnexpected);
    }
    let signer = signer.ok_or(Refusal::KindUnexpected)?;
    let (fleet_id, computers, issued_at, expected_digest) = match &record {
        Record::Grant(g) => (
            &g.fleet_id,
            Some(&g.computers),
            g.issued_at_ms,
            Some(&g.payload_digest),
        ),
        Record::Revoke(r) => (&r.fleet_id, Some(&r.computers), r.issued_at_ms, None),
        Record::Setting(s) => (&s.fleet_id, None, s.issued_at_ms, Some(&s.value_digest)),
        Record::Result(_) => return Err(Refusal::KindUnexpected),
    };

    if fleet_id != context.fleet_id {
        return Err(Refusal::FleetMismatch);
    }
    match computers {
        Some(Computers::Fleet) if record.kind() == Kind::Grant => {
            return Err(Refusal::FleetScopeRefused)
        }
        Some(Computers::Listed(ids))
            if ids
                .binary_search_by(|id| id.as_str().cmp(context.machine_id))
                .is_err() =>
        {
            return Err(Refusal::NotAddressed);
        }
        _ => {}
    }

    let valid_signature = match &signer {
        Signer::Computer { box_id } => {
            if record.kind() != Kind::Revoke {
                return Err(Refusal::SignerFormRefused);
            }
            let keys = context.keys.computer(box_id);
            if keys.is_empty() {
                return Err(Refusal::SignerUnknown);
            }
            crypto::verify_computer(&keys, &signing_envelope(bytes, &signer), &signature)
        }
        Signer::Device { fingerprint } => {
            let key = context
                .keys
                .device(fingerprint)
                .ok_or(Refusal::SignerUnknown)?;
            if let Some(removed) = key.removed_after.filter(|_| record.kind() != Kind::Revoke) {
                if removed > issued_at {
                    return Err(Refusal::SignerRemoved);
                }
                if removed >= key.registered_at_ms {
                    return Err(Refusal::SignerUnknown);
                }
            }
            crypto::fingerprint(&key.public_key) == *fingerprint
                && crypto::verify_device(
                    &key.public_key,
                    &signing_envelope(bytes, &signer),
                    &signature,
                )
        }
    };
    if !valid_signature {
        return Err(Refusal::SignatureInvalid);
    }
    if issued_at > context.now_ms.saturating_add(CLOCK_SKEW_MS) {
        return Err(Refusal::IssuedInFuture);
    }

    if let Record::Grant(grant) = &record {
        if grant.deliver_until_ms > issued_at.saturating_add(7 * DAY_MS) {
            return Err(Refusal::WindowTooLong);
        }
        if context.first_apply && context.now_ms > grant.deliver_until_ms {
            return Err(Refusal::Expired);
        }
    }

    if let Some(expected_digest) = expected_digest {
        let payload = payload.as_deref().ok_or(Refusal::PayloadMissing)?;
        if !canonical_json(payload) {
            return Err(Refusal::PayloadNotCanonical);
        }
        if crypto::sha256_hex(payload) != *expected_digest {
            return Err(Refusal::PayloadDigestMismatch);
        }
    }
    Ok(Verified {
        record,
        signer,
        payload,
    })
}
