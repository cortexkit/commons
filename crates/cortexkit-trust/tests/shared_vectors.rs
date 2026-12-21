use std::{cell::RefCell, collections::BTreeMap};

use cortexkit_trust::{
    issuer, verify, Accepted, CatalogKind, HistoryEvidence, KeyListState, KeyListStore, Loaded,
    Purpose, Replace, StoreError, TrustError, TrustRoot, VerifiedKeyList, VerifyingKey,
};
use ed25519_dalek::Signature;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn root(trust: &Value) -> TrustRoot {
    TrustRoot {
        key_id: text(&trust["key_id"]).into(),
        public_key: VerifyingKey::from_bytes(&bytes(&trust["public_key"])).unwrap(),
    }
}

fn bytes<const N: usize>(value: &Value) -> [u8; N] {
    hex::decode(text(value)).unwrap().try_into().unwrap()
}

fn evidence(e: &Value) -> HistoryEvidence {
    if let Some(seq) = e["seq"].as_u64() {
        HistoryEvidence::HarnessOrPolicy {
            seq,
            sha256: bytes(&e["sha256"]),
        }
    } else if let Some(release) = e["release"].as_u64() {
        HistoryEvidence::ModelCheckpoint {
            release,
            state_hash: bytes(&e["state_hash"]),
            snapshot_sha256: bytes(&e["snapshot_sha256"]),
            history_sha256: bytes(&e["history_sha256"]),
        }
    } else {
        HistoryEvidence::CatalogRecord {
            kind: CatalogKind::from_name(text(&e["kind"])).unwrap(),
            sha256: bytes(&e["sha256"]),
        }
    }
}

type StoredVector = (Vec<u8>, Option<[u8; 32]>);

#[derive(Default)]
struct VectorStore {
    record: RefCell<Option<StoredVector>>,
    known: bool,
}

impl KeyListStore for VectorStore {
    fn load(&self) -> Result<Loaded, StoreError> {
        match &*self.record.borrow() {
            Some((bytes, _)) => Ok(Loaded::Record(bytes.clone())),
            None if self.known => Err(StoreError::Damaged),
            None => Ok(Loaded::Empty),
        }
    }

    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self
            .record
            .borrow()
            .as_ref()
            .and_then(|(_, digest)| *digest))
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        if self.revision()?.as_ref() != expected {
            return Ok(Replace::LostRace);
        }
        *self.record.borrow_mut() = Some((
            next.envelope_bytes().to_vec(),
            Some(*next.document_digest()),
        ));
        Ok(Replace::Written)
    }
}

#[test]
fn invalid_root_is_refused_even_without_a_list() {
    let root = TrustRoot {
        key_id: "fixture".into(),
        public_key: VerifyingKey::from_bytes(&[0; 32]).unwrap(),
    };
    assert!(matches!(
        verify(&[], &root),
        Err(TrustError::InvalidPublicKey)
    ));
    assert!(matches!(
        KeyListState::open(root, VectorStore::default(), &[]),
        Err(TrustError::InvalidPublicKey)
    ));
}

#[test]
fn shared_vectors_revision_3() {
    let vectors: Value =
        serde_json::from_slice(include_bytes!("vectors/fleet-keys-v1/vectors.json")).unwrap();
    let trust = root(&vectors["trust"]);
    let envelopes = vectors["envelopes"].as_object().unwrap();
    let envelope = |name: &str| text(&envelopes[name]).as_bytes();
    let group = |name: &str| vectors[name].as_array().unwrap();
    let mut failures = Vec::new();
    let mut compare = |case: String, expected: &str, got: &str| {
        if expected != got {
            failures.push(format!("{case}: expected {expected}, got {got}"));
        }
    };

    let mut checked = BTreeMap::new();
    for case in group("checks") {
        let name = text(&case["name"]);
        assert!(
            checked.insert(name, ()).is_none(),
            "duplicate check for {name}"
        );
        let result = verify(envelope(name), &trust);
        let expected = text(&case["expected"]);
        match result {
            Ok(list) => {
                compare(format!("check/{name}"), expected, "valid");
                if expected == "valid" {
                    compare(
                        format!("digest/{name}"),
                        text(&case["sha256"]),
                        list.document_digest_hex(),
                    );
                }
                assert_eq!(list.envelope_bytes(), envelope(name));
            }
            Err(error) => compare(format!("check/{name} ({error})"), expected, "reject"),
        }
    }
    assert_eq!(
        checked.len(),
        envelopes.len(),
        "every envelope needs a check"
    );

    for case in group("transitions") {
        let prev = text(&case["previous"]);
        let next = text(&case["candidate"]);
        let mut state =
            KeyListState::open(trust.clone(), VectorStore::default(), &[envelope(prev)]).unwrap();
        let read = state.accept(envelope(next));
        let verdict = match read {
            Ok(Accepted::Unchanged) => "same",
            Ok(Accepted::Advanced { .. }) => "advance",
            Err(_) => "reject",
        };
        compare(
            format!("reader/{prev}->{next} ({read:?})"),
            text(&case["reader"]),
            verdict,
        );
        let retained = if verdict == "advance" { next } else { prev };
        assert_eq!(
            state.current().unwrap().unwrap().envelope_bytes(),
            envelope(retained)
        );
        let prev_list = verify(envelope(prev), &trust).unwrap();
        let next_list = verify(envelope(next), &trust).unwrap();
        let issued = issuer::validate(&trust, Some(&prev_list), next_list.document_bytes());
        let verdict = match issued {
            Ok(_) => "advance",
            Err(TrustError::Replay) => "same",
            Err(_) => "reject",
        };
        compare(
            format!("issuer/{prev}->{next} ({issued:?})"),
            text(&case["issuer"]),
            verdict,
        );
    }

    for case in group("lookups") {
        let name = text(&case["list"]);
        let purpose = Purpose::from_name(text(&case["purpose"]));
        let id = text(&case["key_id"]);
        let list = verify(envelope(name), &trust).unwrap();
        let document: Value = serde_json::from_slice(list.document_bytes()).unwrap();
        // Get candidate evidence from the signed bytes, not from an expected verdict.
        let cutoff = document["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|key| key["purpose"] == purpose.as_str() && key["key_id"] == id)
            .and_then(|key| key.get("cutoff"))
            .map(|value| if value.is_array() { &value[0] } else { value });
        let history = !matches!(purpose, Purpose::Other(_))
            && cutoff.is_some_and(|e| list.for_history(&purpose, id, &evidence(e)).is_ok());
        let verdict = if list.for_new(&purpose, id).is_ok() {
            "active"
        } else if history {
            "history"
        } else if purpose == Purpose::PeerCheck && list.for_installed_peer(id).is_ok() {
            "installed-peer"
        } else {
            "deny"
        };
        compare(
            format!("lookup/{name}/{}/{id}", purpose.as_str()),
            text(&case["result"]),
            verdict,
        );
    }

    for (index, case) in group("uses").iter().enumerate() {
        let name = text(&case["list"]);
        let usage = text(&case["use"]);
        let purpose = Purpose::from_name(text(&case["purpose"]));
        let id = text(&case["key_id"]);
        let list = verify(envelope(name), &trust).unwrap();
        let result = match usage {
            "new" => list.for_new(&purpose, id),
            "installed-peer" => list.for_installed_peer(id),
            "history" => list.for_history(&purpose, id, &evidence(&case["evidence"])),
            _ => panic!("unknown fixture use {usage}"),
        };
        let verdict = result.map_or_else(|refusal| refusal.kind.to_string(), |_| "allow".into());
        compare(
            format!("uses/{index}/{name}/{usage}/{id}"),
            text(&case["expected"]),
            &verdict,
        );
    }

    for (index, case) in group("storage").iter().enumerate() {
        let record = case["stored"].as_str().map(|name| {
            (
                envelope(name).to_vec(),
                verify(envelope(name), &trust)
                    .ok()
                    .map(|list| *list.document_digest()),
            )
        });
        let store = VectorStore {
            record: RefCell::new(record),
            known: case["known"].as_bool().unwrap(),
        };
        let opened = KeyListState::open(trust.clone(), store, &[envelope(text(&case["bundle"]))]);
        let expected = text(&case["expected"]);
        match opened {
            Ok(state) => {
                let bytes = state.current().unwrap().unwrap().envelope_bytes();
                let got = envelopes
                    .iter()
                    .find(|(_, value)| text(value).as_bytes() == bytes)
                    .unwrap()
                    .0;
                compare(format!("storage/{index}"), expected, got);
            }
            Err(error) => compare(format!("storage/{index}"), expected, &error.to_string()),
        }
    }

    for (index, case) in group("roots").iter().enumerate() {
        let result = verify(envelope(text(&case["list"])), &root(&case["trust"]));
        let verdict = match result {
            Ok(_) => "valid",
            Err(TrustError::WrongRoot) => "wrong_root",
            Err(_) => "reject",
        };
        compare(
            format!("roots/{index} ({result:?})"),
            text(&case["expected"]),
            verdict,
        );
    }

    let bundle = &vectors["bundle"];
    let statement: BTreeMap<String, Value> =
        serde_json::from_value(bundle["statement"].clone()).unwrap();
    let mut input = text(&statement["schema"]).as_bytes().to_vec();
    input.push(0);
    input.extend(serde_json::to_vec(&statement).unwrap());
    let signature = bytes(&bundle["signature"]);
    let mut digest = Sha256::new();
    digest.update(&input);
    digest.update(signature);
    let sha256: [u8; 32] = digest.finalize().into();
    compare(
        "bundle/digest".into(),
        text(&bundle["evidence"]["sha256"]),
        &hex::encode(sha256),
    );
    let list = verify(envelope(text(&bundle["list"])), &trust).unwrap();
    let result = list.for_history(
        &Purpose::PublisherCert,
        text(&bundle["issuer"]),
        &HistoryEvidence::CatalogRecord {
            kind: CatalogKind::PublisherCert,
            sha256,
        },
    );
    let got = match result {
        Ok(key)
            if key
                .verify_strict(&input, &Signature::from_bytes(&signature))
                .is_ok() =>
        {
            "allow".into()
        }
        Ok(_) => "invalid publisher signature".into(),
        Err(refusal) => refusal.kind.to_string(),
    };
    compare("bundle/signature_and_history".into(), "allow", &got);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    println!("{} envelopes, {} transitions, {} lookups, {} uses, {} storage, {} roots, starter certificate",
        checked.len(), group("transitions").len(), group("lookups").len(), group("uses").len(), group("storage").len(), group("roots").len());
}
