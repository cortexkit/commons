use super::{assert_none_failed_but, assert_passed, cutting, failed, run};
use crate::fake::{native_empty, Defects};
use cortexkit_role_llm_runner_conformance::{Capability, SCRIPTED_TOOL};
use native_empty::{Event, Mode, CASE, ERROR_BYTES};
use serde_json::json;

#[tokio::test]
async fn both_shapes_get_one_independent_control_before_their_three_trials() {
    for mode in [Mode::DistinctText, Mode::SameText] {
        let subject = cutting(Defects {
            native_empty: Some(mode),
            ..Defects::default()
        });
        let report = run(&subject).await;
        assert_passed(&report, CASE);
        assert_none_failed_but(&report, &[]);

        let mut expected = Vec::new();
        for content in [json!([]), json!([{"type":"text","text":""}])] {
            expected.push(Event::Control(SCRIPTED_TOOL.into(), content.clone()));
            for size in [None, Some(80), Some(61_440)] {
                expected.push(Event::Trial(content.clone(), size));
                expected.push(Event::ReadHandoff(content.clone()));
            }
        }
        assert_eq!(native_empty::events(&subject), expected, "{mode:?}");
    }
}

#[tokio::test]
async fn identical_native_text_does_not_hide_wrong_handoff_shapes() {
    for (mode, variant) in [
        (
            Mode::ArrayToPart,
            "empty content array (absent program data)",
        ),
        (Mode::PartToArray, "empty text part (absent program data)"),
        (Mode::CorruptThird, "empty text part (60 KiB program data)"),
    ] {
        rejects(
            Defects { native_empty: Some(mode), ..Defects::default() },
            &format!("{variant}: the native tool-result handoff did not preserve the empty content array"),
        )
        .await;
    }
}

#[tokio::test]
async fn native_control_requires_the_handoff_and_model_captures() {
    for (mode, reason) in [
        (
            Mode::Missing,
            "could not observe the native tool-result handoff",
        ),
        (
            Mode::Ambiguous,
            "could not observe the native tool-result handoff",
        ),
        (
            Mode::MissingModel,
            "the adapter did not record tool results at model ingress",
        ),
    ] {
        rejects(
            Defects {
                native_empty: Some(mode),
                ..Defects::default()
            },
            &format!("empty content array (absent program data): {reason}"),
        )
        .await;
    }
}

#[tokio::test]
async fn native_text_must_match_exactly_and_has_no_substitute_without_a_control() {
    for (mode, reason) in [
        (Mode::WrongText, "empty content array (absent program data): the model did not receive exactly the expected uncut text"),
        (Mode::NoControl, "empty content array (absent program data): the model did not receive exactly the expected uncut text"),
        (Mode::ControlError, "empty content array: could not obtain the native empty control"),
    ] {
        rejects(Defects { native_empty: Some(mode), ..Defects::default() }, reason).await;
    }
}

#[tokio::test]
async fn native_empty_control_does_not_exempt_program_data_marker_leaks() {
    for (raw, rendered, reason) in [
        (
            true,
            false,
            "program-data marker reached the raw model request",
        ),
        (false, true, "program-data marker reached model input"),
    ] {
        rejects(
            Defects {
                native_empty: Some(Mode::DistinctText),
                program_data_leaks_raw: raw,
                program_data_leaks_rendered: rendered,
                ..Defects::default()
            },
            &format!("empty content array (small program data): {reason}"),
        )
        .await;
    }
}

async fn rejects(defects: Defects, expected: &str) {
    let mut subject = cutting(defects);
    subject.capabilities.remove(&Capability::RunToolCalls);
    let report = run(&subject).await;
    assert_eq!(failed(&report, CASE), expected);
    let rendered = report.render();
    assert!(rendered.contains(&format!("FAIL {CASE}")));
    assert!(!rendered.contains(ERROR_BYTES));
    assert!(!rendered.contains("program-data-marker"));
}
