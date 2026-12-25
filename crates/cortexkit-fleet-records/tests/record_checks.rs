use std::convert::Infallible;

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use cortexkit_fleet_records::{
    bucket_key, denies_in_force, encode_container, encode_list_container, fingerprint,
    list_signing_input,
    result::{self, ResultContext, ResultRecord, State},
    result_key, setting_subject_key, signing_input, verify, verify_list, Cancel, Computers,
    Context, Deny, DenyLift, DeviceKey, Grant, KeyBook, KeyError, Kind, LiftedDeny, Record,
    Refusal, Revoke, Setting, SettingSubject, SignError, Signer, MAX_CONTAINER_BYTES, MAX_DIGESTS,
};
use ed25519_dalek::{Signer as _, SigningKey};
use p256::ecdsa::{Signature as P256Signature, SigningKey as P256Key};
use serde_json::{json, Value};

const ID: &str = "00000000000000000000000000000001";
const ID2: &str = "00000000000000000000000000000002";
const MACHINE: &str = "0000000000000000000000000000000a";
const OTHER_MACHINE: &str = "0000000000000000000000000000000b";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAX_INTEGER: u64 = (1 << 53) - 1;

struct Book([u8; 32]);

impl KeyBook for Book {
    fn device(&self, _: &str) -> Option<DeviceKey> {
        None
    }
    fn computer(&self, id: &str) -> Vec<[u8; 32]> {
        if id == MACHINE {
            vec![self.0]
        } else {
            Vec::new()
        }
    }
}

struct DeviceBook<'a> {
    registered_as: &'a str,
    public_key: &'a [u8],
    registration: u64,
    removed_after: Option<u64>,
}

impl KeyBook for DeviceBook<'_> {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        (self.registered_as == fingerprint).then(|| DeviceKey {
            public_key: self.public_key.to_vec(),
            registered_at_ms: self.registration,
            removed_after: self.removed_after,
        })
    }

    fn computer(&self, _: &str) -> Vec<[u8; 32]> {
        Vec::new()
    }
}

fn context<'a>(keys: &'a dyn KeyBook, expected_kinds: &'a [Kind]) -> Context<'a> {
    Context {
        expected_kinds,
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        now_ms: 20,
        keys,
        first_apply: true,
    }
}

fn p256_fixture(payload: &[u8]) -> (P256Key, Vec<u8>, String, Grant) {
    let key = P256Key::from_slice(&[0x5a; 32]).unwrap();
    let public = key
        .verifying_key()
        .to_encoded_point(false)
        .as_bytes()
        .to_vec();
    let id = fingerprint(&public);
    let grant = Grant {
        payload_digest: fingerprint(payload),
        ..grant()
    };
    (key, public, id, grant)
}

fn device_signer(id: &str) -> Signer {
    Signer::Device {
        fingerprint: id.into(),
    }
}

fn computer_signer(machine: &str) -> Signer {
    Signer::Computer {
        box_id: machine.into(),
    }
}

fn sign_p256(grant: Grant, signer: &Signer, key: &P256Key, payload: Option<&[u8]>) -> Vec<u8> {
    let record = Record::Grant(grant);
    let signature: P256Signature = key.sign(&signing_input(&record, signer));
    let low = signature.normalize_s().unwrap_or(signature);
    encode_container(&record, signer, low.to_der().as_bytes(), payload).unwrap()
}

fn grant() -> Grant {
    Grant {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Listed(vec![MACHINE.into()]),
        payload_digest: DIGEST.into(),
        issued_at_ms: 10,
        deliver_until_ms: 100,
    }
}

fn revoke() -> Revoke {
    Revoke {
        id: ID2.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        cancels: vec![Cancel::Grant {
            grant_id: ID.into(),
            row_key: None,
            action_id: None,
        }],
        issued_at_ms: 30,
    }
}

fn deny(payload: &[u8]) -> Deny {
    Deny {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        payload_digest: fingerprint(payload),
        issued_at_ms: 10,
    }
}

fn lift(deny: &Deny) -> DenyLift {
    DenyLift {
        id: ID2.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Fleet,
        lifts: vec![LiftedDeny {
            deny_id: deny.id.clone(),
            deny_digest: Record::Deny(deny.clone()).canonical_digest().unwrap(),
        }],
        issued_at_ms: 20,
    }
}

fn answer() -> ResultRecord {
    ResultRecord {
        fleet_id: "test-fleet".into(),
        record_id: ID.into(),
        record_digest: DIGEST.into(),
        machine_id: MACHINE.into(),
        guard: "test-guard".into(),
        state: State::Applied,
        reason: None,
        superseded_by: None,
        revision: 1,
        at_ms: 20,
    }
}

fn raw_record(record: Value) -> Result<Record, Refusal> {
    Record::decode(&serde_jcs::to_vec(&record).unwrap())
}

#[test]
fn fleet_bounds_record_sizes_and_payload_sizes() {
    let mut grant = grant();
    grant.issuer.clear();
    let fixed = Record::Grant(grant.clone())
        .canonical_bytes()
        .unwrap()
        .len();
    grant.issuer = "a".repeat(16 * 1024 - fixed);
    let record = Record::Grant(grant.clone());
    assert_eq!(record.canonical_bytes().unwrap().len(), 16 * 1024);
    assert_eq!(
        Record::decode(&record.canonical_bytes().unwrap()),
        Ok(record.clone())
    );
    let no_key = Book([0; 32]);
    let context = Context {
        expected_kinds: &[Kind::Grant],
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        now_ms: 20,
        keys: &no_key,
        first_apply: true,
    };
    let legal_bytes = vec![b'x'; 64 * 1024];
    let signer = device_signer(DIGEST);
    let legal = encode_container(&record, &signer, &[], Some(&legal_bytes)).unwrap();
    assert_eq!(verify(&legal, &context), Err(Refusal::SignerUnknown));
    assert_eq!(
        encode_container(&record, &signer, &[], Some(&[b'x'; 64 * 1024 + 1])),
        Err(Refusal::RecordInvalid)
    );
    // The limit also holds for input assembled without the builder.
    let mut oversized: Value = serde_json::from_slice(&legal).unwrap();
    oversized["payload"] = json!("A".repeat((64usize * 1024 * 4).div_ceil(3) + 1));
    assert_eq!(
        verify(&serde_json::to_vec(&oversized).unwrap(), &context),
        Err(Refusal::RecordInvalid)
    );
    grant.issuer.push('a');
    let oversized = Record::Grant(grant);
    assert_eq!(oversized.canonical_bytes(), Err(Refusal::RecordInvalid));
    assert_eq!(
        Record::decode(&serde_jcs::to_vec(&oversized).unwrap()),
        Err(Refusal::RecordInvalid)
    );
}

#[test]
fn fleet_bounds_computers_and_cancels() {
    let mut grant = grant();
    for ids in [
        vec![],
        vec![OTHER_MACHINE.into(), MACHINE.into()],
        vec![MACHINE.into(), MACHINE.into()],
        vec!["".into()],
        vec!["a b".into()],
        vec!["a\u{7f}".into()],
        vec!["é".into()],
        vec!["a".repeat(31)],
        vec!["a".repeat(33)],
        vec!["A".repeat(32)],
    ] {
        grant.computers = Computers::Listed(ids);
        assert_eq!(
            Record::Grant(grant.clone()).canonical_bytes(),
            Err(Refusal::RecordInvalid)
        );
    }
    grant.computers = Computers::Listed((0..64).map(|i| format!("{i:032x}")).collect());
    assert!(Record::Grant(grant.clone()).canonical_bytes().is_ok());
    let Computers::Listed(ids) = &mut grant.computers else {
        panic!("expected a list")
    };
    ids.push("f".repeat(32));
    assert_eq!(
        Record::Grant(grant).canonical_bytes(),
        Err(Refusal::RecordInvalid)
    );

    let mut revoke = revoke();
    let cancel = revoke.cancels[0].clone();
    for length in [0, 64, 65] {
        revoke.cancels = vec![cancel.clone(); length];
        assert_eq!(
            Record::Revoke(revoke.clone()).canonical_bytes().is_ok(),
            length == 64
        );
    }
}

#[test]
fn fleet_bounds_fields_and_nested_unknown_members() {
    let grant = serde_json::to_value(Record::Grant(grant())).unwrap();
    for (field, invalid) in [
        ("id", json!(ID.to_ascii_uppercase().replace('1', "A"))),
        ("id", json!("0000000000000000000000000000001")),
        ("issued_at_ms", json!(-1)),
        ("deliver_until_ms", json!(MAX_INTEGER + 1)),
        ("payload_digest", json!("bad")),
        (
            "signer",
            json!({"key":"device","fingerprint":DIGEST,"extra":false}),
        ),
    ] {
        let mut bad = grant.clone();
        bad[field] = invalid;
        assert_eq!(raw_record(bad), Err(Refusal::RecordInvalid), "{field}");
    }
    let mut already = grant.clone();
    already["issued_at_ms"] = json!(MAX_INTEGER);
    already["deliver_until_ms"] = json!(MAX_INTEGER);
    assert!(raw_record(already).is_ok());

    let mut revoke = serde_json::to_value(Record::Revoke(revoke())).unwrap();
    for entry in [
        json!({"grant_id": ID, "subject": "test:a"}),
        json!({"grant_id": ID, "extra": 1}),
        json!({"grant_id": ID, "action_id": null}),
        json!({"subject": ":a"}),
        json!({"subject": "test:"}),
        json!({"subject": "test"}),
    ] {
        revoke["cancels"] = json!([entry]);
        assert_eq!(raw_record(revoke.clone()), Err(Refusal::RecordInvalid));
    }
    let mut setting = json!({"kind": "fleet-setting/v1", "id":ID, "fleet_id":"test-fleet", "issuer":"test-guard",
        "subject": {"guard":"test-guard", "key":"/setting"}, "value_digest":DIGEST, "supersedes":null,
         "generation":1, "issued_at_ms":10});
    assert!(raw_record(setting.clone()).is_ok());
    setting["subject"]["extra"] = json!(1);
    assert_eq!(raw_record(setting.clone()), Err(Refusal::RecordInvalid));
    setting["subject"].as_object_mut().unwrap().remove("extra");
    setting.as_object_mut().unwrap().remove("supersedes");
    assert_eq!(raw_record(setting), Err(Refusal::RecordInvalid));

    let bytes = serde_jcs::to_string(&grant).unwrap();
    let duplicate = format!("{{\"id\":\"{ID}\",{}", &bytes[1..]);
    assert_eq!(
        Record::decode(duplicate.as_bytes()),
        Err(Refusal::RecordInvalid)
    );
    let signer = serde_json::to_string(&device_signer(DIGEST)).unwrap();
    let context = Context {
        expected_kinds: &[Kind::Grant],
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        now_ms: 1,
        keys: &Book([0; 32]),
        first_apply: true,
    };
    for wire in [
        format!(r#"{{"record":{bytes},"signer":{signer},"signature":"","extra":1}}"#),
        format!(r#"{{"record":{bytes},"signer":{signer},"signature":"","payload":null}}"#),
        format!(r#"{{"record":{bytes},"signature":""}}"#),
        format!(r#"{{"record":{bytes},"signer":null,"signature":""}}"#),
        format!(r#"{{"record":{bytes},"signer":{signer},"signer":{signer},"signature":""}}"#),
        format!(
            r#"{{"record":{bytes},"signer":{{"key":"computer","box_id":"fixture-a"}},"signature":""}}"#
        ),
        format!(
            r#"{{"record":{bytes},"signer":{{"key":"device","fingerprint":"{DIGEST}","extra":1}},"signature":""}}"#
        ),
    ] {
        assert_eq!(
            verify(wire.as_bytes(), &context),
            Err(Refusal::RecordInvalid)
        );
    }
}

#[test]
fn fleet_sign_computer_revoke_round_trips() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let revoke = revoke();
    let signer = computer_signer(MACHINE);
    let record = Record::Revoke(revoke.clone());
    let signed = revoke
        .sign_with(&signer, |message| {
            assert_eq!(message, signing_input(&record, &signer));
            Ok::<_, Infallible>(key.sign(message).to_bytes())
        })
        .unwrap();
    let result = verify(
        &signed,
        &Context {
            expected_kinds: &[Kind::Revoke],
            fleet_id: "test-fleet",
            machine_id: OTHER_MACHINE,
            now_ms: 30,
            keys: &keys,
            first_apply: true,
        },
    )
    .unwrap();
    assert_eq!(result.record, record);
    assert_eq!(result.signer, signer);
    assert_eq!(result.payload, None);
    assert_eq!(
        revoke.sign_with(&signer, |_| Err::<_, &str>("key unavailable")),
        Err(SignError::Signer("key unavailable"))
    );

    let mut bad = revoke.clone();
    bad.issued_at_ms = MAX_INTEGER + 1;
    assert_eq!(
        bad.sign_with::<Infallible>(&signer, |_| panic!("must not sign an unsafe integer")),
        Err(SignError::Record(Refusal::RecordInvalid))
    );
    assert_eq!(
        revoke.sign_with::<Infallible>(&device_signer(DIGEST), |_| panic!(
            "must not sign as a device"
        )),
        Err(SignError::Record(Refusal::SignerFormRefused))
    );
}

#[test]
fn fleet_computer_signs_a_deny_but_never_its_lift() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let signer = computer_signer(MACHINE);
    let payload = b"[]";
    let deny = deny(payload);
    let context = context(&keys, &[Kind::Deny, Kind::DenyLift]);
    let sign = |record: &Record, payload| {
        let signature = key.sign(&signing_input(record, &signer)).to_bytes();
        encode_container(record, &signer, &signature, payload)
    };

    let record = Record::Deny(deny.clone());
    let container = sign(&record, Some(payload)).unwrap();
    let verified = verify(&container, &context).unwrap();
    assert_eq!(verified.record, record);
    assert_eq!(verified.signer, signer);
    assert_eq!(verified.payload.as_deref(), Some(payload.as_slice()));
    assert_eq!(
        verify(&sign(&record, None).unwrap(), &context),
        Err(Refusal::PayloadMissing)
    );

    let record = Record::DenyLift(lift(&deny));
    assert_eq!(
        verify(&sign(&record, None).unwrap(), &context),
        Err(Refusal::SignerFormRefused)
    );
    assert_eq!(sign(&record, Some(payload)), Err(Refusal::RecordInvalid));
}

#[test]
fn fleet_malformed_deny_stays_in_force() {
    let mut deny = deny(b"[]");
    let lift = lift(&deny);
    assert!(denies_in_force(&[deny.clone()], std::slice::from_ref(&lift)).is_empty());
    deny.payload_digest = "bad".into();
    assert_eq!(denies_in_force(&[deny], &[lift]), [ID.to_owned()].into());
}

#[test]
fn fleet_sign_result_round_trips_and_keeps_latest_revision() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let context = ResultContext {
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        expected_guard: "test-guard",
        now_ms: 30,
        keys: &keys,
        record_id: ID,
        record_digest: DIGEST,
    };
    let answer = answer();
    let signed = answer
        .sign_with(|message| Ok::<_, Infallible>(key.sign(message).to_bytes()))
        .unwrap();
    assert_eq!(result::verify(&signed, &context), Ok(answer.clone()));

    let mut updated = answer.clone();
    updated.revision = 2;
    updated.state = State::Removed;
    let mut other_machine = answer.clone();
    other_machine.machine_id = OTHER_MACHINE.into();
    let mut other_record = answer.clone();
    other_record.record_id = ID2.into();
    for pair in [
        [answer.clone(), updated.clone()],
        [updated.clone(), answer.clone()],
    ] {
        let latest = result::latest(
            pair.into_iter()
                .chain([other_machine.clone(), other_record.clone()]),
        );
        assert_eq!(latest.len(), 3);
        assert_eq!(latest[&(ID.into(), MACHINE.into())], updated);
        assert_eq!(latest[&(ID.into(), OTHER_MACHINE.into())], other_machine);
        assert_eq!(latest[&(ID2.into(), MACHINE.into())], other_record);
    }

    for invalid in [
        ResultRecord {
            revision: MAX_INTEGER + 1,
            ..answer.clone()
        },
        ResultRecord {
            at_ms: MAX_INTEGER + 1,
            ..answer.clone()
        },
    ] {
        assert_eq!(
            result::sign::<Infallible>(&invalid, |_| panic!("must not sign an unsafe integer")),
            Err(SignError::Record(Refusal::RecordInvalid))
        );
    }
}

#[test]
fn fleet_waiting_requires_a_listed_reason_and_is_selected_by_revision() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let base = answer();
    let context = ResultContext {
        fleet_id: &base.fleet_id,
        machine_id: MACHINE,
        expected_guard: "test-guard",
        now_ms: 20,
        keys: &keys,
        record_id: ID,
        record_digest: DIGEST,
    };
    let check = |result: &ResultRecord| {
        let container = result
            .sign_with(|input| Ok::<_, Infallible>(key.sign(input).to_bytes()))
            .unwrap();
        result::verify(&container, &context).unwrap()
    };
    for reason in ["signer_unknown", "guard_unavailable", "deny_unknown"] {
        let waiting = ResultRecord {
            state: State::Waiting,
            reason: Some(reason.into()),
            revision: 2,
            ..base.clone()
        };
        let resolved = ResultRecord {
            revision: 3,
            ..base.clone()
        };
        assert_eq!(check(&waiting), waiting);
        assert_eq!(
            result::latest([check(&waiting), check(&base)])
                .into_values()
                .next(),
            Some(waiting.clone())
        );
        assert_eq!(
            result::latest([check(&resolved), check(&waiting)])
                .into_values()
                .next(),
            Some(resolved)
        );
    }
    for reason in [
        None,
        Some(""),
        Some("future_reason"),
        Some("needs_setup"),
        Some("signer_not_paired"),
        Some("guard_not_installed"),
    ] {
        let invalid = ResultRecord {
            state: State::Waiting,
            reason: reason.map(str::to_owned),
            ..base.clone()
        };
        assert_eq!(
            invalid.sign_with::<Infallible>(|_| panic!("must not sign malformed waiting results")),
            Err(SignError::Record(Refusal::RecordInvalid))
        );
    }
}

#[test]
fn fleet_bucket_keys_validate_ids_and_reuse_a_settings_subject() {
    assert_eq!(
        bucket_key(&Record::Grant(grant())).unwrap(),
        format!("grant.{ID}")
    );
    assert_eq!(
        bucket_key(&Record::Revoke(revoke())).unwrap(),
        format!("revoke.{ID2}")
    );
    assert_eq!(
        bucket_key(&Record::Result(answer())).unwrap(),
        format!("{ID}.{MACHINE}")
    );
    let mut setting = setting(b"[]");
    let subject_key = "b5c37a566aecba71122709a56f5027c6";
    assert_eq!(setting_subject_key(&setting.subject), subject_key);
    let expected = format!("setting.{subject_key}");
    assert_eq!(
        bucket_key(&Record::Setting(setting.clone())).unwrap(),
        expected
    );
    setting.id = ID2.into();
    setting.supersedes = Some(ID.into());
    setting.generation = 2;
    assert_eq!(
        bucket_key(&Record::Setting(setting.clone())).unwrap(),
        expected
    );
    setting.id = "invalid".into();
    assert_eq!(
        bucket_key(&Record::Setting(setting)),
        Err(KeyError::InvalidId)
    );
    for bad in [
        "",
        "0000000000000000000000000000000A",
        "0000000000000000000000000000000g",
        "000000000000000.000000000000000a",
    ] {
        assert_eq!(result_key(bad, MACHINE), Err(KeyError::InvalidId));
        assert_eq!(result_key(ID, bad), Err(KeyError::InvalidMachineId));
        let bad_result = Record::Result(ResultRecord {
            machine_id: bad.into(),
            ..answer()
        });
        assert_eq!(bucket_key(&bad_result), Err(KeyError::InvalidMachineId));
        assert_eq!(bad_result.canonical_bytes(), Err(Refusal::RecordInvalid));
    }
}

#[test]
fn fleet_verify_p256_accepts_high_s_and_binds_the_device_key() {
    let payload = br#"{"test":true}"#;
    let (key, public, id, grant) = p256_fixture(payload);
    let record = Record::Grant(grant.clone());
    let signer = device_signer(&id);
    let original: P256Signature = key.sign(&signing_input(&record, &signer));
    let low = original.normalize_s().unwrap_or(original);
    let (r, s) = low.split_scalars();
    let high = P256Signature::from_scalars(r.to_bytes(), (-s).to_bytes()).unwrap();
    assert_eq!(high.normalize_s(), Some(low));
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
        removed_after: None,
    };
    for signature in [low, high] {
        let container = encode_container(
            &record,
            &signer,
            signature.to_der().as_bytes(),
            Some(payload),
        )
        .unwrap();
        let verified = verify(&container, &context(&book, &[Kind::Grant])).unwrap();
        assert_eq!(verified.record, record);
        assert_eq!(verified.signer, signer);
        assert_eq!(verified.payload.as_deref(), Some(payload.as_slice()));
    }

    let aliased_book = DeviceBook {
        registered_as: DIGEST,
        ..book
    };
    // The returned key made the signature, but its SHA-256 is not the signed fingerprint.
    let container = sign_p256(grant, &device_signer(DIGEST), &key, Some(payload));
    assert_eq!(
        verify(&container, &context(&aliased_book, &[Kind::Grant])),
        Err(Refusal::SignatureInvalid)
    );
}

fn setting(payload: &[u8]) -> Setting {
    Setting {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        subject: SettingSubject {
            guard: "test-guard".into(),
            key: "/test-setting".into(),
        },
        value_digest: fingerprint(payload),
        supersedes: None,
        generation: 1,
        issued_at_ms: 10,
    }
}

// Only public keys and precomputed signatures from synthetic keys are stored.
// Each DER variant has its own signature because the key's byte fingerprint
// is part of the signed envelope, even when the RSA numbers are unchanged.
const RSA_SPKI: &str = "\
    MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAk70QcU9fUbExubtejUqP8QAVqdgW\
    rqYDlP5Uu37pLwq9h6ykyJTE0JMf86dE/ESpCZgkVJDFB9LPhxT59NyFQCXYiLwNekcXuJbI\
    Zs6mJaKcVQQBvwXQ8WSa8iguvmiFFotwveJbK0/PUurpfeuGwTeEi0PpGUMDnI14y0FxrCAr\
    I8e9RZr0K4V7y5wqEE3nxfxKT+9GA4f7dKxDjGEV5ZFA/BHyCLu/P/hLuL7UdutzewpuVz9O\
    tggRzHNjKn5RDxJf2B8Zch1vukbK2SKuM48NT+o02zh2u6x4PGG3YODiL3XzTrGri6/m3U1O\
    sytKZa7eXwnTbXS+AdtERr+n5QIDAQAB";

const RSA_SIGNATURE: &str = "\
    ilO8SWUg4v4Daum2yQYC7xvh35jigivEwWFFmhKJCrH5lCoHpoIfCmApGl9ckKRzXWiV9I+n\
    VfLVN5smJg0GkjYZ8yOtNp2jGCX0zymh3EbG2Sv7nCjJ6g3XBr+cSUX8SYfn5fSNg9z6+Pnn\
    Ab4InHC10iIop33TnLLGTHIsPmp4kb+m4vXolRz4BUygXqTmiwScTJDuaUqlHYj0fj3FPAco\
    kPRTuZ8QKpHBERch3Uv+MhoqV08k+vitblDPWrjfJa8wxeZwR35tsGsDwhnbWV3gKkTJ3+6C\
    8B0k3HIk35O4N9UHw5i62lVr6RzkLoTe/9RYcXurLBc/QSwCmvX2fw==";

const RSA_TRAILING_SIGNATURE: &str = "\
    FpVD9FyXLQQXeSnMsDHYLlyTArkWNsRez5SO1FNfYeoHL/p/XLTztcTaUs7wJmi4kuPHy1Pu\
    t3IKaOmzWfIMTZnEWepRzBzmRonDqhigSTwgMC51BYGH9ixKJWCBh2s4frGF7oU8vCIb2od7\
    fu3g3XwfpaOavPiOtfE9HczuiAKyrJ0wq1ADl7JM4VtBSLWyYL7YY6vrqsxOS5Cxh/52usoa\
    UJMUy79fa2T+3TnulnQjJbs+RLGP+5YAAOuq/zW5ByclPtbojBW2b4daXo1My6IKrV/vkfrM\
    SfWPWhWkYsLhvN+Gr+95Xr55M01FdBiEyCUUnY2HPESMT6t8bF0o3A==";

const RSA_BAD_OID_SIGNATURE: &str = "\
    KmhSZs0T9BCGZ9EoW5D4TxjOXzHVe673SccTDuPNMRWtxYmgFRBh1+g+cvxbJhMxSQjCY9lD\
    7JK0ISOhJGUO+AplsBlzGImkPrkBW2KSmGm2k+1hkTDwg7ok9b+VET56f3zKuQyyQDn3lceU\
    5UMuYfQHzzucoqkqT5bRJxSw9jiq35AENIDvglTixRAz5hrBVlqHy8D/iLNGyC3ULp6dRbSY\
    cIbGGb+uYiJlVLvwo8luks7Jv6+HGT8iJIgk+Vpe9i+EpUUpNKKcjaN9uSawv4nwd1l3j1Ug\
    yY9UI2qNO4y3SSh5UQPQQJfnz6lT0QXbnDi+Dv9LWfAsCG2F1XnO4A==";

const RSA_2047_SPKI: &str = "\
    MIIBITANBgkqhkiG9w0BAQEFAAOCAQ4AMIIBCQKCAQBybGi0Qi+PwoTisIeGymhWPaEzrnf7\
    r+xgOFIyaUj7/ol7MhjQYWSR532Jim4gl2YE3xpZqzLSUXFLAV7gp+5+wAEUtSyOeMtkgdRn\
    fktFUHzjz2ONqQOQ2VSbKOvL3BbxyEaBfK3bWF7SbdZ2Bmzxxk/NKgSskfwtRXJP8wSivcij\
    cUbP+1btXRx0Rda52/e1d7opKr2hz/8sR1RwpVM1afcSvIVxWNWxcB0jMdSu9QFrhfuNs6LI\
    987Y3bn7D1un7AiLuXp1HHkdX5uwyoRRBAS9b2McI8cLqXrbsZn0RqQDw67cbCW/y2Z0uuYK\
    1wgom/f7flT3kfTRBYLmvI6fAgMBAAE=";

const RSA_2047_SIGNATURE: &str = "\
    Qt0i7KSY+TpRUvRQFLOT5jJ82T0/KRDXo8WNL4Xx2gI6dD/DnIdCpYxp9EnYUxOVP/w3kZXB\
    lITfqDan7WckUsxTi4tsFLWUUYyoGMm0aIwl9iKetlZV7Vy5Hid4mQvlMkkCNWzX8QyLGl9W\
    9RfVeHMI0CoGFcG4s1DLxgK8ah7m32aVASrCU0WLs3R4cevqTw6qq+ZU9eMog706sDvED6/n\
    bsBByKpY3LIo8oi7ony9COrGtKfWViJTDNuV9q6mhSi0SeYwQeLq5GcAc0wFVONPB5L5OoJW\
    SDBVkcbNzNnpZA4emuSCMjkKk3pctqsCRqiVfB7cGZ/nNmHhVGzWlQ==";

const RSA_EXPONENT_65539_SIGNATURE: &str = "\
    cAFggI34k3lmaa75N3ym0kxkWKGfPuY6etYtEffTuEcN192TsuU0JlOUqCDZhgIzQXBvP5YU\
    Rd1nYTcukxhu3REdsyLMlc52LHiyqE0TC1BcvKbdd8ZKKwLGuCRvWct3kSAJt3/94kv5wqGG\
    m+RP8g5tBd913RhrdpUXZV9d7EAXsOzn2pbfxO3w9sMSllf7I2qqgC7XOhe1NPTQDKZMwIo+\
    6HYrlcP2awp18wAnXiipQAJktYTzy78Ht1SWhYU77jcks9yjYkn8SuVuW+ez+3LdgQk65M2A\
    TrMcHRSHSD7RKkQJvhmrinDdjcHJn6y8fGKBHxdoFyv8/4MlADAZ9w==";

const RSA_EXPONENT_3_SPKI: &str = "\
    MIIBIDANBgkqhkiG9w0BAQEFAAOCAQ0AMIIBCAKCAQEA33MVtPX3UTDSQOrQvLVuXMelQXdu\
    CsYR6RXIrNHuz+bKQspR2QoFDgJ+vjzZ/DZnLXwjEq1x3AIeb8W26sJgRI4BuknWqR7ewBvp\
    IcBWMHh7Tdf7GkgVVuCCcSvTXNfv6h2oo7i1q4lYOqZURfPaslr0uRcvZ3TEFJEMRx2oK9Yj\
    L0jorU1Y/vxHlzvaaERjcGq/ufpWIbM4x0t1fBOhU/z4VHIgOzF+4/ruf/i7TDHh7XbM/ebU\
    rd5xbmJ/15KuKWq34NMKSTg3a2jY72PNc8T8xJVElomwwjR2n87JiGZDTL6LwhApdOaxdDHE\
    DV9xidvdqDbLo+sB4i+B1PdePwIBAw==";

const RSA_EXPONENT_3_SIGNATURE: &str = "\
    23assnSo+0I2/SpoG7/6iuJquyQu1IyNuWyGmh1zC+UW0s4/VJzmsCU1yilsWNTtoIAqAOK5\
    YEeYg69cSG4w8czH0fPBXzxvxNJ2mJx5soLlX/0Ls/jGwvN3qBYdmBBrwJmP0hY0nE3KGXjM\
    ryhQlXvm769cVAfPmD7mLVuCHffboMTTsuSLZDsTzBjij1VghwMgxpCEW6Lvu55oi4+a9s3e\
    nRhA1n0yChUW7L6AtpJG5vdJeGTQ9p2hFcaB6JTyPVzTgrvkHoKBxVLpxfjM6xo4Ip6Ms/QV\
    x6A3lUDfWF+Xof/znPlnNbinrpzbkAzxLTJazsqstDIVYbz4CXZ5/A==";

const RSA_NONMINIMAL_LENGTH_SIGNATURE: &str = "\
    jvlbqpLXIAFIO9mMlXmKpS6U3+7P1pLLKoZL2UE+36D9isnf85CL608G1W9neR9y8LeFswdm\
    JFVsTUh/9xHAKeh+4rgkk/JGuAox61Bjyhd+moy7P4AQ6zCK8NRGdejpkyOnhR8pmOvx0B0w\
    VurAvRTgGmEaDMMif0Na4QFY1gEYoL6AbWxkCK3PFHndL4uDWtPBqOBFAWusFSTI1rIAGO56\
    BDdmraeQ2kxKRUPngqLNPaccP9oGf4/43jfTqTcNbMpvJFVFT7ehR6MC9pO+k+GMhIpsBCJ5\
    skgm74WbV1hiDnJLoyFuDPuJVbIjKFwP+/LmxZ9WlIdXyCnpaKYUsQ==";

const RSA_PADDED_2047_SIGNATURE: &str = "\
    HLKxlaG8Fl+rH7n+XWGttNebHvwkVW3oga+SJuWTirjG/+8UZmseJen8LVYT+MOhNCDzaVCt\
    Pb5qA7JeyVT82MUoqxjw1TOlcISbuwLuUkUmjIgojT+mNzyqiOqlVYn7GnWMyJm5HQpuDGMd\
    QkQvjER4vk570QdavKIHL91IzIA3SLRsxBDDQ7Cbk6b+x+LoISVV7okBrcZ5CKRGk7UC7hkv\
    sUhLgyiTqaSBe28GGzv2C5Z03TEnOuKelbJBarS3EFtA0vRUHlUfRpB9u7DkerpU6yLHWJnt\
    smRxzg6oTDbPQAUc08UCW1etpBUPvIz9r5nyKlG0gg0qchyapDx5kA==";

fn verify_rsa_setting(public: &[u8], signature: &str, setting: Setting) -> Result<Record, Refusal> {
    let record = Record::Setting(setting);
    let id = fingerprint(public);
    let signer = device_signer(&id);
    let signature = STANDARD.decode(signature).unwrap();
    let container = encode_container(&record, &signer, &signature, Some(b"[]")).unwrap();
    let book = DeviceBook {
        registered_as: &id,
        public_key: public,
        registration: 10,
        removed_after: None,
    };
    verify(&container, &context(&book, &[Kind::Setting])).map(|verified| verified.record)
}

#[test]
fn fleet_verify_rsa_requires_exact_spki_modulus_and_exponent() {
    let public = STANDARD.decode(RSA_SPKI).unwrap();
    assert_eq!(public.len(), 294);
    assert_eq!(
        verify_rsa_setting(&public, RSA_SIGNATURE, setting(b"[]")),
        Ok(Record::Setting(setting(b"[]")))
    );

    let mut trailing = public.clone();
    trailing.push(0);
    assert_eq!(
        verify_rsa_setting(&trailing, RSA_TRAILING_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );

    // Change the rsaEncryption OID without altering the DER size or any RSA numbers.
    let mut bad_oid = public.clone();
    let rsa_oid = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
    let start = bad_oid
        .windows(rsa_oid.len())
        .position(|window| window == rsa_oid)
        .unwrap();
    bad_oid[start + rsa_oid.len() - 1] = 0x7f;
    assert_eq!(
        verify_rsa_setting(&bad_oid, RSA_BAD_OID_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );

    let short = STANDARD.decode(RSA_2047_SPKI).unwrap();
    assert_eq!(short.len(), 293);
    assert_eq!(short[32] >> 6, 1, "the modulus is exactly 2047 bits");
    assert_eq!(
        verify_rsa_setting(&short, RSA_2047_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );

    // Exponent 65539 has the same DER length as 65537.
    let mut wrong_exponent = public;
    *wrong_exponent.last_mut().unwrap() = 3;
    assert_eq!(
        verify_rsa_setting(
            &wrong_exponent,
            RSA_EXPONENT_65539_SIGNATURE,
            setting(b"[]")
        ),
        Err(Refusal::SignatureInvalid),
        "refuse exponent 65539 even when the signature and layout are valid"
    );
}

#[test]
fn fleet_verify_rsa_refuses_exponent_three() {
    let public = STANDARD.decode(RSA_EXPONENT_3_SPKI).unwrap();
    assert_eq!(public.len(), 292);
    assert_eq!(
        verify_rsa_setting(&public, RSA_EXPONENT_3_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );
}

#[test]
fn fleet_verify_rsa_refuses_nonminimal_der_length() {
    let public = STANDARD.decode(RSA_SPKI).unwrap();
    // Encode the outer sequence length in three bytes instead of two.
    let nonminimal = [&[0x30, 0x83, 0x00], &public[2..]].concat();
    assert_eq!(
        verify_rsa_setting(&nonminimal, RSA_NONMINIMAL_LENGTH_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );
}

#[test]
fn fleet_verify_rsa_refuses_unnecessary_modulus_padding() {
    let mut padded = STANDARD.decode(RSA_2047_SPKI).unwrap();
    // Count the extra modulus byte in the four enclosing DER lengths.
    for offset in [3, 22, 27, 31] {
        padded[offset] += 1;
    }
    padded.insert(32, 0);
    assert_eq!(padded.len(), 294);
    assert_eq!(
        verify_rsa_setting(&padded, RSA_PADDED_2047_SIGNATURE, setting(b"[]")),
        Err(Refusal::SignatureInvalid)
    );
}

#[test]
fn fleet_verify_rsa_refuses_signature_over_different_bytes() {
    let public = STANDARD.decode(RSA_SPKI).unwrap();
    let mut changed = setting(b"[]");
    changed.subject.key = "/different-setting".into();
    assert_eq!(
        verify_rsa_setting(&public, RSA_SIGNATURE, changed),
        Err(Refusal::SignatureInvalid)
    );
}

#[test]
fn fleet_verify_refuses_in_check_order_when_multiple_checks_fail() {
    let payload = b"{}";
    let (key, public, id, grant) = p256_fixture(payload);
    let signer = device_signer(&id);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
        removed_after: None,
    };
    let base = context(&book, &[Kind::Grant]);

    let wrong_fleet = Grant {
        fleet_id: "test-other-fleet".into(),
        computers: Computers::Fleet,
        ..grant.clone()
    };
    let envelope = sign_p256(wrong_fleet, &signer, &key, None);
    assert_eq!(
        verify(
            &envelope,
            &Context {
                expected_kinds: &[Kind::Setting],
                ..base
            }
        ),
        Err(Refusal::KindUnexpected)
    );
    assert_eq!(verify(&envelope, &base), Err(Refusal::FleetMismatch));

    let wrong_signer = Grant {
        computers: Computers::Listed(vec![OTHER_MACHINE.into()]),
        ..grant.clone()
    };
    let wrong_form = computer_signer(OTHER_MACHINE);
    let envelope = sign_p256(wrong_signer.clone(), &wrong_form, &key, None);
    assert_eq!(verify(&envelope, &base), Err(Refusal::NotAddressed));
    let envelope = sign_p256(
        Grant {
            computers: Computers::Fleet,
            ..wrong_signer.clone()
        },
        &wrong_form,
        &key,
        None,
    );
    assert_eq!(verify(&envelope, &base), Err(Refusal::FleetScopeRefused));
    let envelope = sign_p256(
        Grant {
            computers: grant.computers.clone(),
            ..wrong_signer
        },
        &wrong_form,
        &key,
        None,
    );
    assert_eq!(verify(&envelope, &base), Err(Refusal::SignerFormRefused));

    let issued_at_ms = base.now_ms + 300_001;
    let late = Grant {
        issued_at_ms,
        deliver_until_ms: issued_at_ms + 7 * 86_400_000 + 1,
        ..grant.clone()
    };
    let bad_signature = encode_container(
        &Record::Grant(late.clone()),
        &signer,
        b"not an ECDSA signature",
        None,
    )
    .unwrap();
    let unknown = DeviceBook {
        registered_as: DIGEST,
        ..book
    };
    assert_eq!(
        verify(
            &bad_signature,
            &Context {
                keys: &unknown,
                ..base
            }
        ),
        Err(Refusal::SignerUnknown)
    );
    let removed = DeviceBook {
        removed_after: Some(issued_at_ms + 1),
        ..book
    };
    assert_eq!(
        verify(
            &bad_signature,
            &Context {
                keys: &removed,
                ..base
            }
        ),
        Err(Refusal::SignerRemoved)
    );
    assert_eq!(
        verify(&bad_signature, &base),
        Err(Refusal::SignatureInvalid)
    );
    let future = sign_p256(late, &signer, &key, None);
    assert_eq!(verify(&future, &base), Err(Refusal::IssuedInFuture));
    assert_eq!(
        verify(
            &future,
            &Context {
                now_ms: issued_at_ms,
                ..base
            }
        ),
        Err(Refusal::WindowTooLong)
    );

    let expired = sign_p256(grant.clone(), &signer, &key, None);
    assert_eq!(
        verify(
            &expired,
            &Context {
                now_ms: grant.deliver_until_ms + 1,
                ..base
            }
        ),
        Err(Refusal::Expired)
    );
    for (payload, refusal) in [
        (None, Refusal::PayloadMissing),
        (Some(b"{ }".as_slice()), Refusal::PayloadNotCanonical),
        (Some(b"[]".as_slice()), Refusal::PayloadDigestMismatch),
    ] {
        assert_eq!(
            verify(&sign_p256(grant.clone(), &signer, &key, payload), &base),
            Err(refusal)
        );
    }
}

#[test]
fn fleet_verify_bounds_container_signature_and_payload_depth() {
    let payload = b"[]";
    let (key, public, id, grant) = p256_fixture(payload);
    let signer = device_signer(&id);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
        removed_after: None,
    };
    let context = context(&book, &[Kind::Grant]);

    let mut envelope = sign_p256(grant.clone(), &signer, &key, Some(payload));
    assert_eq!(MAX_CONTAINER_BYTES, 16 * 1024 + 87_382 + 1_024 + 5_120);
    assert_eq!(MAX_CONTAINER_BYTES, 109_910);
    assert_eq!(MAX_DIGESTS, 64);
    envelope.resize(MAX_CONTAINER_BYTES, b' ');
    assert!(
        verify(&envelope, &context).is_ok(),
        "outer whitespace counts toward the limit but is not signed"
    );
    envelope.push(b' ');
    assert_eq!(verify(&envelope, &context), Err(Refusal::RecordInvalid));

    let record = Record::Grant(grant.clone());
    let max_sig = encode_container(&record, &signer, &[0; 384], Some(payload)).unwrap();
    assert_eq!(verify(&max_sig, &context), Err(Refusal::SignatureInvalid));
    assert_eq!(
        encode_container(&record, &signer, &[0; 385], Some(payload)),
        Err(Refusal::RecordInvalid)
    );
    let mut oversized: Value = serde_json::from_slice(&max_sig).unwrap();
    oversized["signature"] = json!("A".repeat(514));
    assert_eq!(
        verify(&serde_json::to_vec(&oversized).unwrap(), &context),
        Err(Refusal::RecordInvalid)
    );

    for (depth, expected) in [(127, Ok(())), (128, Err(Refusal::PayloadNotCanonical))] {
        let payload = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let grant = Grant {
            payload_digest: fingerprint(payload.as_bytes()),
            ..grant.clone()
        };
        let container = sign_p256(grant, &signer, &key, Some(payload.as_bytes()));
        assert_eq!(verify(&container, &context).map(|_| ()), expected);
    }
    let deep_record = format!(
        r#"{{"kind":"fleet-grant/v1","unknown":{}0{}}}"#,
        "[".repeat(127),
        "]".repeat(127)
    );
    assert_eq!(
        Record::decode(deep_record.as_bytes()),
        Err(Refusal::RecordInvalid)
    );
}

#[test]
fn fleet_verify_invalid_window_and_self_supersedes_are_check_one() {
    let mut grant = grant();
    grant.deliver_until_ms = grant.issued_at_ms - 1;
    let mut setting = setting(b"[]");
    setting.generation = 2;
    setting.supersedes = Some(setting.id.clone());
    for record in [Record::Grant(grant), Record::Setting(setting)] {
        assert_eq!(record.canonical_bytes(), Err(Refusal::RecordInvalid));
        let bytes = serde_jcs::to_string(&record).unwrap();
        let signer = serde_json::to_string(&device_signer(DIGEST)).unwrap();
        let envelope = format!(r#"{{"record":{bytes},"signer":{signer},"signature":""}}"#);
        // Even a replay to the wrong fleet with the wrong expected kind is a shape error.
        let keys = Book([0; 32]);
        let base = context(&keys, &[Kind::Revoke]);
        assert_eq!(
            verify(
                envelope.as_bytes(),
                &Context {
                    fleet_id: "wrong-fleet",
                    first_apply: false,
                    ..base
                }
            ),
            Err(Refusal::RecordInvalid)
        );
    }
}

#[test]
fn fleet_verify_result_requires_all_bindings_and_digest_breaks_ties() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let book = Book(key.verifying_key().to_bytes());
    let context = ResultContext {
        fleet_id: "test-fleet",
        machine_id: MACHINE,
        expected_guard: "test-guard",
        now_ms: 20,
        keys: &book,
        record_id: ID,
        record_digest: DIGEST,
    };
    let result = answer();
    let signed = result
        .sign_with(|message| Ok::<_, Infallible>(key.sign(message).to_bytes()))
        .unwrap();
    assert_eq!(
        result::verify(
            &signed,
            &ResultContext {
                record_id: ID2,
                ..context
            }
        ),
        Err(Refusal::ResultMismatch)
    );

    for wrong_slot in [
        ResultContext {
            machine_id: OTHER_MACHINE,
            ..context
        },
        ResultContext {
            expected_guard: "other-guard",
            ..context
        },
    ] {
        assert_eq!(
            result::verify(&signed, &wrong_slot),
            Err(Refusal::ResultMismatch)
        );
    }
    assert_eq!(
        result::verify(
            &signed,
            &ResultContext {
                record_digest: "different-digest",
                ..context
            }
        ),
        Err(Refusal::ResultMismatch)
    );

    let expired = ResultRecord {
        state: State::Expired,
        ..result.clone()
    };
    let refused = ResultRecord {
        state: State::Refused,
        ..result
    };
    // The independently computed SHA-256 prefixes are a47ee3 for expired and c9c8db for refused.
    for permutation in [
        [expired.clone(), refused.clone()],
        [refused.clone(), expired],
    ] {
        assert_eq!(
            result::latest(permutation)
                .into_values()
                .collect::<Vec<_>>(),
            vec![refused.clone()]
        );
    }
}

/// Every way in which a list that holds `own` can break the shape rules.
fn malformed_lists(own: &str) -> Vec<Vec<String>> {
    let many: Vec<_> = (0..MAX_DIGESTS).map(|i| format!("{i:064x}")).collect();
    let sorted = |mut digests: Vec<String>| {
        digests.sort();
        digests
    };
    vec![
        vec![],
        vec![own.into()],
        sorted([many, vec![own.into()]].concat()),
        vec![own.into(), own.into()],
        sorted(vec![own.into(), "A".repeat(64)]),
        sorted(vec![own.into(), "a".repeat(63)]),
        sorted(vec![own.into(), "a".repeat(65)]),
        sorted(vec![own.into(), "g".repeat(64)]),
        sorted(vec![own.into(), String::new()]),
    ]
}

#[test]
fn fleet_list_signing_input_sorts_and_refuses_malformed_lists() {
    let signer = device_signer(DIGEST);
    let (low, high) = ("0".repeat(64), "f".repeat(64));
    let text = format!(
        r#"{{"digests":["{low}","{high}"],"kind":"signature-list/v1","signer":{{"fingerprint":"{DIGEST}","key":"device"}}}}"#
    );
    for digests in [[low.clone(), high.clone()], [high.clone(), low.clone()]] {
        assert_eq!(
            list_signing_input(&digests, &signer).unwrap(),
            text.as_bytes()
        );
    }
    for digests in malformed_lists(DIGEST) {
        assert_eq!(
            list_signing_input(&digests, &signer),
            Err(Refusal::RecordInvalid),
            "{digests:?}"
        );
    }
    let digests = [low, high];
    for signer in [computer_signer(MACHINE), device_signer("not a fingerprint")] {
        assert_eq!(
            list_signing_input(&digests, &signer),
            Err(Refusal::RecordInvalid)
        );
    }
}

#[test]
fn fleet_record_digest_is_the_one_signing_input_uses() {
    let record = Record::Grant(grant());
    let digest = record.canonical_digest().unwrap();
    assert_eq!(digest, fingerprint(&record.canonical_bytes().unwrap()));
    let text: Value =
        serde_json::from_slice(&signing_input(&record, &device_signer(DIGEST))).unwrap();
    assert_eq!(text["record_digest"], json!(digest));
    let invalid = Record::Grant(Grant {
        id: "bad".into(),
        ..grant()
    });
    assert_eq!(invalid.canonical_digest(), Err(Refusal::RecordInvalid));
}

#[test]
fn fleet_encode_list_container_refuses_what_a_verifier_would() {
    let signer = device_signer(DIGEST);
    let record = Record::Grant(grant());
    let own = record.canonical_digest().unwrap();
    let encode = |record: &Record, signer: &Signer, digests: &[String]| {
        encode_list_container(record, signer, digests, &[], None)
    };
    let mut digests = vec![own.clone(), "f".repeat(64)];
    digests.sort();
    let container: Value =
        serde_json::from_slice(&encode(&record, &signer, &digests).unwrap()).unwrap();
    assert_eq!(container["digests"], json!(digests));

    for bad in malformed_lists(&own) {
        assert_eq!(
            encode(&record, &signer, &bad),
            Err(Refusal::RecordInvalid),
            "{bad:?}"
        );
    }
    digests.reverse();
    assert_eq!(
        encode(&record, &signer, &digests),
        Err(Refusal::RecordInvalid),
        "an unsorted list can't be sent as it is"
    );
    digests.reverse();
    assert_eq!(
        encode(&record, &computer_signer(MACHINE), &digests),
        Err(Refusal::RecordInvalid)
    );
    for (other, allowed) in [
        (Record::Setting(setting(b"[]")), true),
        (Record::DenyLift(lift(&deny(b"[]"))), true),
        (Record::Revoke(revoke()), false),
        (Record::Deny(deny(b"[]")), false),
        (Record::Result(answer()), false),
    ] {
        let mut digests = vec![other.canonical_digest().unwrap(), own.clone()];
        digests.sort();
        let encoded = encode(&other, &signer, &digests);
        if allowed {
            let container: Value = serde_json::from_slice(&encoded.unwrap()).unwrap();
            assert_eq!(container["digests"], json!(digests));
        } else {
            assert_eq!(encoded, Err(Refusal::RecordInvalid), "{:?}", other.kind());
        }
    }
    let no_payload = Record::DenyLift(lift(&deny(b"[]")));
    let mut lift_digests = vec![no_payload.canonical_digest().unwrap(), own];
    lift_digests.sort();
    assert_eq!(
        encode_list_container(&no_payload, &signer, &lift_digests, &[], Some(b"[]")),
        Err(Refusal::RecordInvalid)
    );
    assert_eq!(
        encode(&record, &signer, &["0".repeat(64), "f".repeat(64)]),
        Err(Refusal::SignatureInvalid),
        "the list doesn't hold this record's digest"
    );
    for (signature, payload) in [
        (&[0; 385][..], &b"[]"[..]),
        (&[][..], &[b'x'; 64 * 1024 + 1][..]),
    ] {
        assert_eq!(
            encode_list_container(&record, &signer, &digests, signature, Some(payload)),
            Err(Refusal::RecordInvalid)
        );
    }
}

/// A container with a list for any record and signer, also those that
/// `encode_list_container` refuses.
fn listed_container(
    record: &Record,
    signer: &Signer,
    digests: &[String],
    signature: &[u8],
    payload: Option<&[u8]>,
) -> Vec<u8> {
    let payload = payload.map_or(String::new(), |bytes| {
        format!(r#","payload":"{}""#, URL_SAFE_NO_PAD.encode(bytes))
    });
    format!(
        r#"{{"record":{},"signer":{},"signature":"{}","digests":{}{payload}}}"#,
        String::from_utf8(record.canonical_bytes().unwrap()).unwrap(),
        serde_json::to_string(signer).unwrap(),
        URL_SAFE_NO_PAD.encode(signature),
        json!(digests),
    )
    .into_bytes()
}

/// The verdict on a record beside a list with a good signature of a known device. The
/// list holds the digests of `listed`.
fn verify_in_list(
    record: &Record,
    payload: Option<&[u8]>,
    listed: &[&Record],
) -> Result<Vec<String>, Refusal> {
    let (key, public, id, _) = p256_fixture(b"[]");
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: 0,
        removed_after: None,
    };
    let signer = device_signer(&id);
    let mut digests: Vec<_> = listed
        .iter()
        .map(|record| record.canonical_digest().unwrap())
        .collect();
    digests.sort();
    let signature: P256Signature = key.sign(&list_signing_input(&digests, &signer).unwrap());
    let signature = signature.to_der();
    let container = listed_container(record, &signer, &digests, signature.as_bytes(), payload);
    let verified = verify(&container, &context(&book, &[record.kind()]))?;
    assert_eq!(verified.record, *record);
    assert_eq!(verified.payload.as_deref(), payload);
    assert_eq!(verified.digests.as_ref(), Some(&digests));
    Ok(digests)
}

#[test]
fn fleet_verify_accepts_a_setting_signed_in_a_list() {
    let first = Record::Setting(setting(b"[]"));
    let second = Record::Setting(Setting {
        id: ID2.into(),
        ..setting(b"{}")
    });
    let listed = [&first, &second];
    let digests = verify_in_list(&first, Some(b"[]"), &listed).unwrap();
    assert_eq!(verify_in_list(&second, Some(b"{}"), &listed), Ok(digests));
    // Its value is still needed.
    assert_eq!(
        verify_in_list(&first, None, &listed),
        Err(Refusal::PayloadMissing)
    );
}

#[test]
fn fleet_verify_accepts_a_lift_signed_in_a_list() {
    let first = Record::DenyLift(lift(&deny(b"[]")));
    let second = Record::DenyLift(lift(&deny(b"{}")));
    let listed = [&first, &second];
    let digests = verify_in_list(&first, None, &listed).unwrap();
    assert_eq!(verify_in_list(&second, None, &listed), Ok(digests));
}

#[test]
fn fleet_verify_accepts_each_record_of_a_mixed_list() {
    let grant = Record::Grant(Grant {
        payload_digest: fingerprint(b"[]"),
        ..grant()
    });
    let setting = Record::Setting(setting(b"[]"));
    let lift = Record::DenyLift(lift(&deny(b"[]")));
    let listed = [&grant, &setting, &lift];
    for (record, payload) in [
        (&grant, Some(&b"[]"[..])),
        (&setting, Some(b"[]")),
        (&lift, None),
    ] {
        let digests = verify_in_list(record, payload, &listed).unwrap();
        assert_eq!(digests.len(), 3);
    }
}

#[test]
fn fleet_verify_refuses_a_deny_signed_in_a_list() {
    let record = Record::Deny(deny(b"[]"));
    let other = Record::DenyLift(lift(&deny(b"[]")));
    assert_eq!(
        verify_in_list(&record, Some(b"[]"), &[&record, &other]),
        Err(Refusal::RecordInvalid)
    );
}

#[test]
fn fleet_verify_refuses_a_revoke_signed_in_a_list() {
    let record = Record::Revoke(revoke());
    let other = Record::DenyLift(lift(&deny(b"[]")));
    assert_eq!(
        verify_in_list(&record, None, &[&record, &other]),
        Err(Refusal::RecordInvalid)
    );
}

#[test]
fn fleet_verify_looks_for_the_digest_of_a_setting_and_a_lift_in_the_list() {
    let others = [
        &Record::Grant(grant()),
        &Record::DenyLift(lift(&deny(b"{}"))),
    ];
    for (record, payload) in [
        (Record::Setting(setting(b"[]")), Some(&b"[]"[..])),
        (Record::DenyLift(lift(&deny(b"[]"))), None),
    ] {
        assert_eq!(
            verify_in_list(&record, payload, &others),
            Err(Refusal::SignatureInvalid),
            "{:?}",
            record.kind()
        );
    }
}

#[test]
fn fleet_verify_refuses_a_computer_beside_a_list_on_a_setting_and_a_lift() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let signer = computer_signer(MACHINE);
    for (record, payload) in [
        (Record::Setting(setting(b"[]")), Some(&b"[]"[..])),
        (Record::DenyLift(lift(&deny(b"[]"))), None),
    ] {
        let mut digests = [record.canonical_digest().unwrap(), "f".repeat(64)];
        digests.sort();
        let list_text = serde_jcs::to_vec(
            &json!({"digests": digests, "kind": "signature-list/v1", "signer": signer}),
        )
        .unwrap();
        // Neither text that a computer could sign makes the list count.
        for text in [list_text, signing_input(&record, &signer)] {
            let signature = key.sign(&text).to_bytes();
            let container = listed_container(&record, &signer, &digests, &signature, payload);
            assert_eq!(
                verify(&container, &context(&keys, &[record.kind()])),
                Err(Refusal::RecordInvalid),
                "{:?}",
                record.kind()
            );
        }
    }
}

#[test]
fn fleet_verify_accepts_the_largest_list_container() {
    let payload = format!("\"{}\"", "x".repeat(64 * 1024 - 2)).into_bytes();
    let (key, public, id, mut grant) = p256_fixture(&payload);
    grant.issuer.clear();
    let fixed = Record::Grant(grant.clone())
        .canonical_bytes()
        .unwrap()
        .len();
    grant.issuer = "a".repeat(16 * 1024 - fixed);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
        removed_after: None,
    };
    let signer = device_signer(&id);
    let record = Record::Grant(grant);
    let mut digests: Vec<_> = (1..MAX_DIGESTS).map(|i| format!("{i:064x}")).collect();
    digests.push(record.canonical_digest().unwrap());
    digests.sort();
    let signature: P256Signature = key.sign(&list_signing_input(&digests, &signer).unwrap());
    let container = encode_list_container(
        &record,
        &signer,
        &digests,
        signature.to_der().as_bytes(),
        Some(&payload),
    )
    .unwrap();
    // Even the longest signature text would fit beside a full record, payload and list.
    assert!(container.len() + 512 <= MAX_CONTAINER_BYTES);
    let verified = verify(&container, &context(&book, &[Kind::Grant])).unwrap();
    assert_eq!(verified.digests, Some(digests));
}

#[test]
fn fleet_verify_refuses_a_digests_member_that_is_not_one_list_of_strings() {
    let payload = b"[]";
    let (key, public, id, grant) = p256_fixture(payload);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
        removed_after: None,
    };
    let context = context(&book, &[Kind::Grant]);
    // The single signature is valid, so a member that was skipped would verify.
    let single = sign_p256(grant.clone(), &device_signer(&id), &key, Some(payload));
    let verified = verify(&single, &context).unwrap();
    assert_eq!(verified.digests, None);
    let own = Record::Grant(grant).canonical_digest().unwrap();
    let mut pair = [own, "f".repeat(64)];
    pair.sort();
    let list = json!(pair);
    for member in [
        r#""digests":null"#.to_owned(),
        r#""digests":[]"#.to_owned(),
        r#""digests":"""#.to_owned(),
        r#""digests":{}"#.to_owned(),
        r#""digests":[null,1]"#.to_owned(),
        format!(r#""digests":{list},"digests":{list}"#),
        format!(r#""record_digests":{list}"#),
    ] {
        let container = format!("{{{member},{}", std::str::from_utf8(&single[1..]).unwrap());
        assert_eq!(
            verify(container.as_bytes(), &context),
            Err(Refusal::RecordInvalid),
            "{member}"
        );
    }
}

#[test]
fn fleet_verify_list_refuses_a_digest_or_fingerprint_that_only_looks_right() {
    let (key, public, id, _) = p256_fixture(b"[]");
    let document = "a".repeat(64);
    let digests = [document.clone(), "f".repeat(64)];
    let check = |signer: &Signer, digest: &str| {
        let signature: P256Signature = key.sign(&list_signing_input(&digests, signer).unwrap());
        verify_list(
            &digests,
            digest,
            signer,
            signature.to_der().as_bytes(),
            &public,
        )
    };
    let signer = device_signer(&id);
    assert_eq!(check(&signer, &document), Ok(()));
    assert_eq!(
        check(&signer, &document.to_ascii_uppercase()),
        Err(Refusal::SignatureInvalid)
    );
    assert_eq!(check(&signer, ""), Err(Refusal::SignatureInvalid));
    // The signature is right for the given key, but the signer names another key.
    assert_eq!(
        check(&device_signer(DIGEST), &document),
        Err(Refusal::SignatureInvalid)
    );
}
