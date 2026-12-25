//! Runs the published fixtures against the verifier and evaluators.

use std::collections::{BTreeMap, BTreeSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_fleet_records::{
    bucket_key, denies_in_force, effective, encode_list_container, fingerprint, list_signing_input,
    result, select_setting, signing_input, vectors, verify, verify_list, verify_tapped, Context,
    DeviceKey, EffectiveSet, GrantFacts, KeyBook, Kind, Record, Refusal, RemovalFacts,
    SettingSubject, Signer, MAX_CONTAINER_BYTES,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixtures {
    #[serde(flatten)]
    root: WireFixtures,
    effective: Vec<EffectiveCase>,
    settings: Vec<SettingCase>,
}

/// Cases for denies, their lifts and the denies that stay in force.
#[derive(Deserialize)]
struct DenyFixtures {
    #[serde(flatten)]
    root: WireFixtures,
    in_force: Vec<InForceCase>,
}

/// The document root that every file but `list-vectors.json` has.
#[derive(Deserialize)]
struct WireFixtures {
    schema: String,
    fleet_id: String,
    machine_id: String,
    now_ms: u64,
    registered_at_ms: u64,
    keys: Keys,
    result_binding: ResultBinding,
    wire: Vec<WireCase>,
}

#[derive(Deserialize)]
struct Keys {
    devices: BTreeMap<String, String>,
    #[serde(default)]
    tap_devices: BTreeMap<String, String>,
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
    hide_tap_keys: bool,
}

impl Book<'_> {
    fn known(&self, public_key: &str) -> DeviceKey {
        DeviceKey {
            public_key: URL_SAFE_NO_PAD.decode(public_key).unwrap(),
            registered_at_ms: self.registered_at_ms,
            removed_after: self.removed_after,
        }
    }
}

impl KeyBook for Book<'_> {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        if self.hide_device_keys {
            return None;
        }
        Some(self.known(self.keys.devices.get(fingerprint)?))
    }

    fn tap_device(&self, fingerprint: &str) -> Option<DeviceKey> {
        if self.hide_tap_keys {
            return None;
        }
        Some(self.known(self.keys.tap_devices.get(fingerprint)?))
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

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Function {
    Verify,
    VerifyTapped,
    ResultVerify,
}

#[derive(Deserialize)]
struct WireCase {
    name: String,
    /// Named by every case of `tap-vectors.json` and `ahead-vectors.json`, and only there.
    function: Option<Function>,
    context: Overrides,
    expected: String,
    kind: Kind,
    container: String,
    canonical_record: Option<String>,
    canonical_payload: Option<String>,
    signing_input: Option<String>,
    bucket_key: Option<String>,
    signer: Option<Signer>,
    /// The signed list, for a verified case that has one.
    digests: Option<Vec<String>>,
}

/// Cases for one device signature over a list of digests.
#[derive(Deserialize)]
struct ListFixtures {
    schema: String,
    fleet_id: String,
    machine_id: String,
    now_ms: u64,
    registered_at_ms: u64,
    keys: Keys,
    result_binding: ResultBinding,
    lists: Vec<SignedList>,
    wire: Vec<ListWireCase>,
    verify_list: Vec<VerifyListCase>,
}

#[derive(Deserialize)]
struct SignedList {
    name: String,
    signer: Signer,
    digests: Vec<String>,
    signing_input: String,
    signature: String,
    grants: Vec<ListedRecord>,
    #[serde(default)]
    settings: Vec<ListedRecord>,
    #[serde(default)]
    lifts: Vec<ListedRecord>,
    documents: Vec<ListedDocument>,
}

#[derive(Deserialize)]
struct ListedRecord {
    digest: String,
    canonical_record: String,
    canonical_payload: Option<String>,
    bucket_key: String,
    container: String,
}

#[derive(Deserialize)]
struct ListedDocument {
    digest: String,
    canonical_document: String,
}

#[derive(Deserialize)]
struct ListWireCase {
    #[serde(flatten)]
    case: WireCase,
    pad_to_bytes: Option<usize>,
}

#[derive(Deserialize)]
struct VerifyListCase {
    name: String,
    expected: String,
    digests: Vec<String>,
    digest: String,
    signer: Signer,
    signature: String,
    public_key: String,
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
    hide_tap_keys: bool,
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

#[derive(Deserialize)]
struct InForceCase {
    name: String,
    denies: Vec<Record>,
    lifts: Vec<Record>,
    expected: BTreeSet<String>,
}

fn fixtures() -> Fixtures {
    let data: Fixtures = serde_json::from_str(vectors::VECTORS_JSON).unwrap();
    assert_eq!(data.root.schema, "fleet-records/v1");
    data
}

/// Runs every wire case. Returns the refusal codes that occurred and the kinds of
/// the noncanonical cases.
fn check_wire_cases(data: &WireFixtures) -> (BTreeSet<&'static str>, Vec<Kind>) {
    let mut names = BTreeSet::new();
    let mut refusals = BTreeSet::new();
    let mut noncanonical = Vec::new();
    for (digest, key) in data.keys.devices.iter().chain(&data.keys.tap_devices) {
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
            hide_tap_keys: config.hide_tap_keys,
        };
        let now_ms = config.now_ms.unwrap_or(data.now_ms);
        let function =
            case.function
                .unwrap_or(if case.kind == Kind::Result && !config.common_verifier {
                    Function::ResultVerify
                } else {
                    Function::Verify
                });
        let checked = if function == Function::ResultVerify {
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
            let verify = if function == Function::VerifyTapped {
                verify_tapped
            } else {
                verify
            };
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
            .map(|record| {
                assert_eq!(record.digests, case.digests, "{}", case.name);
                (record.record, record.payload, Some(record.signer))
            })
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
                let input = match (signer, &case.digests) {
                    (Some(signer), Some(digests)) => list_signing_input(digests, &signer).unwrap(),
                    (Some(signer), None) => signing_input(&record, &signer),
                    (None, _) => record.canonical_bytes().unwrap(),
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
    (refusals, noncanonical)
}

#[test]
fn fleet_vectors_wire_cases() {
    let (refusals, noncanonical) = check_wire_cases(&fixtures().root);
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

fn deny_fixtures() -> DenyFixtures {
    let data: DenyFixtures = serde_json::from_str(vectors::DENY_VECTORS_JSON).unwrap();
    assert_eq!(data.root.schema, "fleet-records-denies/v1");
    data
}

#[test]
fn fleet_deny_vectors_wire_cases() {
    let (refusals, noncanonical) = check_wire_cases(&deny_fixtures().root);
    assert_eq!(noncanonical, [Kind::Deny, Kind::DenyLift]);
    // Neither kind has a delivery window, is refused for the scope "fleet", or is
    // refused because its device was removed later.
    assert_eq!(
        refusals,
        BTreeSet::from([
            "record_invalid",
            "record_not_canonical",
            "kind_unexpected",
            "fleet_mismatch",
            "not_addressed",
            "signer_form_refused",
            "signer_unknown",
            "signature_invalid",
            "issued_in_future",
            "payload_missing",
            "payload_not_canonical",
            "payload_digest_mismatch",
        ])
    );
}

#[test]
fn fleet_tap_vectors_wire_cases() {
    let data: WireFixtures = serde_json::from_str(vectors::TAP_VECTORS_JSON).unwrap();
    assert_eq!(data.schema, "fleet-records-taps/v1");
    let functions: BTreeSet<_> = data
        .wire
        .iter()
        .map(|case| case.function.expect("each case names its function"))
        .collect();
    assert_eq!(
        functions,
        BTreeSet::from([
            Function::Verify,
            Function::VerifyTapped,
            Function::ResultVerify
        ])
    );
    let (refusals, noncanonical) = check_wire_cases(&data);
    assert_eq!(noncanonical, [Kind::Grant]);
    // Every refusal of the verification table.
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
        ])
    );
}

#[test]
fn fleet_ahead_vectors_wire_cases() {
    let data: WireFixtures = serde_json::from_str(vectors::AHEAD_VECTORS_JSON).unwrap();
    assert_eq!(data.schema, "fleet-records-ahead/v1");
    let (refusals, _) = check_wire_cases(&data);
    assert_eq!(
        refusals,
        BTreeSet::from(["issued_in_future", "signature_invalid"])
    );
    // Each kind has a case on both sides of its limit.
    let verdicts = |verdict: &str| -> BTreeSet<_> {
        let cases = data.wire.iter().filter(|case| case.expected == verdict);
        cases.map(|case| format!("{:?}", case.kind)).collect()
    };
    assert_eq!(verdicts("verified").len(), 6);
    assert_eq!(verdicts("verified"), verdicts("issued_in_future"));
}

#[test]
fn fleet_deny_vectors_in_force_cases_in_any_order() {
    let mut names = BTreeSet::new();
    for case in deny_fixtures().in_force {
        let name = case.name;
        // Each record goes through its bytes, so the cases hold only valid records.
        let decoded = |record: Record| Record::decode(&record.canonical_bytes().unwrap()).unwrap();
        let mut denies: Vec<_> = case
            .denies
            .into_iter()
            .map(|record| match decoded(record) {
                Record::Deny(deny) => deny,
                _ => panic!("{name}: not a deny"),
            })
            .collect();
        let mut lifts: Vec<_> = case
            .lifts
            .into_iter()
            .map(|record| match decoded(record) {
                Record::DenyLift(lift) => lift,
                _ => panic!("{name}: not a lift"),
            })
            .collect();
        for _ in 0..2 {
            for _ in 0..2 {
                assert_eq!(denies_in_force(&denies, &lifts), case.expected, "{name}");
                lifts.reverse();
            }
            denies.reverse();
        }
        assert!(names.insert(name));
    }
}

#[test]
fn fleet_vectors_distinct_devices_verify_the_same_grant_and_bucket_key() {
    let data = fixtures().root;
    let keys = Book {
        keys: &data.keys,
        registered_at_ms: data.registered_at_ms,
        removed_after: None,
        hide_device_keys: false,
        hide_tap_keys: false,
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

fn list_fixtures() -> ListFixtures {
    let data: ListFixtures = serde_json::from_str(vectors::LIST_VECTORS_JSON).unwrap();
    assert_eq!(data.schema, "fleet-records-lists/v1");
    data
}

#[test]
fn fleet_list_vectors_verify_each_record_by_itself() {
    let data = list_fixtures();
    let keys = Book {
        keys: &data.keys,
        registered_at_ms: data.registered_at_ms,
        removed_after: None,
        hide_device_keys: false,
        hide_tap_keys: false,
    };
    let mut shapes = Vec::new();
    for list in &data.lists {
        let name = &list.name;
        let signature = URL_SAFE_NO_PAD.decode(&list.signature).unwrap();
        // The signing helper accepts any order and always gives the one ascending text.
        let mut reversed = list.digests.clone();
        reversed.reverse();
        assert_ne!(reversed, list.digests, "{name}");
        for digests in [&list.digests, &reversed] {
            assert_eq!(
                list_signing_input(digests, &list.signer).unwrap(),
                list.signing_input.as_bytes(),
                "{name}"
            );
        }
        let mut found = Vec::new();
        let grants = list.grants.iter().map(|record| (Kind::Grant, record));
        let settings = list.settings.iter().map(|record| (Kind::Setting, record));
        let lifts = list.lifts.iter().map(|record| (Kind::DenyLift, record));
        for (kind, listed) in grants.chain(settings).chain(lifts) {
            let verified = verify(
                listed.container.as_bytes(),
                &Context {
                    expected_kinds: &[kind],
                    fleet_id: &data.fleet_id,
                    machine_id: &data.machine_id,
                    now_ms: data.now_ms,
                    keys: &keys,
                    first_apply: true,
                },
            )
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let payload = listed.canonical_payload.as_ref().map(String::as_bytes);
            assert_eq!(
                verified.record.canonical_bytes().unwrap(),
                listed.canonical_record.as_bytes()
            );
            assert_eq!(verified.record.canonical_digest().unwrap(), listed.digest);
            assert_eq!(verified.payload.as_deref(), payload);
            assert_eq!(verified.signer, list.signer);
            assert_eq!(verified.digests.as_ref(), Some(&list.digests), "{name}");
            assert_eq!(bucket_key(&verified.record).unwrap(), listed.bucket_key);
            let encoded = encode_list_container(
                &verified.record,
                &list.signer,
                &list.digests,
                &signature,
                payload,
            )
            .unwrap();
            let json = |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
            assert_eq!(json(&encoded), json(listed.container.as_bytes()), "{name}");
            found.push(listed.digest.clone());
        }
        for document in &list.documents {
            assert_eq!(
                fingerprint(document.canonical_document.as_bytes()),
                document.digest
            );
            found.push(document.digest.clone());
        }
        found.sort();
        assert_eq!(found, list.digests, "{name}");
        shapes.push((
            name.as_str(),
            [
                list.grants.len(),
                list.settings.len(),
                list.lifts.len(),
                list.documents.len(),
            ],
        ));
    }
    assert_eq!(
        shapes,
        [
            ("two_grants_p256", [2, 0, 0, 0]),
            ("32_grants_p256", [32, 0, 0, 0]),
            ("64_grants_p256", [64, 0, 0, 0]),
            ("grant_and_document_p256", [1, 0, 0, 1]),
            ("two_grants_rsa", [2, 0, 0, 0]),
            ("32_grants_rsa", [32, 0, 0, 0]),
            ("64_grants_rsa", [64, 0, 0, 0]),
            ("grant_and_document_rsa", [1, 0, 0, 1]),
            ("two_settings_p256", [0, 2, 0, 0]),
            ("two_lifts_p256", [0, 0, 2, 0]),
            ("grant_setting_and_lift_p256", [1, 1, 1, 0]),
            ("two_settings_rsa", [0, 2, 0, 0]),
            ("two_lifts_rsa", [0, 0, 2, 0]),
            ("grant_setting_and_lift_rsa", [1, 1, 1, 0]),
        ]
    );
}

#[test]
fn fleet_list_vectors_wire_cases() {
    let data = list_fixtures();
    let mut names = BTreeSet::new();
    for ListWireCase { case, pad_to_bytes } in &data.wire {
        let name = &case.name;
        assert!(names.insert(name), "duplicate fixture: {name}");
        let config = &case.context;
        let keys = Book {
            keys: &data.keys,
            registered_at_ms: data.registered_at_ms,
            removed_after: config.removed_after,
            hide_device_keys: config.hide_device_keys,
            hide_tap_keys: config.hide_tap_keys,
        };
        let now_ms = config.now_ms.unwrap_or(data.now_ms);
        let mut container = case.container.clone().into_bytes();
        if let Some(size) = *pad_to_bytes {
            assert!(container.len() < size, "{name}");
            container.resize(size, b' ');
        }
        if case.kind == Kind::Result {
            let refusal = result::verify(
                &container,
                &result::ResultContext {
                    fleet_id: &data.fleet_id,
                    machine_id: &data.machine_id,
                    expected_guard: &data.result_binding.expected_guard,
                    now_ms,
                    keys: &keys,
                    record_id: &data.result_binding.record_id,
                    record_digest: &data.result_binding.record_digest,
                },
            )
            .unwrap_err();
            assert_eq!(refusal.code(), case.expected, "{name}");
            continue;
        }
        let checked = verify(
            &container,
            &Context {
                expected_kinds: &[config.expected_kind.unwrap_or(case.kind)],
                fleet_id: &data.fleet_id,
                machine_id: &data.machine_id,
                now_ms,
                keys: &keys,
                first_apply: true,
            },
        );
        match checked {
            Ok(verified) => {
                assert_eq!(case.expected, "verified", "{name}");
                let digests = case.digests.as_ref().unwrap();
                assert_eq!(verified.digests.as_ref(), Some(digests), "{name}");
                assert_eq!(
                    list_signing_input(digests, &verified.signer).unwrap(),
                    case.signing_input.as_ref().unwrap().as_bytes(),
                    "{name}"
                );
                assert_eq!(Some(verified.signer), case.signer, "{name}");
                assert_eq!(
                    verified.record.canonical_bytes().unwrap(),
                    case.canonical_record.as_ref().unwrap().as_bytes(),
                    "{name}"
                );
                assert_eq!(
                    verified.payload.as_deref(),
                    case.canonical_payload.as_ref().map(String::as_bytes),
                    "{name}"
                );
                assert_eq!(
                    bucket_key(&verified.record).unwrap(),
                    *case.bucket_key.as_ref().unwrap(),
                    "{name}"
                );
            }
            Err(refusal) => assert_eq!(refusal.code(), case.expected, "{name}"),
        }
    }
    let sizes: BTreeSet<_> = data
        .wire
        .iter()
        .filter_map(|case| case.pad_to_bytes)
        .collect();
    assert_eq!(
        sizes,
        BTreeSet::from([MAX_CONTAINER_BYTES, MAX_CONTAINER_BYTES + 1])
    );
}

#[test]
fn fleet_list_vectors_verify_list_cases() {
    let mut names = BTreeSet::new();
    let mut verified = 0;
    for case in list_fixtures().verify_list {
        let code = match verify_list(
            &case.digests,
            &case.digest,
            &case.signer,
            &URL_SAFE_NO_PAD.decode(&case.signature).unwrap(),
            &URL_SAFE_NO_PAD.decode(&case.public_key).unwrap(),
        ) {
            Ok(()) => {
                verified += 1;
                "verified"
            }
            Err(refusal) => refusal.code(),
        };
        assert_eq!(code, case.expected, "{}", case.name);
        assert!(names.insert(case.name));
    }
    assert_eq!(verified, 2, "one per device algorithm");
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
