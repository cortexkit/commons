//! Runs the published fixtures against the verifier and evaluators.

use std::collections::{BTreeMap, BTreeSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_fleet_records::{
    bucket_key, effective, fingerprint, result, select_setting, signing_input, vectors, verify,
    Context, DeviceKey, EffectiveSet, GrantFacts, KeyBook, Kind, Record, Refusal, RemovalFacts,
    SettingSubject, Signer,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixtures {
    schema: String,
    fleet_id: String,
    machine_id: String,
    now_ms: u64,
    registered_at_ms: u64,
    keys: Keys,
    result_binding: ResultBinding,
    wire: Vec<WireCase>,
    effective: Vec<EffectiveCase>,
    settings: Vec<SettingCase>,
}

#[derive(Deserialize)]
struct Keys {
    devices: BTreeMap<String, String>,
    computers: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct ResultBinding {
    record_id: String,
    record_digest: String,
    expected_guard: String,
}

struct Book<'a> {
    keys: &'a Keys,
    registered_at_ms: u64,
    removed_after: Option<u64>,
    hide_device_keys: bool,
}

impl KeyBook for Book<'_> {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        if self.hide_device_keys {
            return None;
        }
        Some(DeviceKey {
            public_key: URL_SAFE_NO_PAD
                .decode(self.keys.devices.get(fingerprint)?)
                .unwrap(),
            registered_at_ms: self.registered_at_ms,
            removed_after: self.removed_after,
        })
    }

    fn computer(&self, id: &str) -> Vec<[u8; 32]> {
        self.keys
            .computers
            .get(id)
            .into_iter()
            .flatten()
            .map(|key| URL_SAFE_NO_PAD.decode(key).unwrap().try_into().unwrap())
            .collect()
    }
}

#[derive(Deserialize)]
struct WireCase {
    name: String,
    context: Overrides,
    expected: String,
    kind: Kind,
    container: String,
    canonical_record: Option<String>,
    canonical_payload: Option<String>,
    signing_input: Option<String>,
    bucket_key: Option<String>,
    signer: Option<Signer>,
}

#[derive(Deserialize)]
struct Overrides {
    expected_kind: Option<Kind>,
    now_ms: Option<u64>,
    first_apply: Option<bool>,
    registered_at_ms: Option<u64>,
    removed_after: Option<u64>,
    #[serde(default)]
    hide_device_keys: bool,
    #[serde(default)]
    common_verifier: bool,
    record_id: Option<String>,
    record_digest: Option<String>,
    machine_id: Option<String>,
    expected_guard: Option<String>,
}

#[derive(Deserialize)]
struct EffectiveCase {
    name: String,
    grants: Vec<GrantFacts>,
    removals: Vec<RemovalFacts>,
    now_ms: u64,
    expected: EffectiveSet,
}

#[derive(Deserialize)]
struct SettingCase {
    name: String,
    settings: Vec<Record>,
    subject: SettingSubject,
    winner: String,
    winner_digest: String,
    conflicts: BTreeMap<u64, Vec<(String, String)>>,
}

fn fixtures() -> Fixtures {
    let data: Fixtures = serde_json::from_str(vectors::VECTORS_JSON).unwrap();
    assert_eq!(data.schema, "fleet-records/v1");
    data
}

#[test]
fn fleet_vectors_wire_cases() {
    let data = fixtures();
    let mut names = BTreeSet::new();
    let mut refusals = BTreeSet::new();
    let mut noncanonical = Vec::new();
    for (digest, key) in &data.keys.devices {
        assert_eq!(&fingerprint(&URL_SAFE_NO_PAD.decode(key).unwrap()), digest);
    }
    for case in &data.wire {
        assert!(names.insert(&case.name), "duplicate fixture: {}", case.name);
        let config = &case.context;
        let keys = Book {
            keys: &data.keys,
            registered_at_ms: config.registered_at_ms.unwrap_or(data.registered_at_ms),
            removed_after: config.removed_after,
            hide_device_keys: config.hide_device_keys,
        };
        let now_ms = config.now_ms.unwrap_or(data.now_ms);
        let checked = if case.kind == Kind::Result && !config.common_verifier {
            result::verify(
                case.container.as_bytes(),
                &result::ResultContext {
                    fleet_id: &data.fleet_id,
                    machine_id: config.machine_id.as_deref().unwrap_or(&data.machine_id),
                    expected_guard: config
                        .expected_guard
                        .as_deref()
                        .unwrap_or(&data.result_binding.expected_guard),
                    now_ms,
                    keys: &keys,
                    record_id: config
                        .record_id
                        .as_deref()
                        .unwrap_or(&data.result_binding.record_id),
                    record_digest: config
                        .record_digest
                        .as_deref()
                        .unwrap_or(&data.result_binding.record_digest),
                },
            )
            .map(|record| (Record::Result(record), None, None))
        } else {
            verify(
                case.container.as_bytes(),
                &Context {
                    expected_kinds: &[config.expected_kind.unwrap_or(case.kind)],
                    fleet_id: &data.fleet_id,
                    machine_id: &data.machine_id,
                    now_ms,
                    keys: &keys,
                    first_apply: config.first_apply.unwrap_or(true),
                },
            )
            .map(|record| (record.record, record.payload, Some(record.signer)))
        };
        match checked {
            Ok((record, payload, signer)) => {
                assert_eq!(case.expected, "verified", "{}", case.name);
                assert_eq!(
                    record.canonical_bytes().unwrap(),
                    case.canonical_record.as_ref().unwrap().as_bytes(),
                    "{}",
                    case.name
                );
                assert_eq!(
                    payload.as_deref(),
                    case.canonical_payload.as_ref().map(String::as_bytes),
                    "{}",
                    case.name
                );
                assert_eq!(signer, case.signer, "{}", case.name);
                let input = match signer {
                    Some(signer) => signing_input(&record, &signer),
                    None => record.canonical_bytes().unwrap(),
                };
                assert_eq!(
                    input,
                    case.signing_input.as_ref().unwrap().as_bytes(),
                    "{}",
                    case.name
                );
                assert_eq!(
                    bucket_key(&record).unwrap(),
                    *case.bucket_key.as_ref().unwrap(),
                    "{}",
                    case.name
                );
            }
            Err(error) => {
                assert_eq!(error.code(), case.expected, "{}", case.name);
                refusals.insert(error.code());
                if error == Refusal::RecordNotCanonical {
                    let canonical = case.canonical_record.as_ref().unwrap().as_bytes();
                    assert_eq!(
                        Record::decode(canonical)
                            .unwrap()
                            .canonical_bytes()
                            .unwrap(),
                        canonical,
                        "{}",
                        case.name
                    );
                    noncanonical.push(case.kind);
                }
            }
        }
    }
    assert_eq!(
        noncanonical,
        [Kind::Grant, Kind::Revoke, Kind::Setting, Kind::Result]
    );
    assert_eq!(
        refusals,
        BTreeSet::from([
            "record_invalid",
            "record_not_canonical",
            "kind_unexpected",
            "fleet_mismatch",
            "not_addressed",
            "fleet_scope_refused",
            "signer_form_refused",
            "signer_unknown",
            "signer_removed",
            "signature_invalid",
            "issued_in_future",
            "window_too_long",
            "expired",
            "payload_missing",
            "payload_not_canonical",
            "payload_digest_mismatch",
            "result_mismatch",
        ])
    );
}

#[test]
fn fleet_vectors_distinct_devices_verify_the_same_grant_and_bucket_key() {
    let data = fixtures();
    let keys = Book {
        keys: &data.keys,
        registered_at_ms: data.registered_at_ms,
        removed_after: None,
        hide_device_keys: false,
    };
    let context = Context {
        expected_kinds: &[Kind::Grant],
        fleet_id: &data.fleet_id,
        machine_id: &data.machine_id,
        now_ms: data.now_ms,
        keys: &keys,
        first_apply: true,
    };
    let load = |name| {
        let case = data.wire.iter().find(|case| case.name == name).unwrap();
        verify(case.container.as_bytes(), &context).unwrap()
    };
    let p256 = load("grant_p256");
    let rsa = load("grant_rsa_same_record");
    assert_ne!(p256.signer, rsa.signer);
    assert_eq!(p256.record, rsa.record);
    assert_eq!(bucket_key(&p256.record), bucket_key(&rsa.record));
}

#[test]
fn fleet_vectors_effective_cases() {
    for case in fixtures().effective {
        assert_eq!(
            effective(&case.grants, &case.removals, case.now_ms),
            case.expected,
            "{}",
            case.name
        );
    }
}

#[test]
fn fleet_vectors_setting_cases() {
    for case in fixtures().settings {
        let mut settings: Vec<_> = case
            .settings
            .into_iter()
            .map(|record| match record {
                Record::Setting(setting) => setting,
                _ => panic!("{}: not a setting", case.name),
            })
            .collect();
        for _ in 0..2 {
            let selected = select_setting(&settings, &case.subject).unwrap();
            let identity = |setting: &cortexkit_fleet_records::Setting| {
                let bytes = Record::Setting(setting.clone()).canonical_bytes().unwrap();
                (setting.id.clone(), fingerprint(&bytes))
            };
            assert_eq!(
                identity(selected.current),
                (case.winner.clone(), case.winner_digest.clone()),
                "{}",
                case.name
            );
            let conflicts: BTreeMap<_, _> = selected
                .conflicts
                .into_iter()
                .map(|(generation, records)| {
                    (generation, records.into_iter().map(identity).collect())
                })
                .collect();
            assert_eq!(conflicts, case.conflicts, "{}", case.name);
            settings.reverse();
        }
    }
}

#[test]
fn fleet_vectors_checksums() {
    let mut found = BTreeSet::new();
    for line in vectors::SHA256SUMS.lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        let (_, text) = vectors::FILES
            .iter()
            .find(|(file, _)| *file == name)
            .unwrap();
        assert!(found.insert(name));
        assert_eq!(fingerprint(text.as_bytes()), digest, "{name}");
    }
    assert_eq!(
        found,
        vectors::FILES.iter().map(|(name, _)| *name).collect()
    );
}
