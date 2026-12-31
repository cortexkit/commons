//! The cases about live calls, each run with one protocol at a time so that a
//! rule broken on either one is caught there.

use super::*;

type Setup = fn(Fake) -> Fake;

const GEMINI: (&str, Setup) = ("gemini_live", Fake::with_gemini_live);
const OPENAI: (&str, Setup) = ("openai_live", Fake::with_openai_live);
const OPENAI_COMPANION: (&str, Setup) = (
    "openai_live with a companion",
    Fake::with_openai_live_companion,
);
const BOTH: &[(&str, Setup)] = &[GEMINI, OPENAI];

const CASES_ON_BOTH: &[&str] = &[
    "realtime_watch",
    "realtime_token_uses_requested_model",
    "realtime_token_requires_realtime_engine",
    "realtime_token_requires_decision",
    "realtime_token_refuses_unadmitted_principal",
    "realtime_token_refuses_unknown_purpose",
    "realtime_token_takes_languages",
    "realtime_token_within_max_ttl",
    "realtime_front_unavailable",
    "realtime_front_check_order",
    "calls_scoped_by_principal",
    "call_ended_unrecorded",
    "call_ended_refuses_other_protocol_members",
    "ended_call_never_reattaches",
    "live_call_token_repeat_other_call",
    "call_end_writes_one_record",
    "call_usage_per_billed_model",
    "call_id_bounds",
    "stream_realtime_admission_lifecycle",
    "stream_realtime_renewal_lapse",
    "privacy_remote_token_refused",
];
const CASES_ON_GEMINI: &[&str] = &[
    "realtime_token_bound_to_call",
    "call_started_replay_after_expiry",
    "call_started_refuses_swapped_vendor_call",
    "call_started_refuses_other_principal",
];
const CASES_ON_OPENAI: &[&str] = &["call_usage_duplicate_model"];

/// Require that a provider with `fault` fails `case` by name, for the reason
/// `message` states.
async fn rejects(case: &str, fault: &'static str, protocols: &[(&str, Setup)], message: &str) {
    for (protocol, setup) in protocols {
        let bad = run_case(&setup(Fake::new(Some(fault), true, true)), case).await;
        assert!(
            matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{case}:")) && reason.contains(message)),
            "{case} with {fault} on {protocol}: {bad:?}"
        );
    }
}

#[tokio::test]
async fn live_calls_conforming_provider_passes_on_each_protocol_alone() {
    for (cases, protocols) in [
        (CASES_ON_BOTH, BOTH),
        (CASES_ON_GEMINI, &[GEMINI]),
        (CASES_ON_OPENAI, &[OPENAI]),
    ] {
        for case in cases {
            for (protocol, setup) in protocols {
                assert_eq!(
                    run_case(&setup(Fake::new(None, true, true)), case).await,
                    Outcome::Passed,
                    "{case} on {protocol}"
                );
            }
        }
    }
}

#[tokio::test]
async fn live_calls_openai_usage_passes_with_and_without_companion() {
    for (provider, setup) in [OPENAI, OPENAI_COMPANION] {
        for case in ["call_usage_per_billed_model", "call_usage_duplicate_model"] {
            let outcome = run_case(&setup(Fake::new(None, true, true)), case).await;
            assert_eq!(outcome, Outcome::Passed, "{case} on {provider}");
        }
    }
}

#[tokio::test]
async fn live_calls_need_a_model_for_their_protocol() {
    for case in CASES_ON_BOTH
        .iter()
        .chain(CASES_ON_GEMINI)
        .chain(CASES_ON_OPENAI)
    {
        let outcome = run_case(&Fake::new(None, true, true), case).await;
        if case.starts_with("stream_") {
            // Their stream half needs no live call.
            assert_eq!(outcome, Outcome::Passed, "{case}");
        } else {
            assert!(
                matches!(outcome, Outcome::NotApplicable(_)),
                "{case}: {outcome:?}"
            );
        }
    }
    for (cases, setup, missing) in [
        (CASES_ON_GEMINI, OPENAI.1, "gemini_live_model is not set"),
        (CASES_ON_OPENAI, GEMINI.1, "openai_live_model is not set"),
    ] {
        for case in cases {
            assert_eq!(
                run_case(&setup(Fake::new(None, true, true)), case).await,
                Outcome::NotApplicable(missing.into()),
                "{case}"
            );
        }
    }
}

#[tokio::test]
async fn live_calls_repeat_other_call_needs_configurable_engines() {
    let subject = Fake::new(None, true, true)
        .with_fixed_catalog(None, None)
        .with_gemini_live();
    let outcome = run_case(&subject, "live_call_token_repeat_other_call").await;
    assert!(
        matches!(outcome, Outcome::NotApplicable(ref reason) if reason.contains("configure_engines")),
        "{outcome:?}"
    );
}

/// The provider may release the admission of a call that ends before it was
/// attached, or leave it to lapse, as the conforming fixture does.
#[tokio::test]
async fn live_calls_unattached_end_may_release_at_once() {
    let subject = Fake::new(Some("unattached_end_releases_at_once"), true, true).with_gemini_live();
    assert_eq!(
        run_case(&subject, "call_ended_unrecorded").await,
        Outcome::Passed
    );
}

/// A call that nobody renews may lapse beside the one that goes on. The provider
/// may finish it once then, or say nothing, as the conforming fixture does.
#[tokio::test]
async fn live_calls_a_lapsed_call_may_be_finished_once() {
    let subject = Fake::new(Some("unattached_lapse_releases_once"), true, true).with_gemini_live();
    for case in [
        "stream_realtime_admission_lifecycle",
        "gemini_live_unattached_lapse",
    ] {
        assert_eq!(run_case(&subject, case).await, Outcome::Passed, "{case}");
    }
}

macro_rules! rejects_faults {
    ($($test:ident: $case:literal { $($fault:literal on $protocols:expr => $message:literal),+ $(,)? })*) => {$(
        #[tokio::test]
        async fn $test() {
            $(rejects($case, $fault, $protocols, $message).await;)+
        }
    )*};
}

rejects_faults! {
    live_calls_requested_model: "realtime_token_uses_requested_model" {
        "realtime_token_uses_requested_model" on BOTH => "requested model/decision not used",
        "answer_without_protocol" on BOTH => "missing field `protocol`",
    }
    live_calls_realtime_engine: "realtime_token_requires_realtime_engine" {
        "realtime_token_requires_realtime_engine" on BOTH => "accepted instead of unsupported",
    }
    live_calls_decision: "realtime_token_requires_decision" {
        "realtime_token_requires_decision" on BOTH => "expected field decision_id",
    }
    live_calls_call_id_bounds: "call_id_bounds" {
        "call_id_bounds" on BOTH => "accepted instead of invalid_params",
    }
    live_calls_unadmitted_principal: "realtime_token_refuses_unadmitted_principal" {
        "realtime_token_refuses_unadmitted_principal" on BOTH => "accepted instead of unknown_agent",
    }
    live_calls_unknown_purpose: "realtime_token_refuses_unknown_purpose" {
        "realtime_token_refuses_unknown_purpose" on BOTH => "expected unsupported",
        "unknown_purpose_invalid_params" on BOTH => "expected unsupported",
        "unknown_purpose_admitted" on BOTH => "without effect reached routing",
    }
    live_calls_languages: "realtime_token_takes_languages" {
        "languages_unchecked" on BOTH => "accepted instead of invalid_params",
        "unknown_language_refused" on BOTH => "refused",
        "repeat_other_languages_is_reuse" on BOTH => "refused",
    }
    live_calls_bound_to_call: "realtime_token_bound_to_call" {
        "realtime_token_bound_to_call" on &[GEMINI] => "accepted instead of token_call_mismatch",
    }
    live_calls_swapped_vendor_call: "call_started_refuses_swapped_vendor_call" {
        "call_started_refuses_swapped_vendor_call" on &[GEMINI] => "accepted instead of vendor_call_mismatch",
    }
    live_calls_attach_by_other_principal: "call_started_refuses_other_principal" {
        "call_started_refuses_other_principal" on &[GEMINI] => "accepted instead of token_call_mismatch",
    }
    live_calls_expiry: "realtime_token_within_max_ttl" {
        "realtime_token_within_max_ttl" on BOTH => "token exceeds declared TTL",
        "realtime_token_admission_bound" on BOTH => "token exceeds admission validity",
    }
    live_calls_front_unavailable: "realtime_front_unavailable" {
        "realtime_front_unavailable" on BOTH => "accepted instead of front_unavailable",
    }
    live_calls_front_check_order: "realtime_front_check_order" {
        "realtime_front_check_order" on BOTH => "expected unknown_agent",
    }
    live_calls_replay_after_expiry: "call_started_replay_after_expiry" {
        "call_started_replay_after_expiry" on &[GEMINI] => "expired recorded attach did not replay",
    }
    live_calls_scoped_by_principal: "calls_scoped_by_principal" {
        "calls_scoped_by_principal" on BOTH => "foreign call_ended ended live call",
        "call_usage_record_principal" on BOTH => "different principals reused a call usage record id",
    }
    live_calls_ended_unrecorded: "call_ended_unrecorded" {
        "call_ended_unrecorded" on &[OPENAI] => "without effect reached routing",
        "call_ended_unrecorded" on &[GEMINI] => "something else than its release",
        "unattached_end_releases_every_time" on &[GEMINI] => "released its admission twice",
        "unattached_end_writes_record" on &[GEMINI] => "unattached call wrote usage",
    }
    live_calls_never_reattach: "ended_call_never_reattaches" {
        "ended_call_never_reattaches" on BOTH => "accepted instead of call_id_reuse",
        "restart_end_without_failure" on BOTH => "ended answered without failure",
        "restart_failure_other_code" on BOTH => "expected an ended answer with module_restarted",
        "caller_end_becomes_restart_failure" on BOTH => "changed the ended answer",
        "restart_failure_answered_once" on BOTH => "changed the ended answer",
    }
    live_calls_repeat_other_call: "live_call_token_repeat_other_call" {
        "live_call_repeat_other_model_answered" on BOTH => "other model: realtime.token accepted instead of call_id_reuse",
        "live_call_repeat_other_agent_answered" on BOTH => "other agent_id: realtime.token accepted instead of call_id_reuse",
        "live_call_repeat_other_purpose_is_reuse" on BOTH => "repeat with other purpose: ",
        "live_call_repeat_protocols_unchecked" on BOTH => "other protocols: realtime.token accepted instead of protocol_unsupported",
        "live_call_repeat_other_decision_refused" on BOTH => "correct repeat after other model",
        "live_call_repeat_other_model_ends_call" on &[GEMINI] => "correct repeat after other model",
        "live_call_repeat_other_model_ends_call" on &[OPENAI] => "repeat with other model: a request without effect",
        "live_call_repeat_other_agent_changes_call" on BOTH => "changed the recorded call's model or agent",
    }
    live_calls_one_record: "call_end_writes_one_record" {
        "call_end_writes_one_record" on BOTH => "end must write one vendor-stated usage record",
        "ended_call_not_released" on BOTH => "observations:",
        "restart_end_without_failure" on BOTH => "ended answered without failure",
        "restart_failure_other_code" on BOTH => "expected an ended answer with module_restarted",
        "caller_end_becomes_restart_failure" on BOTH => "changed the ended answer",
        "restart_failure_answered_once" on BOTH => "changed the ended answer",
        "call_usage_restart_writes_record" on BOTH => "without effect reached routing",
    }
    live_calls_usage_per_billed_model: "call_usage_per_billed_model" {
        "call_usage_per_billed_model" on &[OPENAI_COMPANION] => "missing call usage records",
        "call_usage_loses_decision" on BOTH => "admission decision",
        "call_usage_extra_model" on &[OPENAI] => "call usage record count",
        "call_usage_wrong_model" on &[OPENAI] => "missing routed-model record",
        "call_usage_seconds_as_tokens" on &[OPENAI] => "routed model quantities changed",
        "call_usage_repeat_writes_record" on &[OPENAI] => "repeat end changed call usage records",
        "call_usage_restart_writes_record" on &[OPENAI] => "restart changed call usage records",
    }
    live_calls_usage_duplicate_model: "call_usage_duplicate_model" {
        "call_usage_duplicate_model" on &[OPENAI, OPENAI_COMPANION] => "invalid_usage_record: model",
    }
    live_calls_other_protocol_members: "call_ended_refuses_other_protocol_members" {
        "call_ended_refuses_other_protocol_members" on BOTH => "accepted instead of invalid_params",
    }
    live_calls_watch: "realtime_watch" {
        "realtime_watch" on BOTH => "wrong call_id",
        "realtime_watch_scope" on BOTH => "foreign principal or unknown call",
        "realtime_watch_quotes_secret" on BOTH => "watch push quoted the token",
        "realtime_watch_tool_not_string" on BOTH => "invalid type",
        "realtime_watch_tool_outside_call" on BOTH => "invalid_params: tool",
    }
    live_calls_admission_lifecycle: "stream_realtime_admission_lifecycle" {
        "live_call_not_renewed" on &[OPENAI] => "attached call did not renew",
        "gemini_live_renewed_by_provider" on &[GEMINI] => "renewed a gemini_live admission itself",
        "gemini_live_renewed_at_call_started" on &[GEMINI] => "renewed a gemini_live admission itself",
        "gemini_live_repeat_admitted_again" on &[GEMINI] => "a repeat made another admission",
        "gemini_live_repeat_does_not_renew" on &[GEMINI] => "did not renew the call's admission exactly once",
        "gemini_live_repeat_renews_twice" on &[GEMINI] => "did not renew the call's admission exactly once",
        "gemini_live_renewal_not_applied" on &[GEMINI] => "ended with its first permission",
        "unattached_lapse_releases_twice" on &[GEMINI] => "between the caller's requests",
        "gemini_live_renewal_keeps_first_pin" on &[GEMINI] => "expect the pin of the latest answer",
        "gemini_live_renewal_carries_decision" on &[GEMINI] => "carried a decision_id",
        "gemini_live_renewal_reuses_id" on &[GEMINI] => "not numbered after",
        "ended_call_not_released" on &[GEMINI] => "did not release its admission once",
        "ended_call_not_released" on &[OPENAI] => "observations:",
    }
    live_calls_renewal_lapse: "stream_realtime_renewal_lapse" {
        "ended_call_not_released" on BOTH => "observations:",
        "lapse_keeps_vendor_session" on &[OPENAI] => "kept its vendor session",
    }
    live_calls_gemini_token_repeat: "gemini_live_token_repeat" {
        "gemini_live_repeat_admitted_again" on &[GEMINI] => "a repeat made another admission",
        "live_call_repeat_other_decision_refused" on &[GEMINI] => "refused without asking routing",
        "gemini_live_repeat_decision_unbounded" on &[GEMINI] => "accepted instead of invalid_params",
        "gemini_live_repeat_revokes_earlier_tokens" on &[GEMINI] => "a repeat ended an earlier token",
    }
    live_calls_gemini_renewal_refused: "gemini_live_renewal_refused" {
        "gemini_live_refused_renewal_hides_code" on &[GEMINI] => "lost routing's code or class",
        "gemini_live_ungranted_renewal_answered" on &[GEMINI] => "although its renewal was not granted",
        "gemini_live_ungranted_renewal_admits_again" on &[GEMINI] => "a repeat made another admission",
        "gemini_live_ungranted_renewal_ends_call" on &[GEMINI] => "repeat after a renewal that was not granted",
        "gemini_live_ungranted_renewal_extends_call" on &[GEMINI] => "not granted extended the call",
    }
    live_calls_gemini_renewal_other_account: "gemini_live_renewal_other_account" {
        "gemini_live_other_account_accepted" on &[GEMINI] => "although its renewal was not granted",
        "gemini_live_other_credential_accepted" on &[GEMINI] => "although its renewal was not granted",
        "gemini_live_ungranted_renewal_ends_call" on &[GEMINI] => "repeat after a renewal that was not granted",
    }
    live_calls_gemini_unattached_lapse: "gemini_live_unattached_lapse" {
        "gemini_live_lapsed_call_admitted_again" on &[GEMINI] => "accepted instead of call_id_reuse",
        "gemini_live_unattached_lapse_recorded" on &[GEMINI] => "never attached was recorded",
        "gemini_live_renewal_not_applied" on &[GEMINI] => "ended with its first permission",
    }
    live_calls_gemini_protocol: "gemini_live_protocol_before_admission" {
        "protocol_refusal_admitted" on &[GEMINI] => "changed routing, usage or the vendor",
        "absent_protocols_offer_all" on &[GEMINI] => "accepted instead of protocol_unsupported",
        "empty_protocols_invalid" on &[GEMINI] => "expected protocol_unsupported",
    }
    live_calls_openai_protocol: "openai_live_protocol_before_admission" {
        "protocol_refusal_admitted" on &[OPENAI] => "changed routing, usage or the vendor",
        "absent_protocols_offer_all" on &[OPENAI] => "expected protocol_unsupported",
        "empty_protocols_invalid" on &[OPENAI] => "expected protocol_unsupported",
    }
    live_calls_tool_name_prefix: "gemini_live_tool_name_prefix" {
        "gemini_live_tool_name_prefix" on &[GEMINI] => "not handled as the name without the prefix",
        "tool_prefix_is_another_repeat" on &[GEMINI] => "no equal repeat",
        "tool_prefix_in_watch" on &[GEMINI] => "watch did not name the tool without the prefix",
    }
}
