use std::{convert::Infallible, sync::OnceLock};

use cortexkit_fleet_records::{
    encode_container, fingerprint,
    result::{self, ResultContext, ResultRecord, State},
    verify, Cancel, Computers, Context, DeviceKey, Grant, KeyBook, Kind, Record, Refusal, Revoke,
    Setting, SettingSubject, SignError, Signer,
};
use ed25519_dalek::{Signer as _, SigningKey};
use p256::ecdsa::{Signature as P256Signature, SigningKey as P256Key};
use rand::{rngs::StdRng, SeedableRng};
use rsa::{pkcs8::EncodePublicKey, traits::PublicKeyParts, BigUint, Pkcs1v15Sign, RsaPrivateKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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

struct DeviceBook<'a> {
    registered_as: &'a str,
    public_key: &'a [u8],
    registration: u64,
}

impl KeyBook for DeviceBook<'_> {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        (self.registered_as == fingerprint).then(|| DeviceKey {
            public_key: self.public_key.to_vec(),
            registered_at_ms: self.registration,
        })
    }

    fn computer(&self, _: &str) -> Option<[u8; 32]> {
        None
    }
}

fn context<'a>(keys: &'a dyn KeyBook, expected_kinds: &'a [Kind]) -> Context<'a> {
    Context {
        expected_kinds,
        fleet_id: "test-fleet",
        machine_id: "fixture-a",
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
        signer: Signer::Device {
            fingerprint: id.clone(),
        },
        payload_digest: fingerprint(payload),
        ..grant()
    };
    (key, public, id, grant)
}

fn sign_p256(grant: Grant, key: &P256Key, payload: Option<&[u8]>) -> Vec<u8> {
    let record = Record::Grant(grant);
    let signature: P256Signature = key.sign(&record.canonical_bytes().unwrap());
    encode_container(&record, signature.to_der().as_bytes(), payload).unwrap()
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

#[test]
fn fleet_verify_p256_accepts_high_s_and_binds_the_device_key() {
    let payload = br#"{"test":true}"#;
    let (key, public, id, grant) = p256_fixture(payload);
    let record = Record::Grant(grant.clone());
    let original: P256Signature = key.sign(&record.canonical_bytes().unwrap());
    let low = original.normalize_s().unwrap_or(original);
    let (r, s) = low.split_scalars();
    let high = P256Signature::from_scalars(r.to_bytes(), (-s).to_bytes()).unwrap();
    assert_eq!(high.normalize_s(), Some(low));
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
    };
    for signature in [low, high] {
        let container =
            encode_container(&record, signature.to_der().as_bytes(), Some(payload)).unwrap();
        let verified = verify(&container, &context(&book, &[Kind::Grant])).unwrap();
        assert_eq!(verified.record, record);
        assert_eq!(verified.payload.as_deref(), Some(payload.as_slice()));
    }

    let mut unbound = grant;
    unbound.signer = Signer::Device {
        fingerprint: DIGEST.into(),
    };
    let aliased_book = DeviceBook {
        registered_as: DIGEST,
        ..book
    };
    // The returned key really did sign this record, but its SHA-256 is not the signed fingerprint.
    let container = sign_p256(unbound, &key, Some(payload));
    assert_eq!(
        verify(&container, &context(&aliased_book, &[Kind::Grant])),
        Err(Refusal::SignatureInvalid)
    );
}

fn rsa_key() -> &'static RsaPrivateKey {
    static KEY: OnceLock<RsaPrivateKey> = OnceLock::new();
    KEY.get_or_init(|| RsaPrivateKey::new(&mut StdRng::seed_from_u64(0xf1ee7), 2048).unwrap())
}

fn setting(public: &[u8], payload: &[u8]) -> Setting {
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
        signer: Signer::Device {
            fingerprint: fingerprint(public),
        },
    }
}

fn rsa_fixture(key: &RsaPrivateKey, public: &[u8]) -> Result<Record, Refusal> {
    let payload = b"[]";
    let record = Record::Setting(setting(public, payload));
    let signature = key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(record.canonical_bytes().unwrap()),
        )
        .unwrap();
    let container = encode_container(&record, &signature, Some(payload)).unwrap();
    let id = fingerprint(public);
    let book = DeviceBook {
        registered_as: &id,
        public_key: public,
        registration: 10,
    };
    verify(&container, &context(&book, &[Kind::Setting])).map(|verified| verified.record)
}

#[test]
fn fleet_verify_rsa_requires_exact_spki_modulus_and_exponent() {
    let good = rsa_key();
    let public = good.to_public_key().to_public_key_der().unwrap();
    assert_eq!(public.as_bytes().len(), 294);
    assert_eq!(
        rsa_fixture(good, public.as_bytes()),
        Ok(Record::Setting(setting(public.as_bytes(), b"[]")))
    );

    let mut trailing = public.as_bytes().to_vec();
    trailing.push(0);
    assert_eq!(rsa_fixture(good, &trailing), Err(Refusal::SignatureInvalid));

    // Change the rsaEncryption OID without altering the DER size or any RSA numbers.
    let mut bad_oid = public.as_bytes().to_vec();
    let rsa_oid = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
    let start = bad_oid
        .windows(rsa_oid.len())
        .position(|window| window == rsa_oid)
        .unwrap();
    bad_oid[start + rsa_oid.len() - 1] = 0x7f;
    assert_eq!(rsa_fixture(good, &bad_oid), Err(Refusal::SignatureInvalid));

    let mut rng = StdRng::seed_from_u64(0x24);
    let short = RsaPrivateKey::new(&mut rng, 2047).unwrap();
    assert_eq!(short.n().bits(), 2047);
    let spki = short.to_public_key().to_public_key_der().unwrap();
    assert_eq!(
        rsa_fixture(&short, spki.as_bytes()),
        Err(Refusal::SignatureInvalid)
    );

    let wrong = RsaPrivateKey::new_with_exp(&mut rng, 2048, &BigUint::from(65539u32)).unwrap();
    let spki = wrong.to_public_key().to_public_key_der().unwrap();
    assert_eq!(spki.as_bytes().len(), 294);
    assert_eq!(
        rsa_fixture(&wrong, spki.as_bytes()),
        Err(Refusal::SignatureInvalid)
    );
}

#[test]
fn fleet_verify_refuses_in_check_order_when_multiple_checks_fail() {
    let payload = b"{}";
    let (key, public, id, grant) = p256_fixture(payload);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
    };
    let base = context(&book, &[Kind::Grant]);

    let wrong_fleet = Grant {
        fleet_id: "test-other-fleet".into(),
        computers: Computers::Fleet,
        ..grant.clone()
    };
    let envelope = sign_p256(wrong_fleet, &key, None);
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
        computers: Computers::Listed(vec!["fixture-b".into()]),
        signer: Signer::Computer {
            box_id: "not-registered".into(),
        },
        ..grant.clone()
    };
    let envelope = sign_p256(wrong_signer.clone(), &key, None);
    assert_eq!(verify(&envelope, &base), Err(Refusal::NotAddressed));
    let envelope = sign_p256(
        Grant {
            computers: Computers::Fleet,
            ..wrong_signer.clone()
        },
        &key,
        None,
    );
    assert_eq!(verify(&envelope, &base), Err(Refusal::FleetScopeRefused));
    let envelope = sign_p256(
        Grant {
            computers: grant.computers.clone(),
            ..wrong_signer
        },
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
        registration: issued_at_ms + 1,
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
    let future = sign_p256(late, &key, None);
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

    let expired = sign_p256(grant.clone(), &key, None);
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
            verify(&sign_p256(grant.clone(), &key, payload), &base),
            Err(refusal)
        );
    }
}

#[test]
fn fleet_verify_bounds_container_signature_and_payload_depth() {
    let payload = b"[]";
    let (key, public, id, grant) = p256_fixture(payload);
    let book = DeviceBook {
        registered_as: &id,
        public_key: &public,
        registration: grant.issued_at_ms,
    };
    let context = context(&book, &[Kind::Grant]);

    let mut envelope = sign_p256(grant.clone(), &key, Some(payload));
    envelope.resize(16 * 1024 + 87_382 + 1_024, b' ');
    assert!(
        verify(&envelope, &context).is_ok(),
        "outer whitespace counts toward the limit but is not signed"
    );
    envelope.push(b' ');
    assert_eq!(verify(&envelope, &context), Err(Refusal::RecordInvalid));

    let record = Record::Grant(grant.clone());
    let max_sig = encode_container(&record, &[0; 384], Some(payload)).unwrap();
    assert_eq!(verify(&max_sig, &context), Err(Refusal::SignatureInvalid));
    assert_eq!(
        encode_container(&record, &[0; 385], Some(payload)),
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
        let container = sign_p256(grant, &key, Some(payload.as_bytes()));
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
    let (_, public, _, mut grant) = p256_fixture(b"{}");
    grant.deliver_until_ms = grant.issued_at_ms - 1;
    let mut setting = setting(&public, b"[]");
    setting.generation = 2;
    setting.supersedes = Some(setting.id.clone());
    for record in [Record::Grant(grant), Record::Setting(setting)] {
        assert_eq!(record.canonical_bytes(), Err(Refusal::RecordInvalid));
        let bytes = serde_jcs::to_string(&record).unwrap();
        let envelope = format!(r#"{{"record":{bytes},"signature":""}}"#);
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
fn fleet_verify_result_requires_both_bindings_and_digest_breaks_ties() {
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    let book = Book(key.verifying_key().to_bytes());
    let context = ResultContext {
        fleet_id: "test-fleet",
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
    // The independently computed SHA-256 prefixes are 6fa07d for expired and 6660d8 for refused.
    for permutation in [
        [expired.clone(), refused.clone()],
        [refused, expired.clone()],
    ] {
        assert_eq!(
            result::latest(permutation)
                .into_values()
                .collect::<Vec<_>>(),
            vec![expired.clone()]
        );
    }
}
