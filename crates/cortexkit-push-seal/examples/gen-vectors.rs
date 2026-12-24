//! Mints the lab-keyed conformance corpus at `test-vectors/push-sealed-payload.json`.
//!
//! PRODUCER-MINTED ON PURPOSE: a consumer's self-written fixture tests its
//! decoder against its own reading of the layout, and both come from one head.
//! This binary is the producer's head; the Swift opener executes THESE bytes.
//!
//! The keypairs are fixed lab scalars, so every identity in the file is
//! re-derivable — but the envelopes are NOT deterministic across runs (HPKE
//! mints a fresh ephemeral per seal). The committed file is therefore the
//! artifact of ONE run; re-running REPLACES the corpus rather than reproducing
//! it, and the vector-set version below must move when the case set changes so
//! consumers comparing case-name sets fail loudly rather than passing quietly.
//!
//! Re-mint against the Mac's real re-enrolled key: pass the sender keypair as
//! `--sender-sk-hex <64> --sender-pk-hex <64>` (the golden re-mint the push
//! room sequenced after ALF's sitting); lab default otherwise.
//!
//! With `v3` as its only argument it prints the vectors for version 3 envelopes
//! (`test-vectors/push-sealed-payload-v3.json`) instead. Those use lab keys only.
//! After writing either file, refresh `test-vectors/SHA256SUMS`.

use cortexkit_push_seal::{
    open, open_auth, open_auth_psk, seal, seal_auth, seal_auth_psk, sender_key_id, OpenError,
    PresharedSecret, AUTH_INFO, AUTH_PSK_INFO, FINGERPRINT_LEN, KEY_ID_LEN, MAX_PLAINTEXT_BYTES,
    SECRET_LEN, VERSION, VERSION_AUTH, VERSION_AUTH_PSK,
};
use hpke::{Deserializable, OpModeS, PskBundle, Serializable};

type Kem = hpke::kem::X25519HkdfSha256;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

/// A fixed lab scalar: value-repeated bytes are valid X25519 scalars after the
/// KEM's own clamping, and a recognizable pattern marks these as LAB material
/// in any capture they leak into.
fn lab_keypair(fill: u8) -> (Vec<u8>, Vec<u8>) {
    let sk_bytes = [fill; 32];
    let sk = <Kem as hpke::Kem>::PrivateKey::from_bytes(&sk_bytes).expect("lab scalar");
    let pk = <Kem as hpke::Kem>::sk_to_pk(&sk);
    (sk.to_bytes().to_vec(), pk.to_bytes().to_vec())
}

/// Seals with every HPKE input chosen freely, so the vectors can contain
/// envelopes the crate itself refuses to produce. `header` goes into the
/// envelope; `aad` is what the tag covers.
fn seal_raw(
    mode: &OpModeS<'_, Kem>,
    recipient: &[u8],
    info: &[u8],
    header: &[u8],
    aad: &[u8],
    text: &[u8],
) -> Vec<u8> {
    let recipient = <Kem as hpke::Kem>::PublicKey::from_bytes(recipient).expect("recipient");
    let (enc, ciphertext) =
        hpke::single_shot_seal::<hpke::aead::ChaCha20Poly1305, hpke::kdf::HkdfSha256, Kem>(
            mode, &recipient, info, text, aad,
        )
        .expect("seal_raw");
    [header, &enc.to_bytes(), &ciphertext].concat()
}

/// Builds the version 3 vectors. Every case is checked against the crate before
/// it is recorded.
fn v3_vectors() -> serde_json::Value {
    let (sender_sk, sender_pk) = lab_keypair(0x11);
    let (phone_sk, phone_pk) = lab_keypair(0x22);
    let (other_sk, other_pk) = lab_keypair(0x33);

    let fingerprint = [0x55; FINGERPRINT_LEN];
    let (root, other_root) = ([0x44; SECRET_LEN], [0x66; SECRET_LEN]);
    let secret = PresharedSecret::derive(&root, &fingerprint);
    let other_secret = PresharedSecret::derive(&other_root, &fingerprint);
    let secret_json = |root: &[u8], secret: &PresharedSecret| {
        serde_json::json!({
            "root_hex": hex(root),
            "fingerprint_hex": hex(&fingerprint),
            "psk_hex": hex(secret.as_bytes()),
            "psk_id_hex": hex(&secret.id()),
        })
    };

    let key_id = sender_key_id(&sender_pk);
    let header = [&[VERSION_AUTH_PSK][..], &key_id].concat();
    let enc_end = header.len() + 32;

    let at_limit = "0123456789abcdef".repeat(MAX_PLAINTEXT_BYTES / 16);
    let mut opens = Vec::new();
    for (name, text) in [
        ("short", "Your build finished."),
        ("empty", ""),
        (
            "non-ascii",
            "Größe geändert — onay bekleniyor, 承認が必要です 🔔",
        ),
        ("at-limit", at_limit.as_str()),
    ] {
        let envelope = seal_auth_psk(&sender_sk, &sender_pk, &phone_pk, &secret, text.as_bytes())
            .expect("seal_auth_psk");
        assert_eq!(
            open_auth_psk(&phone_sk, &sender_pk, &secret, &envelope).as_deref(),
            Ok(text.as_bytes()),
            "{name}"
        );
        opens.push(serde_json::json!({
            "name": name,
            "expected_sender_pubkey_hex": hex(&sender_pk),
            "psk_hex": hex(secret.as_bytes()),
            "psk_id_hex": hex(&secret.id()),
            "info_hex": hex(AUTH_PSK_INFO),
            "aad_hex": hex(&header),
            "enc_hex": hex(&envelope[header.len()..enc_end]),
            "ciphertext_hex": hex(&envelope[enc_end..]),
            "envelope_hex": hex(&envelope),
            "text_utf8": text,
        }));
    }

    let text = b"This must not open.";
    let keypair = || {
        (
            <Kem as hpke::Kem>::PrivateKey::from_bytes(&sender_sk).expect("sender"),
            <Kem as hpke::Kem>::PublicKey::from_bytes(&sender_pk).expect("sender"),
        )
    };
    let auth_psk = |psk_id| {
        OpModeS::AuthPsk(
            keypair(),
            PskBundle::new(secret.as_bytes(), psk_id).expect("psk"),
        )
    };
    let v3 = seal_auth_psk(&sender_sk, &sender_pk, &phone_pk, &secret, text).expect("v3");
    let v2 = seal_auth(&sender_sk, &sender_pk, &phone_pk, text).expect("v2");

    let mut must_not_open = Vec::new();
    // `held` is the secret the opener uses; `None` hands the envelope to the
    // version 2 open call, which takes no secret.
    let mut refuse = |name: &str,
                      envelope: &[u8],
                      expected_sender: &[u8],
                      held: Option<&PresharedSecret>,
                      expected: OpenError,
                      note: &str| {
        let outcome = match held {
            Some(held) => open_auth_psk(&phone_sk, expected_sender, held, envelope),
            None => open_auth(&phone_sk, expected_sender, envelope),
        };
        assert_eq!(outcome.as_ref(), Err(&expected), "{name}");
        let (error, observed) = match &expected {
            OpenError::Aead => ("Aead", serde_json::Value::Null),
            OpenError::KeyIdMismatch { observed } => ("KeyIdMismatch", hex(observed).into()),
            OpenError::ModeMismatch { observed } => ("ModeMismatch", (*observed).into()),
            OpenError::Malformed { observed } => ("Malformed", (*observed).into()),
            other => panic!("{name}: no vector vocabulary for {other:?}"),
        };
        must_not_open.push(serde_json::json!({
            "name": name,
            "open_as": if held.is_some() { "auth-psk" } else { "auth" },
            "expected_sender_pubkey_hex": hex(expected_sender),
            "psk_hex": held.map(|held| hex(held.as_bytes())),
            "psk_id_hex": held.map(|held| hex(&held.id())),
            "envelope_hex": hex(envelope),
            "error": error,
            "observed": observed,
            "wire_code": expected.wire_code(),
            "note": note,
        }));
    };

    refuse(
        "another-secret",
        &v3,
        &sender_pk,
        Some(&other_secret),
        OpenError::Aead,
        "a correct envelope, opened with the secret of another root",
    );
    let wrong_id = other_secret.id();
    refuse(
        "sealed-with-wrong-psk-id",
        &seal_raw(
            &auth_psk(&wrong_id),
            &phone_pk,
            AUTH_PSK_INFO,
            &header,
            &header,
            text,
        ),
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "sealed with the right psk but the other secret's psk_id; opened with the right pair",
    );
    let from_other =
        seal_auth_psk(&other_sk, &other_pk, &phone_pk, &secret, text).expect("other sender");
    refuse(
        "another-sender-key",
        &from_other,
        &sender_pk,
        Some(&secret),
        OpenError::KeyIdMismatch {
            observed: sender_key_id(&other_pk),
        },
        "sealed by other_sender; its key_id is refused before anything is opened",
    );
    let mut forged_id = from_other.clone();
    forged_id[..header.len()].copy_from_slice(&header);
    refuse(
        "another-sender-key-with-forged-key-id",
        &forged_id,
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "sealed by other_sender, then given computer_sender's key_id",
    );
    let mut changed_aad = header.clone();
    *changed_aad.last_mut().expect("header") ^= 0x01;
    let psk_id = secret.id();
    refuse(
        "sealed-with-changed-aad",
        &seal_raw(&auth_psk(&psk_id), &phone_pk, AUTH_PSK_INFO, &header, &changed_aad, text),
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "the envelope starts with the right version and key_id, but was sealed over an aad whose last bit differs",
    );
    refuse(
        "sealed-with-v2-info",
        &seal_raw(
            &auth_psk(&psk_id),
            &phone_pk,
            AUTH_INFO,
            &header,
            &header,
            text,
        ),
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "AuthPSK mode with version 2's info",
    );
    refuse(
        "sealed-in-auth-mode-without-secret",
        &seal_raw(
            &OpModeS::Auth(keypair()),
            &phone_pk,
            AUTH_PSK_INFO,
            &header,
            &header,
            text,
        ),
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "version 3's info and aad, but HPKE Auth mode and no psk",
    );

    let mut v3_as_2 = v3.clone();
    v3_as_2[0] = VERSION_AUTH;
    refuse(
        "v3-envelope-with-version-byte-2-opened-as-v3",
        &v3_as_2,
        &sender_pk,
        Some(&secret),
        OpenError::ModeMismatch {
            observed: VERSION_AUTH,
        },
        "the version 3 open call makes no attempt to open it",
    );
    refuse(
        "v3-envelope-with-version-byte-2-opened-as-v2",
        &v3_as_2,
        &sender_pk,
        None,
        OpenError::Aead,
        "the version 2 open call accepts the version byte and fails on the tag",
    );
    let mut v2_as_3 = v2.clone();
    v2_as_3[0] = VERSION_AUTH_PSK;
    refuse(
        "v2-envelope-with-version-byte-3-opened-as-v3",
        &v2_as_3,
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "the version 3 open call accepts the version byte and fails on the tag",
    );
    refuse(
        "v2-envelope-with-version-byte-3-opened-as-v2",
        &v2_as_3,
        &sender_pk,
        None,
        OpenError::ModeMismatch {
            observed: VERSION_AUTH_PSK,
        },
        "the version 2 open call says that this is a version 3 envelope",
    );
    refuse(
        "cut-inside-enc",
        &v3[..enc_end - 1],
        &sender_pk,
        Some(&secret),
        OpenError::Malformed {
            observed: enc_end - 1,
        },
        "one byte shorter than version, key_id and enc; observed is the length",
    );
    refuse(
        "cut-inside-ciphertext",
        &v3[..v3.len() - 1],
        &sender_pk,
        Some(&secret),
        OpenError::Aead,
        "the last byte of the tag is missing",
    );

    serde_json::json!({
        "corpus_meta": {
            "vector_set_version": 1,
            "producer": "cortexkit-push-seal examples/gen-vectors.rs",
            "key_provenance": "lab: every private key, root and fingerprint is one repeated byte and must never be used outside tests",
            "envelope_version": VERSION_AUTH_PSK,
            "hpke_mode": 3,
            "suite": { "kem_id": 0x0020, "kdf_id": 0x0001, "aead_id": 0x0003 },
            "layout": "0x03 || key_id (8) || enc (32) || ciphertext (text length + 16)",
            "aad": "0x03 || key_id",
            "info_utf8": String::from_utf8_lossy(AUTH_PSK_INFO),
            "key_id_derivation": "first 8 bytes of SHA-256(sender public key)",
            "psk_derivation": "HKDF-SHA256(salt = empty, ikm = root, info = \"ck-push-psk-v1\" || fingerprint, 32 bytes)",
            "psk_id_derivation": "first 8 bytes of SHA-256(\"ck-push-psk-id-v1\" || psk)",
        },
        "keys": {
            "computer_sender": { "sk_hex": hex(&sender_sk), "pk_hex": hex(&sender_pk), "key_id_hex": hex(&key_id) },
            "phone_recipient": { "sk_hex": hex(&phone_sk), "pk_hex": hex(&phone_pk) },
            "other_sender": { "sk_hex": hex(&other_sk), "pk_hex": hex(&other_pk), "key_id_hex": hex(&sender_key_id(&other_pk)) },
        },
        "secrets": {
            "phone": secret_json(&root, &secret),
            "other": secret_json(&other_root, &other_secret),
        },
        "opens": opens,
        "must_not_open": must_not_open,
    })
}

fn main() {
    // --sender-sk-hex/--sender-pk-hex switch the corpus onto a REAL sender key
    // (the golden re-mint); everything else stays lab-keyed.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "v3") {
        assert_eq!(args.len(), 2, "v3 takes no further arguments");
        let vectors = v3_vectors();
        println!("{}", serde_json::to_string_pretty(&vectors).expect("json"));
        return;
    }
    let flag = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let (mac_sk, mac_pk, provenance) = match (flag("--sender-sk-hex"), flag("--sender-pk-hex")) {
        (Some(sk), Some(pk)) => (unhex(&sk), unhex(&pk), "production-sender"),
        (None, None) => {
            let (sk, pk) = lab_keypair(0x11);
            (sk, pk, "lab")
        }
        _ => panic!("--sender-sk-hex and --sender-pk-hex travel together"),
    };
    let (phone_sk, phone_pk) = lab_keypair(0x22);
    let (imposter_sk, imposter_pk) = lab_keypair(0x33);

    let plaintext: &[u8] = br#"{"kind":"ask","asker":"ALF","title":"A decision needs you"}"#;

    let mut cases: Vec<serde_json::Value> = Vec::new();
    let mut push = |name: &str,
                    envelope: Vec<u8>,
                    expect: &str,
                    open_as: &str,
                    expected_sender: Option<&[u8]>,
                    note: &str| {
        cases.push(serde_json::json!({
            "name": name,
            "envelope_hex": hex(&envelope),
            "open_as": open_as,
            "expected_sender_pubkey_hex": expected_sender.map(hex),
            "expect": expect,
            "note": note,
        }));
    };

    // ep-valid-auth: the rich-banner arm.
    let auth = seal_auth(&mac_sk, &mac_pk, &phone_pk, plaintext).expect("seal_auth");
    assert_eq!(
        open_auth(&phone_sk, &mac_pk, &auth).expect("self-check"),
        plaintext
    );
    push(
        "ep-valid-auth-mode",
        auth.clone(),
        "opens",
        "auth",
        Some(&mac_pk),
        "verifies against the pinned sender key and yields the plaintext; rich rendering is licensed by THIS outcome only",
    );

    // ep-valid-base: the downgrade arm — must open as v1, and its rendering
    // contract is GENERIC, never rich.
    let base = seal(&phone_pk, plaintext).expect("seal");
    assert_eq!(open(&phone_sk, &base).expect("self-check"), plaintext);
    push(
        "ep-valid-base-mode-downgrade",
        base.clone(),
        "opens",
        "base",
        None,
        "opens as v1; rendering contract: GENERIC banner (unauthenticated input), never rich, never a refused notification",
    );

    // ep-reject-cross-role: CKCRED's REQUIRED arm. A base seal TO the phone,
    // re-framed as v2 claiming the MAC (and separately the PHONE) authored it.
    for (label, claimed_pk) in [("mac", &mac_pk), ("phone-self", &phone_pk)] {
        let mut forged = Vec::with_capacity(base.len() + KEY_ID_LEN);
        forged.push(VERSION_AUTH);
        forged.extend_from_slice(&sender_key_id(claimed_pk));
        forged.extend_from_slice(&base[1..]);
        assert_eq!(
            open_auth(&phone_sk, claimed_pk, &forged),
            Err(OpenError::Aead),
            "cross-role self-check"
        );
        push(
            &format!("ep-reject-cross-role-{label}"),
            forged,
            "malformed",
            "auth",
            Some(claimed_pk),
            "a blob sealed TO a key must not verify as authored BY it (RFC 9180 mode separation, OUR binding pinned)",
        );
    }

    // ep-reject-wrong-sender: imposter authorship against the pinned key —
    // key-id forged to the Mac's so it reaches the tag, which refuses.
    let imposter = seal_auth(&imposter_sk, &imposter_pk, &phone_pk, plaintext).expect("seal_auth");
    let mut id_forged = imposter.clone();
    id_forged[1..1 + KEY_ID_LEN].copy_from_slice(&sender_key_id(&mac_pk));
    assert_eq!(
        open_auth(&phone_sk, &mac_pk, &id_forged),
        Err(OpenError::Aead),
        "wrong-sender self-check"
    );
    push(
        "ep-reject-wrong-sender-static",
        id_forged,
        "malformed",
        "auth",
        Some(&mac_pk),
        "an imposter forging the key-id still fails the tag: the id is routing, the tag is the boundary",
    );

    // ep-reject-key-id-mismatch: honest seal, opener pins a different key —
    // the rotation-window routing signal, distinct from forgery.
    assert_eq!(
        open_auth(&phone_sk, &imposter_pk, &auth),
        Err(OpenError::KeyIdMismatch {
            observed: sender_key_id(&mac_pk)
        }),
        "key-id self-check"
    );
    push(
        "ep-reject-key-id-mismatch",
        auth.clone(),
        "key_id_mismatch",
        "auth",
        Some(&imposter_pk),
        "routing refusal: try the OTHER pinned key; never retried against forgery (Aead on a MATCHING id)",
    );

    // ep-reject-mode-confusion, both directions.
    assert_eq!(
        open_auth(&phone_sk, &mac_pk, &base),
        Err(OpenError::ModeMismatch { observed: VERSION }),
        "mode self-check v1->auth"
    );
    push(
        "ep-reject-mode-confusion-v1-as-auth",
        base.clone(),
        "mode_mismatch",
        "auth",
        Some(&mac_pk),
        "the downgrade signal: distinct from corruption so the render layer maps it to the GENERIC banner",
    );
    assert_eq!(
        open(&phone_sk, &auth),
        Err(OpenError::ModeMismatch {
            observed: VERSION_AUTH
        }),
        "mode self-check auth->v1"
    );
    push(
        "ep-reject-mode-confusion-auth-as-v1",
        auth.clone(),
        "mode_mismatch",
        "base",
        None,
        "an authenticated envelope must not be silently opened unauthenticated: the downgrade decision belongs to the render layer",
    );

    // ep-reject-tampered-ciphertext: last byte flipped on a valid auth seal.
    let mut tampered = auth.clone();
    *tampered.last_mut().expect("nonempty") ^= 0x01;
    assert_eq!(
        open_auth(&phone_sk, &mac_pk, &tampered),
        Err(OpenError::Aead),
        "tamper self-check"
    );
    push(
        "ep-reject-tampered-ciphertext",
        tampered,
        "malformed",
        "auth",
        Some(&mac_pk),
        "altered bytes fail the tag",
    );

    let corpus = serde_json::json!({
        "corpus_meta": {
            "vector_set_version": 2,
            "spec": "subconscious/docs/specs/push-sealed-payload.md",
            "producer": "cortexkit-push-seal examples/gen-vectors.rs",
            "sender_key_provenance": provenance,
            "suite": { "kem_id": 0x0020, "kdf_id": 0x0001, "aead_id": 0x0003 },
            "auth_info_utf8": String::from_utf8_lossy(AUTH_INFO),
            "versions": { "base": VERSION, "auth": VERSION_AUTH },
            "key_id_len": KEY_ID_LEN,
            "key_id_derivation": "first 8 bytes of SHA-256 over the sender public key bytes",
        },
        "keys": {
            "mac_sender": { "sk_hex": if provenance == "lab" { hex(&mac_sk) } else { "withheld-production-key".to_string() }, "pk_hex": hex(&mac_pk), "key_id_hex": hex(&sender_key_id(&mac_pk)) },
            "phone_recipient": { "sk_hex": hex(&phone_sk), "pk_hex": hex(&phone_pk) },
            "imposter": { "sk_hex": hex(&imposter_sk), "pk_hex": hex(&imposter_pk), "key_id_hex": hex(&sender_key_id(&imposter_pk)) },
        },
        "plaintext_utf8": String::from_utf8_lossy(plaintext),
        "cases": cases,
    });

    println!("{}", serde_json::to_string_pretty(&corpus).expect("json"));
}
