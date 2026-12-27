use cortexkit_trust::{
    check_successor, verify, HistoryEvidence, Purpose, RefusalKind, TrustError, TrustRoot,
    VerifiedKeyList, MAX_DOCUMENT_BYTES, MAX_ENVELOPE_BYTES,
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const ROOT_ID: &str = "fleet-test-root-1";
const DATE: &str = "2026-12-01T00:00:00Z";

struct Fixture {
    signing: SigningKey,
    root: TrustRoot,
}

fn test_key() -> SigningKey {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).unwrap();
    SigningKey::from_bytes(&seed)
}

impl Fixture {
    fn new() -> Self {
        let signing = test_key();
        let root = TrustRoot {
            key_id: ROOT_ID.into(),
            public_key: signing.verifying_key(),
        };
        Self { signing, root }
    }

    fn envelope(&self, document: &str) -> Vec<u8> {
        let mut input = b"cortexkit-keys/v1\0".to_vec();
        input.extend(Sha256::digest(document));
        let signature = hex::encode(self.signing.sign(&input).to_bytes());
        serde_json::to_vec(&json!({"key_id":ROOT_ID,"document":document,"signature":signature}))
            .unwrap()
    }

    fn list(&self, seq: u64, keys: &[Value]) -> VerifiedKeyList {
        verify(&self.envelope(&document(seq, keys).to_string()), &self.root).unwrap()
    }
}

fn entry(purpose: &str) -> Value {
    json!({"purpose": purpose, "key_id": "test-key-1", "state": "active",
        "public_key": hex::encode(test_key().verifying_key().as_bytes())})
}

fn document(seq: u64, keys: &[Value]) -> Value {
    json!({"format": "cortexkit-keys/v1", "seq": seq, "issued_at": DATE, "keys": keys})
}

fn closed(key: &Value, state: &str, cutoff: Option<Value>) -> Value {
    let mut key = key.clone();
    key["state"] = json!(state);
    if let Some(cutoff) = cutoff {
        key["cutoff"] = cutoff;
    }
    key
}

#[test]
fn verification_orders_signature_before_document_and_binds_the_root() {
    let f = Fixture::new();
    let other = Fixture::new();
    let document = format!(" {}\n", document(1, &[entry("peer-check")]));
    let envelope = f.envelope(&document);
    let verified = verify(&envelope, &f.root).unwrap();
    assert_eq!(verified.document_bytes(), document.as_bytes());
    assert_eq!(
        verified.document_digest_hex(),
        hex::encode(Sha256::digest(document))
    );
    let production = TrustRoot {
        key_id: "fleet-root-1".into(),
        public_key: f.root.public_key,
    };
    assert_eq!(
        verify(&envelope, &production).unwrap_err(),
        TrustError::WrongRoot
    );
    assert_eq!(
        verify(&envelope, &other.root).unwrap_err(),
        TrustError::InvalidSignature
    );
    let invalid = f.envelope("not JSON");
    assert_eq!(
        verify(&invalid, &other.root).unwrap_err(),
        TrustError::InvalidSignature
    );
    assert_eq!(
        verify(&invalid, &f.root).unwrap_err(),
        TrustError::InvalidJson
    );
}

#[test]
fn strict_json_limits_and_number_tokens_in_both_layers() {
    let f = Fixture::new();
    let doc = document(1, &[entry("harness-versions")]).to_string();
    let envelope = String::from_utf8(f.envelope(&doc)).unwrap();
    for (malformed, expected) in [
        (format!("\u{feff}{envelope}"), TrustError::ByteOrderMark),
        (format!("{envelope} null"), TrustError::InvalidJson),
        (
            format!(r#"{{"key\u005fid":"x",{}"#, &envelope[1..]),
            TrustError::DuplicateMember,
        ),
        (
            r#"{"document":"\uD800","signature":"","key_id":"fleet-test-root-1"}"#.into(),
            TrustError::InvalidJson,
        ),
        (
            r#"{"document":1e0,"signature":"","key_id":"fleet-test-root-1"}"#.into(),
            TrustError::InvalidNumber,
        ),
        (
            r#"{"document":1,"signature":"","key_id":"fleet-test-root-1"}"#.into(),
            TrustError::InvalidEnvelope,
        ),
        (
            format!("{{\"extra\":{}1{}}}", "[".repeat(16), "]".repeat(16)),
            TrustError::NestingLimit,
        ),
    ] {
        assert_eq!(verify(malformed.as_bytes(), &f.root).unwrap_err(), expected);
    }
    assert_eq!(
        verify(&[0xff], &f.root).unwrap_err(),
        TrustError::InvalidUtf8
    );
    assert_eq!(
        verify(&vec![b' '; MAX_ENVELOPE_BYTES + 1], &f.root).unwrap_err(),
        TrustError::EnvelopeTooLarge
    );
    for (malformed, expected) in [
        (format!("\u{feff}{doc}"), TrustError::ByteOrderMark),
        (format!("{doc} true"), TrustError::InvalidJson),
        (
            format!(r#"{{"s\u0065q":1,{}"#, &doc[1..]),
            TrustError::DuplicateMember,
        ),
        (doc.replace(DATE, r"\uD800"), TrustError::InvalidJson),
        (
            doc.replace(DATE, "2026-02-30T00:00:00Z"),
            TrustError::InvalidIssuedAt,
        ),
        (
            doc.replace(DATE, "0000-02-29T00:00:00Z"),
            TrustError::InvalidIssuedAt,
        ),
        (
            doc.replace(DATE, "1900-02-29T00:00:00Z"),
            TrustError::InvalidIssuedAt,
        ),
        (
            doc.replace(DATE, "2000-02-29T00:00:60Z"),
            TrustError::InvalidIssuedAt,
        ),
        (
            " ".repeat(MAX_DOCUMENT_BYTES + 1),
            TrustError::DocumentTooLarge,
        ),
    ] {
        assert_eq!(
            verify(&f.envelope(&malformed), &f.root).unwrap_err(),
            expected
        );
    }
    for integer in ["1.0", "1e0", "-1", "0", "9007199254740992"] {
        let bad = doc.replace(r#""seq":1"#, &format!(r#""seq":{integer}"#));
        assert_eq!(
            verify(&f.envelope(&bad), &f.root).unwrap_err(),
            TrustError::InvalidNumber
        );
        let opaque = closed(&entry("future-purpose"), "retired", Some(json!(["number"])));
        let bad = document(1, &[opaque])
            .to_string()
            .replace("\"number\"", integer);
        assert_eq!(
            verify(&f.envelope(&bad), &f.root).unwrap_err(),
            TrustError::InvalidNumber
        );
    }
    let opaque = closed(&entry("future-purpose"), "retired", Some(json!(["nest"])));
    let nested = document(1, &[opaque]).to_string();
    let nested_at =
        |n: usize| nested.replace("\"nest\"", &format!("{}1{}", "[".repeat(n), "]".repeat(n)));
    verify(&f.envelope(&nested_at(12)), &f.root).unwrap();
    assert_eq!(
        verify(&f.envelope(&nested_at(13)), &f.root).unwrap_err(),
        TrustError::NestingLimit
    );
}

#[test]
fn identity_and_cutoff_validation_refuses_the_whole_list() {
    let f = Fixture::new();
    let key = entry("catalog-root");
    let mut inbox = key.clone();
    inbox["purpose"] = json!("peer-check");
    let mut rebound = entry("catalog-root");
    rebound["public_key"] = json!(hex::encode(f.root.public_key.as_bytes()));
    let publisher = entry("publisher-cert");
    let mut second_publisher = entry("publisher-cert");
    second_publisher["key_id"] = json!("other");
    let record = |kind: &str| json!({"kind":kind,"sha256":"00".repeat(32)});
    for (entries, expected) in [
        (vec![key.clone(), inbox], TrustError::DuplicatePublicKey),
        (
            vec![key.clone(), entry("catalog-root")],
            TrustError::DuplicateIdentity,
        ),
        (vec![rebound], TrustError::RootKeyReuse),
        (
            vec![publisher.clone(), second_publisher],
            TrustError::MultipleActivePublishers,
        ),
        (
            vec![closed(&key, "active", Some(json!([record("defaults")])))],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(&key, "retired", Some(Value::Null))],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &key,
                "retired",
                Some(json!([record("publisher-cert")])),
            )],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &publisher,
                "retired",
                Some(json!([record("defaults")])),
            )],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &key,
                "retired",
                Some(json!([record("tombstone"), record("defaults")])),
            )],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &key,
                "retired",
                Some(json!([record("defaults"), record("defaults")])),
            )],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &entry("peer-check"),
                "retired",
                Some(json!([record("defaults")])),
            )],
            TrustError::InvalidCutoff,
        ),
        (
            vec![closed(
                &entry("future-purpose"),
                "compromised",
                Some(json!({})),
            )],
            TrustError::InvalidCutoff,
        ),
    ] {
        assert_eq!(
            verify(&f.envelope(&document(1, &entries).to_string()), &f.root).unwrap_err(),
            expected
        );
    }
}

#[test]
fn successor_enforces_each_state_transition_and_preserves_cutoff_restrictions() {
    let f = Fixture::new();
    let key = entry("harness-versions");
    let history = json!({"seq":9,"sha256":"00".repeat(32)});
    let other_history = json!({"seq":9,"sha256":"11".repeat(32)});
    for (from, to, allowed) in [
        ("active", "active", true),
        ("active", "retired", true),
        ("active", "compromised", true),
        ("retired", "active", false),
        ("retired", "retired", true),
        ("retired", "compromised", true),
        ("compromised", "active", false),
        ("compromised", "retired", false),
        ("compromised", "compromised", true),
    ] {
        let prev = f.list(1, &[closed(&key, from, None)]);
        let next = f.list(4, &[closed(&key, to, None)]);
        assert_eq!(
            check_successor(&prev, &next),
            if allowed {
                Ok(())
            } else {
                Err(TrustError::StateRegressed)
            },
            "{from} -> {to}"
        );
    }
    for (from, to, before, after, allowed) in [
        ("active", "retired", None, Some(&history), true),
        ("active", "compromised", None, Some(&history), true),
        ("retired", "retired", None, Some(&history), false),
        ("retired", "compromised", None, Some(&history), false),
        ("compromised", "compromised", None, Some(&history), false),
        (
            "retired",
            "compromised",
            Some(&history),
            Some(&history),
            true,
        ),
        ("retired", "compromised", Some(&history), None, true),
        ("retired", "retired", Some(&history), None, true),
        ("compromised", "compromised", Some(&history), None, true),
        (
            "retired",
            "compromised",
            Some(&history),
            Some(&other_history),
            false,
        ),
        (
            "retired",
            "retired",
            Some(&history),
            Some(&other_history),
            false,
        ),
        (
            "compromised",
            "compromised",
            Some(&history),
            Some(&other_history),
            false,
        ),
    ] {
        let prev = f.list(1, &[closed(&key, from, before.cloned())]);
        let next = f.list(4, &[closed(&key, to, after.cloned())]);
        assert_eq!(
            check_successor(&prev, &next),
            if allowed {
                Ok(())
            } else {
                Err(TrustError::CutoffExpanded)
            },
            "{from} {before:?} -> {to} {after:?}"
        );
    }
    let new = f.list(1, std::slice::from_ref(&key));
    let compromised = f.list(9, &[closed(&key, "compromised", Some(history))]);
    assert_eq!(check_successor(&new, &compromised), Ok(()));
    assert_eq!(check_successor(&new, &new), Ok(()));
    assert_eq!(
        check_successor(&compromised, &new),
        Err(TrustError::OlderList)
    );
    let same_seq = f.list(1, &[closed(&key, "retired", None)]);
    assert_eq!(
        check_successor(&new, &same_seq),
        Err(TrustError::ConflictingList)
    );
    let other = Fixture::new().list(1, &[key]);
    assert_eq!(check_successor(&new, &other), Err(TrustError::WrongRoot));
    assert_eq!(
        compromised
            .for_new(&Purpose::HarnessVersions, "test-key-1")
            .unwrap_err()
            .kind,
        RefusalKind::Compromised
    );
    assert!(compromised
        .for_history(
            &Purpose::HarnessVersions,
            "test-key-1",
            &HistoryEvidence::HarnessOrPolicy {
                seq: 9,
                sha256: [0; 32]
            }
        )
        .is_ok());
}

#[test]
fn catalog_can_shrink_but_model_and_opaque_cutoffs_cannot_be_replaced() {
    let f = Fixture::new();
    let catalog = entry("catalog-root");
    let defaults = json!({"kind":"defaults","sha256":"00".repeat(32)});
    let tombstone = json!({"kind":"tombstone","sha256":"11".repeat(32)});
    let prev = f.list(
        1,
        &[closed(
            &catalog,
            "retired",
            Some(json!([defaults, tombstone])),
        )],
    );
    let next = f.list(
        2,
        &[closed(&catalog, "compromised", Some(json!([tombstone])))],
    );
    assert_eq!(check_successor(&prev, &next), Ok(()));
    let widened = f.list(
        3,
        &[closed(
            &catalog,
            "compromised",
            Some(json!([defaults, tombstone])),
        )],
    );
    assert_eq!(
        check_successor(&next, &widened),
        Err(TrustError::CutoffExpanded)
    );
    let model = entry("models-release");
    let checkpoint = |release| json!({"release":release, "state_hash":"00".repeat(32), "snapshot_sha256":"11".repeat(32), "history_sha256":"22".repeat(32)});
    let prev = f.list(1, &[closed(&model, "retired", Some(checkpoint(4)))]);
    let next = f.list(2, &[closed(&model, "compromised", Some(checkpoint(3)))]);
    assert_eq!(
        check_successor(&prev, &next),
        Err(TrustError::CutoffExpanded)
    );
    let opaque = entry("future-purpose");
    let prev = f.list(
        1,
        &[closed(&opaque, "retired", Some(json!({"a":1,"b":[2,3]})))],
    );
    let reordered_object = document(
        2,
        &[closed(&opaque, "retired", Some(json!({"a":1,"b":[2,3]})))],
    )
    .to_string()
    .replace(r#""a":1,"b":[2,3]"#, r#""b":[2,3],"a":1"#);
    let next = verify(&f.envelope(&reordered_object), &f.root).unwrap();
    assert_eq!(check_successor(&prev, &next), Ok(()));
    let reordered_array = f.list(
        2,
        &[closed(&opaque, "retired", Some(json!({"a":1,"b":[3,2]})))],
    );
    assert_eq!(
        check_successor(&prev, &reordered_array),
        Err(TrustError::CutoffExpanded)
    );
    let removed = f.list(2, &[closed(&opaque, "retired", None)]);
    assert_eq!(check_successor(&prev, &removed), Ok(()));
    assert_eq!(
        prev.for_new(&Purpose::from_name("future-purpose"), "test-key-1")
            .unwrap_err()
            .kind,
        RefusalKind::UnknownKey
    );
}

/// Contradicting lists, and which later lists follow them. List 1 has six active keys.
/// Each list 2 retires a different one, so list 2 number `n` closes only key `n`.
struct Contradiction {
    keys: Vec<Value>,
}

impl Contradiction {
    fn new() -> Self {
        let keys = (0..6).map(|n| {
            let mut key = entry("peer-check");
            key["key_id"] = json!(format!("test-key-{n}"));
            key
        });
        Self {
            keys: keys.collect(),
        }
    }

    /// A list that retires the keys with these numbers.
    fn retiring(&self, f: &Fixture, seq: u64, retired: &[usize]) -> VerifiedKeyList {
        let keys: Vec<_> = self
            .keys
            .iter()
            .enumerate()
            .map(|(n, key)| {
                let state = if retired.contains(&n) {
                    "retired"
                } else {
                    "active"
                };
                closed(key, state, None)
            })
            .collect();
        f.list(seq, &keys)
    }
}

#[cfg(feature = "file-store")]
#[path = "support/file_store.rs"]
mod file_store;

#[cfg(feature = "file-store")]
#[path = "support/repair.rs"]
mod repair;

#[cfg(feature = "file-store")]
#[path = "support/conflicts.rs"]
mod conflicts;

#[cfg(feature = "file-store")]
#[path = "support/io_errors.rs"]
mod io_errors;

#[path = "support/plain_store.rs"]
mod plain_store;

#[test]
fn a_publisher_certificate_without_an_issuer_id_finds_its_issuer() {
    let f = Fixture::new();
    let record = |byte: &str| json!([{"kind":"publisher-cert","sha256":byte.repeat(32)}]);
    let named = |id: &str| {
        let mut key = entry("publisher-cert");
        key["key_id"] = json!(id);
        key
    };
    let (active, old, stolen) = (named("active"), named("old"), named("stolen"));
    let old = closed(&old, "retired", Some(record("11")));
    let stolen = closed(&stolen, "compromised", Some(record("22")));
    let list = f.list(
        1,
        &[
            entry("catalog-root"),
            active.clone(),
            old.clone(),
            stolen.clone(),
        ],
    );
    let found = |result: Result<(&cortexkit_trust::KeyId, cortexkit_trust::VerifyingKey), _>| {
        let (id, key) = result.map_err(|refusal: cortexkit_trust::Refusal| refusal.kind)?;
        assert_eq!(id.purpose, Purpose::PublisherCert);
        Ok::<_, RefusalKind>((id.key_id.clone(), hex::encode(key.as_bytes())))
    };
    let expected = |key: &Value| {
        Ok((
            key["key_id"].as_str().unwrap().to_owned(),
            key["public_key"].as_str().unwrap().to_owned(),
        ))
    };
    assert_eq!(found(list.publisher_for_new()), expected(&active));
    assert_eq!(
        found(list.publisher_for_history(&[0x11; 32])),
        expected(&old)
    );
    assert_eq!(
        found(list.publisher_for_history(&[0x22; 32])),
        expected(&stolen)
    );
    assert_eq!(
        found(list.publisher_for_history(&[0x33; 32])),
        Err(RefusalKind::HistoryMismatch)
    );

    let without_history = closed(&named("bare"), "retired", None);
    for (keys, for_new, for_history) in [
        (
            vec![entry("catalog-root")],
            RefusalKind::UnknownKey,
            RefusalKind::UnknownKey,
        ),
        (
            vec![without_history.clone()],
            RefusalKind::NotActive,
            RefusalKind::NoHistoryException,
        ),
        (
            vec![without_history, old.clone()],
            RefusalKind::NotActive,
            RefusalKind::HistoryMismatch,
        ),
        (
            vec![old, closed(&named("twin"), "retired", Some(record("11")))],
            RefusalKind::NotActive,
            RefusalKind::HistoryMismatch,
        ),
    ] {
        let digest = if keys.len() == 2 && keys[1]["key_id"] == "twin" {
            [0x11; 32]
        } else {
            [0x33; 32]
        };
        let list = f.list(1, &keys);
        assert_eq!(found(list.publisher_for_new()), Err(for_new));
        assert_eq!(found(list.publisher_for_history(&digest)), Err(for_history));
    }
}

#[test]
fn the_keys_for_a_new_and_for_a_kept_signature_leave_the_closed_ones_out() {
    let f = Fixture::new();
    let named = |id: &str, purpose: &str| {
        let mut key = entry(purpose);
        key["key_id"] = json!(id);
        key
    };
    let release = |id: &str| named(id, "release-index");
    let keys = [
        entry("catalog-root"),
        release("first"),
        release("second"),
        closed(&release("old"), "retired", None),
        closed(&release("stolen"), "compromised", None),
        named("other", "account-key"),
    ];
    let list = f.list(1, &keys);
    let found: Vec<_> = list
        .active(&Purpose::ReleaseIndex)
        .map(|(id, key)| (id.key_id.as_str(), hex::encode(key.as_bytes())))
        .collect();
    let expected = |key: &Value| key["public_key"].as_str().unwrap().to_owned();
    assert_eq!(
        found,
        [
            ("first", expected(&keys[1])),
            ("second", expected(&keys[2]))
        ]
    );
    let mut kept: Vec<_> = list
        .release_index_for_kept()
        .map(|(id, key)| (id.key_id.as_str(), hex::encode(key.as_bytes())))
        .collect();
    kept.sort_unstable();
    assert_eq!(
        kept,
        [
            ("first", expected(&keys[1])),
            ("old", expected(&keys[3])),
            ("second", expected(&keys[2]))
        ]
    );
    assert_eq!(list.active(&Purpose::BotPolicy).count(), 0);
    let unknown = Purpose::Other("release-index".into());
    assert_eq!(list.active(&unknown).count(), 0);
}

#[test]
fn only_an_active_account_key_certifies_an_account() {
    let f = Fixture::new();
    let key = entry("account-key");
    let find = |list: &VerifiedKeyList, id: &str| {
        list.for_new(&Purpose::AccountKey, id)
            .map(|key| hex::encode(key.as_bytes()))
            .map_err(|refusal| refusal.kind)
    };
    let list = f.list(1, std::slice::from_ref(&key));
    assert_eq!(
        find(&list, "test-key-1"),
        Ok(key["public_key"].as_str().unwrap().into())
    );
    assert_eq!(find(&list, "test-key-2"), Err(RefusalKind::UnknownKey));
    // Another purpose doesn't open it, and it opens no other one.
    let refusal = list.for_new(&Purpose::DeviceRecord, "test-key-1");
    assert_eq!(refusal.unwrap_err().kind, RefusalKind::UnknownKey);

    for (state, kind) in [
        ("retired", RefusalKind::NotActive),
        ("compromised", RefusalKind::Compromised),
    ] {
        let list = f.list(1, &[closed(&key, state, None)]);
        assert_eq!(find(&list, "test-key-1"), Err(kind));
        let evidence = HistoryEvidence::HarnessOrPolicy {
            seq: 1,
            sha256: [0; 32],
        };
        let old = list.for_history(&Purpose::AccountKey, "test-key-1", &evidence);
        assert_eq!(old.unwrap_err().kind, RefusalKind::NoHistoryException);
    }

    let with_cutoff = closed(&key, "retired", Some(json!({"seq": 1})));
    let envelope = f.envelope(&document(1, &[with_cutoff]).to_string());
    assert_eq!(
        verify(&envelope, &f.root).unwrap_err(),
        TrustError::InvalidCutoff
    );
}
