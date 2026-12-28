use std::collections::BTreeSet;

use super::{
    CauseFolder, CauseThing, ContentPolicy, FileKind, LlmRunnerCause, PlanWindow, CAUSES_JSON, LIST,
};
use cortexkit_causes::CauseList;

fn thing() -> CauseThing {
    CauseThing::new("fixture-id")
        .unwrap()
        .with_name("Fixture Name")
}

#[test]
fn runner_causes_match_the_published_list_in_both_directions() {
    use LlmRunnerCause::*;
    let list = LIST.to_list();
    assert_eq!(list.to_json(), CAUSES_JSON);
    assert_eq!(CauseList::parse(CAUSES_JSON).unwrap(), list);
    let cases: [(LlmRunnerCause, &str, &[&str]); 75] = [
        (
            AccessEnded {
                provider: Some(thing()),
            },
            "access_ended",
            &["provider"],
        ),
        (
            AnswerTooLong {
                model: Some(thing()),
            },
            "answer_too_long",
            &["model"],
        ),
        (ChatAtItsCeiling, "chat_at_its_ceiling", &[]),
        (ChatAtWork, "chat_at_work", &[]),
        (ChatDeleted, "chat_deleted", &[]),
        (
            ChatElsewhere {
                place: Some(thing()),
            },
            "chat_elsewhere",
            &["place"],
        ),
        (ChatMoving, "chat_moving", &[]),
        (ChatOnHold, "chat_on_hold", &[]),
        (
            ChatSwitched {
                program: Some(thing()),
            },
            "chat_switched",
            &["program"],
        ),
        (
            ChatTooLong {
                model: Some(thing()),
            },
            "chat_too_long",
            &["model"],
        ),
        (ChatWithoutFonso, "chat_without_fonso", &[]),
        (
            ContentRefused {
                provider: Some(thing()),
                about: Some(ContentPolicy::Security),
            },
            "content_refused",
            &["provider", "about"],
        ),
        (
            CreditUsedUp {
                provider: Some(thing()),
            },
            "credit_used_up",
            &["provider"],
        ),
        (CutByRestart, "cut_by_restart", &[]),
        (
            EffortNotAvailable {
                model: Some(thing()),
            },
            "effort_not_available",
            &["model"],
        ),
        (
            FileKindNotRead {
                model: Some(thing()),
                kind: Some(FileKind::Picture),
            },
            "file_kind_not_read",
            &["model", "kind"],
        ),
        (
            FileTooLarge {
                size: Some(2048),
                limit: Some(2048),
            },
            "file_too_large",
            &["size", "limit"],
        ),
        (FileUnreadable, "file_unreadable", &[]),
        (
            FolderMissing {
                folder: CauseFolder::new("/actions/fixture-folder").unwrap(),
            },
            "folder_missing",
            &["folder"],
        ),
        (
            KeyRefused {
                provider: Some(thing()),
            },
            "key_refused",
            &["provider"],
        ),
        (MemoryUnavailable, "memory_unavailable", &[]),
        (MessageAlreadyStarted, "message_already_started", &[]),
        (MessageExpired, "message_expired", &[]),
        (
            MessageNotDelivered {
                program: Some(thing()),
            },
            "message_not_delivered",
            &["program"],
        ),
        (
            MessageTooLong { limit: Some(2048) },
            "message_too_long",
            &["limit"],
        ),
        (MessageUncertain, "message_uncertain", &[]),
        (MessageWithdrawn, "message_withdrawn", &[]),
        (ModelListChanged, "model_list_changed", &[]),
        (ModelListWaits, "model_list_waits", &[]),
        (
            ModelMissing {
                model: thing(),
                provider: Some(thing()),
            },
            "model_missing",
            &["model", "provider"],
        ),
        (
            ModelRetired {
                model: thing(),
                provider: Some(thing()),
            },
            "model_retired",
            &["model", "provider"],
        ),
        (
            NewerPartNeeded {
                part: Some(thing()),
            },
            "newer_part_needed",
            &["part"],
        ),
        (
            NoAccountFits {
                provider: Some(thing()),
            },
            "no_account_fits",
            &["provider"],
        ),
        (NoAccountYet, "no_account_yet", &[]),
        (NoNetwork, "no_network", &[]),
        (NoSignIn { provider: thing() }, "no_sign_in", &["provider"]),
        (
            PartNotAnswering { part: thing() },
            "part_not_answering",
            &["part"],
        ),
        (PartRefused { part: thing() }, "part_refused", &["part"]),
        (PlacesTaken, "places_taken", &[]),
        (
            PlanUsedUp {
                provider: Some(thing()),
                until: Some(1_700_000_000_000),
                window: Some(PlanWindow::FiveHour),
            },
            "plan_used_up",
            &["provider", "until", "window"],
        ),
        (
            ProgramBroken { program: thing() },
            "program_broken",
            &["program"],
        ),
        (
            ProgramEnded {
                program: Some(thing()),
            },
            "program_ended",
            &["program"],
        ),
        (
            ProgramNotAllowed { program: thing() },
            "program_not_allowed",
            &["program"],
        ),
        (
            ProgramNotThere { program: thing() },
            "program_not_there",
            &["program"],
        ),
        (ProgramOff { program: thing() }, "program_off", &["program"]),
        (
            ProgramStarting {
                program: Some(thing()),
            },
            "program_starting",
            &["program"],
        ),
        (
            ProviderBusy {
                provider: Some(thing()),
            },
            "provider_busy",
            &["provider"],
        ),
        (
            ProviderHasAFault {
                provider: Some(thing()),
            },
            "provider_has_a_fault",
            &["provider"],
        ),
        (
            ProviderRefused {
                provider: Some(thing()),
            },
            "provider_refused",
            &["provider"],
        ),
        (
            ProviderSilent {
                provider: Some(thing()),
            },
            "provider_silent",
            &["provider"],
        ),
        (
            ProviderUnreachable {
                provider: Some(thing()),
            },
            "provider_unreachable",
            &["provider"],
        ),
        (
            RepeatsItself {
                tool: Some("sample-tool".into()),
            },
            "repeats_itself",
            &["tool"],
        ),
        (ReplacedSendUnproven, "replaced_send_unproven", &[]),
        (Restarting, "restarting", &[]),
        (RunnerFault, "runner_fault", &[]),
        (SelectionChanged, "selection_changed", &[]),
        (
            SignInEnded {
                provider: Some(thing()),
            },
            "sign_in_ended",
            &["provider"],
        ),
        (
            SpeedNotAvailable {
                model: Some(thing()),
            },
            "speed_not_available",
            &["model"],
        ),
        (SpendingApprovalPending, "spending_approval_pending", &[]),
        (SpendingCheckAway, "spending_check_away", &[]),
        (
            SpendingLimit {
                until: Some(1_700_000_000_000),
            },
            "spending_limit",
            &["until"],
        ),
        (SpendingPlacementChanged, "spending_placement_changed", &[]),
        (SpendingUnsettled, "spending_unsettled", &[]),
        (StepsUsedUp { limit: Some(12) }, "steps_used_up", &["limit"]),
        (
            StopNotFinished { chats: Some(12) },
            "stop_not_finished",
            &["chats"],
        ),
        (StopTooOld, "stop_too_old", &[]),
        (TimeUsedUp, "time_used_up", &[]),
        (
            TooMuchAttached { limit: Some(12) },
            "too_much_attached",
            &["limit"],
        ),
        (
            ToolNotRun {
                tool: Some("sample-tool".into()),
            },
            "tool_not_run",
            &["tool"],
        ),
        (
            ToolUncertain {
                tool: Some("sample-tool".into()),
            },
            "tool_uncertain",
            &["tool"],
        ),
        (WaitsForAccount, "waits_for_account", &[]),
        (WaitsForPlace, "waits_for_place", &[]),
        (
            WaitsForPlan {
                provider: Some(thing()),
                until: Some(1_700_000_000_000),
            },
            "waits_for_plan",
            &["provider", "until"],
        ),
        (
            WaitsForSignIn {
                provider: Some(thing()),
            },
            "waits_for_sign_in",
            &["provider"],
        ),
        (WorkEnded, "work_ended", &[]),
    ];
    let mut emitted = BTreeSet::new();
    for (sample, code, keys) in cases {
        let cause = sample.cause();
        assert_eq!(cause.module.as_deref(), Some("llm-runner"));
        assert_eq!(cause.code, code);
        assert!(cause.started.is_none());
        assert_eq!(
            cause
                .values
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            keys.iter().copied().collect()
        );
        cause.check().unwrap();
        list.allows(&cause).unwrap();
        assert!(emitted.insert(cause.code));
    }
    assert_eq!(
        emitted,
        list.causes.into_iter().map(|row| row.code).collect()
    );
}

#[test]
fn runner_causes_preserve_valid_facts_and_omit_invalid_optional_values() {
    use super::CauseTextError::*;
    use cortexkit_causes::{Value, MAX_SAFE_INTEGER};

    let max_text = "é".repeat(400);
    let too_long = format!("{max_text}é");
    for (text, error) in [
        ("", Empty),
        ("one\ntwo", ControlCharacter),
        ("a\u{85}", ControlCharacter),
        (&too_long, TooLong),
    ] {
        assert_eq!(CauseThing::new(text), Err(error));
        assert_eq!(CauseFolder::new(text), Err(error));
        const MODEL: CauseThing = CauseThing::from_static("fixture-model");
        let missing = LlmRunnerCause::ModelMissing {
            model: MODEL.with_name(text),
            provider: None,
        }
        .cause();
        assert_eq!(missing.values["model"], Value::thing("fixture-model"));
        LIST.to_list().allows(&missing).unwrap();

        let repeats = LlmRunnerCause::RepeatsItself {
            tool: Some(text.into()),
        }
        .cause();
        assert!(repeats.values.is_empty());
        LIST.to_list().allows(&repeats).unwrap();
    }

    let file = LlmRunnerCause::FileTooLarge {
        size: Some(u64::MAX),
        limit: Some(MAX_SAFE_INTEGER),
    }
    .cause();
    assert!(!file.values.contains_key("size"));
    assert_eq!(file.values["limit"], Value::size(MAX_SAFE_INTEGER));
    LIST.to_list().allows(&file).unwrap();

    let folder = LlmRunnerCause::FolderMissing {
        folder: CauseFolder::new(&max_text).unwrap(),
    }
    .cause();
    assert_eq!(folder.values["folder"], Value::name(&max_text));
    let provider = CauseThing::new(&max_text).unwrap().with_name(&max_text);
    let sign_in = LlmRunnerCause::NoSignIn { provider }.cause();
    assert_eq!(
        sign_in.values["provider"],
        Value::thing_named(&max_text, &max_text)
    );
    LIST.to_list().allows(&sign_in).unwrap();
}

#[test]
fn runner_causes_use_the_catalog_words_for_each_choice() {
    for (choice, word) in [
        (ContentPolicy::Security, "security"),
        (ContentPolicy::Biology, "biology"),
        (ContentPolicy::Other, "other"),
    ] {
        assert_eq!(choice.as_str(), word);
    }
    for (choice, word) in [
        (FileKind::Picture, "picture"),
        (FileKind::Pdf, "pdf"),
        (FileKind::Sound, "sound"),
        (FileKind::Video, "video"),
        (FileKind::Other, "other"),
    ] {
        assert_eq!(choice.as_str(), word);
    }
    for (choice, word) in [
        (PlanWindow::FiveHour, "five_hour"),
        (PlanWindow::SevenDay, "seven_day"),
        (PlanWindow::Monthly, "monthly"),
        (PlanWindow::Other, "other"),
    ] {
        assert_eq!(choice.as_str(), word);
    }
}
