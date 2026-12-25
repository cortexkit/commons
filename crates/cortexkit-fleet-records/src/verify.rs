use std::fmt;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::{
    crypto,
    record::{canonical_json, hex, MAX_PAYLOAD, MAX_RECORD},
    Computers, DeviceKey, KeyBook, Kind, Record, Signer,
};

const HOUR_MS: u64 = 60 * 60 * 1_000;
const DAY_MS: u64 = 24 * HOUR_MS;
const MAX_PAYLOAD_TEXT: usize = (MAX_PAYLOAD * 4).div_ceil(3);
const MAX_SIGNATURE_TEXT: usize = 512;
/// Fits [`MAX_DIGESTS`] digests of 64 characters with their JSON punctuation and member name.
const MAX_DIGESTS_TEXT: usize = 5_120;
const MIN_DIGESTS: usize = 2;
/// The most records that one signature may cover, see [`list_signing_input`].
///
/// A verifier refuses a longer list. So whoever builds one counts to this number
/// before the person is asked, and every verifier has to know it first.
pub const MAX_DIGESTS: usize = 64;

/// The most bytes a signed container may have, for every record kind.
///
/// Counts the container's whole JSON text as passed to [`verify`], including
/// whitespace around and between its members: 16 KiB for the record, 87,382 for
/// the base64url text of a 64 KiB payload, 5,120 for `digests`, and 1,024 for the
/// signer, the signature and the member names. Anything that a transport or
/// store puts around the container is not included.
pub const MAX_CONTAINER_BYTES: usize = MAX_RECORD + MAX_PAYLOAD_TEXT + 1_024 + MAX_DIGESTS_TEXT;
pub(crate) const CLOCK_SKEW_MS: u64 = 5 * 60 * 1_000;

/// How far ahead of this computer's clock a record of this kind may be dated.
///
/// A revoke and a deny only take away, so a signer whose clock is wrong must not delay them.
/// They have a limit even so: a revoke reaches every grant that is dated before it. Without the
/// limit, one with a date far in the future would take a permission away for good.
const fn max_ahead_ms(kind: Kind) -> u64 {
    match kind {
        Kind::Revoke | Kind::Deny => 48 * HOUR_MS,
        _ => CLOCK_SKEW_MS,
    }
}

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

/// Receiver-supplied policy and trusted keys for every record kind but results.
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
    /// The ascending digests that the device signed together, one of them this
    /// record's own. `None` when the signature covers this record alone. The other
    /// digests may belong to documents that aren't fleet records.
    pub digests: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Container<'a> {
    #[serde(borrow)]
    record: &'a RawValue,
    #[serde(default, deserialize_with = "present_signer")]
    signer: Option<Signer>,
    signature: String,
    #[serde(default, deserialize_with = "present_digests")]
    digests: Option<Vec<String>>,
    #[serde(default, deserialize_with = "crate::record::present")]
    payload: Option<String>,
}

fn present_signer<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Signer>, D::Error> {
    Signer::deserialize(d).map(Some)
}

// Reads the member as a list, so a `null` is an error and not an absent member.
fn present_digests<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

/// Whether a signature over a list of digests may stand beside a record of this kind.
///
/// Each revoke, deny and result needs a signature of its own.
const fn may_have_list(kind: Kind) -> bool {
    matches!(kind, Kind::Grant | Kind::Setting | Kind::DenyLift)
}

/// The shape rules for a signed list, apart from the kind of the record beside it.
fn valid_list(digests: &[String], signer: &Signer) -> bool {
    matches!(signer, Signer::Device { .. })
        && signer.valid()
        && (MIN_DIGESTS..=MAX_DIGESTS).contains(&digests.len())
        && digests.iter().all(|digest| hex(digest, 64))
        && digests.windows(2).all(|pair| pair[0] < pair[1])
}

pub(crate) struct Decoded<'a> {
    pub record: Record,
    pub bytes: &'a [u8],
    pub signer: Option<Signer>,
    pub signature: Vec<u8>,
    pub digests: Option<Vec<String>>,
    pub payload: Option<Vec<u8>>,
}

impl<'a> Decoded<'a> {
    pub fn from_bytes(container: &'a [u8]) -> Result<Self, Refusal> {
        if container.len() > MAX_CONTAINER_BYTES {
            return Err(Refusal::RecordInvalid);
        }
        let Container {
            record,
            signer,
            signature,
            digests,
            payload,
        } = serde_json::from_slice(container).map_err(|_| Refusal::RecordInvalid)?;
        if signer.as_ref().is_some_and(|signer| !signer.valid())
            || signature.len() > MAX_SIGNATURE_TEXT
            || payload
                .as_ref()
                .is_some_and(|text| text.len() > MAX_PAYLOAD_TEXT)
            || digests.as_ref().is_some_and(|digests| {
                !signer
                    .as_ref()
                    .is_some_and(|signer| valid_list(digests, signer))
            })
        {
            return Err(Refusal::RecordInvalid);
        }
        let bytes = record.get().as_bytes();
        let signature = decode_base64(&signature)?;
        let payload = payload.as_deref().map(decode_base64).transpose()?;
        let record = Record::decode(bytes)?;
        if (signer.is_none() != matches!(record, Record::Result(_)))
            || (payload.is_some() && !record.has_payload())
            || (digests.is_some() && !may_have_list(record.kind()))
        {
            return Err(Refusal::RecordInvalid);
        }
        Ok(Self {
            record,
            bytes,
            signer,
            signature,
            digests,
            payload,
        })
    }
}

fn decode_base64(text: &str) -> Result<Vec<u8>, Refusal> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| Refusal::RecordInvalid)
}

/// Builds the RFC 8785 signing input for a grant, revoke, setting, deny or lift.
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

/// Builds the RFC 8785 text for one device signature over 2 to
/// [`MAX_DIGESTS`] digests.
///
/// Take the digest of each grant, setting and lift from [`Record::canonical_digest`];
/// one list may mix the three kinds. A digest may also
/// belong to another canonical JSON document that the same card approves. The
/// digests can come in any order: the text holds them in ascending order, as do
/// the containers. Refuses a digest that occurs twice, an entry that isn't 64
/// lowercase hex characters, a list that is too short or too long, and a signer
/// that isn't a well-formed device, all as [`Refusal::RecordInvalid`].
pub fn list_signing_input(digests: &[String], signer: &Signer) -> Result<Vec<u8>, Refusal> {
    let mut digests = digests.to_vec();
    digests.sort_unstable();
    if !valid_list(&digests, signer) {
        return Err(Refusal::RecordInvalid);
    }
    Ok(list_text(&digests, signer))
}

fn list_text(digests: &[String], signer: &Signer) -> Vec<u8> {
    #[derive(Serialize)]
    struct SignatureList<'a> {
        digests: &'a [String],
        kind: &'static str,
        signer: &'a Signer,
    }
    serde_jcs::to_vec(&SignatureList {
        digests,
        kind: "signature-list/v1",
        signer,
    })
    .expect("signature lists are JSON-serializable")
}

/// Packages an externally signed grant, revoke, setting, deny or lift.
///
/// Checks the shape only. It doesn't verify the signature or whether this signer
/// may sign the record's kind; [`verify`] does.
pub fn encode_container(
    record: &Record,
    signer: &Signer,
    signature: &[u8],
    payload: Option<&[u8]>,
) -> Result<Vec<u8>, Refusal> {
    if matches!(record, Record::Result(_))
        || !signer.valid()
        || payload.is_some_and(|bytes| bytes.len() > MAX_PAYLOAD)
        || (payload.is_some() && !record.has_payload())
    {
        return Err(Refusal::RecordInvalid);
    }
    wrap(
        &record.canonical_bytes()?,
        Some(signer),
        signature,
        None,
        payload,
    )
}

/// Packages one grant, setting or lift of a list that a device signed once.
///
/// `digests` is the signed list in ascending order. Refuses a list that breaks the
/// shape rules or stands beside a revoke, a deny or a result, and a payload beside a
/// lift, as [`Refusal::RecordInvalid`]. Refuses a list without this record's own digest
/// as [`Refusal::SignatureInvalid`]. These are the codes that [`verify`] would give.
/// Does not verify the signature.
pub fn encode_list_container(
    record: &Record,
    signer: &Signer,
    digests: &[String],
    signature: &[u8],
    payload: Option<&[u8]>,
) -> Result<Vec<u8>, Refusal> {
    if !may_have_list(record.kind())
        || !valid_list(digests, signer)
        || payload.is_some_and(|bytes| bytes.len() > MAX_PAYLOAD)
        || (payload.is_some() && !record.has_payload())
    {
        return Err(Refusal::RecordInvalid);
    }
    let canonical = record.canonical_bytes()?;
    if !digests.contains(&crypto::sha256_hex(&canonical)) {
        return Err(Refusal::SignatureInvalid);
    }
    wrap(&canonical, Some(signer), signature, Some(digests), payload)
}

pub(crate) fn wrap(
    canonical: &[u8],
    signer: Option<&Signer>,
    signature: &[u8],
    digests: Option<&[String]>,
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
        digests: Option<&'a [String]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        payload: Option<String>,
    }
    let record = serde_json::from_slice(canonical).map_err(|_| Refusal::RecordInvalid)?;
    serde_json::to_vec(&Wire {
        record,
        signer,
        signature: URL_SAFE_NO_PAD.encode(signature),
        digests,
        payload: payload.map(|bytes| URL_SAFE_NO_PAD.encode(bytes)),
    })
    .map_err(|_| Refusal::RecordInvalid)
}

/// Verifies that a device signed a list which holds `digest`.
///
/// For a reader of another canonical JSON document that a card approved together
/// with fleet records; those go to [`verify`] in their containers. `digest` is the
/// lowercase SHA-256 hex that the caller computed from its document's exact bytes,
/// and `public_key` the key registered for the device, not one that came with the
/// document. Take it from [`KeyBook::device`]: a list is signed with the check of the
/// person, and this function can't tell a key that signs after a tap.
///
/// Refuses a list that breaks the shape rules, including one that isn't strictly
/// ascending or whose signer isn't a device, as [`Refusal::RecordInvalid`]. A list
/// without `digest`, a key that doesn't match the signer's fingerprint and a
/// signature that doesn't verify are [`Refusal::SignatureInvalid`].
///
/// Success doesn't say that the device may still approve: the caller checks its
/// registration and removal.
pub fn verify_list(
    digests: &[String],
    digest: &str,
    signer: &Signer,
    signature: &[u8],
    public_key: &[u8],
) -> Result<(), Refusal> {
    if !valid_list(digests, signer) {
        return Err(Refusal::RecordInvalid);
    }
    if !digests.iter().any(|entry| entry == digest)
        || !device_signed(signer, public_key, &list_text(digests, signer), signature)
    {
        return Err(Refusal::SignatureInvalid);
    }
    Ok(())
}

/// Whether the key is the one that the signer names and made the signature.
fn device_signed(signer: &Signer, public_key: &[u8], text: &[u8], signature: &[u8]) -> bool {
    let Signer::Device { fingerprint } = signer else {
        return false;
    };
    crypto::fingerprint(public_key) == *fingerprint
        && crypto::verify_device(public_key, text, signature)
}

type DeviceList = fn(&dyn KeyBook, &str) -> Option<DeviceKey>;

/// All that differs between [`verify`] and [`verify_tapped`].
struct SignerRules {
    /// The signer forms that count, given the record's kind and whether the signature
    /// covers a list of digests.
    allows: fn(&Signer, Kind, bool) -> bool,
    /// The only list whose keys count.
    list: DeviceList,
    /// A key that is in this list too is unknown. Its keys never verify anything here.
    excluded: DeviceList,
}

const FIRST_KEYS: DeviceList = |keys, fingerprint| keys.device(fingerprint);
const TAP_KEYS: DeviceList = |keys, fingerprint| keys.tap_device(fingerprint);

const CHECKED: SignerRules = SignerRules {
    allows: |signer, kind, _| match signer {
        Signer::Device { .. } => true,
        // A computer may only take permissions away, so it can't lift a deny.
        Signer::Computer { .. } => matches!(kind, Kind::Revoke | Kind::Deny),
    },
    list: FIRST_KEYS,
    excluded: TAP_KEYS,
};

const TAPPED: SignerRules = SignerRules {
    allows: |signer, kind, listed| {
        matches!((signer, kind), (Signer::Device { .. }, Kind::Grant)) && !listed
    },
    list: TAP_KEYS,
    excluded: FIRST_KEYS,
};

impl SignerRules {
    fn device(&self, keys: &dyn KeyBook, fingerprint: &str) -> Option<DeviceKey> {
        let key = (self.list)(keys, fingerprint)?;
        (self.excluded)(keys, fingerprint).is_none().then_some(key)
    }
}

/// Verifies a signed container in refusal order. No guard payload fields are interpreted.
///
/// Device signatures count only from the keys of [`KeyBook::device`]. A record signed
/// with a key from [`KeyBook::tap_device`] is [`Refusal::SignerUnknown`]; then
/// [`verify_tapped`] tells whether it is a grant signed by a tap.
pub fn verify(container: &[u8], context: &Context<'_>) -> Result<Verified, Refusal> {
    verify_with(container, context, &CHECKED)
}

/// Verifies a grant that a device signed after a tap, without checking the person.
///
/// Makes the checks of [`verify`] in the same order, with two differences. The key comes
/// from [`KeyBook::tap_device`] alone. And only a grant with a signature of its own
/// counts: another kind, anything signed in a list and a computer as the signer are
/// [`Refusal::SignerFormRefused`], whether or not the key is known.
///
/// Call this only after [`verify`] refused the container as [`Refusal::SignerUnknown`].
///
/// **Success doesn't say that a tap is enough for this permission.** This function
/// doesn't decide whether the permission is an everyday one: ask the library that defines
/// the payload. It doesn't know either whether this computer accepts a tap: ask the
/// computer's own setting. A caller that skips either question accepts a tap for
/// everything. When the computer asks for more, answer with the state `waiting` and
/// the reason `needs_check`.
pub fn verify_tapped(container: &[u8], context: &Context<'_>) -> Result<Verified, Refusal> {
    verify_with(container, context, &TAPPED)
}

fn verify_with(
    container: &[u8],
    context: &Context<'_>,
    rules: &SignerRules,
) -> Result<Verified, Refusal> {
    let Decoded {
        record,
        bytes,
        signer,
        signature,
        digests,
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
        Record::Deny(d) => (
            &d.fleet_id,
            Some(&d.computers),
            d.issued_at_ms,
            Some(&d.payload_digest),
        ),
        Record::DenyLift(l) => (&l.fleet_id, Some(&l.computers), l.issued_at_ms, None),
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

    if !(rules.allows)(&signer, record.kind(), digests.is_some()) {
        return Err(Refusal::SignerFormRefused);
    }
    let valid_signature = match &signer {
        Signer::Computer { box_id } => {
            let keys = context.keys.computer(box_id);
            if keys.is_empty() {
                return Err(Refusal::SignerUnknown);
            }
            crypto::verify_computer(&keys, &signing_envelope(bytes, &signer), &signature)
        }
        Signer::Device { fingerprint } => {
            let key = rules
                .device(context.keys, fingerprint)
                .ok_or(Refusal::SignerUnknown)?;
            if let Some(removed) = key.removed_after {
                let signed_before_removal = issued_at < removed;
                match record.kind() {
                    Kind::Revoke | Kind::Deny => {}
                    // Otherwise removing a device would bring back, on every computer
                    // that joins later, all the denies which that device had lifted.
                    Kind::DenyLift if signed_before_removal => {}
                    _ if signed_before_removal => return Err(Refusal::SignerRemoved),
                    _ if removed >= key.registered_at_ms => return Err(Refusal::SignerUnknown),
                    _ => {}
                }
            }
            match &digests {
                Some(digests) => {
                    let own = crypto::sha256_hex(bytes);
                    verify_list(digests, &own, &signer, &signature, &key.public_key).is_ok()
                }
                None => device_signed(
                    &signer,
                    &key.public_key,
                    &signing_envelope(bytes, &signer),
                    &signature,
                ),
            }
        }
    };
    if !valid_signature {
        return Err(Refusal::SignatureInvalid);
    }
    if issued_at > context.now_ms.saturating_add(max_ahead_ms(record.kind())) {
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
        digests,
    })
}
