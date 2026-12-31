//! The kit's checks and what a run reports.

/// One check: its stable name, the contract rule it holds a provider to,
/// and what it asserts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckSpec {
    pub name: &'static str,
    pub checks: &'static str,
}

const fn check(name: &'static str, checks: &'static str) -> CheckSpec {
    CheckSpec { name, checks }
}

/// Every check, in the order the kit runs them.
pub const CHECKS: &[CheckSpec] = &[
    check("pool_reset_distinct_accounts", "two sign-ins to one account count once"),
    check("pool_reset_working_sign_ins", "an account with no usable sign-in is not counted"),
    check("pool_reset_earliest_account", "a continuation hold names the first known account, not the failed account"),
    check("pool_reset_last_window", "the last blocking window determines when an account can serve"),
    check("pool_reset_provider_time_only", "retry times and times without provenance do not end a blocking window"),
    check("pool_reset_time_needs_window", "a reset time comes with its window"),
    check("pool_reset_unknown_count", "an unknown eligible count omits the snapshot"),
    check("pool_reset_quota_only", "a concurrency refusal has no quota snapshot"),
    check("pool_reset_refusal_keeps_recheck", "the display time does not change reset_at_ms"),
    check("pool_reset_hold_keeps_recheck", "the display time does not change until_ms"),
    check("select_search_advertisement", "select_search: requires select_kind/select_media and advertises search before accepting it"),
    check("select_search_declarations", "select_search: search-provider slots are atomic and nonce verified"),
    check("select_search_nonce", "select_search: only nonce-verified search-provider slots supply routes"),
    check("select_search_requirements", "select_search: only optional iq is admitted; other requirements refuse by name"),
    check("select_search_privacy", "select_search: required privacy, remote-only routes and caller_local refusal"),
    check("select_search_allowance", "select_search: allowance routes must be eligible; other kinds refuse the member"),
    check("select_search_ranking", "select_search: allowance zero wins only among adequate routes; grade leads without a level"),
    check("select_search_reports", "select_search: attempt statuses and provider-named waits apply to search decisions"),
    check("select_search_key_reports", "select_search: a report that one key is refused or used up doesn't pause the route"),
    check("account_head_turn_runner", "account_head_turn: an attested runner's head turn counts toward the cap and is never refused for full places; it may wait for a saved reset"),
    check("account_head_turn_non_runner", "account_head_turn: a non-runner's declaration does not bypass concurrency"),
    check("account_observe_success_clears", "account_observe_success: served retests end only their captured block"),
    check("account_observe_success_newer_block", "account_observe_success: a block recorded after admission survives"),
    check("account_observe_success_other_credential", "account_observe_success: independent credential-scoped or other-account quota blocks survive"),
    check("account_observe_success_quota_shared", "account_observe_success: quota blocks and retests are shared by an account's credentials, not other accounts"),
    check("account_observe_success_other_account", "account_observe_success: another account stays blocked"),
    check("account_observe_success_unbound", "account_observe_success: unbound success changes nothing"),
    check("account_observe_success_unknown", "account_observe_success: unknown status counts nothing"),
    check("account_observe_success_status_refusals", "account_observe_success: known failures are refused by status"),
    check("account_observe_success_companions", "account_observe_success: admission, account and credential are required by name"),
    check("account_observe_success_kind", "account_observe_success: only attempt carries an outcome"),
    check("account_observe_success_retry", "account_observe_success: retry_after_ms is refused by its field path"),
    check("account_observe_success_duplicate", "account_observe_success: duplicate events apply nothing"),
    check("account_observe_success_undeclared", "without account_observe_success: attempt_outcome is refused by name"),
    check("select_media_input_characters", "select_media: synthesize admits unsigned character counts and prefers them for per-character estimates"),
    check("select_media_privacy", "select_media: required privacy, local-only filtering and validated caller-local engines"),
    check("select_media_requirements", "select_media: admit and match media requirements through route.select"),
    check("select_media_video", "select_media: video duration and aspect ratio are hard catalog requirements; audio: true needs the fact, audio: false never does"),
    check("select_media_image", "select_media: images take an aspect ratio; a requirement that the kind doesn't have is refused by name"),
    check("select_media_unmet", "select_media: a pinned engine that misses requirements is refused with their names"),
    check("select_media_ranking", "select_media: grade outranks cost without a level; evaluation breaks equal-grade ties"),
    check("select_media_ladder", "select_media: caller-local ladder entries require an offer and module pins never select them"),
    check("select_media_llm_refuses_media", "select_media: llm refuses media requirements and top-level members"),
    check("select_media_refuses_llm", "select_media: non-llm refuses llm requirements including eq"),
    check("select_media_metric_limit", "select_media: exactly one finite bound and missing evaluations fail a hard metric limit"),
    check("select_media_unlisted_kind", "select_media: unlisted kinds refuse invalid_request naming kind"),
    check("select_media_answer", "select_media: distinct engine answer with ten-minute expiry; llm answer stays strict"),
    check("select_media_pin", "select_media: caller-local pins require the offered engine; module pins exclude caller-local"),
    check("select_media_price", "select_media: catalog unit keys pass verbatim; unmatched units stay unpriced"),
    check("select_media_demand", "select_media: optional relative grade level chooses expected job cost; no level chooses highest grade"),
    check("select_media_ungraded_level", "select_media: ungraded routes remain eligible under a level, after adequate graded routes, ordered by cost, measurement and identity"),
    check("select_media_policy", "select_media: provider/model exclusions and eligible subsets also constrain engines"),
    check("select_media_preferred_first", "select_media_preferred: a listed local engine comes before better graded, cheaper and caller-local engines, whatever the level"),
    check("select_media_preferred_order", "select_media_preferred: listed engines keep the list's order; of several providers the smaller module id comes first"),
    check("select_media_preferred_policy", "select_media_preferred: a pin, an exclusion, eligible_routes and a ladder decide before the list"),
    check("select_media_preferred_filters", "select_media_preferred: a listed engine that fails a requirement is not chosen"),
    check("select_media_preferred_malformed", "select_media_preferred: a malformed, online or repeated entry and a malformed list cost no other entry or engine anything, and a malformed list still says that the module takes words"),
    check("select_media_preferred_removed_engine", "select_media_preferred: an entry whose engine has just gone from the slot costs no other entry or engine anything"),
    check("select_media_preferred_paused", "select_media_preferred: a listed engine in a pause ranks as unlisted and stays in the set; the next one moves up"),
    check("select_media_local_unlisted", "select_media_preferred: an unlisted local engine ranks with an unknown cost and does not win by being free"),
    check("select_media_local_price", "select_media_preferred: a local engine's answer carries no price, even where the catalog has a rate"),
    check("select_media_local_bias_unchanged", "select_media_preferred: with bias, the caller's free engine without bias_limit does not win over an engine that takes the terms"),
    check("select_media_local_bias_listed", "select_media_preferred: a listed local engine without bias_limit takes a request with bias"),
    check("select_media_local_bias_named", "select_media_preferred: a pin or ladder can use a caller-local engine or a local engine from a slot with preferred, but never an online engine without bias_limit"),
    check("select_media_local_bias_last", "select_media_preferred: if no engine with bias_limit is left, the caller's local engine or a local engine from a slot with preferred can take a request with bias"),
    check("select_media_local_bias_word_list_wins", "select_media_preferred: with bias, an engine with bias_limit wins over an unlisted local one without, also when it costs money"),
    check("select_media_report_admission", "select_media: attempt reports and module-bound admission reuse engine decisions"),
    check("placement_consumer_declarations", "consumer_declarations: attested names, selector and scope admission, inherited defaults, ladder and placement only narrow selection"),
    check("placement_harness_facts", "runner_harness_facts: non-starting harnesses cannot create sessions and per-harness exclusions narrow routes"),
    check("placement_decision_harness", "decision_harness: selection names a declared harness when the runner has programs, and omits it otherwise"),
    check("placement_select_kind", "select_kind: default llm and explicit kinds never mix candidate kinds"),
    check("placement_eligible_routes", "select_eligible_routes: routing never expands the subset; empty is no_route"),
    check("placement_select_price", "select_price: list and divided subscription rates, multiplier, TTLs, reserve estimate and unpriced omission"),
    check("placement_attempt_outcomes", "report_attempt_outcomes: every status is accepted, unknown counts nothing, and retry_after_ms belongs only to throttled"),
    check("runner_gateway_credential", "a runner serving a gateway provider selects its borrowed catalog route and admits the gateway credential/account"),
    check("runner_serves_absent_harness", "a missing harness places nothing until ready, then a missing refresh keeps the last good list"),
    check("runner_serves_empty_harness", "an explicit empty harness list replaces a non-empty list and places nothing"),
    check("runner_serves_except", "an all-models entry places catalog models except the named model"),
    check("runner_serves_login_none", "a matching route with no usable login becomes placeable only with login none"),
    check("select_engine_eval_measured", "engine_evals: measured engines outrank unmeasured engines and cost"),
    check("select_engine_eval_higher_score", "engine_evals: newest score on the same set ranks higher first"),
    check("select_engine_eval_different_set", "engine_evals: scores from another set are not comparable"),
    check("select_engine_eval_new_model", "engine_evals: a new model id starts unmeasured"),
    check("select_engine_eval_default_metric", "engine_evals: transcription defaults to wer regardless of arrival order"),
    check("select_engine_eval_requested_metric", "engine_evals: the requested metric overrides the kind default"),
    check("select_engine_eval_newest_set", "engine_evals: the newest reference set decides ranking"),
    check("select_engine_eval_authorization", "engine_evals: refuse non-declaring callers"),
    check("select_engine_eval_score_range", "engine_evals: refuse out-of-range scores naming score"),
    check("select_engine_speed_authorization", "engine_reports: refuse non-declaring callers"),
    check("select_engine_opt_in", "select_engine: declare the operation with its group"),
    check("select_engine_slot_malformed", "select_engine: reject the whole malformed slot"),
    check("select_engine_slot_duplicate", "select_engine: reject a duplicate kind/model atomically"),
    check("select_engine_slot_empty_formats", "select_engine: reject empty formats atomically"),
    check("select_engine_slot_media_02_facts", "select_engine: accept media 0.2 facts and reject malformed facts atomically"),
    check("select_engine_slot_unverified", "select_engine: ignore nonce-unverified slots"),
    check("select_engine_request", "select_engine: validate ownership and params without priced_only restricting local engines"),
    check("select_engine_requirements_valid", "select_engine: refuse unknown or malformed requirements by path"),
    check("select_engine_caller_local", "select_engine: refuse non-local caller engines by indexed path"),
    check("select_engine_filters", "select_engine: name the first empty filter without a reset time"),
    check("select_engine_match_requirements", "select_engine: match every requirement against otherwise equivalent engines and missing facts"),
    check("select_engine_privacy", "select_engine: keep local engines and admit remote engines only when allowed"),
    check("select_engine_reachability", "select_engine: fence remote but not local or caller-local engines"),
    check("select_engine_answer", "select_engine: check module/index matrix and ten-minute expiry"),
    check("select_engine_ranking", "select_engine: rank unmeasured engines by known cost and deterministic ties"),
    check("select_engine_report", "select_engine: join by decision_id and outcome and refuse foreign reports"),
    check("select_engine_explain", "select_engine: refuse engine decisions as unknown_decision"),
    check("select_engine_media_admission", "select_engine: admit attested remote slot pairs only, without requiring a decision"),
    check("select_engine_admission_before_expiry", "select_engine: honour an engine decision from its selected module"),
    check("select_engine_admission_expiry", "select_engine: refuse a new admission at expiry"),
    check("select_engine_admission_foreign", "select_engine: refuse another attested module even for its authorized pair"),
    check("select_engine_admission_pair", "select_engine: refuse another authorized provider/model pair"),
    check("select_engine_admission_replay", "select_engine: replay the pre-expiry admission unchanged after expiry"),
    check("select_engine_admission_caller_local", "select_engine: refuse caller-local decisions for admission"),
    check("panel_full", "select_panel: enough eligible families fill the configured policy"),
    check("panel_shortfall", "select_panel: one candidate seats one member with shortfall"),
    check("panel_family_and_route_unique", "select_panel: no repeated family or route; families match the catalog"),
    check("panel_temperatures_by_slot", "select_panel: temperatures follow slot indices, absent past the list"),
    check("panel_same_seed", "select_panel: reset and reconfigure, then compare deterministic panel members for the same seed"),
    check("panel_replacement_preserves_slot", "select_panel: replacements preserve phase and temperature in top and extra slots"),
    check("panel_replacement_detail_requires_cause", "select_panel: a seated replacement must not carry diagnostic detail"),
    check("panel_foreign_replacement_unknown", "select_panel: a foreign panel replacement is unknown_decision"),
    check("panel_replacement_invalid_slot", "select_panel: replace.slot at policy.size is invalid_request naming replace.slot"),
    check("budget_quote_matches_helper", "budget_quote: the answer equals budget::quote over retained selection capacities"),
    check("budget_quote_foreign_unknown", "budget_quote: a foreign decision is unknown_decision"),
    check("budget_quote_output_placeholder", "budget_quote: an output limit equal to the context window uses the unknown output reserve"),
    check("explain_matches_selection", "explain: check_explain validates decision, route, runner and serving provider"),
    check("explain_foreign_unknown", "explain: a foreign decision is unknown_decision"),
    check("account_status_blocked_limited", "account_status: a blocked account is limited with its configured reset"),
    check("account_status_unknown", "account_status: an unconfigured account is unknown with no reset"),
    check("account_release_unknown", "account_release: an id with no admission answers state null and nothing released, not a refusal"),
    check("account_release_unstarted", "account_release: an admission that never started ends its lease, and its place is free for the next one"),
    check("account_release_started", "account_release: a started admission keeps its place, and run_finished still ends it"),
    check("account_release_twice", "account_release: a second release takes nothing back and leaves the next run's place alone"),
    check("pool_block_empty_roster_no_proof", "pool_block: an empty catalog returns a strict no-proof response on the coordination binding"),
    check("pool_block_invalid_params_refused", "pool_block: malformed params and a supplied caller are refused as invalid_request"),
    check("pool_block_unbound_callers_refused", "pool_block: consumer, project-scoped, scope-stamped, and delegated callers are refused account_not_authorized, and so is a runner without pool_block_runner"),
    check("pool_block_runner_no_proof", "pool_block_runner: a runner on its own binding gets the strict no-proof response for an empty catalog"),
    check("head_choices_valid", "head_choices: check_head_choices validates sorting, uniqueness and default_variant without prescribing provider listing policy"),
    check("head_choices_runner_routes", "head_choices: every listed pair belongs to the named runner's route_keys"),
    check("head_choices_non_starting_empty", "head_choices: starts_sessions false answers empty models"),
    check("head_choices_billing_valid", "head_choices: decoding rejects billing outside subscription/per_token as malformed"),
    check("head_choices_absent_program", "head_choices: a program that the runner names absent gives its reason before any other; without a harness only when no program can run, and an unknown word gives none"),
    check("consumer_models_valid", "consumer_models: check_consumer_models validates echo, ordering, uniqueness and finite scores; decoding checks billing"),
    check("consumer_models_unknown_consumer", "consumer_models: an unknown consumer gets unknown_consumer naming consumer"),
    check("media_choices_valid", "media_choices: the answer echoes consumer and kind, is bytewise sorted with unique engine pairs, and decodes with closed billing"),
    check("media_choices_unknown_member_refused", "media_choices: an unknown request member is refused invalid_request naming that member"),
    check("pinnable_models_valid", "pinnable_models: check_pinnable_models validates the echo, page size, halves, unique pairs, options and causes"),
    check("pinnable_models_unknown_consumer", "pinnable_models: an unknown consumer gets unknown_consumer naming consumer"),
    check("pinnable_models_unknown_member_refused", "pinnable_models: an unknown project member, even null, is refused by field"),
    check("pinnable_models_bad_query_refused", "pinnable_models: malformed queries are refused by field"),
    check("pinnable_models_bad_limit_refused", "pinnable_models: invalid limits are refused by field"),
    check("pinnable_models_query_matches", "pinnable_models: the query finds a known match and returns no non-matching rows"),
    check("pinnable_models_without_query", "pinnable_models: no query or a blank query lists usable pins but no blocked model"),
    check("pinnable_models_paging", "pinnable_models: small pages, including a changed limit, give every pair once in large-page order; retry once on a stale cursor"),
    check("pinnable_models_cursor_query_refused", "pinnable_models: a cursor used with another query is refused by field"),
    check("pinnable_models_select_agreement", "pinnable_models: the first page agrees with the least-demanding select for each pin, including the code and detail for a cooled model"),
    check("pinnable_models_read_only", "pinnable_models: a read does not change select or leave observable account or spending effects"),
    check("report_usage_run_id_repeat_accepted", "report_usage_run_id: different runs and a repeated decision/run pair with changed usage are accepted"),
    check("report_usage_run_id_overlong_refused", "report_usage_run_id: a 129-character id is invalid_request naming usage.run_id"),
    check("pin_slot_configured_pinned", "select_pin_slot: a configured slot answers pinned on its configured route"),
    check("pin_slot_unknown_unavailable", "select_pin_slot: an unknown slot is pin_unavailable naming the slot with unknown_slot"),
    check("undeclared_pin_slot_refused", "without select_pin_slot: pin_slot is refused by name"),
    check("available_routes_honoured", "select_available_routes: the answered route is among available_routes"),
    check("available_routes_empty_refused", "select_available_routes: an empty list is refused by name"),
    check("undeclared_available_routes_refused", "without select_available_routes: available_routes is refused by name"),
    check("prefer_prompt_cache_accepted", "select_prefer_prompt_cache: a request with the preference answers and passes check_answer"),
    check("undeclared_prefer_prompt_cache_refused", "without select_prefer_prompt_cache: prefer_prompt_cache is refused by name"),
    check("settings_unresolved_selects", "select_settings: an unconfigured project selects with project_settings unresolved"),
    check("settings_unknown_member_refused", "select_settings: an unknown settings member is refused by field path"),
    check("undeclared_settings_refused", "without select_settings: settings is refused by name"),
    check("backoff_with_admission_accepted", "observe_backoff: transient_backoff with retry_at_ms and an admission answers"),
    check("backoff_missing_retry_refused", "observe_backoff: transient_backoff without retry_at_ms is refused by name"),
    check("observe_credential_refused_requires_backoff", "observe_credential_refused: describe also declares observe_backoff"),
    check("credential_refused_blocks_credential", "observe_credential_refused: a refused credential is not admitted again, across runners and models"),
    check("credential_refused_retry_at_ms_refused", "observe_credential_refused: retry_at_ms is refused by name"),
    check("model_retired_blocks_route", "observe_model_retired: a matching report blocks the route in selection"),
    check("model_retired_mismatched_route", "observe_model_retired: a different provider or model does not block the route"),
    check("model_retired_unbound", "observe_model_retired: a report without a matching admission does not block the route"),
    check("model_retired_duplicate", "observe_model_retired: replaying an event returns its first observation id and does nothing"),
    check("model_retired_missing_admission_id", "observe_model_retired: admission_id is required"),
    check("model_retired_missing_provider", "observe_model_retired: provider is required"),
    check("model_retired_missing_model", "observe_model_retired: model is required"),
    check("model_retired_missing_provider_code", "observe_model_retired: provider_code is required"),
    check("model_retired_retry_at_ms_refused", "observe_model_retired: retry_at_ms is refused by name"),
    check("model_retired_decision_owner_refused", "observe_model_retired: a decision owner cannot report retirement"),
    check("undeclared_observe_decision_id_refused", "without observe_backoff: decision_id is refused by name"),
    check("undeclared_observe_retry_at_ms_refused", "without observe_backoff: retry_at_ms is refused by name"),
    check("undeclared_observe_provider_code_refused", "without observe_backoff: provider_code is refused by name"),
    check("account_for_tier_available", "account_for records fast and pins an account whose plan includes it"),
    check("account_for_tier_fallback", "account_for steps ultrafast down to fast then standard, recording each choice"),
    check("account_for_tier_undeclared", "a caller sends no tier to a non-declaring router and receives standard admission"),
    check("warm_credential_fresh_honoured", "a fresh conversation honours an eligible hint and keeps it as affinity"),
    check("warm_credential_hard_filter_ignored", "a hint excluded by candidates is ignored without refusal"),
    check("warm_credential_unknown_ignored", "an unknown credential hint is ignored without refusal"),
    check("warm_credential_existing_affinity", "a hint never moves an existing conversation affinity"),
    check("warm_credential_admission_conflict", "changing a hint under the same admission id is admission_conflict"),
    check("warm_credential_non_admit_refused", "warm_credential outside admit is invalid_request naming warm_credential"),
    check("warm_credential_undeclared_refused", "without account_warm_credential the member is refused by name"),
    check("fork_of_parent_account", "a fork keeps its parent's exact account and credential despite a better sibling, and establishes affinity"),
    check("fork_of_blocked_parent", "a blocked parent refuses account_hold with the fork reason and never falls back"),
    check("fork_of_unknown_retry", "a parent with no known retry time refuses a timed hold to recheck within fifteen minutes"),
    check("fork_of_private_parent", "unknown and other-principal parents receive identical invalid_request naming fork_of"),
    check("fork_of_excludes_requested_account", "fork_of with requested_account is invalid_request naming fork_of"),
    check("fork_of_excludes_warm_credential", "fork_of with warm_credential is invalid_request naming fork_of"),
    check("fork_of_excludes_parent_conversation_key", "fork_of with parent_conversation_key is invalid_request naming fork_of"),
    check("fork_of_excludes_candidates", "fork_of with candidates is invalid_request naming fork_of"),
    check("fork_of_non_admit_refused", "fork_of outside admit is invalid_request naming fork_of"),
    check("fork_of_admission_conflict", "changing fork_of under the same admission id is admission_conflict"),
    check("fork_of_undeclared_refused", "without account_fork_of the member is refused by name"),
    check("continue_credit_window_refused", "account_continue: credit is refused by exhausted.limit_window; a credit wall never triggers continuation"),
    check("spend_check_only_opted_in", "an unanswered spending check refuses only a route that named spend-check-wait/v1 and account-final-on-resume/v1"),
    check("key_search_admits_second", "admission tries the next key only after the first key's own limit, always with strict placement and without a card"),
    check("key_search_exhaustion", "all keys full reports exhaustion only to an opted-in caller and may open only one card"),
    check("key_search_raised_second", "the same admission gets the second key after its limit was raised"),
    check("key_search_wider_limit", "a wider limit stops the search and is named by a no-card refusal; a card question uses the key the wider limit refused"),
    check("key_search_another_key_limit", "a refusal naming another key's limit is not the asked key's own limit"),
    check("key_search_pinned", "an account pin is not left for an eligible second key"),
    check("key_search_lost_answer", "after restart, repeat the unanswered budget question before looking for another key"),
    check("key_search_older_owner", "an owner without strict placement is never asked to search"),
    check("key_search_provisional", "another key's provisional admission opens no card and does not change affinity; an intervening pin wins"),
    check("key_search_unknown_or_foreign_admission", "unknown admission is no_other_key, while an admission of another conversation is refused by field"),
    check("key_search_full_list", "a complete 64-key list yields no_other_key with known exhaustion, no hold and no card"),
    check("key_search_repeat_after_prior_end", "a recorded provisional grant is replayed even after the earlier admission ends"),
    check("account_first_step_price", "the hold reports the amount of a question with strict_placement, which covers at least the input at its known rates"),
    check("account_first_step_repeat", "a repeat keeps the first-step amount, and changing the input size conflicts"),
    check("account_first_step_run", "only an owner that can approve a run gets the attested runner and run id"),
    check("account_first_step_whole_run", "a whole-run estimate does not carry a first-step amount or an approval run"),
    check("account_first_step_unpriced", "a placement without a price does not carry a first-step amount"),
    check("account_first_step_undeclared", "a router without first-step pricing refuses the three members by name"),
    check("nothing_extra_select", "restricted selection echoes cost and leaves out pay-per-use and paid overage routes"),
    check("nothing_extra_admission", "direct and decision-bound admission never use pay-per-use or paid credits; only the direct request receives an echo"),
    check("nothing_extra_renewal", "renewal keeps the restriction when only an expected pin identifies it"),
    check("nothing_extra_continuation", "continuation keeps the restriction and cannot offer a spare that pays beyond the plan"),
    check("nothing_extra_restart", "a restricted decision still cannot allocate paid credits after a router restart"),
    check("nothing_extra_unknown_decision", "an unknown decision never gives an unrestricted admission"),
    check("nothing_extra_pinned", "a pin that costs extra is refused even when pin_fallback is route"),
    check("nothing_extra_panel", "every selected or estimated seat honors the restriction; inadequate seats give ordinary shortfall"),
    check("spend_check_admission_not_recorded", "the untimed no-detail refusal grants and records nothing; the same admission id succeeds after recovery"),
    check("spend_check_continuation_not_recorded", "a continuation gets an error, not a stored first answer; the same selection id gets an offer after recovery"),
    check("continue_account_decision_preserves_route", "account_continue: a select-less admission's account decision offers a spare with unchanged provider, model and auth method"),
    check("continue_account_decision_wrong_admission_refused", "account_continue: another admission's account decision refuses unknown_decision, while the same admission's account decision offers a spare"),
    check("continue_account_decision_chain", "account_continue: a second continuation accepts the first offered account decision under the original admission and preserves provider, model and auth method"),
    check("continue_signed_out", "account_continue_signed_out: on the same owner route, offer a compatible spare, exclude the signed-out credential from fresh admissions, and hold or refuse without a spare; owner-scope equality is not inspectable"),
    check("continue_signed_out_undeclared_refuses_window", "without account_continue_signed_out but with account_continue: signed_out is invalid_request naming exhausted.limit_window"),
    check("continue_billing_undeclared_refuses_window", "without account_continue_billing but with account_continue: billing_exhausted is invalid_request naming exhausted.limit_window"),
    check("continue_billing", "account_continue_billing: offer a compatible unheld key and replay the identical offer on a same-id retry"),
    check("continue_billing_chain", "account_continue_billing: continue from the offered decision to a third key, with no offer when both available keys ran empty"),
    check("continue_billing_never_returns", "account_continue_billing: never re-offer a refused key to the same run even after credit is restored"),
    check("continue_billing_without_another_key", "account_continue_billing: with only a subscription sign-in left, hold without until_ms or refuse"),
    check("continue_billing_asks_for_the_new_key", "account_continue_billing: ask the budget owner about the new key and never offer it on a denial or an unanswered spending question"),
    check("continue_offer_excludes_exhausted_account", "account_continue: an offer never names the exhausted account while no later reading shows a reset"),
    check("continue_offer_after_usage_reset", "account_continue: only a reading taken after the refusal, at most half used, may bring the exhausted account back into an offer"),
    check("continue_offer_preserves_provider", "account_continue: the offered credential has the previous provider"),
    check("continue_offer_preserves_auth_method", "account_continue: the offered credential has the previous auth method"),
    check("continue_offer_preserves_model", "account_continue: the offered credential is eligible for the previous model"),
    check("continue_offer_excludes_known_hold", "account_continue: an account under a known hold for the relevant window or pool is not offered; the check blocks a whole account"),
    check("continue_same_id_returns_identical_offer", "account_continue: retrying the same selection id returns the identical offer"),
    check("continue_changed_question_refused_by_selection_id", "account_continue: a reused selection id with a changed parsed question is invalid_request naming selection_id; the first answer stands"),
    check("continue_hold_unknown_until_stays_unknown", "account_continue: a hold with unknown reset omits until_ms, never substitutes now"),
    check("continue_undeclared_group_refuses_mode", "without account_continue: continue is invalid_request naming mode"),
    check("spending_unsettled_opt_in", "both route words are required for a spending wait and to echo a choice"),
    check("spending_unsettled_admission", "admission forwards the delay without passing over the account or recording a decision, then grants the same choice on allow"),
    check("spending_unsettled_continuation", "continuation keeps no first answer and offers the same choice on allow"),
    check("spending_unsettled_changed_choice", "a different choice never reaches the budget owner and cannot be granted"),
    check("spending_unsettled_unanswered_choice", "silence cannot grant a retry with a choice"),
    check("service_tier_eligible_account", "service_tier: decision admission uses an eligible account and records its non-standard tier with or without a repeated request tier"),
    check("service_tier_fallback_order", "service_tier: ultrafast falls back to fast then standard, recording service_tier_chosen"),
    check("service_tier_absent_is_standard", "service_tier: an absent tier, with no tier settings for the consumer, means standard"),
    check("service_tier_report_members_accepted", "service_tier: a declaring router accepts both tier members in report usage"),
    check("parent_account_preference", "an eligible account other than the parent's is preferred"),
    check("parent_account_fallback", "the parent's account is used when it is the only eligible one"),
    check("account_for_candidates_disjoint", "disjoint runner candidates are permanently account_unservable with the offered and eligible credential ids"),
    check("eligibility_never_holds_or_exhausts", "a model eligibility report never holds or exhausts the account for another model"),
    check("unknown_pool_accepted", "unseen well-formed pools are accepted in account_for, account_observe and report"),
    check("malformed_pool_refused_by_field", "malformed pools are invalid_request with detail.field pool on all three ops"),
    check("pool_body_admission_conflict", "changing pool under a reused admission_id is admission_conflict"),
    check("parent_body_admission_conflict", "changing parent_conversation_key under a reused admission_id is admission_conflict"),
    check("new_report_members_conflict", "changing pool, eligibility, request_input_tokens or usage under a reused decision_id is report_conflict"),
    check(
        "describe_lists_consumers_and_fields",
        "role.describe names routing version 1 and every required op and requirement field, and lists exactly the configured consumers, each with its priced_only",
    ),
    check(
        "unknown_requirement_refused_by_name",
        "a select whose requirements carry a member the provider does not read (gpu_count) is refused invalid_requirements with detail.field gpu_count, never answered",
    ),
    check(
        "unknown_consumer_refused",
        "a select for a consumer id the provider is not configured with is refused unknown_consumer naming it",
    ),
    check(
        "exclude_honoured",
        "a select that excludes the route key the provider otherwise answers is answered with another route",
    ),
    check(
        "declared_consumer_owner_uses_default",
        "a declaring module is admitted for its catalog-declared consumer; an omitted output floor uses the declared default, and an explicit request floor overrides it",
    ),
    check(
        "declared_consumer_scope_owner_admitted",
        "a third-party caller carrying a daemon-stamped scope owned by the declaring module is admitted for that module's declared consumer",
    ),
    check(
        "declared_consumer_non_owner_refused",
        "a third-party caller without the declaring module's scope, unscoped or carrying its own scope, is refused terminal consumer_not_owned naming the consumer",
    ),
    check(
        "operator_config_overrides_declared_default",
        "operator demand overrides both request demand and the declared default, even when those would rule out the explicitly pinned model",
    ),
    check(
        "declared_consumer_unverified_entry_ignored",
        "an unverified catalog declaration grants no name or defaults; configuration-only names remain usable by any caller, and a verified owner wins regardless of catalog order",
    ),
    check(
        "declared_consumer_conflict_refused",
        "two verified declarers of the same name are both refused terminal consumer_not_owned naming the consumer, and role.describe omits the name even when it is configured",
    ),
    check(
        "runners_honoured",
        "a select whose runners list only the runner the provider does not otherwise answer is answered on that runner",
    ),
    check(
        "timed_refusals_carry_reset_at_ms",
        "a pin on a cooled-down route is pin_unavailable reason cooldown with a future reset_at_ms; a pin on an unknown model is pin_unavailable reason unknown_model with no reset_at_ms; when every route is cooling down a select is no_route reason quota_or_cooldown with a future reset_at_ms",
    ),
    check(
        "scope_comes_from_route_stamp",
        "a per-project pin applies to a select on a route bound to that project, and not to one on an unscoped route or a route bound to another project, even when the body names the pinned project",
    ),
    check(
        "report_from_other_principal_unknown_decision",
        "a report on a decision from a principal other than the one that selected it is unknown_decision, the same refusal as for a decision that never existed, and the selecting principal can still report it",
    ),
    check(
        "repeated_report_returns_first_answer",
        "the same report body sent again returns exactly the first answer",
    ),
    check(
        "different_report_is_report_conflict",
        "a report with a different outcome after the first is report_conflict",
    ),
    check(
        "affinity_holds_until_failure_report",
        "a select with an affinity key keeps the previous decision's route for that key, and after a failure report on that decision the next select with the key is answered with another route",
    ),
    check(
        "answer_carries_limits_and_future_expiry",
        "an answer carries a decision_id, the catalog's context_window and max_output_tokens for the answered model, a runner that runs it, an expires_at_ms in the future, and a non-empty explanation of at most 200 characters",
    ),
    check(
        "account_for_idempotent_on_admission_id",
        "route.account_for sent again with the same admission_id and body returns exactly the first answer",
    ),
    check(
        "account_for_different_body_admission_conflict",
        "route.account_for with a used admission_id and a different body is admission_conflict",
    ),
    check(
        "account_for_foreign_decision_unknown",
        "route.account_for with a decision_id from another runner, or for another model than the decision's, is unknown_decision, the same refusal as for a decision that never existed; from the decision's runner and for its model it is honoured",
    ),
    check(
        "account_observe_idempotent_per_event_id",
        "route.account_observe sent twice with one event_id answers duplicate false then duplicate true, with the same observation id",
    ),
    check(
        "account_observe_credit_without_reset_accepted",
        "route.account_observe accepts account_limit_exhausted with limit_window credit and no reset evidence or retry hint",
    ),
    check(
        "tool_capabilities_matched_by_tag",
        "a select requiring a tool capability tag is answered on the runner that reaches a tool provider serving it, and a select listing a tool provider's module name as a tag is no_route",
    ),
    check(
        "harness_only_when_declared",
        "runner.harness is never invented for a runner that declared none, and is not dropped for one declaring a default",
    ),
    check("requested_harness_is_hosted_and_echoed", "select_harness: only a runner listing the requested program answers, echoing it; an unhosted program is no_route harness_unavailable"),
    check("select_harness_capabilities_matched", "select_harness_capabilities: explicit names plus inferred one_off/output_cap are required on one runner/harness pair; unknown names refuse by path and no pair reports every missing name"),
    check("undeclared_select_harness_capabilities_refused", "without select_harness_capabilities: harness_capabilities is invalid_requirements naming the requirement field"),
    check("harness_limits_invalid_falls_back", "a refused harness_limits member leaves every harness selectable with runner-level values"),
    check("unrequested_harness_uses_declaration", "without harness, answer the declared default, else singleton, else omit it without filtering candidates"),
    check("non_starting_runner_never_selected", "starts_sessions false runners never answer select, with or without harness"),
    check("undeclared_harness_group_refuses_member", "a provider without select_harness refuses harness as invalid_request naming the field"),
    check(
        "hold_answers_blocked_entry_within_limits",
        "select_hold_control: a ladder entry whose accounts are all blocked, with a reset within both hold_when_reset_within and max_hold, is answered, and the runner then holds at account_for",
    ),
    check(
        "hold_moves_when_reset_beyond_window",
        "select_hold_control: a blocked entry whose reset is further away than hold_when_reset_within, though within max_hold, is moved past to the next entry",
    ),
    check(
        "hold_moves_when_reset_unknown",
        "select_hold_control: a blocked entry whose reset is unknown is moved past to the next entry",
    ),
    check(
        "hold_moves_beyond_caller_cap",
        "select_hold_control: a blocked entry whose reset is within max_hold but beyond the request's smaller hold_wait_max_s is moved past to the next entry",
    ),
    check(
        "hold_ok_false_moves_to_usable_entry",
        "select_hold_control: with hold_ok false, a blocked entry that would be held is moved past to a later entry usable now",
    ),
    check(
        "hold_ok_false_falls_back_to_soonest_entry",
        "select_hold_control: with hold_ok false and no entry usable now, the blocked entry whose reset is soonest within the limit is answered, not the first in ladder order",
    ),
    check(
        "hold_nothing_within_limit_accounts_blocked",
        "select_hold_control: when every entry is blocked and none resets within the limit, select is no_route accounts_blocked with a recheck from now through the earliest known reset (one-second upper tolerance), and without reset_at_ms when no reset is known",
    ),
    check(
        "hold_demand_mode_skips_blocked_model",
        "select_hold_control: a demand-mode consumer's model whose accounts are all blocked is skipped for the next adequate one, even with its reset within both limits",
    ),
    check(
        "hold_account_for_applies_recorded_cap",
        "select_hold_control: account_for naming a decision holds only within the cap that decision's select recorded; the same wait without the decision is account_hold",
    ),
    check(
        "pin_fallback_routes_and_labels",
        "an unservable pin with pin_fallback route is answered with pin_outcome fell_back and detail pin_reason, and a servable pin with fallback is answered pinned; without fallback it is pin_unavailable",
    ),
    check(
        "report_reset_fences_only_decision_route_and_account",
        "a failed report with a future reset fences only that decision's route on that decision's account until the reset, never other routes, accounts or providers",
    ),
    check(
        "report_past_reset_fences_nothing_and_is_recorded",
        "a failed report with a past reset is recorded as a failure with no fence, never refused for being in the past",
    ),
    check(
        "report_reset_capped_at_24h",
        "a caller-supplied reset further than 24 hours away is capped at 24 hours from now",
    ),
    check(
        "prefer_prefers_listed_adequate_route",
        "select_prefer: among the routes the provider would already answer, a listed adequate one is answered in list order",
    ),
    check(
        "prefer_never_admits_inadequate_route",
        "select_prefer: a listed route the request would not otherwise get is never admitted",
    ),
    check("undeclared_prefer_group_refuses_member", "a provider without select_prefer refuses prefer as invalid_request naming the field"),
    check(
        "report_usage_strict",
        "a report usage with a negative or over-limit count or an unknown member is invalid_request naming usage",
    ),
    check(
        "exclude_providers_answers_another_provider",
        "select_exclude_providers: a select excluding the provider of the route it is otherwise answered is answered with a route from another provider",
    ),
    check(
        "exclude_providers_every_provider_no_route",
        "select_exclude_providers: a select excluding every provider is refused no_route, with the reason and reset_at_ms of a select excluding every route key",
    ),
    check("undeclared_exclude_providers_group_refuses_member", "a provider without select_exclude_providers refuses exclude_providers as invalid_request naming the field"),
    check("select_pin_origin_enrolled", "select_pin_origin: an enrolled caller's user pin bypasses only the subscription reserve"),
    check("select_pin_origin_unenrolled", "select_pin_origin: other callers' valid markers are ignored, not refused as invalid requests"),
    check("select_pin_origin_without_pin", "select_pin_origin: an origin without pin is refused by field"),
    check("select_pin_origin_unknown", "select_pin_origin: an unknown origin is refused by field"),
    check(
        "task_ref_never_changes_selection",
        "select_task_ref: the same select with and without task_ref answers the same route",
    ),
    check(
        "invalid_task_ref_refused_by_name",
        "select_task_ref: an invalid task_ref is refused as invalid_request naming task_ref",
    ),
    check("questions_requirement_honoured", "question limits admit a model at the served limit and refuse when no model meets it; not applicable without the requirement or model-input fixture hook"),
    check("max_cost_usd_requirement_honoured", "an input-cost cap admits equality, refuses over-cap prices, and excludes unstated input prices; not applicable without the requirements or model-input fixture hook"),
];

/// Where the kit checks less than the contract says, and why. Every report
/// prints these.
pub const NARROWINGS: &[&str] = &[
    "pinnable_models: cursor binding is checked against a different query, not a catalog, consumer, project or admission change. First-page select comparison uses a long cooldown, not recovery probes or saved resets; the kit does not verify each variant/tier combination, catalog-paired IDs or the router's ranking policy. The read-only check can compare public account state and existing adapter counters or spending questions when exposed, not private usage totals, provider calls or learning.",
    "placement_*: health-warning text, settings-file placement overrides, real one_off/fork_answer/output_cap/submit_tool/final_text/plans execution, catalog context-tier resolution, pressure-derived pricing, and internal scoring/cooldown counters are not inspected. Attempt safety is observed through nondefault affinity; price fixtures supply list rates, not live catalog or billing data. Numeric iq-to-catalog mapping remains provider policy, so explicit-value precedence is pinned by contract helper tests rather than a required route at iq 100.",
    "Warm credential checks use candidates as one hard filter and observe resulting admissions and affinity. Internal rejection records, reserve counts, explicit-pin priority and other hard-filter or quota conditions are not inspected.",
    "Fork checks observe exact allocation, affinity, whole-account refusal-backed holds, principal privacy, exclusions and replay. The better-sibling case is NotApplicable if a fresh admission also chooses the busy parent's account, so it never passes without a scoring control. One-hour parent retention, expired/refused/other-provider parents, sign-in and pool-specific blocks, grant-list independence, reserve exemption and fork concurrency/head-turn accounting are not independently exercised.",
    "engine_reports: attested owner admission is checked, but rolling speed-window retention, latency inspection and realtime filtering are provider policy and are not observable through these hooks",
    "select_engine: malformed slot health diagnostics, retained consumer attribution and scope isolation are not inspected. Remote reachability is exercised with a cooldown, not separate backoff, quota or recorded-failure fixtures. Accuracy and cost are supplied fixture units, not real billing or engine measurements.",
    "select_media_preferred: ignored entries are observed through selection; what the router shows on health, and that a removed or repeated entry is only a note there, is not inspected. The pause of a listed engine is a cooldown set through cool_down, not real repeated failures, and backoff or a recorded failure on a local engine's route has no hook. The dollar-cap rule is the caller's.",
    "report_usage_run_id: the hooks expose no usage counts, so the kit checks acceptance of distinct runs and repeated pairs with changed usage, not deduplicated totals",
    "consumer_models: the kit checks answer shape and unknown consumers, not stored score/exclusion policy or ownership admission; head_choices billing is checked by decoding, not billing policy or pin_only selection",
    "head_choices: no hook makes the vault withhold a group of keys, so keys_withheld and its categories are checked only as check_head_choices checks every answer. A router that names no reason for an absent program is not held to the program reasons.",
    "account_release: no hook sets a spending limit, so neither the withdrawal of a card nor the return of a budget hold is checked, and neither is card: \"never\" on route.account_for. Whether the place is freed is seen only with account_head_turn, whose hook limits an account to one place.",
    "media_choices: the kit checks request strictness and answer shape, not ownership admission, unknown-kind behavior, engine eligibility, catalog provenance or pin availability. An empty list passes the answer check.",
    "pool_block: the kit exercises the unscoped coordination binding and unauthorized caller/scope stamps. Raw duplicate params are tested by the wire crate because the kit sends JSON values. Provider tests must cover non-own claims and helper or relay provenance, fresh authoritative evidence across all paths and billing tiers, sticky paths and due probes, incomplete or stale evidence, and the absence of selections, admissions, reservations, probes, spending calls and state changes. For pool_block_runner they must cover a runner that isn't enrolled, the reset time and its window in a blocked answer, and that Agent Coordination never gets them.",
    "report_outcomes: the availability and affinity effects of the four added outcomes are unobservable; covered by contract vectors and Outcome::effect unit tests",
    "observe_backoff: the fence a transient_backoff observation sets and the decision-owner authorization arm are unobservable with these hooks",
    "select_prefer_prompt_cache: acceptance is checked, not internal tie-breaking",
    "head_choices: fixture models have no variants; variant rules are covered by check_head_choices unit tests",
    "select_panel: modalities are not visible in an answer",
    "Continuation checks use seeded credential/provider/auth/model facts and whole-account holds to test exclusion of accounts held for the relevant window or pool. They compare complete same-id offers and reject changed parsed questions without replacing the first answer, but cannot count internal reservations, inspect decision ancestry/pricing or exhaustion persistence, advance expiry, verify owner-scope isolation, or observe runner durability, frozen session plans, tools and renderers. Terminal refusal policy, transport retries and pool/window-specific holds are not exercised.",
    "No fixture holds a saved reset, so the kit never requires a wait for one. It accepts that wait from a head turn on a full account, but does not check the 60-second limit, that somebody waits for the reset, or that background work never causes one.",
    "priced_only is checked only as role.describe states it; the kit does not check that a priced_only consumer is never answered with a subscription route.",
    "Tool provider reachability is configured for every project at once, so the kit does not check that reachability is read for the scoped project.",
    "Affinity is checked with one failure outcome (failed); the other failure outcomes, and the rule that a cancelled or completed report keeps the preference, are not checked.",
    "account_observe idempotency is checked for one runner; the kit does not check that another runner's equal event_id is a separate event.",
    "Credit checks cover observation acceptance without reset evidence and refusal as a continuation window, not the one-hour fence cap, single probe, quota-reading isolation, or continued credential validity.",
    "The kit does not check that the runner ops refuse a caller that is not a runner module, nor the account_for refusals other than admission_conflict, unknown_decision, fork-parent account_hold and invalid_request for malformed pools, fork references/modes/exclusions (field: fork_of), non-admit or undeclared warm hints (field: warm_credential), undeclared continuation mode (field: mode), credit continuation windows (field: exhausted.limit_window), and a changed continuation question under a reused selection id (field: selection_id).",
    "Eligibility is checked with model scope and another model on the same account. Account scope cannot distinguish a legitimate account-wide eligibility fence from an incorrect exhaustion/hold with the current hooks, so that distinction is not checked.",
    "Parent preference and fallback are checked on fresh admit requests; priority against an existing child pin, requested_account, renew or reassign is not checked.",
    "Pool isolation, disabled-window omission by runners, and request-size fencing policy are not exercised by the current catalog and provider hooks; vectors check the wire members only.",
    "Declaration precedence is checked with max_output_tokens only; the other demand fields are not independently checked for precedence.",
    "The consumer-declaration checks do not check invalid catalog declarations or provider health reports for invalid, unverified or conflicting entries.",
    "requirements other than tool_capabilities, harness_capabilities, the declared max_output_tokens floor, questions and max_cost_usd are not checked against the catalog beyond what every check's answer must meet. The new input checks use supplied model facts, not real token estimation or billing.",
    "Holds are checked with whole-account blocks set through a hook, on ladders of two entries; the operator max_hold limit alone, variants as separate entries, the metered-fallback rule and pooled windows are not checked, and the hold_ok true path past every entry is checked only through hold_ok false.",
    "When account_for holds only within a decision's recorded cap, the kit checks that a wait beyond it is refused with some code other than account_hold; it does not check which.",
    "exclude_providers is checked on demand-mode selects with no pin and nothing cooling down: a pin on an excluded provider, its pin fallback, its interaction with prefer and ladders, and the no_route comparison with a timed cause are not checked.",
    "task_ref selection neutrality is checked on a fresh demand-mode select; stored attribution, per-task cost profiles, retention and non-disclosure to other callers are not inspected by the kit.",
];

/// How one check ended.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckOutcome {
    Passed,
    Failed {
        reason: String,
    },
    /// The check is inapplicable to the provider's declared groups: serving
    /// rules need the group, while undeclared-group refusal checks need its
    /// absence. Either kind of skipped check leaves the verdict a pass.
    NotApplicable {
        reason: String,
    },
}

/// One check's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckReport {
    pub check: &'static str,
    pub outcome: CheckOutcome,
}

/// The run's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuiteVerdict {
    /// No check failed. Checks skipped because a group is absent or because
    /// it is present (for undeclared-group refusal checks) do not change this.
    Passed,
    Failed {
        reasons: Vec<String>,
    },
}

/// What a run found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteReport {
    pub checks: Vec<CheckReport>,
    pub verdict: SuiteVerdict,
}

impl SuiteReport {
    /// The outcome of the check named `name`.
    pub fn outcome(&self, name: &str) -> Option<&CheckOutcome> {
        self.checks
            .iter()
            .find(|report| report.check == name)
            .map(|report| &report.outcome)
    }

    /// The names of the checks that failed, in run order.
    pub fn failing(&self) -> Vec<&'static str> {
        self.checks
            .iter()
            .filter(|report| matches!(report.outcome, CheckOutcome::Failed { .. }))
            .map(|report| report.check)
            .collect()
    }

    /// The names of the checks that were not applicable, in run order.
    pub fn not_applicable(&self) -> Vec<&'static str> {
        self.checks
            .iter()
            .filter(|report| matches!(report.outcome, CheckOutcome::NotApplicable { .. }))
            .map(|report| report.check)
            .collect()
    }

    /// The report as text, one line per check, then the narrowings and the
    /// verdict.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for report in &self.checks {
            let line = match &report.outcome {
                CheckOutcome::Passed => format!("PASS {}", report.check),
                CheckOutcome::Failed { reason } => format!("FAIL {}: {reason}", report.check),
                CheckOutcome::NotApplicable { reason } => {
                    format!("N/A  {}: {reason}", report.check)
                }
            };
            out.push_str(&line);
            out.push('\n');
        }
        for narrowing in NARROWINGS {
            out.push_str(&format!("NARROWED {narrowing}\n"));
        }
        let verdict = match &self.verdict {
            SuiteVerdict::Passed => "passed".to_owned(),
            SuiteVerdict::Failed { reasons } => format!("failed: {}", reasons.join("; ")),
        };
        out.push_str(&format!("VERDICT {verdict}\n"));
        out
    }
}
