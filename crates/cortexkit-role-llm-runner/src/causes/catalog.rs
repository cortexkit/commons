use super::*;

runner_causes! {
    AccessEnded {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "access_ended", "provider",
        "The provider has ended the access of this account. Only the provider can change that.";
    AnswerTooLong {
        model: Option<CauseThing> => (StaticValueSpec::thing("model", "model").optional(), opt_thing),
    }=> "answer_too_long", "limit",
        "The answer reached its length limit, the model's own or a lower one that was asked for. The person can ask it to go on.";
    ChatAtItsCeiling => "chat_at_its_ceiling", "limit",
        "The chat has reached the length that is set for it.";
    ChatAtWork => "chat_at_work", "wait",
        "The chat is working, and this can be done only while it rests.";
    ChatDeleted => "chat_deleted", "not_found",
        "The chat was deleted, or its time to be kept has ended.";
    ChatElsewhere {
        place: Option<CauseThing> => (StaticValueSpec::thing("place", "computer").optional(), opt_thing),
    }=> "chat_elsewhere", "not_found",
        "The chat goes on at another computer, named in place.";
    ChatMoving => "chat_moving", "wait",
        "The chat is moving to another computer or program. The person sends again in a moment.";
    ChatOnHold => "chat_on_hold", "wait",
        "The chat is on hold until its owner ends that. What was sent goes on afterwards.";
    ChatSwitched {
        program: Option<CauseThing> => (StaticValueSpec::thing("program", "program").optional(), opt_thing),
    }=> "chat_switched", "not_found",
        "The chat goes on in another program on this computer.";
    ChatTooLong {
        model: Option<CauseThing> => (StaticValueSpec::thing("model", "model").optional(), opt_thing),
    }=> "chat_too_long", "limit",
        "The chat is longer than what the model reads. Another model that reads more can go on, or a new chat.";
    ChatWithoutFonso => "chat_without_fonso", "input",
        "Nobody on this computer runs this chat. The person gives it to a Fonso first.";
    ContentRefused {
        about: Option<ContentPolicy> => (StaticValueSpec::choice("about", ContentPolicy::OPTIONS).optional(), opt_choice),
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "content_refused", "provider",
        "The provider's rules on content stopped the answer. The person puts it in other words or chooses another model.";
    CreditUsedUp {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "credit_used_up", "limit",
        "The key or the account has no credit left at the provider. The person tops it up there.";
    CutByRestart => "cut_by_restart", "other",
        "A restart cut the answer, and it couldn't go on by itself. The person can ask again.";
    EffortNotAvailable {
        model: Option<CauseThing> => (StaticValueSpec::thing("model", "model").optional(), opt_thing),
    }=> "effort_not_available", "input",
        "The chosen thinking effort isn't available for this model. The person chooses another one.";
    FileKindNotRead {
        kind: Option<FileKind> => (StaticValueSpec::choice("kind", FileKind::OPTIONS).optional(), opt_choice),
        model: Option<CauseThing> => (StaticValueSpec::thing("model", "model").optional(), opt_thing),
    }=> "file_kind_not_read", "input",
        "The model can't read this kind of file. The person chooses another model or sends it another way.";
    FileTooLarge {
        limit: Option<u64> => (StaticValueSpec::new("limit", ValueType::Size).optional(), opt_number),
        size: Option<u64> => (StaticValueSpec::new("size", ValueType::Size).optional(), opt_number),
    }=> "file_too_large", "limit",
        "The file is larger than what can be sent.";
    FileUnreadable => "file_unreadable", "disk",
        "A stored file of the chat can't be read any more.";
    FolderMissing {
        folder: CauseFolder => (StaticValueSpec::new("folder", ValueType::Name), put_folder),
    }=> "folder_missing", "not_found",
        "The folder of the project isn't there. The person brings it back or chooses another one.";
    KeyRefused {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "key_refused", "sign_in",
        "The provider doesn't accept the API key. The person stores a new one.";
    MemoryUnavailable => "memory_unavailable", "other",
        "The history of the chat couldn't be prepared for this answer, so it ended. The person tries again.";
    MessageAlreadyStarted => "message_already_started", "input",
        "It's too late to take the message back or to change it, because it is on its way or answered already.";
    MessageExpired => "message_expired", "other",
        "The message waited longer than its sender allowed, so it wasn't sent any more.";
    MessageNotDelivered {
        program: Option<CauseThing> => (StaticValueSpec::thing("program", "program").optional(), opt_thing),
    }=> "message_not_delivered", "other",
        "It's proved that the message never reached the model.";
    MessageTooLong {
        limit: Option<u64> => (StaticValueSpec::new("limit", ValueType::Size).optional(), opt_number),
    }=> "message_too_long", "limit",
        "The message is longer than what can be sent.";
    MessageUncertain => "message_uncertain", "other",
        "It isn't known whether the model has got the message. Nothing sends it again by itself; the person looks at the chat first.";
    MessageWithdrawn => "message_withdrawn", "input",
        "The message was taken back before it was read.";
    ModelListChanged => "model_list_changed", "other",
        "The list of models was replaced or withdrawn during the turn, and the turn ended because of it. The person asks again.";
    ModelListWaits => "model_list_waits", "wait",
        "The list of models was withdrawn or can't be checked yet, and it's recorded that it goes on by itself. Never for a final refusal.";
    ModelMissing {
        model: CauseThing => (StaticValueSpec::thing("model", "model"), thing),
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "model_missing", "not_found",
        "This model isn't available here. The person chooses another one.";
    ModelRetired {
        model: CauseThing => (StaticValueSpec::thing("model", "model"), thing),
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "model_retired", "provider",
        "The provider has stopped this model. The person chooses another one.";
    NewerPartNeeded {
        part: Option<CauseThing> => (StaticValueSpec::thing("part", "module").optional(), opt_thing),
    }=> "newer_part_needed", "update",
        "Another part of CortexKit is too old for this. The person updates it.";
    NoAccountFits {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "no_account_fits", "other",
        "None of the accounts can do this, and waiting won't change it. The person chooses another model.";
    NoAccountYet => "no_account_yet", "other",
        "No account could be chosen in time, and the turn ended because of it. The person tries again.";
    NoNetwork => "no_network", "wait",
        "The computer has no internet connection, and it goes on by itself when there is one.";
    NoSignIn {
        provider: CauseThing => (StaticValueSpec::thing("provider", "provider"), thing),
    }=> "no_sign_in", "sign_in",
        "There is no active sign-in or key for the provider of this model. The person adds one or chooses another model.";
    PartNotAnswering {
        part: CauseThing => (StaticValueSpec::thing("part", "module"), thing),
    }=> "part_not_answering", "connection",
        "Another part of CortexKit that the chat needs doesn't answer.";
    PartRefused {
        part: CauseThing => (StaticValueSpec::thing("part", "module"), thing),
    }=> "part_refused", "other",
        "Another part of CortexKit that the chat needs refused.";
    PlacesTaken => "places_taken", "limit",
        "All places for this model were taken, and the turn ended because of it. The person tries again.";
    PlanUsedUp {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
        until: Option<u64> => (StaticValueSpec::new("until", ValueType::Time).optional(), opt_number),
        window: Option<PlanWindow> => (StaticValueSpec::choice("window", PlanWindow::OPTIONS).optional(), opt_choice),
    }=> "plan_used_up", "limit",
        "The plan's limit is used up. It comes back at the reset; until then another model or another account can go on. The value until is a reset that the provider named, never the time of the next look.";
    ProgramBroken {
        program: CauseThing => (StaticValueSpec::thing("program", "program"), thing),
    }=> "program_broken", "other",
        "The program that runs this chat doesn't start.";
    ProgramEnded {
        program: Option<CauseThing> => (StaticValueSpec::thing("program", "program").optional(), opt_thing),
    }=> "program_ended", "other",
        "The program ended in the middle of the answer.";
    ProgramNotAllowed {
        program: CauseThing => (StaticValueSpec::thing("program", "program"), thing),
    }=> "program_not_allowed", "permission",
        "Rules of the company forbid the program that runs this chat.";
    ProgramNotThere {
        program: CauseThing => (StaticValueSpec::thing("program", "program"), thing),
    }=> "program_not_there", "not_found",
        "The program that runs this chat isn't installed.";
    ProgramOff {
        program: CauseThing => (StaticValueSpec::thing("program", "program"), thing),
    }=> "program_off", "settings",
        "The program that runs this chat is switched off in the settings.";
    ProgramStarting {
        program: Option<CauseThing> => (StaticValueSpec::thing("program", "program").optional(), opt_thing),
    }=> "program_starting", "wait",
        "The program that runs this chat is starting. It goes on by itself.";
    ProviderBusy {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "provider_busy", "provider",
        "The provider has too much to do at the moment. The person tries again later.";
    ProviderHasAFault {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "provider_has_a_fault", "provider",
        "The provider failed on its side. The person tries again later.";
    ProviderRefused {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "provider_refused", "provider",
        "The provider refused the request. Its own words stand only under the details to copy, because they can repeat what was sent.";
    ProviderSilent {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "provider_silent", "provider",
        "The provider took too long to answer. The person tries again.";
    ProviderUnreachable {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "provider_unreachable", "connection",
        "No connection to the provider. The person checks the internet.";
    RepeatsItself {
        tool: Option<String> => (StaticValueSpec::new("tool", ValueType::Name).optional(), opt_name),
    }=> "repeats_itself", "other",
        "The same tool call came again and again, so the answer was stopped.";
    ReplacedSendUnproven => "replaced_send_unproven", "other",
        "It isn't known whether the earlier message arrived. Nothing sends it again by itself.";
    Restarting => "restarting", "wait",
        "CortexKit restarts, and the answer goes on by itself afterwards.";
    RunnerFault => "runner_fault", "defect",
        "The runner failed inside.";
    SelectionChanged => "selection_changed", "input",
        "The model chosen for this chat has changed. The message wasn't sent.";
    SignInEnded {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "sign_in_ended", "sign_in",
        "The provider doesn't accept the sign-in any more. The person signs in again.";
    SpeedNotAvailable {
        model: Option<CauseThing> => (StaticValueSpec::thing("model", "model").optional(), opt_thing),
    }=> "speed_not_available", "input",
        "The chosen speed isn't available for this model or account. The person chooses another one.";
    SpendingApprovalPending => "spending_approval_pending", "wait",
        "A question to the person about spending is open. It goes on when they answer it.";
    SpendingCheckAway => "spending_check_away", "wait",
        "It costs money, and the Spending Tracker doesn't answer, so it isn't sent. It's tried again by itself.";
    SpendingLimit {
        until: Option<u64> => (StaticValueSpec::new("until", ValueType::Time).optional(), opt_number),
    }=> "spending_limit", "limit",
        "A spending limit that the person has set stops this. They raise it or wait for the next period.";
    SpendingPlacementChanged => "spending_placement_changed", "input",
        "The price or the key changed since it was checked, so the earlier check doesn't count any more. The person sends again, and it's asked afresh.";
    SpendingUnsettled => "spending_unsettled", "wait",
        "Earlier spending on this computer isn't added up yet. No limit was reached. Trying again in a minute usually helps.";
    StepsUsedUp {
        limit: Option<u64> => (StaticValueSpec::new("limit", ValueType::Count).optional(), opt_number),
    }=> "steps_used_up", "limit",
        "The answer reached the number of steps that is set for it.";
    StopNotFinished {
        chats: Option<u64> => (StaticValueSpec::new("chats", ValueType::Count).optional(), opt_number),
    }=> "stop_not_finished", "other",
        "Something couldn't be stopped yet. The person tries again.";
    StopTooOld => "stop_too_old", "other",
        "This was an old request to stop everything, and newer work goes on. Nothing was stopped by it.";
    TimeUsedUp => "time_used_up", "limit",
        "The answer reached the time that is set for it.";
    TooMuchAttached {
        limit: Option<u64> => (StaticValueSpec::new("limit", ValueType::Count).optional(), opt_number),
    }=> "too_much_attached", "limit",
        "The chat holds more pictures or files than the provider takes at once.";
    ToolNotRun {
        tool: Option<String> => (StaticValueSpec::new("tool", ValueType::Name).optional(), opt_name),
    }=> "tool_not_run", "other",
        "The tool wasn't run.";
    ToolUncertain {
        tool: Option<String> => (StaticValueSpec::new("tool", ValueType::Name).optional(), opt_name),
    }=> "tool_uncertain", "other",
        "It isn't certain whether the tool ran. Whoever repeats it may do the work twice.";
    WaitsForAccount => "waits_for_account", "wait",
        "No account is free yet, and it's recorded that it goes on by itself.";
    WaitsForPlace => "waits_for_place", "wait",
        "All places for this model are taken, and it's recorded that it goes on by itself when one is free.";
    WaitsForPlan {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
        until: Option<u64> => (StaticValueSpec::new("until", ValueType::Time).optional(), opt_number),
    }=> "waits_for_plan", "wait",
        "The plan's limit is used up, and it's recorded that the message or the answer goes on by itself after the reset. Nothing to do.";
    WaitsForSignIn {
        provider: Option<CauseThing> => (StaticValueSpec::thing("provider", "provider").optional(), opt_thing),
    }=> "waits_for_sign_in", "sign_in",
        "The provider doesn't accept the sign-in any more, and it's recorded that the turn goes on by itself after the person has signed in again.";
    WorkEnded => "work_ended", "other",
        "The work that this turn belonged to has ended, so the turn was cut.";
}
