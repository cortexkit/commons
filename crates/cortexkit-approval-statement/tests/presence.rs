use base64::{engine::general_purpose::STANDARD, Engine as _};
use cortexkit_approval_statement::presence::{verify, Answer, Asked, Question, Refusal, Scope};
use cortexkit_approval_statement::ApprovalKey;
use p256::ecdsa::{signature::Signer as _, Signature, SigningKey};
use serde_json::Value;

const DIGEST: &str = "d40b2dd196771d2e67f69e14fa98ea77454c9ada5a32ee001fc7b157dc84398b";

fn asked(question: Question<'_>) -> Asked<'_> {
    Asked {
        question,
        computer: "0101010101010101010101010101010101010101010101010101010101010101",
        device_fingerprint: "75877bb41d393b5fb8455ce60ecd8dda",
        pairing_id: "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0:1",
        request_id: "00000000000000000000000000000010",
        expires_at_ms: 1_700_000_000_000,
    }
}

fn questions() -> [Question<'static>; 4] {
    [
        Question::Device {
            summary_sha256: "sha256:00",
        },
        Question::AnyDevice {
            summary_sha256: "sha256:00",
        },
        Question::Review {
            scope: Scope::Any,
            review_digest: DIGEST,
        },
        Question::Review {
            scope: Scope::Device,
            review_digest: DIGEST,
        },
    ]
}

fn check(statement: &[u8], asked: &Asked<'_>) -> Result<Answer, Refusal> {
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signature: Signature = key.sign(statement);
    let key = ApprovalKey::parse(key.verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    verify(statement, signature.to_der().as_bytes(), &key, asked)
}

#[test]
fn an_answer_counts_for_its_own_question_only() {
    for (at, signed_for) in questions().into_iter().enumerate() {
        for answer in [Answer::Approve, Answer::Decline] {
            let statement = asked(signed_for).statement(answer);
            for (other, question) in questions().into_iter().enumerate() {
                let result = check(&statement, &asked(question));
                if other == at {
                    assert_eq!(result, Ok(answer));
                } else {
                    assert!(
                        matches!(result, Err(Refusal::Value | Refusal::Members)),
                        "{signed_for:?} for {question:?}: {result:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn every_member_is_compared() {
    let question = questions()[0];
    let asked = asked(question);
    let statement = asked.statement(Answer::Approve);
    for changed in [
        Asked {
            computer: "02",
            ..asked
        },
        Asked {
            device_fingerprint: "02",
            ..asked
        },
        Asked {
            pairing_id: "0:2",
            ..asked
        },
        Asked {
            request_id: "02",
            ..asked
        },
        Asked {
            expires_at_ms: 2,
            ..asked
        },
        Asked {
            question: Question::Device {
                summary_sha256: "sha256:01",
            },
            ..asked
        },
    ] {
        assert_eq!(check(&statement, &changed), Err(Refusal::Value));
    }
    let spaced = [b" ", &statement[..]].concat();
    assert_eq!(check(&spaced, &asked), Err(Refusal::Canonical));
    let more = [&statement[..statement.len() - 1], br#","x":""}"#].concat();
    assert_eq!(check(&more, &asked), Err(Refusal::Members));
}

/// A signed answer of the recording: its notice, the key's name, and the verdict.
fn recorded(file: &str, notice: &str, call: &str, key: &str, expected: Result<Answer, Refusal>) {
    let file: Value = serde_json::from_str(file).unwrap();
    let at = |pointer: &str| {
        file.pointer(pointer)
            .unwrap_or_else(|| panic!("no {pointer} in the recording"))
    };
    let (notice, call) = (at(notice), at(call));
    let member = |name: &str| notice[name].as_str().unwrap_or_default();
    let question = if notice.get("review_digest").is_some() {
        Question::Review {
            scope: if member("scope") == "any" {
                Scope::Any
            } else {
                Scope::Device
            },
            review_digest: member("review_digest"),
        }
    } else if notice["any_device"] == true {
        Question::AnyDevice {
            summary_sha256: member("summary_sha256"),
        }
    } else {
        Question::Device {
            summary_sha256: member("summary_sha256"),
        }
    };
    let hex = file[key].as_str().unwrap();
    let key: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect();
    let result = verify(
        call["statement"].as_str().unwrap().as_bytes(),
        &STANDARD
            .decode(call["signature"].as_str().unwrap())
            .unwrap(),
        &ApprovalKey::parse(&key).unwrap(),
        &Asked {
            question,
            computer: member("computer"),
            device_fingerprint: member("device_fingerprint"),
            pairing_id: member("pairing_id"),
            request_id: member("request_id"),
            expires_at_ms: notice["expires_at_ms"].as_u64().unwrap(),
        },
    );
    assert_eq!(result, expected, "{call}");
}

#[test]
fn the_recorded_answers_get_the_same_verdict() {
    let device = include_str!("../test-vectors/presence.json");
    let any = include_str!("../test-vectors/presence-any.json");
    let review = include_str!("../test-vectors/presence-review.json");
    let (phone, desktop) = (
        "phone_public_key_sec1_hex",
        "desktop_rsa_public_key_spki_hex",
    );
    for (reason, refusal) in [
        ("canonical", Refusal::Canonical),
        ("members", Refusal::Members),
        ("signature", Refusal::Signature),
        ("value", Refusal::Value),
    ] {
        recorded(
            device,
            "/notice",
            &format!("/answer_refusals/{reason}/params"),
            "approval_public_key_sec1_hex",
            Err(refusal),
        );
    }
    recorded(
        device,
        "/notice",
        "/approve",
        "approval_public_key_sec1_hex",
        Ok(Answer::Approve),
    );
    recorded(
        device,
        "/signed_decline/notice",
        "/signed_decline/params",
        "approval_public_key_sec1_hex",
        Ok(Answer::Decline),
    );
    // The statement for one device doesn't answer the question to every device.
    recorded(
        any,
        "/purpose_mismatch/targeted/notice",
        "/purpose_mismatch/targeted/params",
        phone,
        Err(Refusal::Value),
    );
    recorded(
        any,
        "/bad_statement_then_decline/phone_notices/0",
        "/bad_statement_then_decline/bad_answer/request/params",
        phone,
        Err(Refusal::Signature),
    );
    recorded(
        any,
        "/rsa_approve/desktop_notices/0",
        "/rsa_approve/answer/request/params",
        desktop,
        Ok(Answer::Approve),
    );
    recorded(
        review,
        "/any_approve/notice",
        "/any_approve/answer/request/params",
        phone,
        Ok(Answer::Approve),
    );
    recorded(
        review,
        "/any_approve/notice",
        "/any_device_statement_on_review/request/params",
        phone,
        Err(Refusal::Members),
    );
}
