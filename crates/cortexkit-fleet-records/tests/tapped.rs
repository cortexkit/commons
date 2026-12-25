//! Keys that sign after a tap: which list a key counts in, which record forms it may sign,
//! and that `verify_tapped` makes every other check of `verify`.

use cortexkit_fleet_records::{
    encode_container, encode_list_container, fingerprint, list_signing_input,
    result::{ResultRecord, State},
    signing_input, verify, verify_tapped, Cancel, Computers, Context, Deny, DenyLift, DeviceKey,
    Grant, KeyBook, Kind, LiftedDeny, Record, Refusal, Revoke, Setting, SettingSubject, Signer,
    Verified,
};
use ed25519_dalek::Signer as _;
use p256::ecdsa::{Signature, SigningKey};

const ID: &str = "00000000000000000000000000000001";
const MACHINE: &str = "0000000000000000000000000000000a";
const OTHER_MACHINE: &str = "0000000000000000000000000000000b";
const PAYLOAD: &[u8] = b"[]";
const ISSUED: u64 = 1_000;
const NOW: u64 = 2_000;
const MINUTE: u64 = 60 * 1_000;
const DAY: u64 = 24 * 60 * MINUTE;
const EVERY_KIND: &[Kind] = &[
    Kind::Grant,
    Kind::Revoke,
    Kind::Setting,
    Kind::Deny,
    Kind::DenyLift,
    Kind::Result,
];

struct Device {
    key: SigningKey,
    public: Vec<u8>,
}

impl Device {
    fn new(seed: u8) -> Self {
        let key = SigningKey::from_slice(&[seed; 32]).unwrap();
        let public = key
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec();
        Self { key, public }
    }

    fn signer(&self) -> Signer {
        Signer::Device {
            fingerprint: fingerprint(&self.public),
        }
    }

    fn sign(&self, text: &[u8]) -> Vec<u8> {
        let signature: Signature = self.key.sign(text);
        signature.to_der().as_bytes().to_vec()
    }

    /// Signs the record by itself.
    fn container(&self, record: &Record, payload: Option<&[u8]>) -> Vec<u8> {
        let signer = self.signer();
        let signature = self.sign(&signing_input(record, &signer));
        encode_container(record, &signer, &signature, payload).unwrap()
    }

    /// Signs the record in a list with one other digest.
    fn list_container(&self, record: &Record, payload: Option<&[u8]>) -> Vec<u8> {
        let signer = self.signer();
        let mut digests = [record.canonical_digest().unwrap(), "f".repeat(64)];
        digests.sort();
        let signature = self.sign(&list_signing_input(&digests, &signer).unwrap());
        encode_list_container(record, &signer, &digests, &signature, payload).unwrap()
    }

    fn known(&self, registered_at_ms: u64, removed_after: Option<u64>) -> DeviceKey {
        DeviceKey {
            public_key: self.public.clone(),
            registered_at_ms,
            removed_after,
        }
    }
}

fn first() -> Device {
    Device::new(0x11)
}

fn tap() -> Device {
    Device::new(0x22)
}

fn computer() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[0x33; 32])
}

fn find(list: &[DeviceKey], wanted: &str) -> Option<DeviceKey> {
    list.iter()
        .find(|key| fingerprint(&key.public_key) == wanted)
        .cloned()
}

struct Book {
    first: Vec<DeviceKey>,
    tap: Vec<DeviceKey>,
}

impl KeyBook for Book {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        find(&self.first, fingerprint)
    }
    fn tap_device(&self, fingerprint: &str) -> Option<DeviceKey> {
        find(&self.tap, fingerprint)
    }
    fn computer(&self, id: &str) -> Vec<[u8; 32]> {
        let key = computer().verifying_key().to_bytes();
        (id == MACHINE).then_some(key).into_iter().collect()
    }
}

/// Has no second list: it leaves `tap_device` to the default of the trait.
struct BookWithoutTaps(Book);

impl KeyBook for BookWithoutTaps {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        self.0.device(fingerprint)
    }
    fn computer(&self, id: &str) -> Vec<[u8; 32]> {
        self.0.computer(id)
    }
}

/// Fails the test when a verifier looks up any key.
struct NoLookups;

impl KeyBook for NoLookups {
    fn device(&self, _: &str) -> Option<DeviceKey> {
        panic!("the first list was asked")
    }
    fn tap_device(&self, _: &str) -> Option<DeviceKey> {
        panic!("the second list was asked")
    }
    fn computer(&self, _: &str) -> Vec<[u8; 32]> {
        panic!("a computer's key was asked for")
    }
}

/// The first key in the first list and the tap key in the second one.
fn book() -> Book {
    Book {
        first: vec![first().known(0, None)],
        tap: vec![tap().known(0, None)],
    }
}

fn context(keys: &dyn KeyBook) -> Context<'_> {
    Context {
        expected_kinds: EVERY_KIND,
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        now_ms: NOW,
        keys,
        first_apply: true,
    }
}

fn code(result: Result<Verified, Refusal>) -> &'static str {
    result.map_or_else(Refusal::code, |_| "verified")
}

/// The verdicts of `verify` and `verify_tapped`, in this order.
fn verdicts(container: &[u8], keys: &dyn KeyBook) -> [&'static str; 2] {
    let context = context(keys);
    [
        code(verify(container, &context)),
        code(verify_tapped(container, &context)),
    ]
}

fn grant() -> Grant {
    Grant {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Listed(vec![MACHINE.into()]),
        payload_digest: fingerprint(PAYLOAD),
        issued_at_ms: ISSUED,
        deliver_until_ms: ISSUED + DAY,
    }
}

fn tapped_grant(grant: Grant) -> Vec<u8> {
    tap().container(&Record::Grant(grant), Some(PAYLOAD))
}

fn revoke() -> Record {
    Record::Revoke(Revoke {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        cancels: vec![Cancel::Grant {
            grant_id: ID.into(),
            row_key: None,
            action_id: None,
        }],
        issued_at_ms: ISSUED,
    })
}

fn deny() -> Record {
    Record::Deny(Deny {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        payload_digest: fingerprint(PAYLOAD),
        issued_at_ms: ISSUED,
    })
}

/// Every kind but a grant and a result, with the payload that it needs.
fn other_kinds() -> [(Record, Option<&'static [u8]>); 4] {
    let setting = Record::Setting(Setting {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        subject: SettingSubject {
            guard: "test-guard".into(),
            key: "/test-setting".into(),
        },
        value_digest: fingerprint(PAYLOAD),
        supersedes: None,
        generation: 1,
        issued_at_ms: ISSUED,
    });
    let lift = Record::DenyLift(DenyLift {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        lifts: vec![LiftedDeny {
            deny_id: ID.into(),
            deny_digest: deny().canonical_digest().unwrap(),
        }],
        issued_at_ms: ISSUED,
    });
    [
        (setting, Some(PAYLOAD)),
        (revoke(), None),
        (deny(), Some(PAYLOAD)),
        (lift, None),
    ]
}

#[test]
fn a_grant_counts_only_in_the_function_of_the_list_that_holds_its_key() {
    let book = book();
    let record = Record::Grant(grant());
    let tapped = tap().container(&record, Some(PAYLOAD));
    assert_eq!(verdicts(&tapped, &book), ["signer_unknown", "verified"]);
    let checked = first().container(&record, Some(PAYLOAD));
    assert_eq!(verdicts(&checked, &book), ["verified", "signer_unknown"]);
    let stranger = Device::new(0x44).container(&record, Some(PAYLOAD));
    assert_eq!(
        verdicts(&stranger, &book),
        ["signer_unknown", "signer_unknown"]
    );

    let verified = verify_tapped(&tapped, &context(&book)).unwrap();
    assert_eq!(verified.record, record);
    assert_eq!(verified.signer, tap().signer());
    assert_eq!(verified.payload.as_deref(), Some(PAYLOAD));
    assert_eq!(verified.digests, None);
}

#[test]
fn only_a_grant_with_its_own_signature_counts_after_a_tap() {
    let book = book();
    for (record, payload) in other_kinds() {
        let kind = record.kind();
        // The signature is good and the key is in the second list.
        assert_eq!(
            verdicts(&tap().container(&record, payload), &book),
            ["signer_unknown", "signer_form_refused"],
            "{kind:?}"
        );
        // The same record is fine when it was signed with the first key.
        assert_eq!(
            verdicts(&first().container(&record, payload), &book),
            ["verified", "signer_form_refused"],
            "{kind:?}"
        );
    }
    let record = Record::Grant(grant());
    assert_eq!(
        verdicts(&tap().list_container(&record, Some(PAYLOAD)), &book),
        ["signer_unknown", "signer_form_refused"]
    );
    assert_eq!(
        verdicts(&first().list_container(&record, Some(PAYLOAD)), &book),
        ["verified", "signer_form_refused"]
    );

    let signer = Signer::Computer {
        box_id: MACHINE.into(),
    };
    for (record, payload, checked) in [
        (revoke(), None, "verified"),
        (deny(), Some(PAYLOAD), "verified"),
        (record, Some(PAYLOAD), "signer_form_refused"),
    ] {
        let signature = computer().sign(&signing_input(&record, &signer)).to_bytes();
        let container = encode_container(&record, &signer, &signature, payload).unwrap();
        assert_eq!(
            verdicts(&container, &book),
            [checked, "signer_form_refused"],
            "{:?}",
            record.kind()
        );
    }
}

#[test]
fn a_tap_never_counts_on_a_setting_or_a_lift() {
    let book = book();
    let records = other_kinds()
        .into_iter()
        .filter(|(record, _)| matches!(record.kind(), Kind::Setting | Kind::DenyLift));
    let mut checked = 0;
    for (record, payload) in records {
        let kind = record.kind();
        // Each signature is good, and the key is in the second list.
        for container in [
            tap().container(&record, payload),
            tap().list_container(&record, payload),
        ] {
            assert_eq!(
                verdicts(&container, &book),
                ["signer_unknown", "signer_form_refused"],
                "{kind:?}"
            );
        }
        // The same list is fine when it was signed with the first key.
        assert_eq!(
            verdicts(&first().list_container(&record, payload), &book),
            ["verified", "signer_form_refused"],
            "{kind:?}"
        );
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn the_signer_form_is_refused_before_any_key_is_looked_up() {
    let device = tap().signer();
    let computer = Signer::Computer {
        box_id: MACHINE.into(),
    };
    let grant = Record::Grant(grant());
    let mut digests = [grant.canonical_digest().unwrap(), "f".repeat(64)];
    digests.sort();
    let mut containers = vec![
        encode_list_container(&grant, &device, &digests, b"bad", Some(PAYLOAD)).unwrap(),
        encode_container(&grant, &computer, b"bad", Some(PAYLOAD)).unwrap(),
        encode_container(&revoke(), &computer, b"bad", None).unwrap(),
    ];
    for (record, payload) in other_kinds() {
        containers.push(encode_container(&record, &device, b"bad", payload).unwrap());
    }
    for container in containers {
        assert_eq!(
            code(verify_tapped(&container, &context(&NoLookups))),
            "signer_form_refused"
        );
    }
}

#[test]
fn a_key_in_both_lists_is_unknown_to_both_functions() {
    let both = tap().known(0, None);
    // Not even its history in one of the lists changes that.
    for other in [both.clone(), tap().known(0, Some(ISSUED + 1))] {
        for (first, second) in [(&both, &other), (&other, &both)] {
            let book = Book {
                first: vec![first.clone()],
                tap: vec![second.clone()],
            };
            assert_eq!(
                verdicts(&tapped_grant(grant()), &book),
                ["signer_unknown", "signer_unknown"]
            );
            assert_eq!(
                verdicts(&tap().container(&revoke(), None), &book),
                ["signer_unknown", "signer_form_refused"]
            );
        }
    }
}

#[test]
fn the_removal_table_holds_for_a_second_key() {
    // Registered, removed, and the verdict on a grant that was issued at `ISSUED`.
    for (name, registered, removed, expected) in [
        ("never removed", 0, None, "verified"),
        ("registered after signing", ISSUED + 1, None, "verified"),
        ("signed, removed", 0, Some(ISSUED + 1), "signer_removed"),
        ("signed at the removal", 0, Some(ISSUED), "signer_unknown"),
        ("removed, signed", 0, Some(ISSUED - 1), "signer_unknown"),
        (
            "signed, removed, registered again",
            ISSUED + 2,
            Some(ISSUED + 1),
            "signer_removed",
        ),
        (
            "signed at the removal, registered again",
            ISSUED + 2,
            Some(ISSUED),
            "verified",
        ),
        (
            "removed, registered again, signed",
            ISSUED - 1,
            Some(ISSUED - 2),
            "verified",
        ),
    ] {
        let book = Book {
            first: vec![first().known(0, None)],
            tap: vec![tap().known(registered, removed)],
        };
        assert_eq!(
            verdicts(&tapped_grant(grant()), &book),
            ["signer_unknown", expected],
            "{name}"
        );
    }
}

#[test]
fn a_tapped_grant_passes_every_other_check_of_verify() {
    let book = book();
    let base = || context(&book);
    let check =
        |grant: Grant, context: Context<'_>| code(verify_tapped(&tapped_grant(grant), &context));

    assert_eq!(
        check(
            grant(),
            Context {
                expected_kinds: &[Kind::Revoke],
                ..base()
            }
        ),
        "kind_unexpected"
    );
    assert_eq!(
        check(
            grant(),
            Context {
                fleet_id: "other-fleet",
                ..base()
            }
        ),
        "fleet_mismatch"
    );
    assert_eq!(
        check(
            grant(),
            Context {
                machine_id: OTHER_MACHINE,
                ..base()
            }
        ),
        "not_addressed"
    );
    let fleet_wide = Grant {
        computers: Computers::Fleet,
        ..grant()
    };
    assert_eq!(check(fleet_wide, base()), "fleet_scope_refused");

    // Signed by the first key in the name of the second one.
    let record = Record::Grant(grant());
    let signature = first().sign(&signing_input(&record, &tap().signer()));
    let forged = encode_container(&record, &tap().signer(), &signature, Some(PAYLOAD)).unwrap();
    assert_eq!(code(verify_tapped(&forged, &base())), "signature_invalid");

    for (ahead, expected) in [
        (5 * MINUTE, "verified"),
        (5 * MINUTE + 1, "issued_in_future"),
    ] {
        let future = Grant {
            issued_at_ms: NOW + ahead,
            deliver_until_ms: NOW + DAY,
            ..grant()
        };
        assert_eq!(check(future, base()), expected);
    }
    for (window, expected) in [(7 * DAY, "verified"), (7 * DAY + 1, "window_too_long")] {
        let wide = Grant {
            deliver_until_ms: ISSUED + window,
            ..grant()
        };
        assert_eq!(check(wide, base()), expected);
    }
    for (now_ms, first_apply, expected) in [
        (ISSUED + DAY, true, "verified"),
        (ISSUED + DAY + 1, true, "expired"),
        (ISSUED + DAY + 1, false, "verified"),
    ] {
        let late = Context {
            now_ms,
            first_apply,
            ..base()
        };
        assert_eq!(check(grant(), late), expected);
    }

    for (payload, expected) in [
        (None, "payload_missing"),
        (Some(&b"[ ]"[..]), "payload_not_canonical"),
        (Some(&b"{}"[..]), "payload_digest_mismatch"),
    ] {
        let container = tap().container(&Record::Grant(grant()), payload);
        assert_eq!(code(verify_tapped(&container, &base())), expected);
    }
}

#[test]
fn a_book_without_the_second_list_knows_no_tap() {
    let book = BookWithoutTaps(book());
    assert_eq!(book.tap_device(&fingerprint(&tap().public)), None);
    let record = Record::Grant(grant());
    let checked = first().container(&record, Some(PAYLOAD));
    let tapped = tap().container(&record, Some(PAYLOAD));
    assert_eq!(verdicts(&checked, &book), ["verified", "signer_unknown"]);
    assert_eq!(
        verdicts(&tapped, &book),
        ["signer_unknown", "signer_unknown"]
    );
    assert_eq!(
        code(verify(
            &first().list_container(&record, Some(PAYLOAD)),
            &context(&book)
        )),
        "verified"
    );
    for (record, payload) in other_kinds() {
        let container = first().container(&record, payload);
        assert_eq!(code(verify(&container, &context(&book))), "verified");
    }
}

#[test]
fn needs_check_is_a_reason_for_waiting_only() {
    for (state, reason, valid) in [
        (State::Waiting, "needs_check", true),
        (State::Waiting, "needs_checks", false),
        (State::Applied, "needs_check", false),
        (State::AppliedOverridden, "needs_check", false),
        (State::Expired, "needs_check", false),
        (State::Removed, "needs_check", false),
        (State::Superseded, "needs_check", false),
    ] {
        let record = Record::Result(ResultRecord {
            fleet_id: "test-fleet".into(),
            record_id: ID.into(),
            record_digest: fingerprint(PAYLOAD),
            machine_id: MACHINE.into(),
            guard: "test-guard".into(),
            state,
            reason: Some(reason.into()),
            superseded_by: None,
            revision: 1,
            at_ms: NOW,
        });
        // Both the writer and the reader of a result go through these two.
        assert_eq!(record.canonical_bytes().is_ok(), valid, "{state:?}");
        let decoded = Record::decode(&serde_jcs::to_vec(&record).unwrap());
        let expected = valid.then_some(record).ok_or(Refusal::RecordInvalid);
        assert_eq!(decoded, expected, "{state:?}");
    }
}
