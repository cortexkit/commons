use std::collections::{BTreeMap, BTreeSet};

use crate::json::{self, Value};
use crate::{TrustError, TrustRoot, VerifyingKey, FORMAT, MAX_DOCUMENT_BYTES};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum Purpose {
    ReleaseIndex,
    CatalogRoot,
    PublisherCert,
    ModelsRelease,
    HarnessVersions,
    BotPolicy,
    DeviceRecord,
    PeerCheck,
    /// Certifies the signing keys of accounts, for a device that joins one.
    AccountKey,
    Other(String),
}

impl Purpose {
    pub fn from_name(name: &str) -> Self {
        match name {
            "release-index" => Self::ReleaseIndex,
            "catalog-root" => Self::CatalogRoot,
            "publisher-cert" => Self::PublisherCert,
            "models-release" => Self::ModelsRelease,
            "harness-versions" => Self::HarnessVersions,
            "bot-policy" => Self::BotPolicy,
            "device-record" => Self::DeviceRecord,
            "peer-check" => Self::PeerCheck,
            "account-key" => Self::AccountKey,
            _ => Self::Other(name.into()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::ReleaseIndex => "release-index",
            Self::CatalogRoot => "catalog-root",
            Self::PublisherCert => "publisher-cert",
            Self::ModelsRelease => "models-release",
            Self::HarnessVersions => "harness-versions",
            Self::BotPolicy => "bot-policy",
            Self::DeviceRecord => "device-record",
            Self::PeerCheck => "peer-check",
            Self::AccountKey => "account-key",
            Self::Other(name) => name,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct KeyId {
    pub purpose: Purpose,
    pub key_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyState {
    Active,
    Retired,
    Compromised,
}

// Declaration order is ASCII order on the wire, for cutoff validation and searching.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum CatalogKind {
    Defaults,
    PublisherCert,
    RegistryKey,
    Tombstone,
}

impl CatalogKind {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "defaults" => Self::Defaults,
            "publisher-cert" => Self::PublisherCert,
            "registry-key" => Self::RegistryKey,
            "tombstone" => Self::Tombstone,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Cutoff {
    Sequence {
        seq: u64,
        sha256: [u8; 32],
    },
    Model {
        release: u64,
        state_hash: [u8; 32],
        snapshot_sha256: [u8; 32],
        history_sha256: [u8; 32],
    },
    Catalog(Vec<(CatalogKind, [u8; 32])>),
    Opaque(Value),
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) public_key: VerifyingKey,
    pub(crate) state: KeyState,
    pub(crate) cutoff: Option<Cutoff>,
}

#[derive(Clone)]
pub(crate) struct Document {
    pub(crate) seq: u64,
    pub(crate) issued_at: String,
    pub(crate) keys: BTreeMap<KeyId, Entry>,
}

pub(crate) fn parse(bytes: &[u8], root: &TrustRoot) -> Result<Document, TrustError> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(TrustError::DocumentTooLarge);
    }
    let [format, seq, issued_at, keys] =
        exact(json::parse(bytes)?, ["format", "seq", "issued_at", "keys"])
            .ok_or(TrustError::InvalidDocument)?;
    if text(format).ok_or(TrustError::InvalidDocument)? != FORMAT {
        return Err(TrustError::WrongFormat);
    }
    let seq = json::positive_integer(seq).ok_or(TrustError::InvalidNumber)?;
    let issued_at = text(issued_at)
        .filter(|s| is_utc(s))
        .ok_or(TrustError::InvalidIssuedAt)?;
    let Value::Array(keys) = keys else {
        return Err(TrustError::InvalidDocument);
    };
    if keys.is_empty() {
        return Err(TrustError::InvalidDocument);
    }
    let mut entries = BTreeMap::new();
    let mut public_keys = BTreeSet::new();
    let root_point = root.public_key.to_edwards().compress().to_bytes();
    let mut publisher_active = false;
    for key in keys {
        let (id, entry) = entry(key)?;
        if entry.public_key.as_bytes() == &root_point {
            return Err(TrustError::RootKeyReuse);
        }
        if !public_keys.insert(*entry.public_key.as_bytes()) {
            return Err(TrustError::DuplicatePublicKey);
        }
        if id.purpose == Purpose::PublisherCert && entry.state == KeyState::Active {
            if publisher_active {
                return Err(TrustError::MultipleActivePublishers);
            }
            publisher_active = true;
        }
        if entries.insert(id, entry).is_some() {
            return Err(TrustError::DuplicateIdentity);
        }
    }
    Ok(Document {
        seq,
        issued_at,
        keys: entries,
    })
}

pub(crate) fn validate_key(key: &VerifyingKey) -> Result<(), TrustError> {
    if key.is_weak() || key.to_edwards().compress().to_bytes() != *key.as_bytes() {
        return Err(TrustError::InvalidPublicKey);
    }
    Ok(())
}

fn entry(value: Value) -> Result<(KeyId, Entry), TrustError> {
    let Value::Object(mut object) = value else {
        return Err(TrustError::InvalidDocument);
    };
    let cutoff = object.remove("cutoff");
    let [purpose, key_id, public_key, state] = exact(
        Value::Object(object),
        ["purpose", "key_id", "public_key", "state"],
    )
    .ok_or(TrustError::InvalidDocument)?;
    let purpose = text(purpose)
        .filter(|s| valid_purpose(s))
        .ok_or(TrustError::InvalidPurpose)?;
    let purpose = Purpose::from_name(&purpose);
    let key_id = text(key_id)
        .filter(|s| valid_key_id(s))
        .ok_or(TrustError::InvalidKeyId)?;
    let bytes = text(public_key)
        .and_then(|s| decode_hex(&s))
        .ok_or(TrustError::InvalidPublicKey)?;
    let public_key = VerifyingKey::from_bytes(&bytes).map_err(|_| TrustError::InvalidPublicKey)?;
    validate_key(&public_key)?;
    let state = match text(state).as_deref() {
        Some("active") => KeyState::Active,
        Some("retired") => KeyState::Retired,
        Some("compromised") => KeyState::Compromised,
        _ => return Err(TrustError::InvalidState),
    };
    let cutoff = match cutoff {
        None => None,
        Some(_) if state == KeyState::Active => return Err(TrustError::InvalidCutoff),
        Some(cutoff) => Some(parse_cutoff(&purpose, cutoff).ok_or(TrustError::InvalidCutoff)?),
    };
    Ok((
        KeyId { purpose, key_id },
        Entry {
            public_key,
            state,
            cutoff,
        },
    ))
}

fn parse_cutoff(purpose: &Purpose, value: Value) -> Option<Cutoff> {
    match purpose {
        Purpose::HarnessVersions | Purpose::BotPolicy => {
            let [seq, sha256] = exact(value, ["seq", "sha256"])?;
            Some(Cutoff::Sequence {
                seq: json::positive_integer(seq)?,
                sha256: hash(sha256)?,
            })
        }
        Purpose::ModelsRelease => {
            let [release, state, snapshot, history] = exact(
                value,
                ["release", "state_hash", "snapshot_sha256", "history_sha256"],
            )?;
            Some(Cutoff::Model {
                release: json::positive_integer(release)?,
                state_hash: hash(state)?,
                snapshot_sha256: hash(snapshot)?,
                history_sha256: hash(history)?,
            })
        }
        Purpose::CatalogRoot | Purpose::PublisherCert => {
            let Value::Array(records) = value else {
                return None;
            };
            if records.is_empty() {
                return None;
            }
            let mut cutoff = Vec::with_capacity(records.len());
            for record in records {
                let [kind, sha256] = exact(record, ["kind", "sha256"])?;
                let kind = CatalogKind::from_name(&text(kind)?)?;
                if (*purpose == Purpose::PublisherCert) != (kind == CatalogKind::PublisherCert) {
                    return None;
                }
                let record = (kind, hash(sha256)?);
                if cutoff.last().is_some_and(|last| last >= &record) {
                    return None;
                }
                cutoff.push(record);
            }
            Some(Cutoff::Catalog(cutoff))
        }
        Purpose::Other(_) => match &value {
            Value::Object(map) if !map.is_empty() => Some(Cutoff::Opaque(value)),
            Value::Array(array) if !array.is_empty() => Some(Cutoff::Opaque(value)),
            _ => None,
        },
        Purpose::ReleaseIndex
        | Purpose::DeviceRecord
        | Purpose::PeerCheck
        | Purpose::AccountKey => None,
    }
}

pub(crate) fn exact<const N: usize>(value: Value, names: [&str; N]) -> Option<[Value; N]> {
    let Value::Object(mut object) = value else {
        return None;
    };
    if object.len() != N {
        return None;
    }
    let mut values = Vec::with_capacity(N);
    for name in names {
        values.push(object.remove(name)?);
    }
    values.try_into().ok()
}

pub(crate) fn text(value: Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s),
        _ => None,
    }
}

pub(crate) fn decode_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(s, &mut bytes).ok()?;
    Some(bytes)
}

fn hash(value: Value) -> Option<[u8; 32]> {
    decode_hex(&text(value)?)
}

fn valid_purpose(purpose: &str) -> bool {
    purpose.len() <= 64
        && matches!(purpose.as_bytes().first(), Some(b'a'..=b'z'))
        && purpose
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

pub(crate) fn valid_key_id(id: &str) -> bool {
    id.len() <= 64
        && matches!(id.as_bytes().first(), Some(b'a'..=b'z' | b'0'..=b'9'))
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b':' | b'-'))
}

fn is_utc(value: &str) -> bool {
    let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1, b'T', h0, h1, b':', n0, n1, b':', s0, s1, b'Z'] =
        value.as_bytes()
    else {
        return false;
    };
    let fields = [
        *y0, *y1, *y2, *y3, *m0, *m1, *d0, *d1, *h0, *h1, *n0, *n1, *s0, *s1,
    ];
    if !fields.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let pair = |i: usize| (fields[i] - b'0') * 10 + fields[i + 1] - b'0';
    let year = u16::from(pair(0)) * 100 + u16::from(pair(2));
    let days = match pair(4) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    year != 0 && (1..=days).contains(&pair(6)) && pair(8) < 24 && pair(10) < 60 && pair(12) < 60
}
