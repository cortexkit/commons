use std::convert::Infallible;

use cortexkit_fleet_records::{
    encode_container,
    result::{self, ResultContext, ResultRecord, State},
    verify, Cancel, Computers, Context, DeviceKey, Grant, KeyBook, Kind, Record, Refusal, Revoke,
    SignError, Signer,
};
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{json, Value};

const ID: &str = "00000000000000000000000000000001";
const ID2: &str = "00000000000000000000000000000002";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAX_INTEGER: u64 = (1 << 53) - 1;

struct Book([u8; 32]);

impl KeyBook for Book {
    fn device(&self, _: &str) -> Option<DeviceKey> {
        None
    }
    fn computer(&self, id: &str) -> Option<[u8; 32]> {
        (id == "fixture-a").then_some(self.0)
    }
}

fn grant() -> Grant {
    Grant {
        id: ID.into(),
        fleet_id: "test-fleet".into(),
        issuer: "test-guard".into(),
        computers: Computers::Listed(vec!["fixture-a".into()]),
        payload_digest: DIGEST.into(),
        issued_at_ms: 10,
        deliver_until_ms: 100,
        signer: Signer::Device {
            fingerprint: DIGEST.into(),
        },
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
        signer: Signer::Computer {
            box_id: "fixture-a".into(),
        },
    }
}

fn answer() -> ResultRecord {
    ResultRecord {
        fleet_id: "test-fleet".into(),
        record_id: ID.into(),
        record_digest: DIGEST.into(),
        machine_id: "fixture-a".into(),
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
        machine_id: "fixture-a",
        now_ms: 20,
        keys: &no_key,
        first_apply: true,
    };
    let legal_bytes = vec![b'x'; 64 * 1024];
    let legal = encode_container(&record, &[], Some(&legal_bytes)).unwrap();
    assert_eq!(verify(&legal, &context), Err(Refusal::SignerUnknown));
    assert_eq!(
        encode_container(&record, &[], Some(&[b'x'; 64 * 1024 + 1])),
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
        vec!["b".into(), "a".into()],
        vec!["a".into(), "a".into()],
        vec!["".into()],
        vec!["a b".into()],
        vec!["a\u{7f}".into()],
        vec!["é".into()],
        vec!["x".repeat(129)],
    ] {
        grant.computers = Computers::Listed(ids);
        assert_eq!(
            Record::Grant(grant.clone()).canonical_bytes(),
            Err(Refusal::RecordInvalid)
        );
    }
    grant.computers = Computers::Listed(
        (0..64)
            .map(|i| format!("~{i:02}{}", "!".repeat(125)))
            .collect(),
    );
    assert!(Record::Grant(grant.clone()).canonical_bytes().is_ok());
    let Computers::Listed(ids) = &mut grant.computers else {
        panic!("expected a list")
    };
    ids.push("~~".into());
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
        "generation":1, "issued_at_ms":10, "signer": {"key":"device", "fingerprint":DIGEST}});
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
    let extra_member = format!(r#"{{"record":{bytes},"signature":"","extra":1}}"#);
    let null_payload = format!(r#"{{"record":{bytes},"signature":"","payload":null}}"#);
    let context = Context {
        expected_kinds: &[Kind::Grant],
        fleet_id: "test-fleet",
        machine_id: "fixture-a",
        now_ms: 1,
        keys: &Book([0; 32]),
        first_apply: true,
    };
    for wire in [extra_member, null_payload] {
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
    let signed = revoke
        .sign_with(|message| {
            assert_eq!(Record::decode(message), Ok(Record::Revoke(revoke.clone())));
            Ok::<_, Infallible>(key.sign(message).to_bytes())
        })
        .unwrap();
    let result = verify(
        &signed,
        &Context {
            expected_kinds: &[Kind::Revoke],
            fleet_id: "test-fleet",
            machine_id: "fixture-b",
            now_ms: 30,
            keys: &keys,
            first_apply: true,
        },
    )
    .unwrap();
    assert_eq!(result.record, Record::Revoke(revoke.clone()));
    assert_eq!(result.payload, None);
    assert_eq!(
        revoke.sign_with(|_| Err::<_, &str>("key unavailable")),
        Err(SignError::Signer("key unavailable"))
    );

    let mut bad = revoke.clone();
    bad.issued_at_ms = MAX_INTEGER + 1;
    assert_eq!(
        bad.sign_with::<Infallible>(|_| panic!("must not sign an unsafe integer")),
        Err(SignError::Record(Refusal::RecordInvalid))
    );
    bad = revoke;
    bad.signer = Signer::Device {
        fingerprint: DIGEST.into(),
    };
    assert_eq!(
        bad.sign_with::<Infallible>(|_| panic!("must not sign as a device")),
        Err(SignError::Record(Refusal::SignerFormRefused))
    );
}

#[test]
fn fleet_sign_result_round_trips_and_keeps_latest_revision() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let keys = Book(key.verifying_key().to_bytes());
    let context = ResultContext {
        fleet_id: "test-fleet",
        now_ms: 30,
        keys: &keys,
        record_id: Some(ID),
        record_digest: Some(DIGEST),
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
    other_machine.machine_id = "fixture-b".into();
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
        assert_eq!(latest[&(ID.into(), "fixture-a".into())], updated);
        assert_eq!(latest[&(ID.into(), "fixture-b".into())], other_machine);
        assert_eq!(latest[&(ID2.into(), "fixture-a".into())], other_record);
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
