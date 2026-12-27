use std::ops::RangeInclusive;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_approval_statement::settings::{
    verify_approval, Asked, Refusal, Signer, Statement, CLOCK_SKEW_MS,
};
use cortexkit_approval_statement::{ApprovalKey, KeyKind};
use p256::ecdsa::{signature::Signer as _, Signature, SigningKey};
use serde_json::Value;

const COMPUTER: &str = "0101010101010101010101010101010101010101010101010101010101010101";
const PLAN: &str = "sha256:abababababababababababababababababababababababababababababababab";
const TIME: RangeInclusive<u64> = 1_000_000..=1_300_000;

fn signing_key(byte: u8) -> SigningKey {
    SigningKey::from_slice(&[byte; 32]).unwrap()
}

fn public(key: &SigningKey) -> ApprovalKey {
    ApprovalKey::parse(key.verifying_key().to_encoded_point(false).as_bytes()).unwrap()
}

fn statement() -> Statement {
    Statement {
        computer: COMPUTER.into(),
        signer: Signer::Paired {
            device_fingerprint: "75877bb41d393b5fb8455ce60ecd8dda".into(),
            pairing_id: "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0:1".into(),
        },
        elicitation_id: "el_1".into(),
        round: 2,
        plan_digest: PLAN.into(),
        base_revision: "7".into(),
        approved: true,
        issued_at_ms: 1_100_000,
    }
}

fn asked() -> Asked<'static> {
    Asked {
        computer: COMPUTER,
        plan_digest: PLAN,
        base_revision: "7",
        card: Some(("el_1", 2)),
        issued_ms: TIME,
    }
}

/// Sign with key 1 and check with key 1.
fn check(bytes: &[u8], asked: &Asked<'_>) -> Result<Statement, Refusal> {
    let signature: Signature = signing_key(1).sign(bytes);
    verify_approval(bytes, signature.to_der().as_bytes(), asked, |_| {
        Ok(Some(public(&signing_key(1))))
    })
}

#[test]
fn an_approval_counts_with_and_without_the_card() {
    let bytes = statement().to_bytes();
    assert_eq!(check(&bytes, &asked()), Ok(statement()));
    let without_card = Asked {
        card: None,
        ..asked()
    };
    assert_eq!(check(&bytes, &without_card), Ok(statement()));
}

#[test]
fn what_was_not_asked_is_refused() {
    let with = |change: fn(&mut Statement)| {
        let mut statement = statement();
        change(&mut statement);
        check(&statement.to_bytes(), &asked()).unwrap_err()
    };
    assert_eq!(with(|s| s.computer = "02".repeat(32)), Refusal::Computer);
    assert_eq!(with(|s| s.plan_digest = "sha256:cd".into()), Refusal::Plan);
    assert_eq!(with(|s| s.base_revision = "8".into()), Refusal::Plan);
    assert_eq!(with(|s| s.elicitation_id = "el_2".into()), Refusal::Plan);
    assert_eq!(with(|s| s.round = 1), Refusal::Round);
    assert_eq!(with(|s| s.approved = false), Refusal::Declined);
}

#[test]
fn the_time_allows_for_a_wrong_clock_only_as_far_as_it_says() {
    let at = |issued_at_ms| {
        let statement = Statement {
            issued_at_ms,
            ..statement()
        };
        check(&statement.to_bytes(), &asked()).map(|_| ())
    };
    let (first, last) = (TIME.start() - CLOCK_SKEW_MS, TIME.end() + CLOCK_SKEW_MS);
    assert_eq!((at(first), at(last)), (Ok(()), Ok(())));
    assert_eq!(at(first - 1), Err(Refusal::Time));
    assert_eq!(at(last + 1), Err(Refusal::Time));
}

#[test]
fn only_the_key_that_the_caller_has_counts() {
    let bytes = statement().to_bytes();
    let signature: Signature = signing_key(1).sign(&bytes);
    let signature = signature.to_der();
    let with = |key: Result<_, Refusal>| {
        verify_approval(&bytes, signature.as_bytes(), &asked(), |_| key).unwrap_err()
    };
    assert_eq!(with(Ok(None)), Refusal::Key);
    assert_eq!(with(Ok(Some(public(&signing_key(2))))), Refusal::Signature);

    // A local statement names its key.
    let local = |key: u8| Statement {
        signer: Signer::Local {
            key_fingerprint: public(&signing_key(key)).fingerprint(),
        },
        ..statement()
    };
    assert!(check(&local(1).to_bytes(), &asked()).is_ok());
    assert_eq!(check(&local(2).to_bytes(), &asked()), Err(Refusal::Key));
}

#[test]
fn an_error_of_the_callers_list_passes_through() {
    #[derive(Debug, PartialEq)]
    enum Mine {
        Refused(Refusal),
        ListUnreadable,
    }
    impl From<Refusal> for Mine {
        fn from(refusal: Refusal) -> Self {
            Self::Refused(refusal)
        }
    }
    let bytes = statement().to_bytes();
    let unreadable = |_: &Signer| Err(Mine::ListUnreadable);
    assert_eq!(
        verify_approval(&bytes, &[], &asked(), unreadable),
        Err(Mine::ListUnreadable)
    );
    assert_eq!(
        verify_approval(b"{}", &[], &asked(), unreadable),
        Err(Mine::Refused(Refusal::Form))
    );
}

/// The same content in any other form is no statement, whoever signed it.
#[test]
fn only_the_exact_form_is_a_statement() {
    let text = String::from_utf8(statement().to_bytes()).unwrap();
    assert!(Statement::parse(text.as_bytes()).is_some());
    for (from, to) in [
        ("{", "{ "),
        ("\"round\":\"2\"", "\"round\":2"),
        ("\"round\":\"2\"", "\"round\":\"02\""),
        ("\"round\":\"2\"", "\"round\":\"2\",\"round\":\"2\""),
        ("\"round\":\"2\",", ""),
        ("}", ",\"x\":\"\"}"),
        ("el_1", "\\u0065l_1"),
        ("approved", "yes"),
        ("consent/v3", "consent/v2"),
        ("consent/v3", "consent-local/v1"),
    ] {
        let changed = text.replacen(from, to, 1);
        assert_ne!(changed, text);
        assert_eq!(
            check(changed.as_bytes(), &asked()),
            Err(Refusal::Form),
            "{changed}"
        );
    }
}

/// Recorded from Connected Devices: approvals and declines of Alfonso on the same
/// computer, with both kinds of keys.
#[test]
fn the_recorded_answers_get_the_same_verdict() {
    let recorded: Value =
        serde_json::from_str(include_str!("../test-vectors/settings.json")).unwrap();
    let bytes = |value: &Value| URL_SAFE_NO_PAD.decode(value.as_str().unwrap()).unwrap();
    let mut seen = Vec::new();
    for case in recorded["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let (card, answer) = (&case["card"], &case["answer"]);
        let Some(key) = case.get("local_registered_key") else {
            continue;
        };
        let key = ApprovalKey::parse(&bytes(&key["public_key_b64url"])).unwrap();
        let result = verify_approval(
            &bytes(&answer["statement"]),
            &bytes(&answer["signature_b64url"]),
            &Asked {
                computer: recorded["computer"].as_str().unwrap(),
                plan_digest: card["plan_digest"].as_str().unwrap(),
                base_revision: card["base_revision"].as_str().unwrap(),
                card: Some((
                    card["elicitation_id"].as_str().unwrap(),
                    card["round"].as_u64().unwrap(),
                )),
                issued_ms: card["filed_at_ms"].as_u64().unwrap()
                    ..=card["expires_at_ms"].as_u64().unwrap(),
            },
            |signer| Ok(matches!(signer, Signer::Local { .. }).then(|| key.clone())),
        );
        let expected = match name {
            "local_p256_sec1_approve" | "local_rsa2048_spki_approve" => None,
            "local_p256_sec1_decline" | "local_rsa2048_spki_decline" => Some(Refusal::Declined),
            "local_key_replaced" | "paired_statement_on_local_route" => Some(Refusal::Key),
            _ => continue,
        };
        assert_eq!(result.err(), expected, "{name}");
        seen.push(key.kind());
    }
    assert!(seen.contains(&KeyKind::P256) && seen.contains(&KeyKind::Rsa2048));
    assert!(seen.len() >= 5, "{}", seen.len());
}

#[test]
fn only_the_two_forms_of_a_key_are_taken() {
    let recorded: Value =
        serde_json::from_str(include_str!("../test-vectors/settings.json")).unwrap();
    let rsa = recorded["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["local_registered_key"]["form"] == "rsa2048_spki")
        .unwrap();
    let rsa = URL_SAFE_NO_PAD
        .decode(
            rsa["local_registered_key"]["public_key_b64url"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(ApprovalKey::parse(&rsa).unwrap().kind(), KeyKind::Rsa2048);
    // The algorithm, its NULL, the unused bits, the sign byte and first bit of the
    // modulus, and the exponent.
    for (position, byte) in [
        (18, 0x0a),
        (19, 0x04),
        (23, 1),
        (32, 1),
        (33, 0x7f),
        (293, 3),
    ] {
        let mut changed = rsa.clone();
        assert_ne!(changed[position], byte);
        changed[position] = byte;
        assert!(ApprovalKey::parse(&changed).is_none(), "byte {position}");
    }
    assert!(ApprovalKey::parse(&rsa[..293]).is_none());

    let point = signing_key(1).verifying_key().to_encoded_point(false);
    let mut not_on_the_curve = point.as_bytes().to_vec();
    not_on_the_curve[64] ^= 1;
    assert!(ApprovalKey::parse(&not_on_the_curve).is_none());
    let compressed = signing_key(1).verifying_key().to_encoded_point(true);
    assert!(ApprovalKey::parse(compressed.as_bytes()).is_none());
}
