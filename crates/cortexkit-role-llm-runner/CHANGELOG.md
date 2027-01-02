# Changelog

## 0.10.141

- Add host code `display::host_codes::ASKED_FOR_VISIBLE_OUTPUT` (`asked_for_visible_output`)
  with `ASKED_FOR_VISIBLE_OUTPUT_TEXT`: OpenCode 2's request for an answer after a reply
  without visible text (§4.7).

## 0.10.140

- Add host code `display::host_codes::UNANSWERED_FILLER` (`unanswered_filler`) with
  `UNANSWERED_FILLER_TEXT`: a reply that the host wrote itself in place of an answer
  (§4.7). Readers show nothing for it.
- Add host code `display::host_codes::REQUEST_REFUSED` (`request_refused`): the
  host's text for a model request that was refused (§4.7).

## 0.10.139

- `seal_blocked`: only a chat that could still move whole never has it. A runner that offers only moves with sealed parts says it for a chat before its first move, too (`sealed_history.blocked`).

## 0.10.138

- `session.head` may carry `seal_blocked: {reason, message?}`: this chat can't change its program now, for a cause that time alone doesn't end, so that an app says so before the press. Optional, without a capability; absent promises nothing (`sealed_history.blocked`, §9.31.3).
- The reasons of `sealed_history_unavailable` are listed for the first time, as lasting and passing ones (`sealed_history.reasons`, `sealed::unavailable_reasons`). The sample refusal names `unsupported` in place of a word that no runner answers.

## 0.10.137

- `app_readers::admit` admits a plan's readers to every operation that is admitted like a read of the session: `session.outline`, `session.media_read`, `session.output_refs`, `session.output_ref_read`, `session.kept_parts`, `session.kept_part_file` and `session.kept_part_read` answered `false` for everybody, the owner included. `app_readers::SESSION_READS` is the list (§9.19).
- `session.outline` says `role: "tool"` for a `user` message that holds nothing but results of calls, as sealed history does, so that `select {roles: ["user"]}` finds people's messages in Claude Code, too. `outline::message` does it; rows keep their role.

## 0.10.136

- §9: a queued send whose start routing refused ends `not_delivered` with `start_refused`, whose run error says whether waiting can help. `routing_refused` stays a word that readers know and that no runner writes any more.

## 0.10.135

- A stretch of `session.outline` says how many thoughts it holds (`thoughts`) and how many messages reached the chat from a module in it (`arrivals`), so that an app can sum up old work in one line. A listed message has `thoughts`, too. `outline::message` and `outline::Stretch` count them.

## 0.10.134

- `effective.absent_items` names the optional items that are absent from the plan in force after a refresh, also after an append. The top-level `absent_items` goes on describing the frozen prefix. `Baseline::absent_items_in_force` chooses the right list.
- Rust upgrade: a runner builds `EffectiveBaseline` with `EffectiveBaseline::new(generation, applied_by, manifest_digest)` and `.with_absent_items(items)` instead of a struct literal.

## 0.10.133

- §12.1 says what §9 has said since 0.10.82: a queued send that is refused at its own admission ends `not_delivered`, not `finished`.

## 0.10.132

- **For runners and apps:** a listed message of `session.outline` has `joined`, the number of sends that the host stored in it (§4.10). Its `sender` names only the first one, so a person's words could go unnoticed behind a module's message.

## 0.10.131

- **For runners and apps:** `session_outline` (§4.10) lists a chat's messages without their words, and can summarize stretches the app's selection leaves out. `session.read {ordinals}` then fetches exactly the messages the app wants to show. The `outline` module shares message derivation, selection and paging between indexed and on-demand readers.
- **For runners and apps:** with `sealed_first` (§9.31.6), `session.read` and `session.history` can take older messages from the seal without waiting for the harness. Their `sealed_through` says where that read starts using ordinary rows; `session.head` reports the border too.
- **For runners:** with `wait_for_account` (§9.35), a send that would otherwise start at once may be asked for once before it is stored. Only a definite refusal for a cause that can wait makes it wait, under a new id and the same `conversation_key`.

## 0.10.130

- **For runners and apps:** new opt-in group `subscribe_lanes` (§7.1): `session.subscribe {lanes: ["control"]}` sends stored messages, tool calls and runs without the live words, so that a module can keep every chat ready at little cost. `live::SubscribeLanes`, `LiveSubscribeRequest::with_lanes` and `LiveSubscribeRequest::wants_display`.

## 0.10.129

- **For runners and coordinators:** new opt-in group `kept_items` (§10.2) keeps an unchanged optional item's last answer when its provider gives no answer on refresh. With an explicit `refetch`, a runner instead refuses `fetch_unavailable` and the coordinator can retry the same plan. `capabilities::KEPT_ITEMS` requires `session_change` and adds no operation.
- **For runners and apps:** `session-read-direct/v1` (`SESSION_READ_DIRECT_CAPABILITY`) in a runner's manifest says that reading a chat never waits for its running turn and never slows it (§4.1). An app reads ahead only where it stands.

## 0.10.128

- **For runners:** with `decision_accounts_only`, a grant counts for the whole run and not only for its two-minute lease (§9.3.3), as the routing contract says. Contract text only.

## 0.10.127

- **For runners:** a hold that the runner places itself for another key has the new `admission_id` as its `request_id` (§9.41), because the budget owner matches a bill with its hold by that. Contract text only.
- **For coordinators and runners:** a store may name up to 512 formats in `sealed_history.formats` and `sealed_formats`, not only 64 (§9.31.1). Readers go first: take this version before a runner that you work with names a 65th.
- **For runners:** the name `reply-section-signs/v1` in those two lists says that an import keeps a reply's text, section signs included (§9.31.1). Contract text only.

## 0.10.126

- **For runners:** after a person's no to the cost of the first step, a send whose words are already in the runner's own history keeps its ordinary receipt, as with a host's history (§9.33). The run then says `nothing_ran: true`.

## 0.10.125

- **For runners and apps:** new opt-in group `kept_parts` (§9.44): an earlier part of a chat that can't be joined with it can be listed, saved as a document and deleted. New operations `session.kept_parts`, `session.kept_part_file`, `session.kept_part_read` and `session.kept_part_drop`, `HeadMeta::kept_parts`, and the module `kept_parts`.

## 0.10.124

- **For runners, owners and apps:** when a person answers no to the cost of a step, the run ends with `spend_limit_reached` and `limit.reason: "declined"` instead of waiting (§9.33). A send that never started ends `not_delivered` with the same detail, and nobody sends it again by itself.
- **For runners and apps:** a run's error says `nothing_ran: true` when no model request left the computer, and the head's `last_run_error` carries that and `spend_limit`. New: `RunError::nothing_ran`, `LastRunError::{spend_limit, nothing_ran}`.

## 0.10.123

- **For runners and owners:** while a changed plan still waits for its point, `session.adopt` succeeds with the plan that was accepted last, and with the one in effect, as a send does (§9.5). So a chat that was archived in between can be brought back. A kept reply that names another plan than its request isn't repeated. For a chat without a host session, such as an archived one, `harness.host_start` takes a new plan when the kept one can't be used any more (§9.5.1). New cases in `adopt.json`.

## 0.10.122

- §9.36: the answer to a new send may lack `send_awaits` when the runner has to start its program before it can ask; `session.send_status` and the event carry it as soon as the runner knows. Contract text only.

## 0.10.121

- §6.2: a person's stop withdraws a call held as `running` if the run still waits for it, but not a call already handed back. Contract text only.

## 0.10.120

- §6.2: `run.cancel` takes an optional `reason`. `person_stopped` (`run::cancel_reason::PERSON_STOPPED`, `RunCancelRequest::with_reason`) says that a person stopped the run; the runner passes it on in `tool.withdraw`, so the question that a call waits for closes. `session.stop_all`, a stop in a host's own window, and a person's own `interrupt` count the same without the member.
- §9.14: a runner may forget what it keeps of a deleted session from 30 days after the deletion on. Until then it answers `unknown_session` or `expired` as before.

## 0.10.119

- New refusal `harness_move_media_gone` (`errors::HARNESS_MOVE_MEDIA_GONE`, §9.29.5): a chat can change its program although a picture in it doesn't exist any more. The message keeps the reference, and the model is told in the picture's place that it is missing. The same holds for sealed parts (§9.31).
- §9.42: which end counts for the check of an answer. The finish reason decides only when it says that the reply was cut, refused, filtered or failed; an unknown reason and none at all are a natural end. Contract text only.

## 0.10.118

- §9.36: a new send may end at once when spending limits can't be checked because the Spending Tracker's database is damaged. A run in progress still pauses. Contract text only.

## 0.10.117

- New describe group `head_backup` (`head_backup::HeadBackup`, §9.43): `session.head` says when this computer doesn't back the chat's new messages up, since when and why. A chat can then show it where the person writes.

## 0.10.116

- Contract: a run that ends before it starts withdraws its open question about spending, too (section 6.2). For `answer_check`, the form in which an answer is delivered doesn't matter, and a shortened message still counts as the same one (section 9.42). No change to the types.

## 0.10.115

- New describe group `answer_check` (`answer_check::AnswerCheck`, §9.42): when a person's message got no answer through the tool that the plan names, the runner tells the model once and lets it go on in the same run. It never files a card and never waits. The stored reminder has the host code `answer_check`.

## 0.10.114

- New describe group `card_withdrawal` (`capabilities::CARD_WITHDRAWAL`, section 6.2): a runner that declares it withdraws the question about spending that a cancelled run leaves open, and goes on trying after a restart. Without it the card may stay until it's answered or expires. For every runner, a cancel doesn't wait for the card.
- Contract: under one `send_id`, another difference between two plans than the model may be refused `plan_drift` or `send_id_reuse` with `plan` (section 10.1).

## 0.10.113

- Contract: a message that goes to the present chat after `unknown_send` may carry an ID that the caller derives the same way every time (section 9.8). The exact repeat of the send that made a session gets its receipt also after a refresh of the plan (section 10.1). No change to the types.

## 0.10.112

- **For runners whose store can be restored:** a send of a head from before an exchange is looked up under its `session_ref` and under the Fonso of the chat, never only under the sender's stamp, and it's still found after one Fonso's chat was merged into another's (§9.8). Text only.

## 0.10.111

- **For runners whose store can be restored:** a person's command and a side question that left with an exchanged store are refused like a send, with the terminal `outcome_unknown` (§9.8). Text only.

## 0.10.110

- **For callers:** a message is repeated only at the runner that it was handed to, also when the chat has moved to another one since (§9.8). Text only.
- **For runners:** a Fonso's own chat is known by its stamped scope, never by an `agent_id` alone (§9.8). Text only.

## 0.10.109

- **For runners and callers:** `outcome_unknown` is a terminal refusal of a send whose receipt left with an exchanged store (§9.8, `errors::SEND_OUTCOME_UNKNOWN`). A caller uses a `send_id` once in a Fonso's own chat, across all its sessions.
- **For runners whose store can be restored:** the list of accepted sends knows a Fonso's own chat by the Fonso's id and any other session by its `session_ref`. An unreadable store still stops the exchange.

## 0.10.108

- **For runners and callers:** use `decision_accounts_only` to ensure a run under the caller's decision never pays with an account that routing did not grant for that run; require it before starting restricted work.
- **For runners:** advertise `other_key_at_limit` to continue a step on another key when routing supports it. Pass `keys_exhausted` through only to callers that name `spend-keys-exhausted/v1`.
- **For runners whose store can be restored from a backup:** a send that was accepted once is never delivered again after
  the store was exchanged; a list beside the store remembers it (§9.8). Text only.

## 0.10.107

- **For the source of a sealed move:** `size` beside `fits` in the answer of `harness_move.freeze` is the measured size of
  the last real request, so that the coordinator can tell a chat that is too large from one whose size nobody knows
  (§9.31.4). `FreezeSealedAnswer::with_size`. A chat without a view may count a request that carried none.
- **For both ends of a sealed move:** after an abort at the destination the same chat can be prepared again
  (`sealed_history.second_try`). Text only.
- **For runners with `follows_folder`:** a chat that had a folder and whose scope names none now waits until the person has
  chosen one, and a folder that came along from another computer never counts (§9.37). Text only.
- **For runners with `follows_folder`, and for scope owners:** a successful `session.head` on a route at a new epoch says
  that the runner counts with this epoch from then on, and that nothing is still starting in the old folder (§9.37).

## 0.10.106

- **For runners that take uploads:** an upload's ID lives as long as a send that names it, also when that send was
  refused or never delivered (§9.12). An app can then send the same message again without uploading its files again.
  Text only.
- **For runners with `billing_owner`, and for modules that open billed side chats:** when the link to the payer has
  ended, the chat's owner can still read a result and a receipt and close the chat, over a route without a scope
  (§9.40). Text only.
- **For runners that sent their harness's words in a read entry's `role`, and for readers of chats:** the neutral words
  go only to a consumer that names `session-neutral-roles/v1` on its route (`SESSION_NEUTRAL_ROLES_CAPABILITY`), so
  that updating one module alone hides no tool results.

## 0.10.105

- **For runners that choose accounts per model request:** when a pay-per-use key has no credit left, ask routing for
  another key of the same provider before ending the run with `billing_exhausted` (§12.1, routing §9.1.1). Text only.
- **For turns that end at a spending limit** (§9.33): a runner that doesn't know yet whether routing reads
  `card: "never"` asks first, and it says it again when the run changes its account. Without that, a summary or a
  nightly task could still file a card. Text only.

## 0.10.104

- **For runners:** `billing_owner` keeps a parent-billed session's original payer (`CONTRACT.md`, §9.40). Store the stamp's attribution with `BillingOwner`; a mismatch ends paid work with `billing_owner_changed`, while a parent scope that is not yet known can end the wait with retryable `scope_parent_pending`.

## 0.10.103

- **For runners:** `selected_turn` requires `queue` (§9.39). Check the ID before the recorded proof and the person's choice. Check the choice again before starting a turn of its own; never promote the send or use another model.
- **For callers:** use `selected_turn` to send a proved undelivered message again on the chosen model. Repeating the same request returns its current receipt. If delivery of the old message cannot be proved absent, do not send it again automatically.
- **For runners and apps:** carry routing's `pool_reset` on account refusals, run errors, the last run error and account waits (§6.8). It shows when the first account can serve again without changing retry times.
- **For runners:** when routing names both a time and a delay on an account refusal, `retry_after_secs` comes from the time, in whole seconds from the receipt (§12.1). Text only.

## 0.10.102

- Compiles again beside a crate that brings `bytes` along, such as `subc-protocol` 0.40.23 with `subc-os`'s `tokio` feature
  (E0277 in `cache.rs`).
- **For runners with `mid_run_model`:** send `run_status` when a choice of a model for a running turn is accepted, changed or
  taken back (§9.3.4). Without it, another device saw the waiting choice only with its next read. Text only.

## 0.10.101

- **For runners:** declare `mid_run_model` on sessions that can take another model between steps (§9.3.4). Check the refresh's moment and basis, and use the accepted moment in the reply. The costs read leaves the choice of when to switch with the person.
- **For callers:** read `session.model_change_costs` before asking to change at `next_step`. A missing or stale basis defers the choice to `next_run`, which the refresh reply reports.
- **For readers:** `model_change` on the head and run status shows what is waiting or why the change failed. The live events mark when the new model takes over or the old one has to continue. Each assistant display row names the model that wrote it.
- `cortexkit-causes` is now always available to decode model-change failures; the `causes` feature still gates the runner's cause catalog API.

## 0.10.100

- **For runners:** §9.37 says where the path of a missing folder may stand: in every answer that somebody asks for, also in its causes, and in no message that is sent around. Before, it named two places only, which the rule about causes in §6.1.2 contradicted. Text only.

## 0.10.99

- §9.35 says what a send without `wait_for_account` gets from a runner that starts every turn at
  once and pauses it at the plan's limit: the same as before the group. Nothing changes in the code.

## 0.10.98

- **For runners:** a runner that declares `spend_check_wait` names `account-final-on-resume/v1` beside `spend-check-wait/v1` on its routes to routing, and ends on `spending_placement_changed` (§9.36). Text only.

## 0.10.97

- **For runners:** a run whose hold or pending approval belongs to another owner of the limits than the one that serves `budget/v1` now ends with `spend_check_unavailable` instead of going on there (§9.36). An owner that is only away is waited for, as before. Text only.

## 0.10.96

- **For runners and apps:** `spending_unsettled` describes and ends a bounded wait for earlier spending to be added up; it is not a reached limit.

## 0.10.95

- **For runners:** declare `follows_folder` (§9.37) when a chat works in the folder that its scope names now, looked up
  before every start. A folder that isn't there is refused the same way for a direct and for a queued send:
  `invalid_params` with `errors::WorkdirMissingDetail`, which names the folder.
- Runners with `history_intake` say with one durable event, `history_intake_ended`, that the first reading of a chat's
  older messages has ended (§4.3).

## 0.10.94

- **For runners:** declare `spend_check_wait` when you can wait for an unanswered spending check without reporting it as a spending limit. `spend_check` explains the wait; `spend_check_unavailable` ends a timed-out wait and lets callers retry.

## 0.10.93

- A send that waits for an account (§9.35): another service level that the person picked is another question, too, and an
  admission whose time ran out before the run could start is used up: the runner asks again with a new id.

## 0.10.92

- A send that waits for an account (§9.35): one admission id is one question. Every repeat keeps the id and the whole
  request; a changed question (another model, or other sign-ins) gets a new admission of the same send, and nothing of
  the old one counts for it.
- The message id of a send-state notice names its sender (§9.8.1): `<sender module id>:<session_ref>:<send_id>:<seq>`,
  made by `send_state_message_id`. Two modules may use the same `send_id` in one session, and when one record
  changed both sends, the second notice had the first one's id and was lost. The body and the readers don't change.

## 0.10.91

- Notices about a send's state (§9.8.1): `seq` strictly increases per send and never decreases per session. Two
  sends may have the same `seq` when one durable record changed both, as when a turn with joined sends ends.

## 0.10.90

- `session_hold::check_request` refuses a `rev` above 2^53 - 1, and that number with `on: true`, as the
  contract has said since 0.10.88 (`session_hold::MAX_REV`).
- `spend-limit` is a reason why cache warming stopped (§9.3.5): a spending limit that applies to the warm
  request is used up, or would have to ask the person.
- While routing doesn't answer, a runner may start a new run on the choice that routing made for the
  session's run just before (§12.1). Never against a refusal, and only if the choice still fits exactly.
- A runner leaves `detail.causes` out of the tool results that a model reads (§6.1.3).

## 0.10.89

- **For runners:** declare `causes` to carry structured causes beside the existing
  codes, errors and states. The optional Cargo feature `causes` builds the shared
  cause list and `LlmRunnerCause` constructors; the feature is off by default.
- **For callers:** the `causes` capability does not change codes or messages.
  `RunAwaits` preserves structured causes on a waiting send, including on the head.

## 0.10.88

- Where a run's causes stand (§6.1.2): `error.detail.causes` with an error, else `causes` beside `state`
  (`RunResult::causes` looks in the right place), and on the head always `last_run_causes`.
- `session.hold` takes a `rev` up to 2^53 - 1, and `on: true` only below that (§9.34).
- `session.hold` with `rev: 0` reads and never changes anything (§9.34), and what
  `last_run_state` says about an imported chat in which nothing has run yet (§4.3).

- `fetch_unavailable` can say why (§10.1): `reason` `timeout` or `refused`, and for a refusal the provider's
  code and whether trying again can help. `is_retryable_with_detail` reads it. **For callers:** don't send the
  same plan again when `retryable` is `false`.

## 0.10.87

- `session.fork_ask` can say why a side question failed: `error: {code, detail?}` beside
  `finish: "model_error"` (`ForkAskError`, `ForkAskReply::failed`). **For runners:** send it where the
  cause has a code in §12, for example a spending limit that was reached between two model calls.
  **For callers:** read it with `ForkAskReply::why`. Absent means what it meant before.

## 0.10.86

- Adds an optional `cause` to account-selection detail and run errors.
  `spending_placement_changed` ends the send or run without waiting or sending,
  even after a pause. A new message can be checked afresh.
- Runners that handle this refusal after a pause name `account-final-on-resume/v1`
  in the `consumer_capabilities` of the routes they open to routing.
- New opt-in group `adopt_import` (§9.5, `capabilities::ADOPT_IMPORT`): `session.adopt` gives an
  imported chat its first plan, so that an app's message can be its first run. **For owners:** adopt
  imported chats that have no plan, also those of earlier imports, on a runner that declares it.
- Contract only, for runners that move sessions (§9.31.5): what a coordinator and a runner do about
  a move after a restore from a backup, when one of them no longer knows how it ended.
- New opt-in group `wait_for_account` (§9.35, `capabilities::WAIT_FOR_ACCOUNT`): a message that no
  account can take yet is kept and goes out by itself once one can.
  **For runners:** `send_awaits` names the cause from the first answer on, and `session.head` shows the
  oldest such message as `waiting_send` (`wait_for_account::WaitingSend`). A cause that waiting can't
  change still refuses, and one that turns up later ends the wait with `start_refused` and its `run_id`.
  **For apps:** send `wait_for_account: true` with a `send_id`, only to a runner that declares the group
  (`SendRequest::with_wait_for_account`). A repeat keeps the first decision and is never `send_id_reuse`.

## 0.10.85

- Contract only: after a send's own run was refused for good (`start_refused` with a permanent
  class), a program may hand over a notice that provably wasn't delivered once more as
  `[tool_result, steer]` without `idle_start`. It starts no run and waits for the conversation's own
  next request.
- The contract names more cases in which `session.stop_all` answers `stop_all_superseded`: whenever
  the runner couldn't record which turn to stop, also through a vault lock, a repair or a restart.

## 0.10.84

- `session.stop_all` that was refused `stop_all_turn_not_ended` never stops later work: once the
  session has begun a later turn, the same `request_id` is refused with the new final code
  `stop_all_superseded` (`errors::STOP_ALL_SUPERSEDED`, §9.22). **For callers:** let the person
  press Stop again, which sends a new `request_id`, and repeat one by yourself only to the runner
  that took it.
- While a `session.stop_all` is under way, no paused turn goes on, either (§9.22).

## 0.10.83

0.10.82 was never published, because it asked for a `cortexkit-role-tool-provider` that was too old for
it. 0.10.83 has everything that stands under 0.10.82.

- `on_spend_limit` (§9.33) has its types and constants. A runner declares the group from this version on.
  Types and constants: `capabilities::ON_SPEND_LIMIT` (in `capabilities::GROUPS` requiring
  `session.send`, so `check_describe` checks it and asks for no discovery metadata), `send::OnSpendLimit`
  (`Wait` default, `Refuse`), `SendRequest::on_spend_limit` (`Option<OnSpendLimit>`, omitted on the
  wire when absent and refused `invalid_params` naming `on_spend_limit` when `null` or another value),
  `SendRequest::with_on_spend_limit`, `SendRequest::on_spend_limit()`,
  `SendRequest::same_on_spend_limit` (absent equals `wait`; another value is `send_id_reuse` naming
  `send::ON_SPEND_LIMIT_FIELD`), `send::REASON_SPEND_LIMIT_REACHED` and `errors::SPEND_LIMIT_REACHED`
  (also `errors::provider_codes::SPEND_LIMIT_REACHED`, both in their `CODES` lists; neither retryable
  nor an account wait). Samples are in `test-vectors/llm-runner-v1/on-spend-limit.json` and
  `errors.json`.
- A pause for `account_limit` (§6.1) waits until any account that the run may use can take its next
  step, no longer only for a close reset of the same account. It resumes with the account that
  routing gives it, never past a pinned one and never on another payment method.
  `resume_not_before_ms` is absent when no time is known. **For readers:** don't expect the time, and
  don't take the account from before the pause as the one that goes on.
- `harness_broken` can say `detail.cause: "switched_off"` (`errors::CAUSE_SWITCHED_OFF`): the person
  switched the harness off. Then also reads and other session operations that need the harness's
  program answer it, instead of `invalid_params`.

## 0.10.82

- New group `turn_end_stamp` (§9.32, `capabilities::TURN_END_STAMP`), which requires
  `turn_end_word` and `reply_method`. A declaring runner stores with each reply the end-of-turn
  word of the plan it was written under, or that the plan had none, and serves it as
  `turn_end_word` beside the reply method: on display rows, on `run_started`, on `session.read`
  entries with `include_turn_end_word`, and in the new live event `turn_end_word_changed`.
  `null` means that the plan had no word, an absent member that it isn't known.
- `session.head` says as `plan_reply` what the plan in force says about replies, so a reader needn't
  ask `session.plan_view` for it.
- For readers: accept the members and the event before a runner declares the group. A match on
  `LiveEvent` or `EntryFacts` may need the new member; both are non-exhaustive.
- §9.28 says that a reader may show a reply without a stamp by a rule of its own that looks at the
  plan in force, as long as it never stores or passes on the guess.
- `serves` can say why a harness serves nothing (§2.1): `absent` names each harness that no program
  can run for, with `not_installed` or `switched_off` (`Serves::with_absent`, `Serves::absent_reason`,
  the words in `serves::absent_reasons`; an open set). `check_serves` and `decode_serves` refuse a
  wrong one as `serves_invalid_absent`. **For runners:** send it with every list by harness, also
  when it is empty, so that a reader can tell a missing program from a missing login. Older readers
  pass over it.
- An answer of `session.fork_ask` on a session with part numbers is cleaned as a stored reply is
  (§9.20, `fork_answer.answer_cleaned`), also when it is replayed. The fork's next request keeps the
  model's own text. **For runners:** clean the answer before you store it, and repeat
  one that an older version stored as it is. **For callers:** a literal
  `§` doesn't survive.
- `session.send` takes `on_spend_limit: "refuse"`, new group `on_spend_limit` (§9.33): a run that
  nobody waits for ends at a spending limit with `spend_limit_reached` instead of filing a card and
  pausing. A send that had not started ends `not_delivered` with the new reason
  `spend_limit_reached`. **Runners first**, then senders, and only where the group is declared.
- New group `session_hold` with `session.hold` (§9.34, `SessionHoldRequest`, `SessionHoldReply`,
  `SessionHoldState` and `session_hold::apply`): while a chat sleeps, no turn starts or goes on by
  itself. What waits says so with the word of the hold, such as `RunReason::AgentAsleep`.
- `not_delivered` has the general reason `start_refused` (`send::REASON_START_REFUSED`) for a waiting send whose run was refused
  before its first step, for example because its model's sign-in is gone. Until now such a send
  ended `finished` with an error, and whether its words ran was a guess. A sender sends the words
  again when the run's `class` is `transient`, or once what the error names has changed.
- `awaits.person` can say `cause: "key_refused"` (`AwaitCause::KeyRefused`) beside `sign_in`: the provider refused a saved API
  key, so there is nothing to sign in to.
- `fork_account_held` (`ForkAccountHeldDetail`) says how long to wait where routing knows it: `retry_after_s` and
  `retry_after_secs`, as on `session.send`.
- Contract text: a caller whose release with `expect` is refused as `queued` twice, and that wants
  the chat gone, releases without it (§9.14).
- `session.stop_all` (§9.22) starts no turn until its reply is stored: a queued send waits and then
  runs. Two requests with the same `request_id` at the same time ask the providers once. If the turn
  doesn't end in time, the runner refuses with the new retryable code `stop_all_turn_not_ended`
  (`errors::STOP_ALL_TURN_NOT_ENDED`), asks nobody and stores nothing; a caller sends the same
  `request_id` again. **Callers first:** an older one takes the code as final and gives up. A stored reply is kept for at least 24 hours.
- `ProviderStop` has an optional `peer` (`with_peer`), the computer that the provider runs on. A
  provider that a session uses on two computers has two entries. **For apps:** tell entries apart by
  provider and peer, otherwise one provider seems to answer twice.

## 0.10.81

- Contract text, §9.14: after a move or an archive, every operation on the session that stayed
  here refuses `session_held_elsewhere`, reads and subscriptions included; only `session.release`
  is answered. The text named only what starts or steers a run. No code or sample changes.

## 0.10.80

- Two new final codes, for a refused `session.send` and for the run error of a send that was
  accepted and never delivered (§12): `provider_not_signed_in`, when no key or sign-in is left for
  the model's provider, and `model_unknown`, when the runner's model list has no such model. Both
  name the provider in `errors::ModelUnavailableDetail`, and the second one names the model, too; for
  the first it is optional. A plan that is being admitted keeps `invalid_params`, reason
  `unsupported_model`, also the plan of a session-creating send. Until now such a message only
  ended as not delivered, without a cause.
- `read::descriptors::describe` and `media_refs` no longer encode a message to
  measure it, and `SubscribeEvent::live_event` no longer copies the stored
  event. Results don't change.

## 0.10.79

- §9.14: when an agent is retired whose session moved to another computer or was archived,
  `session.release` deletes the copy that the runner kept here. Until now every operation on such a
  session was refused, so nobody could delete that copy.
- §9.31.7: after an archive, the sealed parts stay beside the session's own files until the agent is
  retired. The text had the coordinator release them, although they are this computer's only copy of
  the chat's older messages.

## 0.10.78

- §9.31.7: a chat that has changed its harness can move to another computer, and be archived and brought back, with all its older messages. Every sealed part is a piece of the agent's data with a reference of its own (`sealed::part_ref_kinds`), registered by the coordinator, and written by its owner as a stream of its own (`sealed::PART_STREAM_HARNESS`). The live session refuses a cut that doesn't hold all its parts, as before. Needs `cortexkit-role-agent-data` 0.5.3 for `others` on `prepare`.
- §9 and §6.2 say what `interrupt` and a cancel with `at: "now"` do to a tool call that runs at that moment: the runner takes it back and doesn't wait for it. The text had promised to wait up to the call's deadline, which no runner does.

## 0.10.77

- §6.2 says how a reader that shows the unfinished part of a stopped reply gets
  it: the runner withdraws the words with `display_reset` before
  `run_finished`, and the reader keeps them until the run's next event. Nothing
  changes for a runner that already sends the two in this order.

## 0.10.76

- New group `scope_end_wait` (`capabilities::SCOPE_END_WAIT`) for the end of a run whose session's scope has ended, which 0.10.75 described for every runner. §9 now also names the scope's parent and a scope that the daemon doesn't know, and says what happens to calls and results during the 60 seconds.
- §9 says how a runner withdraws or releases a held call after the scope's epoch rose: under the call's own epoch first, then under the later one. It needs `cortexkit-role-tool-provider` 0.15.43 on the provider's side.

## 0.10.75

- §9 says how a run ends when its session's scope has ended and no other takes its place: `error` with the new provider code `scope_ended`, after 60 seconds in which the scope's owner was there and named none. After an update of the service the run waits for its owner instead of ending.

## 0.10.74

- §9 says what a runner does when the session's scope comes back at a later epoch, for example after a refused move: every further route goes under the later one. A runner that kept the old epoch was refused everything from then on.

## 0.10.73

- §11.3.1 clarifies that a runner may keep none of a tool result's program data, while hooks that ask for it still get it.
- §9 says which id a `step` receipt has in `ref`: the `mid` that `session.read` serves for the message, or for a ride the `mid` of the row with the carrying result. It said "a stored row id", and runners gave a run id or the key of a call there, which nobody could use. A ride's `ref` may come later than its receipt, once the row is stored.

## 0.10.72

- New group `pre_user_replace` (`capabilities::PRE_USER_REPLACE`, contract §11.2): a provider that the user allowed may change the user's own message, and nothing keeps the text from before. It requires `plans` and `pre_user` in `step_hooks`.
  - `hooked_message::HookedMessage` holds a message while the granted providers answer and gives back only the final one, with its `changed_by`. Parts that aren't text stay as they are.
  - `changed_by` names the modules that changed a message, on `ReadMessage`, `HistoryEntry`, `DisplayRow` and the live events `message_started` and `message_finished` (contract §4.2, §7.1), always and without a request flag. An unchanged message has no such member. Samples in `changed-by.json`.
  - It may travel in the `facts` of a move package (contract §9.29.6). `facts` is strict: an importer built with an older version refuses such a package, so both runners of a computer read it before either writes it.
- New group `hooks_at_acceptance` (`capabilities::HOOKS_AT_ACCEPTANCE`, contract §10.2), requires `session_change`. `session_change::hook_plan` gives the plan whose hooks count for a new message or run, and what stays with the plan in force. `session_change::hooks_in_force` gives what is left of a run's hooks while it goes on: what a refresh takes away counts at once, what it adds waits for the next run. Samples in `hooks-at-acceptance.json`.
- New group `hook_structured` (`capabilities::HOOK_STRUCTURED`, contract §11.3.1): a `post_tool` hook that reads structured data gets it. In `tool_result_limit`, `HookedResult::request_with_data` gives such a hook the data within the hook bound, `replace_structured` takes its change, and `hook_unavailable` notes a hook that didn't answer. Data that a replacing hook hasn't seen is gone at once, as before; data it has seen stays as it left it. `FinishedResult::data_changed` tells a runner to drop copies it keeps elsewhere, and `data_checked` tells an executor whether a program may get the data.
- New group `saved_output` (`capabilities::SAVED_OUTPUT`, contract §11.3.1): the whole text of a cut tool result is saved in a file for up to seven days, and the note names it.
  - `saved_output::session_folder`, `file_name` and `folder` make the names; `opens` tells a tool provider whether a path is a saved output of its route's session, of another one, or none at all.
  - `saved_output::SavedOutputs` writes the files (`save`), removes a session's (`forget`) and removes old ones (`clean`). It needs the new optional feature `saved-output-files`, which brings in `cortexkit-lease`; without it this crate has no new dependency.
  - `tool_result_limit::cut_note_saved` is the longer note. `HookedResult::finish_saving`, `finish_for_host_saving` and `finish_refusal_rendered_saving` give the whole text to a callback that saves it, and use the longer note when it fits. Without a file the result is the one of `finish`, `finish_for_host` and `finish_refusal_rendered`. `FinishedResult::saved` holds the file.
  - Samples in `test-vectors/saved-output-v1`, compiled in as `vectors::saved_output`.
  - On Windows the files belong to the account alone.
- Provider codes for the proxy that is set on the computer: `proxy_unreachable` (transient), `proxy_refused` and `proxy_wants_sign_in` (both final). In all three the request was never sent (contract §12.2).

## 0.10.71

- `post_tool` hooks see a tool's whole output, and the runner cuts what they return (contract §11.3.1, `tool_result_limit.hooks_first`). In `tool_result_limit`:
  - `HookedResult` holds a result from its arrival to its storage. `blocks_for_hook` gives the `blocks` and `cut` of the next hook request, within the hook bound; `prepend`, `append` and `replace` take the hook's operations; `finish`, `finish_for_host` and `finish_refusal_rendered` make the final cut. Text a hook added is never cut and doesn't count toward the shared limits, and the counts are those against the tool's whole text. Without a hook the bytes are those of `cut`.
  - `HOOK_BLOCKS_MAX_BYTES` (1,048,576), `hook_blocks_bytes`, which measures `blocks` as compact JSON, and `cut_for_hook`, which makes a result fit that bound.
  - `without_second_version` gives what may be stored and shown of a result that a hook's `replace` changed: `structuredContent`, `held.detail`, an image's `alt` and parts of an unknown kind are left out. The `finish` functions apply it.
  - Contract text (§4.2): a change by a `post_tool` hook never gets `originals`, on `session.read` or `session.history`.
  - `FinishedResult::fits_host` is `false` when the text hooks added and the note alone are over a host's own limit.
- The contract now says what a plan's identity is (§10.1): the lowercase hex SHA-256 of the RFC 8785 bytes of the plan as the runner received it. `content_digest::content_digest` computes it. `applied_plan_digest`, `plan_drift` and a repeated refresh use it.
- New group `stopped_reply` (`capabilities::STOPPED_REPLY`, contract §6.2): the unfinished reply of a step that a person stopped isn't kept, the model isn't told of the stop, and what isn't stored when `run_finished` arrives, the model doesn't have.
- New group `hook_plan_id` (`capabilities::HOOK_PLAN_ID`, contract §11.2) for a runner that names the plan on every step-transform hook call. It adds no op and no describe member.

## 0.10.70

- Provider codes for a connection that ended at its certificate, before the request was sent: `tls_untrusted` (an antivirus program or a company network inspects encrypted connections), `tls_expired` and `tls_wrong_host` (contract §12.2). All three are final. A reader that doesn't know them treats them as final already.
- `part_orders` may be absent on a closed row (contract §9.31.6, `sealed_history.row_facts`), the same way in every read of one session.

## 0.10.69

- Who may read a run's answers (contract §9.19, `app_readers.run_reads`). `app_readers::admit` now also decides `run.result`, `run.tool_calls` and `run.admission`; before, it answered `false` for them. With `readers` in the plan they admit the callers of `session.read`, and a named sender for a run that its own send opened: `ReadAdmission::opened_run`, set with `with_opened_run`. Without `readers` the runner's current admission stays.
- `ops::RUN_ADMISSION`: a runner's own operation; this contract fixes only who may read it. It is in no group.
- Who may see the account that a wait is about (`app_readers.awaited_account`): `app_readers::sees_awaited_account` decides, and `RunAwaits::without_account` gives the wait without `person.on` for everybody else, in every answer and event that carries `awaits`.
- Format names before a move with sealed parts (contract §9.31.1, `sealed_history.formats`):
  - `sealed::Formats`, a map from a store to its format names, is optional on the describe member (`SealedHistory::formats`), on `session.head` (`HeadMeta::sealed_formats`) and on the sealed freeze answer (`FreezeSealedAnswer::formats`). Each has a `with_*` setter.
  - `sealed::check_formats` checks the form. `check_describe` refuses a malformed map, or one that doesn't cover exactly the stores in `reads`, as `invalid_sealed_history`. A malformed one on the head only stops a move; the head itself stays valid.
  - `sealed::missing_format` compares what a chat needs with what a destination reads. It names the first missing store and name, and a map that is absent on either side is an error, never "nothing is missing".
- Samples `describe-member-formats.json`, `head-sealed-formats.json` and `freeze-formats.json` in `test-vectors/sealed-history-v1`.

## 0.10.68

- Contract §4.4 and §4.7: a tool's pictures on a `gemini-steps` step stand in `functionResponse.parts`, as in Google's own form. Bodies of steps served before stay as they are.
- `display::gemini_steps` puts each `functionResponse.parts` picture in the `tool_result`'s `files` in stored order, as a `media_ref` with `mime` and no `part`, whether the read served inline bytes or a `media_ref`. A picture it cannot read lands in `unprojected` with its reason instead of being dropped, and `content` and `is_error` stay as they are. A `functionResponse` without `parts` gives the same row as before.
- `parts` inside `functionResponse` never counts as a top-level part: `top_level_part_count`, `part_digests` rows, `stored_part_texts` and `display_reasoning` positions are unchanged, and digests cover the stored media.
- Sample vectors for two inline pictures (inline and `media_refs` reads and display row), an error with a picture, and a `functionResponse` without `parts` are in `test-vectors/llm-runner-v1/gemini-steps-tool-media/`, listed in `vectors::FILES` and pinned by `SHA256SUMS`.

## 0.10.67

- Two optional read facts (contract §4.2), served with `include_display_facts` and on display rows:
  - `live_id`: the provisional id under which a message was streamed before its host named it.
  - `joined_sends` (`read::JoinedSend`): the host stored several sent messages in one. Each item names one send with the exact range of its words, so a reader draws each as a message of its own.
- Both may travel in the `facts` of a move package. `facts` is strict: an importer built with an older version refuses such a package, so both runners of a computer read them before either writes them.
- Contract text (`CONTRACT.md` §9.31.6, `sealed_history.fresh_head`): the head of a chat that has just moved in says `first_ordinal: 1` until its harness has written a marker.

## 0.10.66

- Contract §9.31.4 `sealed_history.refreeze`: after a wrap-up, the coordinator freezes again under a new `request_key`, and the source answers the later border before the export.
- An empty list of sealed parts is valid: nothing of the chat is closed yet, and the package holds it from its first message on. So a young chat without a summary moves on the same path as every other. `sealed::check_parts` and the package codec accept it.
- `harness_move::Source::session` and `Source::with_session`: a sealed package names the session as its runner does (`sealed_history.source_session`). `Header::source_session` answers it, or `missing_source_session` for an importer in another module. New reasons `invalid_source_session` and `missing_source_session`.

## 0.10.65

- `errors::HARNESS_NOT_INSTALLED` (`harness_not_installed`) and
  `errors::HARNESS_BROKEN` (`harness_broken`), both final: the session's harness
  has no program on this computer, or only one that doesn't work.
- Contract text (`step.finished.v1`): `tools_digest` and `system_digest` also
  leave out a per-run identification line that the provider doesn't count in
  its cache key. No reader has to change.
- Contract text (`CONTRACT.md` §9.31.3, `sealed_history.seal_limit`): a
  `harness_move.freeze` with `sealed` is a step boundary, so an idle source
  first applies a view that it accepted and that still fits.

## 0.10.64

- Contract text (`CONTRACT.md` §9.31.6, `sealed_history.unreadable_refs`): a
  message that is still open and cites a tool output in a sealed part that can't
  be opened is served without `output_refs`. For a reply that the runner scans,
  absent then means "can't be told now"; a reply that cites nothing carries a
  descriptor with `count: 0`.
- Contract text (`CONTRACT.md` §9.29.3, `harness_move.paused`): `paused`
  names only a run that needs a person or waits longer than 15 minutes. A run
  that was accepted before the freeze and goes on by itself may do so.

## 0.10.63

- `read::ReplyModel` (`{provider, model}`) and `ReadMessage::reply_model` name
  the model that wrote an assistant reply, as the runner recorded it with that
  reply (`CONTRACT.md` §4.2). The fact is served only with
  `include_display_facts` beside `mid`, never inside `message` and outside
  message and part digests; absent means unknown, never the session's current
  model or the requested model. `provider` follows the §2.1 provider-id rule
  and `model` is the provider's own model id without the provider in front
  (1–256 bytes, no whitespace or control character). `ReplyModel::new` and
  decoding refuse invalid values. `ReadMessage::with_reply_model` attaches
  the fact and `ReadMessage::check_reply_model(role)` checks it against the
  entry's role, allowing it only on an assistant entry. `ReplyModel::display()`
  gives `<provider>/<model>` for a display row's `model` on a reply the runner
  didn't write itself (§4.7); shared projections still set no `model`.
- Move package `facts` (`harness_move::EntryFacts`, §9.29.6) carries
  `reply_model` and checks it against the package entry's role. `facts` is
  strict, so an older reader refuses a package carrying `reply_model` (and a
  `null` or an extra member inside `reply_model`). Both runners of a computer
  must therefore read `reply_model` before either one of them writes it into a
  move package. A runner that doesn't serve the fact writes nothing new.
  Samples are in `read-display-facts.json` and `harness-move-facts-v1`.

## 0.10.62

- A provider id in a runner's `serves` list may start with a digit, such as
  `302ai`. It had to start with a letter, so a runner had to leave out such a
  provider and its models. Readers take this version first (CONTRACT §2.1).

## 0.10.61

- `read::DisplayReasoning` (`{part, before, text}`) and
  `ReadMessage::display_reasoning` carry reasoning text of a reply that the
  served body doesn't hold: reasoning a host stores outside the body (such as a
  `gemini-steps` `model` step's reasoning, with `part: "thought"` and
  `before: 0`), or reasoning an imported reply couldn't keep a usable signature
  for (`part: "left_out:N"`, in this crate's `CONTRACT.md` §4.2 and §9.29.6). Readers ask for it with
  `include_display_facts` on a reply; each item's `part` is a unique non-index
  key that no stored part has, `text` is non-empty, and `before` never falls and
  stays within the stored part count (`ReadMessage::check_display_reasoning`).
- `display::project_with_facts` with `ProjectionFacts::with_display_reasoning`
  places each block as a `reasoning` part in front of the projected part
  showing stored part `before` (the next shown part when it isn't shown, or the
  end) on every profile this crate projects, leaving stored part ids, `text`
  and digests untouched. An entry read with its facts and its `session.history`
  display row therefore agree.
- `display_reasoning` never enters move package `facts` (`EntryFacts`) or raw
  `session.history`; exporters, closed-row writers and importers can merge or
  extract blocks with `DisplayReasoning::merge` and `DisplayReasoning::extract`.
  Samples are in `read-display-facts.json`.
- The header of a sealed move package carries `tag_floor`, the highest `§N§`
  number that the chat ever gave, and `compaction`
  (`harness_move::Compaction`): the compaction provider, the preset and the
  applied view of the source session. A destination in another
  module needs them for the move list (CONTRACT §9.31,
  `sealed_history.compaction`). The answer of `harness_move.import` has no
  `list` for a chat without a compaction provider: read it as
  `sealed::ImportReply`. `ImportAnswer` stays as it was.
- Contract: a message that an app sends again after a harness switch, because it
  missed the first answer, doesn't run twice (§9.31,
  `harness_move.repeated_send`).

## 0.10.60

- §9.29.3: a send that can't start a turn by itself no longer holds a frozen
  session's `idle` (`harness_move.waiting_sends`). It stays counted in `queued`,
  its sender may take it back, and it ends `not_delivered` with the new reason
  `session_moved` when the coordinator leaves the old session.

## 0.10.59

- §9.31.6: a closed row names its parts as Model Runner's own rows do in the
  same operation: `"0"` in `session.entries`, `"m7#0"` in `session.read` and
  `session.history` (`sealed_history.part_ids`). The text said `"0"` everywhere.
- §9.7.1.1: the marks that a runner derives for the head or tail of a host
  frame stay out of a move package's `facts`.

## 0.10.58

- §9.31.6: in `session.entries`, a closed row's `delivered` list carries only
  `sender` and `text`. `send_id`, `forms` and `template` are absent there, and
  the part's digest is that of the shorter form (`sealed_history.rides`).
- §9.29.6: an entry of a move package may carry `facts`, what `session.read`
  serves beside the message, so a moved chat looks the same
  (`harness_move.entry_facts`). `harness_move::EntryFacts` holds them:
  `from_read` takes them from a read row and `apply_to` puts them beside one.
  A package whose facts don't fit their entry is refused `invalid_facts`.
  Samples are in `test-vectors/harness-move-facts-v1`.
- §9.29.7: an importer leaves out what its store has no place for and names it
  in the list. Only a package that contradicts itself is refused
  (`harness_move.import_leaves_out`).

## 0.10.57

- Add wire types and checks for sealed history, so a harness move can leave
  closed messages in the stores that wrote them. Readers can opt in to pages
  of closed rows, and runners can report why a sealed part could not be read.
  The answer of a tag read names the row's schema when the row is closed.
  Closed rows keep the names of attached files (`file_names`).
- §9.29.6: `signature.data` in a move package names its exact bytes for each
  kind of model. For OpenAI it's the whole reasoning item, because the
  encrypted text is refused without the item's id.

## 0.10.56

- §9: an accepted send whose run is due waits up to five minutes for a
  reloading credential vault instead of failing at once. `send_awaits` names
  it with reason `credential_vault_unavailable`
  (`RunAwaits::credential_vault_unavailable`). After that the send ends
  `not_delivered` and its run `error` under the same code, which
  `errors::is_retryable` accepts. The wait covers only requests that provably
  never reached the vault, and the run never starts after the deadline. A
  runner emits the wait, the reason and the run error only after its callers
  accept them.

## 0.10.55

- §14.8 says what happens to work that holds a list `id` when the catalog's
  store is reset and the trust record says `first_release_pending` again: it
  stops with cause `model_list_replaced`. Work without an `id` runs on.

## 0.10.54

- `session.head`'s `last_run_error` may carry `cause`, the same value as the
  run error's (`read::LastRunError::cause`, §4.3). An app can then say from the
  head alone why a run stopped under `catalog_withdrawn` (§14.8). Older readers
  ignore it; a runner that never sends it still conforms.

## 0.10.53

- Contract text only. `tool_finished.output_bytes` (§7.1) and `call_outcomes`
  (§4.7.2) now state the same size: the content as the runner recorded it,
  after its own cut at intake. `session.head`'s `updated_at` never goes back,
  but calls that end in the same millisecond share one value.
  §14.8 states that a hosted program's own library may repeat a failed request
  by itself before the run stops under a withdrawn list.

## 0.10.52

- Add `call_outcomes` (§4.7.2). A finished call carries its recorded finish
  time, outcome and recorded output byte count on declared display surfaces,
  without waiting for the rest of the batch to finish.
- Add `catalog_withdrawn` (§14.8), a send refusal and a run error. A runner
  checks the model catalog's trust record before every model request and sends
  nothing under a withdrawn list. The caller may send again later. A queued
  send ends `not_delivered` with reason `catalog_withdrawn`. Exact answers are
  in `catalog-withdrawn.json`.

## 0.10.51

- Add `priority`, `flex` and `spot` to the request levels. Check the actual
  account provider and wire before admitting a non-standard request. A
  wire-only declaration can still advertise Fast and Ultrafast, not the new levels.

## 0.10.50

- `tool_result_limit::project` and `project_legacy` select model-only parts
  even when no cut is needed. The legacy cut helpers measure those same
  parts, not the envelope. Empty and media-only results remain valid;
  malformed payloads and media requiring adapter capture are explicit.
- Legacy adapters expecting an envelope use `cut_legacy_envelope` and
  `project_legacy_envelope` to reject missing content even in `{}` instead of
  defaulting to standalone JSON.
- Deprecated typed `enforce` no longer replaces program data with discard
  metadata. Use `typed_size_error` before `enforce` to record that metadata
  separately.

## 0.10.49

- The optional `session.call_input_receipt` read distinguishes a send that
  reached the model attempt responsible for a tool call from an unknown
  outcome. Decode the original response bytes with `call_input_receipt::read_reply`.
- Fit shortened tool errors against the final rendered text, including
  escaping and the omission note. Report when even the fallback cannot fit.

- `harness_move` adds the typed `harness-move/v1` history package and its
  streaming JSON Lines encoder and decoder. They check the cut, counts,
  media references and original result slots without reading media or
  converting history for a destination runner.

## 0.10.48

- `tool_result_limit::cut_for_host_limits(result, failed, succeeded)` fits a
  failed text-only reply to the host's limit for failed results and any other
  text-only reply to its limit for successful results, as CONTRACT §11.3.1's
  "A host's own limit for successful results" requires. 0.10.47 named
  `cut_for_host` for it, which applies a host limit to failed replies only.
  `cut_for_host` is unchanged; `cut_legacy_for_host` documents that it takes
  either limit. The contract now names `cut_for_host_limits`.

## 0.10.47

- CONTRACT §11.3.1 gains "A host's own limit for successful results": a runner
  whose host cuts successful text-only results below the shared limits cuts
  them itself to the host's limit, by the same rules and the same note as the
  host limit for failed results (`tool_result_limit::cut_for_host`). The
  example host cuts at 10,240 UTF-8 bytes of the rendered text, text items
  joined by `\n`. Results with any non-text item, and every other host, keep
  the shared limits. Contract text only; no API change.

## 0.10.46

- The `harness_move` capability group (CONTRACT §9.29): moving a head's whole
  history to another harness. `capabilities::HARNESS_MOVE` lists the seven ops
  `harness_move.freeze`, `harness_move.export`, `harness_move.package_page`,
  `harness_move.media_page`, `harness_move.import`, `harness_move.abort` and
  `harness_move.release_package` (`ops::HARNESS_MOVE_*`).
- The describe member `harness_move: {format, exports, imports, within?}`
  (`RoleDescribe::harness_move`, `RoleDescribe::with_harness_move`, module
  `harness_move`). Optional and omitted when absent, so existing describe
  answers serialize as before. `check_describe` refuses the member without the
  group as `harness_move_undeclared`, the
  group without the member as `harness_move_missing`, and a malformed member
  as `invalid_harness_move: <what is wrong>` (a format other than
  `harness-move/v1`, a name not matching `^[a-z][a-z0-9-]{0,31}$`, a duplicate,
  more than 16 entries in a list, or all three lists empty). The seven ops are
  required (`group_incomplete`) only when `exports` or `imports` is non-empty:
  a runner that lists only `within` pairs serves none of them.
- The refusal codes `harness_move_unsupported`, `harness_move_not_permitted`,
  `harness_move_key_reused`, `harness_move_not_frozen` (retryable),
  `harness_move_source_advanced`, `harness_move_entry_unnumbered`,
  `harness_move_package_gone`, `harness_move_package_invalid`,
  `harness_move_source_unavailable` (retryable), `harness_move_conflict`
  (retryable) and `harness_move_started`, in `errors::CODES` and
  `errors.json`.
- The request and answer types of the seven ops follow in a later release.

## 0.10.45

- `tool_times` items gain an optional `name` (CONTRACT §4.2, `ToolTime::name`,
  `ToolTime::with_name`): the call's tool name as the runner names it to
  readers, the same name its live `tool_started` carries. A runner sets it
  when that name differs from the tool name in the served `message`, so a
  reader that builds rows from `session.read` shows the same name the live
  feed did. Older readers ignore it; served message bytes do not change.
  Sample: `read-display-facts.json` `tool_name_page`.

## 0.10.44

- A host's own limit for failed results (CONTRACT §11.3.1) now covers
  rendered failed text and legacy failed bodies; the contract text and the
  helpers ship together. When a runner renders a failed result before
  handing it to its host, the host's limit applies to the rendered text.
  `tool_result_limit::cut_refusal_for_host_rendered` takes the runner's
  rendering of a refusal's message, cuts the original message with the
  host budget lowered by the rendering's measured overhead, renders and
  measures again, and lowers the budget by any remaining excess, a bounded
  number of times, so the note stays exact for the message as stored. If no
  cut fits, the message becomes `REFUSAL_TOO_LONG` ("The tool's error
  message was too long to show.") and the note for the whole original
  message on its own line. The shared limits still apply to the message.
- `tool_result_limit::cut_legacy_for_host` cuts a legacy failed body (an
  `isError` reply not in `tool-result/v1`) as one text, as `cut_legacy`
  does, to whichever is smaller of the host's limit and the shared limits,
  with the note part counted in the host's measure.
- `tool_result_limit::HostUnit::Utf8Bytes`: a host whose limit for failed
  results counts UTF-8 bytes. Every host cut (`cut_for_host`,
  `cut_refusal_for_host`, `cut_refusal_for_host_rendered`,
  `cut_legacy_for_host`) measures the kept text, the joiner, the note and
  its `\n` in the limit's unit, and never splits a character or a `\r\n`
  pair in either unit. CONTRACT §11.3.1 says a host's limit has its own
  unit, UTF-16 code units or UTF-8 bytes.
## 0.10.43

- A host's own limit for failed results (CONTRACT §11.3.1): the contract
  text and the helper ship together. `tool_result_limit::cut_for_host` cuts a
  failed `tool-result/v1` reply made only of text parts, and
  `cut_refusal_for_host` a refusal's message, once, to whichever is smaller
  of the host's limit and the shared limits, keeping the start, the error
  code and one accurate note. The host's measure is the kept text parts and
  the note part joined by the host's joiner, in the host's unit, the note's
  own `\n` included when the cut adds one. Any other
  reply, including a failed one with an image or other non-text part, goes to
  `cut` unchanged. `HostErrorLimit` names the unit (`HostUnit`, open), the
  maximum and the joiner; `CLAUDE_CODE_TEXT_ERROR_LIMIT` is Claude Code
  2.1.352's measured limit: 11,024 UTF-16 code units with a `\n` joiner.
- The cut note starts its own line in the result text, and says `1 byte` for
  a single byte.

## 0.10.42

- The cut notice says "1 more line ... was left out" for one line.

## 0.10.41

- `last_run_reply_method` (§9.28) and `last_run_rich_ui` (§9.17) report the
  method and stamp in force at the head's cursor. A reader attaching after
  a durable mid-run apply or clear gets the new state even before the next
  model step writes. A pending plan changes neither field. Stored message
  stamps are unchanged. Identical system text with a newer catalog stamp
  still promotes that stamp at the next run's start, not mid-run.

## 0.10.40

- Conditional release (§9.14): a runner declaring
  `session_retention.release_expect: true`
  (`describe::SessionRetention::release_expect`) accepts
  `session.release {expect: {incarnation, history_version, last_ordinal?}}`
  (`session_retention::ReleaseExpect`, `ReleaseRequest::expect`). It
  releases only while that head is still current and nothing is running,
  paused or queued; otherwise it refuses `revision_changed`
  (`RevisionChangedDetail {head}`) or `run_active`
  (`RunActiveDetail {state}`, open `RunActiveState`) and records nothing.
  An already released or absent session answers as an unconditional release
  does. A runner without the flag refuses `expect` as
  `invalid_params {field: "expect"}`. New codes `errors::REVISION_CHANGED`
  and `errors::RUN_ACTIVE`; `ReleaseExpect::from_head` and `matches` copy and
  compare the three members.
- An immediate start carries its receipt at once (§9): a send that starts a
  run right away (a plain send to an idle session, an `interrupt` send, or a
  `delivery` list for which the runner chose `idle_start`) answers
  `session.send` and `session.send_status` with
  `delivered: {as: "turn", ref: R}` and `run_id` R from the moment run R
  exists, the receipt a queued send gets when it later starts its own turn.
  A send that joins a running run as a steer keeps answering without a final
  `delivered` (or `pending`) until it reaches a step, then `as: "step"`.
  No type changes; the `SendReply::delivered` and `delivered_as::TURN` docs
  say so.

- The runner's cut (§11.3.1): a provider result over 51,200 bytes or 2,000
  lines (tool-provider 0.15.38's `MAX_MODEL_VISIBLE_BYTES` and
  `MAX_MODEL_VISIBLE_LINES`, both re-exported) is cut once at intake instead of
  discarded. `tool_result_limit::cut`, `cut_legacy` and `cut_refusal` keep the
  start of the result (whole parts in order, the first text that doesn't fit
  cut just after its last complete line that fits or else at a UTF-8 boundary,
  unknown parts kept or dropped whole, images kept in place), append
  `cut_note`'s fixed text, and return a `ResultCut` with `lines_omitted` and
  `bytes_omitted`. `isError`, `errorCode`, `held` and `structuredContent` are
  untouched. A cut refusal's note follows the kept text on its own line.
- Display tool results gain an optional `cut` member (`ToolResultPart::cut`,
  `with_cut`), the runner's recorded `ResultCut`, separate from `truncated`.
- The earlier discard rule stays for runners whose providers don't fit yet:
  `enforce`, `legacy_oversized`, `legacy_size_error`, `refusal_oversized` and
  `refusal_size_error` are deprecated and still measure against the new
  `LEGACY_DISCARD_BYTES` (65,536); `SizeError::new` still reports
  `limit: 65536`. A runner that cuts never emits `tool_result_too_large`.
- Require `cortexkit-role-tool-provider` 0.15.38 for the line measures.

## 0.10.38

- `reply_method` (§9.28), an opt-in group: the plan names how the agent
  reaches the person (`"say"`: plain text is work notes; `"text"`: the final
  plain text is the answer), and the runner stamps that method on every
  assistant message it writes, from the plan in force for the step. The stamp
  is served on display rows, `run_started`, `session.head`
  (`last_run_reply_method`), `session.plan_view` and, behind
  `include_reply_method`, on `session.read` entries; a mid-run apply that
  changes it sends `reply_method_changed`. Imports carry a source's stamp
  and never invent one. Readers accept the members and the event first; the
  composer sends the plan member last.

## 0.10.37

- `tool_changed` (§7.1, §10.2): a runner with `tool_versions` now also emits it
  when a dispatched call is refused `tool_schema_changed`, with the refusal's
  `expected` and `current` pins, one event per refused call. The owner can then
  refresh the session's tools instead of the session failing every call to
  that tool until its next plan refresh. Readers already decode the event.

## 0.10.36

- `turn_end_word` (§9.27): a display reader may hide a closing line, the last
  line of a turn's final text with no tool call after it, also after prose.
  The line matches the word without letter case, with an optional message
  number before it and one optional period after it. While a reply streams, a
  reader may hold back a possible closing line and must release it once it
  can't be one. Runners are unchanged.

## 0.10.35

- Clarify that only a steer joins a running run and inherits its service tier.
  Queued and interrupt sends start their own runs with their own tiers.

## 0.10.34

- Add the moved form of the plan-note removal string (§10.2). When a plan
  keeps a removed tool for code programs (its bare name stays in the same
  item's `params.tools` but leaves `params.direct`) and still offers
  `codemode`, the note and the offered-set gate's refusal say
  `Tool "{name}" is now available only inside code programs. Call it as
  tools.{program_name} from codemode, not directly.` instead of telling the
  model the tool is gone. A later change that ends the code-program reach is
  corrected with the plain removal note. `plan_notes::tool_moved_to_programs`
  builds the string and `plan_notes::program_only` checks an item's params.

## 0.10.33

- Add the opt-in `turn_end_word` group (§9.27). A plan composer may send
  `plan.turn_end_word`, the one word the plan's guidance tells the model to
  end a turn with when it has already said everything through a tool. The
  word is display data: the runner never sends it to the model or acts on
  it. It applies with the plan under the next-run rule, and
  `session.plan_view` serves the word of the plan in force as
  `turn_end_word`. `PlanView` is closed, so readers decode the member before
  any composer sends it.

## 0.10.32

- Add the `gemini-steps` serializer profile (§4.4) for Gemini-style agent
  hosts, first Google's Antigravity agent in Third-Party Harnesses: a served
  body is one stored step (`prompt`, `model`, `tool`, `checkpoint` or
  `other`) with Gemini parts. `display::gemini_steps` projects its rows
  (§4.7): the row role comes from the step's kind, a `functionResponse`
  becomes a `tool_result` (`{error}` sets `is_error`), `inlineData` is media
  by ref, and `thoughtSignature` never shows. Its part count, cleaned-reply
  payloads and served-body members are in the §4.2 and §4.2.2 tables, and
  §4.8 counts each served step as one entry.

## 0.10.31

- Use `cortexkit-rich-ui-syntax` 0.4.0. Reference scanning is unchanged.

## 0.10.30

- Add the `on_next_view` change-policy rung (§10.2, "The `on_next_view`
  rung"), between `on_history_rebuild` and `immediately` in `rungs::ALL`. A
  pending change under it applies at the first request that renders a newer
  compaction view of any kind (fold, history refresh or drop-only), or
  wherever `on_history_rebuild` is met: mid-run on `mid_run_apply` sessions
  with the riding-point order and exclusions, otherwise at the next run's
  first request. Runners list it in `rungs` only where they implement it;
  owners send it only to sessions that list it.

## 0.10.29

- Add `head_fallback` and the optional `session.head` member `fallback`: the
  refusal recovery round in force now (requested and answering model, when it
  started, what ends it, the idle deadline, the provider category and the
  replies left), computed when the head is read so an ended round never shows.
  Apps use it for their "answering on a fallback model" indicator.
  `read::HeadFallback` decodes as an open object, like the rest of the head,
  so a member added later never makes the whole head unreadable.

## 0.10.28

- Add `tag_read_history` and the optional `session.read` tag selector `window`.
  History lookup can link a display reply to an entry below the citing request's
  compaction window. Omitting the window keeps the existing lookup; either
  explicit value requires the capability, which in turn requires `tag_read`.

## 0.10.27

- `session.send` and `session.send_status` replies can describe a pending
  send's restart wait with `send_awaits` and the `runner_restart` reason.
  Other send states reject the field. Added wire examples for the wait and
  its clearing when the send's run starts.

## 0.10.26

- Contract clarification only: a runner re-announces stored block orders
  after a reset only if it resets a stored message.
- Clarify that a stored tool call and its inline result form one ordered block.

## 0.10.25

- Record estimated counters on stopped `step.finished.v1` events. Run usage
  can include stopped steps with output and identify totals that include an
  estimate. The new members are omitted when not used.

## 0.10.24

- Add the `block_order` capability and subscription opt-in: ordered assistant
  messages announce each block before streaming it. `session.read` exposes
  `part_orders` so display readers can keep the same positions after storage.

## 0.10.23

- Add the explicit per-run `session.send` member `reasoning_mode: "persistent"`
  and the `persistent_reasoning` capability. A send cannot combine a mode with
  explicit reasoning effort, and a runner refuses unsupported or unknown modes
  as `reasoning_mode_unsupported` before recording a run.
- A persistent reasoning deadline ends the run with `reasoning_deadline`, a
  permanent error that keeps the partial reply. Runner-owned persistent tools
  appear as ordinary transcript calls and do not pause the run.
- A runner may also end a run with `tool_loop` when the last 19 repetitions of a
  short cycle (up to 8 calls, the same arguments in the same order, byte-identical
  results) are identical (§14.7). Text only.

## 0.10.22

- Add `last_run_spend_limit` on `session.head`, beside `last_run_state`: the `budget/v1` spend limit (and open card id) while the last run is paused for `spend_limit`, in the same shape `run.status` carries, so apps word the pause and its reset time from the head alone. `LastRunState` itself is unchanged.

## 0.10.21

- Name `spend_limit` as a pause reason. Run status, result and paused stream
  events can carry the `budget/v1` limit and the id of an open card.

## 0.10.20

- Contract and types: an optional `limit_window` on `RunError` and on the head's `last_run_error` names which usage limit stopped a run (`five_hour`, `seven_day`, `monthly`, `credit`; open string, absent means unknown), so apps can say "5-hour limit" or "Weekly limit" with the time left from `resets_at_ms`. Display only; it never decides a wait. New `run::limit_windows` constants and `with_limit_window` builders.

## 0.10.19

- Contract: after an apply, a call to a tool the applied request didn't list may be refused by the host itself before the runner sees it (in the host's own words) instead of at the offered-set gate; either way the call never runs.

## 0.10.18

- Contract: a session admitted without `mid_run_apply` may gain it at a run's first request (never lost), so long-lived sessions get mid-run applies once their runner supports them; the owner reads it through `session.baseline`.

## 0.10.17

- Add `rich_ui_changed` on sessions declaring `mid_run_apply` and
  `rich_ui_stamp`: after a mid-run apply changes the stamp, the event sets or
  clears it for the run's later live words. Stored rows keep their own stamps.
  Upgrade live event readers before enabling `mid_run_apply`.

## 0.10.16

- A pending plan change applies at a riding point: a request after which no
  cached history survives anyway (§10.2). The six-hour forced apply and the
  `no_note_form` apply are gone; such changes wait for a reconcile point. A
  session declaring the new session capability `mid_run_apply` may apply at a
  riding point inside a run, after one durable write and before the
  `compaction.ride`; rows written after it carry the new plan's rich UI stamp.

## 0.10.15

- Add `keep_warm: tool_waits` behind the new `cache_tool_waits` flag (requires
  `cache_policy`): warm only while a run waits on tool calls, with `auto`'s cost
  cap per wait, and never between runs or after a run ends. A warming stop can
  report `run-ended`. Callers send the mode only to a declaring runner.

## 0.10.14

- Allow `session.upload_begin` to refuse MIME types that no runnable model
  accepts, without changing the model-specific check at send admission.

## 0.10.13

- Add `session_moving`, a retryable `session.send` refusal that writes nothing
  while a session is frozen for a move. Once the move commits, retry the message
  on the new session, not the old one.

## 0.10.12

- `RunError.detail` is raw JSON again. 0.10.11 typed it as the media-limit detail, so any run error carrying another detail (such as an account-selection refusal's routing detail) failed to decode. Read the media form with `RunError::media_limit_detail()`, which answers only for `media_limit_exceeded`.

## Unreleased

- Contract text only (§12.1, §14.4 R5). Routing that does not answer is
  `account_selection_unavailable`: a run or send holding no account waits as an
  account wait, asking again 1 s to 30 s apart, and never sends on the runner's
  own credential; a run holding an account keeps it. A host that cannot hold a
  request across a sign-in ends the run with run error
  `provider_code: "auth_required"` and never sends a `signed_out`
  continuation. Evidence for a send handed before a restart ends at the first
  complete read of the host's state after reattach, or 120 s after reattach,
  then settles `outcome_unknown`.

## 0.10.11

- Name `media_limit_exceeded` for terminal media refusals, with typed limit detail when known.

## 0.10.10

- §11.3 defines how runners stamp model tool calls with their message and
  position, and which earlier calls count for the receiving provider.

## 0.10.9

- §9.26 `held_release`: a person's steer, or an urgent message (§9.23),
  can release a call the active run waits on as a hold (§6.1.1
  `tool_held`). The runner sends `tool.yield` on a fresh route declaring
  `held-release/v1`, `call-yield/v1`, `tool-result/v1` and `held-reply/v1`,
  at most once per held call per runner start. An accepted release's terminal
  late entry is the call's tool result, with no `YieldedCall` and no notice.
  The message joins the continued run at its first step boundary. The group
  requires `call_yield`; `check_describe` refuses it otherwise as
  `held_release_without_call_yield`. New `capabilities::HELD_RELEASE` and
  `problem_names::HELD_RELEASE_WITHOUT_CALL_YIELD`. Opt-in: runners that
  don't declare the group are unaffected.

## 0.10.8

- A run cut by a runner restart continues under the same id, regardless of
  runner-specific `on_restart`. Incomplete model replies are requested again.
  A planned stop seals `runner_shutdown` only with an unanswered dispatched
  call; crash recovery seals `runner_crash` with an unresolved dispatch intent.
  A third cut of the same step seals `restart_loop` (`RESTART_LOOP`).

## 0.10.7

- §9.3.5 step facts: `cache.chain: {continued, reason?}` says whether a step
  extended the provider's server-side conversation chain and, when it went out
  in full, why (`first`, `expired`, `account_changed`, `request_changed`,
  `history_changed`, `not_chained`; the set is open). `cache::Chain`,
  `Report::with_chain` and `cache::chain_reason` are new;
  `StepFinished::check` refuses a `reason` with `continued: true` or outside
  the reason grammar.
  Readers first: `cache` is a closed object, so every step-hint reader moves to
  0.10.7 before any runner emits `chain`.

## 0.10.6

- §9.14: `session_held_elsewhere` also answers for a session whose agent was
  archived (an agent-data release to an archive). Its detail then carries
  `archive`, the archive's 32 lowercase hex id, and no `holder`;
  `SessionHeldElsewhereDetail` gains `archive` and `with_archive`. Readers
  first: nothing sends `archive` until runners accept archive releases.

## 0.10.5

- §9.25 wording, no behaviour change: for an error the routed target answered,
  `Ran on <value>.` ends the error's message and the code and detail stay
  unchanged; for a parts result it is the last text part.
- §9.25: only `fed_*` codes are federation refusals. Every other error on a
  routed call is the target's own answer, and a schema refusal from a routed
  target raises no `tool_changed`.

## 0.10.4

- `tool_routes` offers the routing argument only on tools marked `remote: true`.
- Offer an optional string without an enum, so a change to the route values (for
  example, a computer paired or removed) does not alter the model's tool schema.
  Invalid values produce a call error listing the choices.
- Append `Ran on <value>.` to results from a different provider. A selection
  that resolves to the item's own provider is default dispatch, with no
  `tool_route` fact or result suffix.

## 0.10.3

- `plan_notes`: a note whose anchor a view removed before the full apply is
  delivered again at the next request, mid-run included, as a separate
  system-role turn after the last user turn or tool result, on routes with a
  confirmed system-role turn form; otherwise at the next run's start (§10.2).

## 0.10.2

- `plan_notes` compares a refresh with the applied plan plus delivered notes.
  Undoing a delivered difference is a new note; any full apply that drops a
  delivered note waits for reconciliation. `system_note` is required when the
  system text differs from the plan the owner last sent.
- The lenient `RunStatus` reads a `step` it can't decode as absent. 0.10.1
  required `phase`, so a runner that doesn't declare `step_liveness` but sends
  its own `step` object made every active `run.status` fail to decode (§6.7).

## 0.10.1

- Every model step's output is bounded on a runner declaring
  `max_output_tokens`: the caller's cap, else the runner's documented default.
  Where the provider takes no cap, the runner counts streamed output and ends
  the step `length` itself (§9.3.1).
- A step cut at the output limit does not run a tool call whose arguments were
  incomplete; the call gets the new `arguments_incomplete` result and the run
  continues. Three such steps in a row end the run with the new provider code
  `output_limit`. A runner may stop a loop of identical calls with identical
  results with the new code `tool_loop` (§14.7, §12.2, §12.3).
- New describe group `step_liveness`: `run.status` of an active run carries
  `step {phase, last_event_at_ms, idle_deadline_ms, content_deadline_ms}`, and
  the runner fails or ends any attempt that passes a deadline it reported, so
  callers need no timer of their own (§6.7).
- A call its provider answered `held` waits for its late result and is not
  bounded by §14.6.
- Rollout: readers first. Readers of `run.status` check the `step` samples
  before a runner declares `step_liveness`; readers of run errors accept the
  two new codes before a runner emits them.

## 0.10.0

- Add the opt-in `role.describe` `serves` member, including typed snapshots,
  field-path validation and catalog-relative model membership. Ordinary
  describe answers still omit the member.

## 0.9.11

- Text only. `delivered_as` is required on entries from a send whose
  `delivery` is a list. An entry from a string or absent `delivery`
  (`queue`, `steer`, `interrupt`) may carry it or omit it, and readers never
  require it there (§4.2, §9.7). The §9.7 sentence that listed `interrupt`
  and `queue` among list deliveries named modes a list cannot hold.

## 0.9.10

- A failed, timed-out, cut-off or unknown tool outcome gives the model a
  result and the turn continues (§14.6). The runner neither ends the run
  because of that outcome nor dispatches the call again under its key. A Pure
  call cut off by a restart or daemon upgrade can be retried once under a
  fresh key.
- Rollout: runners adopt this rule on their own schedule. No reader or wire
  changes.

## 0.9.9

- A refusal fallback may omit `category` on a step event (§14.3) and its read
  projection (§4.7) when the provider gave no category. Do not invent a value
  or send an empty string. The Rust step fallback field still uses `String`;
  an empty value represents absence and is omitted on the wire.
- Rollout: upgrade readers to 0.9.9 before producers omit `category`. Readers
  on 0.9.8 and older refuse a step fallback record without it.

## 0.9.8

- The plan's composer (the scope owner) can set `yields` on any sender
  (`CONTRACT.md`, §9.23). An attested sender marked `yields: true` can request
  urgent hand-back with a steer-first `yield: true` send. Unscoped sessions and
  runners without `notice_yield` still refuse any `yields` plan member,
  including false.
- Rollout: upgrade runners before a composer sets `yields` on another module's
  entry. Older runners refuse the whole plan.

## 0.9.7

- Host frames become a list (§9.7.1.1): `host_frames` holds one item per framed
  text part, so one message can carry several messages the person sent. Claude
  Code 2.1.332 does this when the person sends twice during one tool call, in
  the `user` message that carries the tool results. `claude_code_mid_turn` now
  pins a second tail, the same 232 bytes plus one newline, for every framed
  part but the last. Each item is verified on its own. Display rows carry the
  list, and a reader draws one message per item.
- Rollout: readers accept both `host_frame` and `host_frames` first. Runners
  send `host_frames` only after that, and a later release removes the single
  `host_frame`.
- A text part with a verified host frame is the person's own message even in a
  tool-result message (§9.7.2), never a send riding a tool result or a notice.

## 0.9.6

- `step.finished.v1` can carry a content-free refusal fallback record (§14.3),
  with the requested model, refusal reason, refused-attempt usage, and recovery
  round. Opted-in assistant reads and display rows can carry the reason in
  `model_fallback`. Update closed step-event readers before runners emit
  `fallback`; bodies without the new members keep their previous bytes.
- `runner_entry` on display rows and opted-in reads marks a runner-written
  entry, not model or person text. `host_stored_no_reply` marks an entry the
  runner wrote because the host stored no reply for a finished model step.
  Other valid codes still identify runner-written entries. The fact changes
  neither stored message bytes nor digests.
- A verified `host_frame` on opted-in reads and display rows separates Claude
  Code's mid-turn wrapper from the person's words without changing stored bytes.
- Contract text only (§9.1, "Calls still running at deletion"): before deleting
  a session's content, withdraw every provider call still awaiting a result by
  its `call_key`. An unanswered withdrawal never delays deletion past its
  deadline. Acknowledge and discard results that arrive after deletion.

## 0.9.5

- Add §14.5: tool calls cut off by an in-place daemon upgrade. A runner that
  declares the daemon's `live-upgrade/v1` module capability holds in-flight
  calls on `module.upgrading`, resolves their custody after the reconnect as
  §14.4 R7 does after a restart, and lists waiting calls in `held_calls` with
  reason `daemon_upgrade`. A call custody doesn't resolve is closed
  `outcome_unknown` with cause `daemon_upgrade`, its text says it may have run,
  and the run continues to its next model call instead of ending.
- `plan_notes` (§10.2): under `notes_until_rebuild`, a `system_note` sent when
  the system text did not change is accepted and ignored instead of refused.
  `plan_notes::check_refresh` and `PlanNotesRefreshRequest::check` follow.

## 0.9.4

- Add host code `display::host_codes::SAFETY_STOP_NOTE` (`safety_stop_note`)
  with its four exact `SAFETY_STOP_NOTE_*_TEXT` constants and the
  `SAFETY_STOP_NOTE_TEXTS` list: Claude Code's own note after a safety
  classifier stops a reply, matched only as the whole text of the flagged
  companion user entry (§4.7).

## 0.9.3

- Contract text only (new §9.3.6, and the rebuild points in §10.2): an effort
  change on a model whose catalog fact `capability.effort_change_cache` is
  `true` is sent in the provider's cache-keeping form, sends no ride, and is not
  a rebuild point, so pending plan changes keep waiting. On `false` or an
  absent fact, the runner rides `effort_change` before the request and pending
  changes apply in that step. A thinking-mode change always rides. The runner
  reports the effort as `variant` in its compaction `ModelRef`.
- Contract text only (§9.14, §9.7.3): only the session's owner may replace a
  runner-sourced `retention_policy` (others are refused `scope_owner_mismatch`);
  a runner that chose storage by `backup` at creation may refuse a different
  `backup` at that replacement as `backup_unsupported` with
  `reason: "backup_fixed_at_creation"`; and a `notice: true` send never creates
  a session or incarnation (`unknown_session`, not retryable).

## 0.9.2

- Contract text only (§9.3.5): a keep-warm request resends the last real
  request's cache prefix byte for byte. Outside the prefix it may change only
  members that cap the answer or how it is returned: the output token cap,
  thinking, reasoning or reasoning-summary settings, streaming, and provider
  fallbacks. A warm never asks for a full answer.

## 0.9.1

- Contract text only: `session.subscribe` is the only surface for `tool_changed`, and its frame may carry a unit such as the message boundary of the refused call.

## 0.9.0

- Add `tool_versions`, refresh `refetch`, `tool_changed` and compatible tool updates at prefix rebuilds.
- Rust upgrade: use `RefreshRequest::new` instead of struct literals and `.with_refetch(...)` when supported. Upgrade live-event readers before emitting `tool_changed`.

## 0.8.66

- Name `host_interrupted` for a turn the host aborted without exiting.
  Interrupt reasons remain an open set; readers preserve unknown values.

## 0.8.65

- §9: a host drain before a planned host update is an untimed wait, never `host_unavailable`.
- §7.1: `tool_input_delta` can name the tool on the first chunk of its
  arguments, including after a display reset and in an attach snapshot.

## 0.8.64

- Add optional `default_variant` to `HeadModel` so readers
  can label the reasoning effort sent by default without treating it as a
  chosen `variant`. Readers that ignore it are unaffected.

## 0.8.63

- Add `session_held_elsewhere` for a session whose agent moved
  to another computer and was released here. It is not retryable here and
  prevents a later send from reincarnating that name until move-back activation.
  Apps and other consumers recognize the code before runners emit it.

- Add opt-in `tool_routes`: a typed optional tool argument selects a provider,
  is stripped before dispatch, and leaves the model's transcript unchanged.
  Dispatch freezes the default pin and transport policy; target late results
  and withdrawals stay with the target, preserving at-most-once behavior.
- Keep `dispatched_to` as the target's string id; add readers-first
  `tool_route: {argument, value}` on routed tool-call reads.
- Add opt-in `fork_tools`: quick questions may use only listed tools whose
  frozen catalogs mark them read-only. Other calls get a fixed result and
  continue. Pin an eight-request cap, `step_limit`, framing placement after
  the cached prefix, and identity/replay rules for both new ask members.
  Fork tools stay on the item's own provider; a routing argument gets the
  same fixed unavailable result instead of reaching another computer.

## 0.8.62

- Add the typed `datetime` plan-template slot with the closed `utc_minute`
  format: integer Unix seconds in `[0, 4102444800)` render as pinned English
  UTC minute text with zero-padded day and time. Invalid values retain the
  existing `invalid_params {field: "template"}` refusal.
- Add the `template_datetime` capability group on `session.send`. Readers
  first: runners declare and render first; a composer sends `datetime`
  templates only to declaring runners. Non-declaring runners refuse such a
  plan as an unknown slot type. Template digests include the slot declaration.
- Pin clock-notice, padding and out-of-range samples with checksums.

## 0.8.61

- Add `serializer_profile::owned_broca::tool_output(output, is_error)` and
  `ToolOutputView` for stored tool output text, ordered media references and
  error status. Pin the conversion with ten identifier-neutralized recordings.
- Add optional `tool_media_refs` (requires `media_refs`) and the readers-first
  `session.read` member `tool_media: "refs"`, valid only with
  `media: "media_refs"`. Opted-in reads preserve structured tool media
  references without bytes. Absent the member, served payloads are unchanged.

## 0.8.60

- Pin the `send_state.v1` bus wake-up for reserved senders of keyed sends,
  including receipt-only changes, retractions, durable publication, headers
  and the at-most-512-byte inline JCS body. Readers re-read `session.send_status`.
- Add `SendStateNotice`, event/version constants, validation and the stable
  message-id helper. Ship eight identifier-neutralized outbox samples and
  exact serializer/checksum tests. No runtime behaviour changes.

## 0.8.59

- Add opt-in `fork_effort` and closed `low`/`medium`/`high` effort hints on
  `session.fork_ask`, with optional `effort_applied` on stored answers. Absent
  members preserve existing wire bytes. Keep strict request decoding.
- Allow only lowering from the head's own effort, for provider/model pairs
  with recorded cache-preservation evidence. Preserve base settings, digest,
  accumulated fork history and parent account routing.
- Include effort in ask replay identity: changing, adding or removing the
  hint for an existing ask id refuses `ask_id_reuse`; identical retries keep
  the original `effort_applied`.
- Upgrading: callers send `effort` only to runners declaring `fork_effort`;
  runners declare it only once they enforce the lowering-only,
  recorded-cache-evidence rule and preserve the base's own request settings.

## 0.8.58

- Add `not_delivered` reason and run-error class `host_refused` for a
  repeatable host or prompt hand-over refusal, with durable proof or a typed
  answer that no model request carried the words. Retire the send in the same
  write. Its own allocated run, if any, ends `error` with no model step and a
  top-level `cause` string that accepts future values. Callers show it as not
  sent with the run's error and never resend automatically; only a new send
  after a change may try again.
- Add provider code `host_policy_refused` for a final managed-policy refusal,
  with the policy's own code or name in `provider_detail_code`. Other host
  refusals use `provider_error`. Ship constants and checksum-pinned send,
  send-status and run-error samples for the refusal causes.
- Name the `host_refused` causes `attachment_unreadable`,
  `host_configuration_invalid`, `host_version_unsupported` and
  `host_policy_refused`, with constants in `errors::causes`. Readers may show
  these named causes and omit unknown causes from the display.
- Add a `host_unavailable` send-status sample beside `host_refused`, paired
  with the existing run-error sample carrying cause `host_unreachable` and
  provider code `provider_error`. The conformance kit round-trips both samples.
- Require readers to accept `host_refused` before runners emit it: older
  readers resend unknown reasons into the same refusal on every backoff.
- Clarify that a never-handed steer is due from acceptance and follows the
  5-minute `host_unavailable` deadline. Only the send ends at that deadline;
  the shared active run ends only on its host's evidence. The no-model-step
  error applies only to a run the send started itself.

## 0.8.57

- Add `not_delivered` reason `host_unavailable` for a due send never handed
  to any host, held only by an unreachable host or one that failed to start
  this time, where a later attempt can succeed. End the wait after 5 minutes
  (300 seconds) from the later of acceptance and becoming due, using durable
  timestamps across runner restarts, and retire the send in the same write.
- End an allocated run with no model step, class `host_unavailable`,
  `provider_code: "provider_error"` and an open top-level `cause`. Upgrade
  callers' readers before emitting the new reason or class. Known repeatable
  failures keep their existing immediate errors and ordinary receipts;
  owner-parked, turn, account, concurrency and context-ceiling waits stay
  unbounded. Reattach never delivers a send already retired by the deadline.
- Ship reason and error-class constants, round-trip tests and checksum-pinned
  send and run-error samples. Runner implementations enforce the deadline.

## 0.8.56

- Add the `deadline-missed` warming stop reason for timing failures, distinct
  from the `auto` cost cap. Readers must accept the new reason before any
  producer emits it.
- Add opt-in `send_promote` and session-bound `session.promote`: atomically move
  the caller's still-queued send into the running turn under the existing steer
  rules, without a second send or a new send state. Require steer support at the
  same declaration level and the caller's current steer admission.
- Pin all four promotion outcomes, durable request-id replay, and terminal
  `request_id_reuse` naming `send_id`. Unsupported runners or harnesses refuse
  `unsupported`. Ship strict request and non-exhaustive outcome/reason types,
  discovery checks and request/reply vectors.

## 0.8.55

- Add optional content-free rewrite facts to `step.finished.v1`: opaque
  account reference, keep-warm status, applied compaction view, tool and system
  digests, and newest signed-floor entry id. Validate identifier grammars and
  require all readers to upgrade before producers emit these members.
- Pin account references to a domain-separated SHA-256 of routing's admitted
  account and credential ids, exposed by `step_events::account_ref`, with
  known-answer vectors. Never send raw ids that may carry account labels.
- Report the shortest lifetime when a request's cache breakpoints differ.
  Completion time and cache lifetime remain the existing `finished_at_ms` and
  `cache` members.
- Allow taking a fork's fixed base at its first ask, refusing and ending the
  fork if the head ran meanwhile or its host was replaced.

## 0.8.54

- Define `not_delivered` by durable proof that the words never ran and can no
  longer run, with retirement in the same write. Add the open `withdrawn`
  reason for an unused host-held prompt whose withdrawal is proven final.
- Limit `not_delivered` to cases where retrying as a new send on a backoff can
  succeed later. Repeatable failures end the run with their own error and keep
  the send's ordinary receipt. Allow proven-unsent hand-over retries under the
  same send id until the runner stops trying; an unavailable host and a send
  queued behind an interrupted turn stay `pending`.
- Name plain host-side hand-over failures with run-error class
  `handover_failed`, `provider_code: "provider_error"` and the existing
  top-level open `cause`, never `interrupted` or `cancelled`. Keep
  `host_relaunch_failed` separate. Upgrade readers before emitting the new
  reason or class.
- Add `detail.cause: "numbers_unknown"` to a `tag_read` `unknown_tag` refusal
  when the runner cannot establish the named part number.
- Fix a fork's prepared base to the head's newest served model request,
  appending its finished answer only when it requests no tool calls, rendered
  as the head's next request would carry it. Exclude unrun later messages and
  refuse an unprovable newest base rather than falling back to an older one.
  The prepared base stays fixed when the head advances; preparing a new fork
  shares the prefix.
- Add send-reason and run-error round-trip coverage without changing the wire
  shape or closing unknown strings.

## 0.8.53

- Clarify that `pending` means durable and not yet delivered, including an
  idle-session send awaiting host hand-over with an allocated `run_id`. No
  hand-over attempt is required before the durable reply.
- Add terminal send state `not_delivered` and its initial open reasons
  `handover_failed` and `routing_refused`. Require a reason
  and no delivery receipt when decoding it; preserve unknown reasons and
  state strings. A same-`send_id` retry stays terminal, and any allocated run
  ends with the refusal and no model step. Upgrade readers before runners
  emit the new state.

## 0.8.52

- Add the dependency-free `plan_facts` capability group for plan-item facts on
  `session.send` and `session.refresh`, with no new operation. Expose it through
  `capabilities::PLAN_FACTS` and the existing group lookup and describe helpers.
- Add `system_text_facts::for_runner` to keep facts unchanged for a declaring
  runner and strip the member from system-text items for other runners.
- Upgrading: composers gate `facts` on `plan_facts`; `harnesses` or `host_facts`
  alone is not sufficient. Runners declare the group only in a build that
  forwards facts. Undeclared runners may refuse the field as `invalid_params`;
  a composer sending it anyway is non-conforming.

## 0.8.51

- Add `errors::is_wait` for account waits plus `concurrency_full`, keeping
  `is_account_wait` narrow: a capacity hold is not an account usage limit.
- Map routing's capacity refusal to a wait at admission and a runner-owned
  pause mid-run. Add `RunReason::ConcurrencyFull` and its `awaits` timing from
  routing's reset; shared error-ending helpers also keep capacity-held work
  waiting rather than classifying it as failed.
- §10.2: a pending plan change whose fetched tools and system text equal the
  effective plan's applies at the next run's start whatever its rung, with no
  plan note and no signed floor.
- §9.17: when a pending change's stamped system-text answer is byte-identical
  to the effective one, a runner may take the newer stamp from the next run
  while the rest of the change keeps its rung.

## 0.8.50

- Add per-harness `RoleDescribe.harnesses` and non-exhaustive `HarnessDescribe`
  with sorted unique `host_facts` tokens. Missing declarations imply no facts;
  this map is independent of routing's hosted-harness declaration.
- Admit optional plan system-text facts using the existing tool-provider
  dependency's shared type. Add a JSON-preserving validation/selection helper,
  require byte-identical forwarding only for providers declaring
  `system-text-facts/v1`, and pin refusal before fetches or writes.

## 0.8.49

- Add optional `cache_write_5m_tokens` and `cache_write_1h_tokens` to
  `RunUsage` and `ModelUsage`, with matching builders. Both types remain
  non-exhaustive, and absent fields preserve existing wire bytes.
- Require aggregate splits to be complete breakdowns of `cache_write_tokens`,
  not additional tokens: both lifetimes must have been reported and summed
  correctly for every counted step. Otherwise omit both; readers keep their
  existing pricing for an absent split. Step events remain permissive about
  partial splits. Keep aggregate decoding lenient: readers use
  `cache_write_split()` to price a complete, summing pair or ignore a malformed
  split without losing the usage or its containing message. Producers MUST NOT
  emit malformed splits; `RunUsage::consistent()` flags them for conformance.

## 0.8.48

- Allow optional host marks, read `host_parts` and tag-read host codes on native
  `synthetic` rows, with the same shape, stored-key order and read/display
  agreement rules as user and assistant rows. Every synthetic part remains
  host text whether marked or not; other roles still refuse host facts.
- Add OpenCode 2's `continued_after_interruption`, `continued_after_output_limit`
  and `continued_after_restart` constants with exact v2.2.3 text bytes. Emit
  these only for whole-text matches on native synthetic text parts, never
  substrings, other roles or guesses. Unknown codes still fall back to text.
- Require readers to pass the synthetic host-code samples before runners emit
  these facts: 0.8.47 readers refuse them. Add display/read/tag-read samples
  and a refused system-row code, with checksum and regression coverage.
- Clarify that readers recognising display `run_status` keep streamed words,
  reasoning and tool-input deltas unchanged: it withdraws nothing. Only
  `display_reset` withdraws streamed words; unknown-event lenient decoding
  still resets the live view.

## 0.8.47

- Name `provider_error` as the required catch-all provider code when no named
  code applies; the provider's own code remains diagnostic detail.
- Pin and type the best-effort display `run_status` signal for live wait changes.

## 0.8.46

- Allow host-part facts, display host marks/codes and tag-read host answers on
  assistant entries as well as user entries. Readers omit host parts when
  quoting either the person or the model. Keep the native synthetic tag-read
  exception unchanged and retain the readers-first rollout.
- Add `server_fallback` and the plugin's documented signature-prefix constants
  for signed reasoning bookkeeping parts. Exact knowledge admits reserved,
  versioned prefixes only at the start of the documented field and part kind;
  whole-block interrupt matching remains unchanged. Shared projections still
  detect nothing and stored/model-bound bytes, digests and tags do not change.
- Add opt-in assistant `model_fallback` read/display facts with required,
  distinct non-empty model ids in the row model's form. Only a well-formed
  boundary marker or the runner's durable replacement record qualifies; readers
  show a quiet note naming both models. Add contextual role/value validation,
  round-trips, refusal tests and fallback samples, including a malformed marker
  that remains a host part without a fallback note.

## 0.8.45

- Add the reader-first `run_awaits` group and open, bounded `RunAwaits`,
  `AwaitPerson` and `AwaitMessage` types. Status, head, run-status stream
  units and paused controls share one wait; terminal errors use the shared
  `errors::expected_party` mapping and other endings carry none. Include
  conservative quoted-message cleaning and cross-surface sample vectors.
- Name `tool_held`, `provider_retry`, `account_free`, `rate_limited`,
  `server_busy`, `quota_reading` and `routing_hold` as open run reasons.
  Keep legacy reason and timing fields until the next breaking release.
- Code building exhaustive `LastRunState` with a struct literal must add
  `awaits: None` (or use `..Default::default()`). Other extended typed
  payloads remain non-exhaustive; subscribe keeps its open body accessors.
- Clarify token-count `exact: true` as the provider's own count from its
  count endpoint or usage. Local tokenizer counts are `exact: false`, even
  when close. Documentation only.

## 0.8.44

- Add the independent `temperature` describe group for
  `generation.temperature`: a finite number from 0 to 2 inclusive, frozen
  at admission for every model response. Declaring runners refuse malformed
  values by field name, clamp to the model's accepted range, and omit the
  setting for models that accept no temperature, without refusing the run.
- Keep the raw wire position and add `SendRequest::temperature()` and
  `with_temperature`, preserving sibling generation settings. Check the
  group's `session.send` requirement alongside the other declared parameters.

## 0.8.43

- Add optional open-string `RunError.cause` with a `with_cause` builder,
  shared by status, result and subscribe control errors. Unknown values are
  retained as strings and treated as absent by readers. Absent causes are
  omitted, preserving the 0.8.42 error bytes. `RunError` remains
  non-exhaustive and does not deny unknown fields.
- Define `signed_reasoning_rejected` for signed reasoning that was changed
  or does not belong to the requested model, with `provider_code` set to
  `request_invalid`. The same request is not retryable as is. Require cause
  recognition to match the whole provider message under its specific error
  type, never a free-text substring. Callers act on the cause, not the
  provider's diagnostic `provider_detail_code`; no recovery rule is defined.
- Pin byte-for-byte cause round trips, unknown values and absent-cause
  compatibility with the existing 0.8.42 error bytes.

## 0.8.42

- Name the self-resuming account-limit pause `RunReason::AccountLimit`, wire
  `account_limit`. The runner resumes the same run on the same account and
  never moves accounts while paused. Add optional `resume_not_before_ms`
  (u64 Unix-epoch milliseconds) to `RunStatus`, head `LastRunState` and the
  paused control event, including the typed `live::RunEnded` payload.
- Keep the original account-limit error on paused `run.result`, without the
  resume floor: polling it classifies the account wait and gives the error's
  time; read `run.status` once for the exact floor. Callers wait on any pause
  as on an active run up to their own deadline; an account-limit pause still
  present then is an account wait, never a failure.
- Compatibility: `RunReason` retains unknown strings as `Unknown`;
  `RunStatus`, `LastRunState` and `live::RunEnded` do not deny unknown fields;
  `SubscribeEvent` keeps extra members in its open body. State/reason strings
  remain open. Older readers decode the additions without adopting 0.8.42
  first; omitted optional members preserve older bytes.
- Code building `LastRunState` with a struct literal must add `resume_not_before_ms: None`.
- Clarify §12.2 timing: `retry_after_secs` names when to ask routing again,
  possibly before the walled account's own `resets_at_ms`. Relative timing
  keeps precedence. Text only.
- Allow §4.9 `session.plan_view` to refuse `transient` with informative
  `cause: awaiting_plan_applied` until the next `plan_applied`. Readers wait
  for that event or the next window open, not a retry timer. Text only.
- Add the account-limit run-status vector and round-trip coverage for the
  status, head and paused event, older bodies and unknown reasons.

- Contract §12.1: a resend is a new send with a new `send_id`. A recorded
  send's id answers from its record for its whole life. A send refused before
  it was recorded leaves no record, so its id may be reused. Text only.
- Contract §4.2.2: reply text on the `session.subscribe` control
  lane is never cleaned. Clients clean it themselves or draw from the display
  lane. Text only.

## 0.8.41

- Extend account waits to run-end errors on every runner. Never fail the work
  for an account wait: continue in the same session saying the previous run
  ended, or replace one-shot work in a new session. Only resend the original
  send when no run began. Paused runs that resume themselves need no caller
  action; unpinned work may move to another model, while pinned work waits.
- Bind retry timing to the account, not the session; a different account may
  resume at once. A send-time refusal binds the whole eligible account pool.
- Add final, non-retryable `account_selection_final` and document the exact
  routing-refusal mapping for send-time and per-model-request selection.
  Unknown routing codes are final, never waits. Per-request runners build run
  errors from routing's answer and timing, not host text or generic errors.
- Add optional diagnostic `RunError.routing_code` and optional
  `LastRunError.provider_code` for wording account waits from the head alone,
  with builders. Both objects are open (no `deny_unknown_fields`); older
  readers ignore unknown members, so readers need not adopt 0.8.41 before
  runners send them. Absent members are omitted with existing bytes unchanged.
- Register the account-selection run codes and extend the error-code vectors.

## 0.8.40

- Breaking change to the closed `session.plan_view` reply: replace
  `pending.note` with optional `pending.notes`, a nonempty array of nonempty
  exact texts in model delivery order. No compatibility member remains.
  App relay readers must adopt 0.8.40 before any runner serves `plan_view`;
  runners serve it only on 0.8.40 or later. No runner has served it yet.

## 0.8.39

- Name the separate account-wait outcome for `session.send` refusals with
  outer code `account_selection_refused` or `account_limit_exhausted`.
  Nothing was sent: hold the work, respect refusal timing before repeating,
  or move it to another model, but never report the work as failed for this
  reason. Runners selecting accounts inside a run need not refuse sends.
- Add `errors::is_account_wait` and refusal constants and register both
  codes. Keep `is_retryable` false for them and classify outcomes by the
  outer code alone, never a diagnostic class or nested routing code.

## 0.8.38

- Clarify that runner-specific `detail.cause` is informational: retry decisions
  use the contract error `code` alone.
- Add opt-in `plan_view` and the closed, validated `session.plan_view` reply:
  exact planned system text with optional UTF-8 provider ranges, ordered tools
  and optional token counts, generation and recorded-time facts, and a newer
  pending generation with an optional note. Require `as_planned: true`; this
  is not a captured provider request. Reuse session-read admission and
  route-bound identity with strict empty params. Refuse `no_plan` or `too_large`
  instead of placeholder text or truncation.
- Add optional `session.send.session_class`, a typed opaque string matching
  `[a-z0-9_-]{1,32}`, its builder and decode validation, and a freezing check.
  Declaring runners freeze a labelled creating send, accept matching or omitted
  labels, and never refuse a valid label on an unlabelled session. Non-declaring
  runners accept and ignore valid labels without storing or freezing them.
- Add the `session_class` discovery group and its `backup_classes` metadata.
  Labels guide storage, backup and cost settings, never authority or model input.
- Readers first: runners adopt 0.8.38 before any sender sends the member to them.
  Older crates may leave it in `runner_params`, where runners checking declared
  parameters may refuse it as unknown. Senders already gate on the declared group
  and continue sending the member only to runners declaring `session_class`.

## 0.8.37

- Add optional `message_id` to `step.finished.v1`, with a builder and
  validation for opaque ids of 1–256 visible ASCII bytes. It copies the
  assistant-message `mid` served by `session.read` and `session.entries`
  without changing attempt identity; attempts that placed no message omit it.
- Require every step-event reader to use 0.8.37 or later before a runner
  emits the new member, since the event body remains closed.

## 0.8.36

- Count an unreferenced `defer_loading: true` addition to the rendered `tools`
  array like any other addition for the signed floor. Appending a system tool
  note, including surfacing an already-declared deferred tool, still preserves
  the floor when `tools` and earlier messages stay byte-identical.
- Mirror compaction's capability-gated `notes_tokens` obligation: count pending
  persistent plan and tool notes on the next request, separate them from
  `system_tokens` only for declaring providers, and account for note growth
  since the last measured request. No public runner wire type changes.

## 0.8.35

- Require a durable, monotonic signed floor when a session's tool set changes
  on a route with prefix-bound signed reasoning, even without compaction and
  across host relaunches. Record it atomically with the tool change and strip
  earlier signed reasoning using the compaction contract's existing strip.
- Define tool-set identity by name, description and RFC 8785 canonical input
  schema, not ordering, tool choice or cache control. Exempt additions consisting
  only of unreferenced deferred-loading tools. Require identical request bytes
  across retry, resume and offline rebuild. No public wire type changes.

## 0.8.34

- Add optional display-only `SpeaksFor.name` (1–64 printable ASCII bytes) and
  `with_name`. Preserve it on stored marks, riding notice facts and delivery
  events, and include it in whole-object retry identity.
- Add `notice_with_speaks_for`, requiring `message_marks`. Only declaring
  runners accept both `notice: true` and `speaks_for`, or an optional name.
  Older request admission explicitly rejects extra speaker members, so callers
  gate names on this group as well as using a version that accepts them.
- Add group-aware admission helpers without changing the legacy helpers;
  legacy combination refusal still names `notice`. Require compaction providers
  to declare attribution before runners project stored marks into entries.
- Add validation, round-trip and retry vectors and tests. Patch bump because
  `SpeaksFor` is non-exhaustive, constructors and helper signatures remain
  compatible, and new behaviour is opt-in. The operator approved the carried-agent
  attribution contract for release.
- Readers first: Magic Context deploys reading `Entry.speaks_for` and declares
  `compaction-entry-speaks-for/v1` before any runner sends the member. Core sends
  `notice` with `speaks_for` only to runners declaring `notice_with_speaks_for`.

## 0.8.33

- Add optional open-vocabulary `host_code` on display parts and `TagReadAnswer`,
  valid only with `host: true`, with 1–64-byte lowercase ASCII/digit/underscore
  shape validation. Unknown or absent codes fall back to text. Publish constants
  for the two exact Claude Code interrupt blocks; native `synthetic` rows have
  no code. Builders set host and code together; clearing host clears the code.
- Add opt-in `ReadMessage.host_parts`, keyed by stored part key in stored order,
  with a builder and contextual role/key/order validator. Readers projecting raw
  entries apply these runner facts themselves; read facts and display rows must
  mark the same parts with the same optional codes. Neither member changes model
  bytes, identity, digests, numbering, compaction, grants or message matching.
- Extend the 0.8.32 readers-first rollout below to cover codes and raw-read facts.
  Add coded/uncoded and invalid vectors, round-trip, shape, builder and older-reader
  coverage. Shared projections still perform no marker detection.

## 0.8.32

- Add optional display-part `host: true` for host-written parts of user entries,
  with an explicit `DisplayPart::with_host` builder. False decodes as absent and
  is omitted on serialization. Shared projections never set it, so upgrading
  alone emits nothing new; runners identify host parts from exact host facts,
  never content guesses. Model bytes and identity remain unchanged.
- Readers show host parts as host notes or hide them, never as the sender's
  words. Native `synthetic` rows follow the same rule without a part flag.
  Verified-word citations omit host parts; a host-only entry is not the person's
  words, even when `tag_read` resolves its tag. Add answer-level `host: true`
  and `TagReadAnswer::with_host` so citation readers can refuse a host part
  without a second read. Citations quote the resolved part, not the whole entry.
- Rollout: display parts, rows, history display entries/pages and live-event
  envelopes and `TagReadAnswer` accept unknown members; none of those response types uses
  `deny_unknown_fields`. Older readers can decode the new member but ignore its
  meaning. Readers MUST update before runners emit `host: true`, `host_code` or
  read `host_parts`: Occipital,
  core (verified words), the phone and desktop apps through Occipital, and
  Magic Context if its compaction views quote user text. Runners set the member
  only after each applicable reader has posted that its support is live.
  Occipital's readiness depends on applying the read `host_parts` fact, not on
  the display-row member, because its readers project raw entries themselves.
- Add host-marked/unmarked projection and tag-read answer vectors, mixed and
  host-only citation examples, and a reader-side `host: false` case.

## 0.8.31

- Document optional `harness.host_start`: owner-only plain-scope head creation
  with a frozen plan and model, no message or run, pre-write refusals that
  create nothing, and replay/drift rules that never create a second head.
- Add strict `HostStartRequest`, `HostStartModel` and `HostStartReply`, the op
  constant and `advertises_host_start`. Add optional describe `extensions`
  with a builder: unknown names are ignored, malformed lists and duplicates
  are refused. Include request, reply and describe sample vectors.
- Add non-retryable `host_unavailable` for a host whose invalid configuration
  or unsupported version needs operator action, preserving its own error code
  in `detail.host_error`. Host-start refusals create nothing.

## 0.8.30

- Ignore unknown names in `role.describe.delivery_order_modes`, as with unknown
  capability groups, instead of refusing the whole description. Unknown names
  declare no known mode; duplicates, empty lists, wrong wire types and missing
  required capability groups remain refused. Keep `UNKNOWN_DELIVERY_ORDER_MODE`
  public, but `check_describe` no longer produces it.
- Clarify that senders use only known modes the runner declared. Readers older
  than 0.8.30 still need a contract upgrade or prior knowledge of every listed mode.

## 0.8.29

- Add template-only `turn_system_cleared` to `delivery_order`, requiring an explicit
  `delivery_order_modes` listing: absence never advertises it, so older decoders
  are not sent the new mode. It needs a tool-result boundary and a
  route confirmed to clear at the next user-role message; otherwise selection
  falls through in list order. Free text never gains system authority.
- Record the chosen form once on the tool-part ride, notices fact and live
  `notice_delivered` event, never as a transcript entry. A cleared ride is omitted
  on a later non-clearing route; a persistent ride never upgrades to cleared.
  Plan notes retain persistent `turn_system` and never use the cleared form.

## 0.8.28

- Clarify that `media_refs` preserves flattened inline tool-result text; only
  media payloads actually present in the inline output are replaced in place.
- Include speaker, notice and keep marks in a send's retry identity, with false
  notice and keep equal to absence. Marks remain outside checksums.
- Clarify that `notice_yield` already implies `delivery_order` through
  `call_yield`; no capability requirement changes.
- Add `admission_reports` for runners that hold their runs' routing admissions
  and send blocking account observations themselves.
- Add optional open-string `notice_delivered.delivered_as` so live readers can
  distinguish delivery forms; absent retains the `tool_result` meaning.

## 0.8.27

- Clarify §9.6.1: `tag_read` still resolves tags for surviving calls across
  compaction cuts and undo, but a call removed by undo refuses `unknown_call`.
  Runners keep nothing about removed messages for this read. No type or wire
  changes.

## 0.8.26

- Add owner-only `tag_read`: resolve model-visible tags against the request
  that made a call, preserving their meaning after cuts and undo. Add typed
  flat selectors and `{entry, part}` answers with display facts, plus named
  `unknown_call` and `unknown_tag` refusals, with canonical request, answer
  and refusal examples under `test-vectors/llm-runner-v1`.

- Add the `notice_keep` group, requiring `message_marks`, and the shared
  `SendRequest::check_notice_keep` admission helper. Only the scope owner's
  attested route may keep a `notice: true` entry; every invalid keep refuses
  before any write. Without the group, even supplied false is refused.
- Persist and serve true `keep` beside entry marks on opted-in reads, raw
  history and display rows; false is absent. Kept notices never ride tool
  results: a delivery list containing `tool_result` refuses naming `delivery`
  because a ride cannot be protected independently of the tool's output.
- Ship accepted/refused send vectors. Roll out runners and providers that decode
  `keep` before core sends it; core sends it only to runners declaring
  `notice_keep`.

## 0.8.25

- Add `notice_yield`, requiring `call_yield`, for scope-owner-requested
  hand-back of waiting calls with reason `urgent_notice`. Reuse the existing
  eligibility, parallel dispatch, five-second wait, durable yielded identity
  and late-result notice rules.
- Add owner-only plan sender `yields` and steer-first send `yield`, with
  shared send and refresh admission helpers and accepted/refused request
  vectors. Notice and speaker marks remain available on these sends.

## 0.8.24

- Pin `display_reset` to the display lane only, including leniently decoded
  unknown events. Applied message, tool and run control state survives resets.
- Require every `streaming` runner to replay the current step's real durable
  controls, in cursor order, before a mid-step `"live"` attach's reset and
  snapshot. Idle live attaches, cursor attaches and start attaches are unchanged.
- Clarify idempotent reader handling when replayed cursors precede a previously
  read head, and the reader-first rollout needed by older reset implementations.

## 0.8.23

- Add optional `cache.key`: 1–128 printable ASCII bytes without spaces, with
  exact plan/creating-send refusal fields, including for null and non-string
  values. Keep the policy's placement and freezing rules from CONTRACT.md
  §9.3.5: `plan.cache` is frozen per run; top-level `cache` is allowed only
  on a planless session's creating send and is fixed for that session's life.
- Define deterministic per-route forwarding of the opaque routing hint,
  independent of lifetime, warming and step reports. Warn against secrets or
  private data in keys; routes without a cache routing hint ignore them.
- Add shared raw-policy validation and accepted/refused cache-key examples;
  `SHA256SUMS` pins the shipped fixture bytes.

## 0.8.22

- Carry display projection failures per part: preserve tool-result text and good
  files with `unprojected` diagnostics, and keep standalone failed parts as
  `other` with their native type, key and optional `reason`.
- Publish fixed, body-independent projection reason constants. Omit the new
  fields on clean rows, retaining existing display bytes and vectors.
- Keep row refusals for never-served entries and bodies without usable shape.

## 0.8.21

- Preserve described media references in OpenCode 2 file `uri`, OpenCode
  AISDK file `url`, and Anthropic base64 source `data` payloads when projecting
  display rows, including tool-result images. Keep OpenCode filenames and
  reject non-string file URLs that are not media references instead of showing
  an empty URL.
- Add checksum-pinned display vectors with invented tool-result images served
  as media references for both OpenCode profiles.

## 0.8.20

- Add opt-in `send_ids`, requiring `message_senders` and `read_display_facts`,
  to guarantee caller-visible `send_id` beside `sender` on opted-in reads and raw
  history. Existing runners need not declare it or serve the new field.
- Readers rely on declaring runners or a present field: any served value must
  equal the send key or returned unkeyed `submission_id`. Message bytes, digests
  and default reads stay unchanged; absence on non-declaring runners is unknown.

## 0.8.19

- Add the flag-only `cache_policy` group and typed cache requests: lifetime,
  optional warming mode and local-time hours. Plan policy is frozen per run;
  a planless session may set its lifetime policy once on its creating send.
  Continuations and sends combining a plan with top-level cache are refused.
- Add pure `cache::check` shape validation and exact plan/creating-send
  refusal fields. Zone recognition remains the runner's responsibility.
  Route support is best-effort; absent policy leaves warming off. Define warm
  byte reuse, cost/count caps, stop reasons and recommended timing.
- Add optional actual cache lifetime (`ttl_ms` or `implicit`) and session
  warming state in `StepFinished.cache`, with checksum-pinned cache vectors.
  The step event still uses `deny_unknown_fields`: every step-hint reader
  must move to 0.8.19 before a runner emits the new member, following the
  readers-first rollout used for the 0.8.7 timing fields. Absent metadata
  remains unknown and preserves older event bytes.

## Unreleased

- Contract §7: read access is checked for a `session.subscribe` stream's
  whole life. When its caller loses read admission (a refresh drops it from
  `readers`, the compaction provider is switched at the next run, or an
  adoption replaces the owner), the runner ends the stream with
  `scope_owner_mismatch`, sending no event recorded after that point.
  §9.19 points to it. Text only.

## 0.8.18

- Add opt-in `restart_survival`, requiring `interrupt_reason` and `live_events`:
  surviving hosts keep active run ids, history identities and cursors across
  crash or orderly runner restart. Pin catch-up ordering, send reconciliation,
  recovery reads/refusals and tool-provider `reply_custody` integration.
- Add typed `HeadMeta.host` degradation and the open interrupted reason
  `host_unknown`. Owner Stop interrupts only the affected session's turn,
  never a shared host process. Add discovery and wire samples with checksums.

## 0.8.17

- Add `stop_all` and `session.stop_all`: durable turn termination followed by
  parallel session-wide cleanup, a 15-second total budget, interrupt-grant
  admission, frozen/applied plan union and durable request-id replay.
- Add the `call_yield` describe group and gated `PlanSender.person` mark.
- Define person-steer hand-back, parallel yield dispatch, durable steer storage,
  yielded held replies without pausing, and durable late-result notices across
  Stop and restart. Add shared helpers and vectors.

## 0.8.16

- Add optional `call_carrier` under `call_identity` to history call facts,
  live tool events and notice/ride identities. Preserve imported keys and
  validate the minting runner's module id without changing absent bytes.
- Add opt-in `fork_answer`: strict prepare, ask and end wire types, open
  fork finishes, per-ask `RunUsage`, and pinned isolation, exact-base,
  replay, expiry, recovery and head-credential routing rules in §9.20.
- Add `fork_idle_s` describe metadata with named missing, undeclared and
  invalid checks, and eight fork refusal codes; only `fork_busy` and
  `fork_account_held` are retryable among the new codes.
- Validate `plan.fork_callers` at admission and refresh only for runners
  declaring the group; otherwise preserve it verbatim and uninterpreted.
  Keep unknown `session.send` members in `runner_params`.
- Contract §11.3: a runner's `call_key` is never reused across any of the
  sessions it serves, not only within one session, as `tool-provider/v1` §4
  now states. Text only.
- Contract §7.1: on one session's stream, a run's `run_finished` or
  `run_paused` comes before the `run_started` of any later run, even when the
  runner learns of both at once. A reader keys run ends by `run_id`, and an
  end naming a run other than the one it last saw start never marks the
  session idle. Text only; no API change.
- Contract §10.2 `plan_notes`: when the runner hasn't confirmed that the
  current route accepts a system-role message in the middle of a turn (the
  form a plan note normally takes), a pending change that includes system
  text is applied in full at that run's first request, with reason
  `no_note_form`. It is never rendered as text with the person's authority. A
  tools-only change stays pending until the next point where the full plan
  applies at no extra cache cost (§10.2's reconcile rule). Text only; no API
  change.

## 0.8.15

- Add independent opt-in `history_intake`, with an additive open-string head
  member for a growing host-history prefix. Reads keep history_version steady;
  sends are accepted while their runs wait for the complete intake. Readers
  cannot seed a new-message boundary until the member is absent on a declaring runner.

- Add opt-in `media_refs`, requiring `attachments` and `transcript_reads`:
  inline reads and raw history with only byte-backed media replaced by refs.
  Add `MediaMode::MediaRefs`, declaration checks and the media-only renderer.
- Add opt-in `plan_notes`, requiring `session_change`, with separate refresh
  policy `notes_until_rebuild`, fixed tool note strings, owner-written short
  system notes, run-boundary delivery, per-call removal gates, and the
  reconcile, restart, anchor and cut rules in contract §10.2.
- Add non-exhaustive `plan_notes::PlanNotesRefreshRequest` and optional
  `system_note` on `RelaunchRefreshRequest`, with declaration-aware checks.
  `RefreshRequest` is an exhaustive public struct; adding a field there would
  break existing struct literals in a patch release. The additive view of the
  same wire body preserves those callers and absent-member bytes.

## 0.8.14

- Contract §9: on an existing session, a route whose scope stamp carries a
  `flow_id` or `run_id` is never admitted as the owner, even when its
  principal matches the owner's. It keeps only what the session grants it by
  name: plan sender or reader rights, or a frozen sender's rights over its own
  sends. Owner operations from it are refused `scope_owner_mismatch` before
  any write. The owner's unscoped or plain-stamped routes are unchanged. Text
  only; no API change.
- Add the opt-in `account_route` group, requiring `routed_accounts`, and the
  typed send setting `account_route: {provider, model}`. A caller acting on a
  routing select answer passes its route names for account admission, renewal
  and reassignment, while the runner keeps its vendor names for model calls.
  The setting is fixed per run; omitted joining values inherit it, and a
  different value refuses before writing. Absent settings keep existing bytes.

## 0.8.13

- Add the opt-in `adopt_open` group, requiring `adopt` and `plans`. On a
  runner declaring it, a plain scope's owner can open a session the runner has
  no record of through `session.adopt`, with its plan, without sending a
  prompt, starting a run or adding history. The opened session answers
  `session.baseline`, `session.head` and `session.read` at once, with an empty
  history. Where the runner also declares `head_sender` and `delivery_order`,
  each sender the plan names sees its own grant on the head before the first
  message. Sessions that already exist, other binds, and runners without the
  group keep today's adoption behaviour.
- Contract §9.7.2: a notice's `send_id` for an unkeyed non-owner send is the
  `submission_id` that send's reply returned. A runner whose reply returned
  none serves no notice for that send, and `(sender, send_id)` stays unique among
  a session's notices. For such a send the value is only a join key, not a
  key to re-send or look up with. Text only; no API change.
- Contract §9.3.1: on a runner declaring `no_tools`, `tools` is fixed by the
  send that creates the session, for every session, not only one with a
  fetch plan. A later send omits it, and the runner refuses it there
  `invalid_params` naming `tools`, even unchanged. A caller never resends
  `tools` on a continuation; dropping it never widens what the model is
  offered. Text only; no API change.
- Contract §9.7.2: where a host stores a tool result as its own entry, the
  `notices` fact sits on that result entry, with `part` the result's index
  there. Readers place a notice by `call_key` either way, and all notices of
  one call are listed on one entry, in delivery order. Text only.

## 0.8.12

- Add the opt-in `message_marks` group. A scope owner can carry another
  agent's words with `speaks_for`, and a module can mark its own automatic
  messages with `notice`. Conflicting marks and unauthorized carriers refuse
  before writing.
- Serve marks beside sender facts on opted-in reads, raw history and display
  rows, outside bodies and checksums. Riding notices and their live events can
  name the agent they speak for. Unmarked sends keep their existing wire bytes.
- Explain the safe reader fallback: unmarked module messages stay visible;
  only positive notice marks or tool-result rides fold away.

## 0.8.11

- Rename 0.8.9's reader names `result_rides`, `rides` and `ride_delivered`
  to `notices`, `notices` and `notice_delivered`: no runner or reader had
  adopted them. Old wire names are not retained. Old Rust type and constant
  names remain deprecated aliases for this release; the public
  `ReadMessage::rides` and `DisplayRow::rides` fields become `notices`, and
  `LiveEvent::RideDelivered` becomes `NoticeDelivered` without field or
  variant aliases. The runner-facing `rides` rendering module is unchanged.
- Add `call_key` and open-string `delivered_as` (currently `"tool_result"`)
  to notice facts, and `text` to the delivery event. Readers place a riding
  notice under its carrying call. Constructor arities remain compatible;
  set the added values with `NoticeFact::with_call_key` and
  `NoticeDelivered::with_text` before serving.
- Serve optional module `sender` beside `mid` in opted-in read entries and
  raw history entries. With both `message_senders` and `read_display_facts`,
  module sends stored under those declarations carry it. Absence proves
  nothing; the fact is outside every checksum and never moves `history_version`.
- Distinguish malformed subscribe `from` (`invalid_params` naming `from`)
  from well-formed cursors no longer held (`cursor_expired`). A store restore
  invalidates every earlier cursor, even when event positions are reused.
  Subscribers recover from either refusal by dropping the cursor, opening
  `"live"` and reading `session.head`.

## 0.8.10

- Add optional `provider_executed` flags and builders to display tool calls
  and results, distinguishing provider-run tools from tool-result text the
  model read. Map OpenCode 2's `executed` and OpenCode AI SDK's stored
  `metadata.providerExecuted` onto both parts. False flags remain omitted
  from existing rows.

## 0.8.9

- Tool-result rides are durable runner records, not transcript entries. Pin
  exact append bytes, list placement, per-model route-support decisions,
  template-only system authority, output-following views and safe pruning.
  Existing ride entries remain stored; tool-result size limits exclude rides.
- Add the dependency-free `rides` helpers and byte vectors, plus the optional
  `result_rides` group with named prerequisites, `rides` reader/display facts
  and `ride_delivered` live events. Facts and events never rewrite history or
  enter checksums. Ride receipts name the carrying `call_key`.
- Contract §4.2.2 (landed as text before this release): an assistant reply whose producing request carried a
  runner-rendered part number is served with W4.6's cleaning
  (`clean_reply(text).text`) applied to its reply text payloads, listed per
  profile, on `session.read`, raw `session.history`, display rows,
  `run.result`'s final text and live text deltas. Reasoning, tool calls and
  results, attachments and a structured-output run's final message are
  untouched, as is the host's stored copy. Scope is decided once per
  message and never reclassified by later plan changes. The served pipeline
  is strip, then clean, then digest. A runner that starts cleaning
  already-served messages validates each old body against its digest, and
  from the raised history_version on serves only cleaned digests, computing
  them on read until it has persisted them. Text only; no API change.

## 0.8.8

- Add opt-in `sender_attribution`: plan senders can request a trusted module
  header stored at intake, verified attribution facts on reads and history,
  and header-free display rows. Existing plans and messages are unchanged
  when the option is absent.

## 0.8.7

- Add optional `sent_to_last_content_ms`, `first_to_last_content_ms` and
  `route_decision_id` to `step.finished.v1`, omitting unknown values. Check
  that first-to-last content time does not exceed send-to-last content time
  when both are known. Preserve 0.8.6 bodies byte for byte when absent and
  require every event reader to use 0.8.7 or later decoders before emission.
- Add the `routed_accounts` discovery group and sign-in method list, with
  `describe::check_routed_accounts` validating token shape, non-empty lists,
  uniqueness and the 64-entry limit without a routing dependency. Require
  `follows_account_choice: true` in the routing runner declaration, define
  pool and credential-id forwarding, and exempt listed methods from routing
  §5.2's key-pool send-without-auth refusal. Other methods remain unchanged.

## 0.8.6

- Require `plans` for `head_selection`; selecting through refresh also needs
  `session_change`. A present model's omitted tier means standard, and
  equality treats that omission and explicit standard as the same selection.
- Define a recorded host model switch: keep the default tier unless the new
  route cannot apply it, in which case record standard and expose it on head.

- Add opt-in `head_selection`: strict `plan.model` decoding and admission
  checks, durable next-run model and tier selection, and optional open-string
  `session.head.service_tier`. Refuse unsupported models or tiers before
  accepting a refresh. Preserve running-run selection and later host switches.

## 0.8.5

- Add optional `ReadMessage::created_at` and `with_created_at` to the
  `read_display_facts` group, served when `include_display_facts: true`: the
  host's recorded creation timestamp for any role, never derived from the
  runner's write, ingest or serve time or from other timestamps. Queued sends
  and steers keep the host's send acceptance time; assistant entries carry the
  host's own message-creation timestamp. Host clocks may step, so no ordering
  against completion time is guaranteed and readers clamp a negative displayed
  duration to zero. Default reply bytes, stored bodies and message/part content
  digests remain unchanged.

## 0.8.4

- Add opt-in `media_only_send`, requiring `attachments`: a non-template send
  with non-empty media content may omit `prompt` or send it empty. In that
  case it stores media parts alone, never an empty text part. Sends with
  neither prompt text nor media remain refused naming `template`.
- Add `SendRequest::check_prompt_for` and `delivery_order_for` for declaring
  runners. The existing helpers retain their strict prompt behaviour, and
  template sends still carry no `prompt`, regardless of media content.
- Add optional `HeadInput` facts and builders for `max_image_bytes` (uploaded
  file bytes, not base64 size) and `max_image_dimension` (longest side for one
  image). Unknown limits remain omitted. A send whose committed image upload
  exceeds a reported limit is refused at admission, before any write, as
  non-retryable `media_too_large`, with only the exceeded limits in
  `MediaTooLargeDetail`; add its constructor and vector.
- Clarify that output-reference numbering may use any durable storage that
  exactly reproduces the producing model request's mapping, not necessarily
  a per-request copy. A recorded reference's part binding never changes, even
  when later numbering reuses its number, and references resolve only to
  parts that request actually showed; other numbers are `unknown_tag`.

## 0.8.3

- Refuse plans naming anyone but the frozen flow/run opener at send admission
  and refresh, before any write, as `invalid_params` naming `plan.senders`.
  Add the pure `scope_admission::check_plan_senders` helper.
- Add opt-in `completed_at` and `reasoning_summaries` read display facts, with
  builders and byte-preserving default serialization. Completion is a host
  finish stamp for assistant entries; summaries index stored content parts.
- Add `display::reasoning_summary` for readable Responses summaries only,
  never opaque content. The `anthropic-messages`, `opencode-aisdk` and `pi`
  projections show such a part as reasoning where they keep it as its own
  display part, without adding stored parts; Pi's tool-result aggregation is
  unchanged.
- Pin runner-initiated host restart/rebuild recovery, for every runner, to
  the recorded effective surface, without refetch or catalog drift; a pending
  refresh is processed afterwards under the normal rules. Failed restore or
  verification ends the next run `host_relaunch_failed`, never the session;
  provider definition changes end a dispatched call, not the session.
- Extend display-fact vectors with completion and reasoning-summary read
  samples; default message bytes and digests are unchanged.

## 0.8.2

- Require the attested owner to create a session under a plain scope, before
  any write. Flow scopes may admit an owner or carrier; run scopes may admit
  only non-owner openers. Runners may be stricter. Pin the admitted sender and
  scope attributes and name later mismatches in sender/flow/run/agent order.
  Frozen-send checks apply even to the scope owner and plan-named senders;
  neither a plan grant nor the optional unkeyed non-owner policy overrides
  them. Read admission is unchanged. Add the four mismatch codes and their
  `detail.field` wire names, with non-retryable entries in the error vectors.
- Add opt-in pure `scope_admission` helpers for start policy and frozen-send
  checks. Existing delivery-order helpers retain their signatures and plan
  grant checks; runners enforce scope admission separately before any write.
- Clarify that reads create no record and an id without a current record
  serves a reserved, empty-only placeholder incarnation. A replacement history
  version is allocated once, strictly greater than every previously served
  version, using the durable high-water; repeated reads keep it. The first
  send creates the real record and incarnation.
- Replace illustrative module ids in samples with role names: `owner-module`,
  `compaction-provider`, `app-server`, `runner-a-head` and `tool-provider`.
  Replace provenance and display-case prose with neutral role words. The
  published serializer-profile identifier is unchanged.

- Contract text only (§10.2): a `refresh_relaunch` relaunch may reinstall
  the host's tools and system text in place, where the host supports that,
  instead of restarting it; every relaunch rule applies either way. A
  relaunch succeeds only when the installed surface, read back from the
  host, matches the pending change; an unobtainable read-back is a failure.
  Fallback restores and verifies the old tools and system text, or ends the
  run `host_relaunch_failed`. Where others can change the host's offered
  tools, the runner gates every model-issued call (a host whose calls can
  bypass the gate can't declare the group) and checks each model request
  against the run's frozen surface at the latest point the host allows,
  restoring it or ending the run. `tool_outside_host_set` applies only to
  runners without `refresh_relaunch`.

## 0.8.1

- `session.user_command` accepts the 0.7 input member `session_ref`, and
  `session.read` accepts the 0.7 input member `lineage_id`. The decoder takes
  an absent, null or string value and discards it, and these request types
  omit both on serialization. Every other unknown member of those two
  requests is still refused. This lets a runner accept 0.7-shaped requests
  during a staged migration; replies, numbering and cursor checks follow 0.8.
  The support is temporary and scheduled for removal in 0.9.
- `lineage_id` does not supply `history_version`: an `after_mid` read without
  it is still refused `invalid_params {field: "history_version"}`, and the
  caller fetches a fresh head and page instead of reusing old ordinals.
- Add `read-renumbering-switch.json`, illustrating one session's read before
  and after the switch to 0.8 numbering.

## 0.8.0

- Require ordinal on every history and display entry. Pre-adoption host
  messages share the one-based count; marker/control rows are not entries.

Breaking release:

- Replace the compaction-provider/v1 integration with a reference to
  `cortexkit-role-compaction` (`compaction-runner/v1`, `compaction-provider/v2`).
  Remove its capability groups, initial-view model-call holds and links between
  successive cut-bounded read windows, notices, views, rides,
  checkpoint anchors, copied-checkpoint fork detection and negotiated edits.
- Remove lineages, model-view reads, `tags`, read tag rows and `session.resolve`.
  Read the entire active path, including below native markers, from ordinal 1;
  zero aliases the first entry. Follow compaction W4.1/W4.2 on every host,
  including dead steps and unfinished OpenCode 1 compaction pairs.
- Require history_version and incarnation on head/read/history pages. Bind
  after-mid cursors to history_version and refuse stale cursors history_changed.
  A durable high-water prevents reuse after session-record loss or restore.
- Add typed, run-fixed route_decision_id, routing_decision_refused before a
  model call on an unknown/expired decision, and caller-only reporting.
- Require compaction_item.preset as the session's role, passed unchanged to
  Setup. Admission names plan.compaction_item.preset when it is missing.
- Reuse tool-provider 0.15.0's 64 KiB measure before rendering. Replace whole
  oversized results with tool_result_too_large carrying bytes/limit; never
  truncate or redispatch. Preserve held and refusal execution states.
- Remove session_ref from user-command bodies. The optional send_status group
  serves session.send_status and the send.status alias until the next break.
- Keep no-provider archive pruning and its page identities; publish part_keys
  when part_digests is absent. Provider plans cannot prune until the compaction
  contract defines acceptance. Remove the v1 pruning gate/view machinery.
- Descriptors publish their own part keys, and output_refs no longer requires
  tags. The retained part_tag template callback uses compaction A3 numbers.

## 0.7.48

- Permit `run.tool_calls` arguments to be rebuilt from requesting messages
  served under §4.2.1, with the same whole-message digest check. A changed
  or missing host row refuses the entire page as non-retryable
  `served_bytes_changed`, naming the first affected message in page order;
  arguments are never omitted or changed. Add a contract example; no new
  paging helper or conformance case is introduced.
- Clarify `session_ref_v1` docs: legacy v1 translation only; new code uses `session_ref` or the runner's reference.
- Refuse any present `plan.senders`, including an empty array or null, on a
  runner without `delivery_order`; document the first send's owner-setting
  exemption from sender grants. Add regression tests.
- Validate optional base64 padding and zero trailing bits in display media
  decoding, with separate regressions for malformed padding and trailing bits.
- Align stored delivery bytes with later authority fall-through, make
  provider-support wording conditional, and remove the obsolete
  `clear_at: next_user_message` analogy. Clarify owner-send drift during a
  pending change, baseline recovery versus reply-time flags, runner-only
  `upfront` hints, and projected display parts; remove a dangling plan-shape
  reference.

## 0.7.47

- Add the `message_senders` guarantee, requiring `history_display` and
  `live_events`: module-principal sends have their attested `sender` and any
  supplied `client_message_id` on the display row before `message_started`.
  This covers start, join and queued sends stored after restart without
  changing event fields, stored bodies or default reads.
- Clarify that absent senders prove nothing and readers decide what a
  present sender means, including whether an app sender relays a person's reply.

## 0.7.46

- Add the `live_ids` group, requiring `live_events`, and per-subscriber
  `LiveSubscribeRequest::with_live_ids` opt-in. Hosts that name messages only
  when storing them can stream provisional display ids, then link them to
  the stored `mid` on `message_started`; control events remain durable.
- Add optional `live_id` fields to display deltas and `MessageEvent`, plus
  `live::validate_live_id` with typed errors and strict event validation.
  Absent fields preserve existing serialized bytes and lenient decoding.

## 0.7.45

- `finish::normalize` accepts a `pi-ai` source for hosts that expose only Pi's normalized `stopReason`: `stop` → `stop`, `length` → `length`, `toolUse` → `tool_calls`, `error` → `error`, and `aborted`, `pending` and `deferred` → `other` (an abort is a user or host cancel, not a provider error). CONTRACT §6.6 adds the table with its sources; `finish-reason.json` adds the samples.

## 0.7.44

- Add the opt-in `finish_reason` group and an open `Finish` type on run
  results and ended status. Missing reasons stay absent; unknown normalized
  values round-trip without a decoding error.
- Add shared provider and host finish normalization, with documented source
  spellings, a tool-call override, and checked public API tables and samples.
  Output limits, including a full context window, normalize to `length`.
  Absent and `other` never prove a reply complete.

## 0.7.43

- `session.read` display facts: on a runner declaring both
  `read_display_facts` and `call_identity`, each `tool_times` item also
  carries `call_key` and `schema_pin`. They're copied from the call's
  stored facts under §9.16's presence rules, absent when not stored, and
  never sent by a runner without `call_identity`. A reader that keeps its
  own records keyed by a call's key and pin, such as an app server's display
  records, gets both identifiers from the page instead of a second read.
  Added `ToolTime::with_call_key` and `ToolTime::with_schema_pin`.
- Contract text: `compaction_unavailable` now names every case it covers: a
  Setup with no answer, a timeout or a rejected answer, and an outstanding
  Setup `view_due` or `view_pending` that did not apply. The old text listed
  only a Setup that failed or timed out with no answer.

## 0.7.42

- Add optional sender succession: a plan sender can name one predecessor for
  keyed retry and status lookup, without delegated sends or withdrawals.
  Shared checks reject malformed or undeclared succession at admission and
  refresh, naming the indexed member before any write.
- Delivery retry comparison ignores `expires_at_ms` for every sender,
  including same-sender retries. This changes which retries match: a changed
  deadline no longer conflicts, and the original deadline still governs.
  `DeliveryOrder::same_payload` compares modes, dedupe key and template.
- Add opt-in display facts to `session.read`: client message ids and ordered
  per-call times/outcomes beside unchanged bodies. Missing facts stay omitted;
  default request and entry bytes are unchanged. All extended types were
  already non-exhaustive, so the additions preserve existing constructors.
- Ship wire samples for both groups with checksum and registry entries.

## 0.7.41

- Refreshed plan senders govern admission as soon as refresh acceptance is
  durable, even during a run or while the rest of the plan waits for a rebuild.
  Sender removals and narrower grants affect later sends, never sends already
  admitted. The same sender list answers `session.head.sender`.
- Add a helper for selecting the sender list from the effective plan and the
  latest accepted pending plan. Apart from sender and reader admission, plan
  changes still follow the next-run rule; senders alone do not touch a
  rung-controlled surface.
- Add opt-in `app_readers` for plan-named read admission, with the same
  acceptance timing as senders. An absent `readers` member keeps that
  runner's current read admission; a present list restricts the six session
  reads named in §9.19, without granting sends or other writes.
- Display tool calls can carry stored dispatch and answer times and an open
  unanswered-outcome string. All three members are omitted when absent;
  existing display rows keep their bytes.

## 0.7.40

- Fix: the plan checks walked `items`, which plans don't carry, so neither
  checked anything on a real plan.
  - `upfront::check_plan` walks the plan's `tool_items`, where a plan
    composer sends tool items. Its refusal field is
    `plan.tool_items[<i>].upfront`, and §9.18 and §10.1 say the hint sits on
    tool items. New `upfront::check_item(item, index, declared)` applies the
    same check to one tool item, for callers that admit items one at a time.
  - `output_refs::check_plan` walks every item list (`tool_items`,
    `system_text_items`, `step_transform_items`) and `compaction_item`,
    since §9.13 refuses the member on any item of a runner without the
    group. Its fields name the item's place: `output_refs::PLAN_FIELD`
    (`plan.tool_items[].output_refs`), `SYSTEM_TEXT_PLAN_FIELD`,
    `STEP_TRANSFORM_PLAN_FIELD` and `COMPACTION_PLAN_FIELD`.
  - The upfront samples use `tool_items`, and tests check plans shaped like a
    composer's, with `tool_items` beside the other item lists.

## 0.7.39

- Add the opt-in `tool_upfront` group and per-plan-item `upfront` list for
  hosts that defer tool definitions. Add admission-validation helpers:
  `upfront::check_plan` for the declaration and list shape, and
  `upfront::resolve`, which reports listed names the item doesn't offer as
  `plan_stale` differences. Neither changes the offered set.
- Pin the rendering, provider-isolation and plan-identity rules in CONTRACT
  §9.18 as runner requirements, and add tool-upfront vectors.

## 0.7.38

- Updates the development-only tool-provider dependency to 0.14 for its
  subc-protocol 0.34 migration; no API or wire change.

## 0.7.37

- Add CONTRACT §4.2.1 and `served_bytes`: a runner that reads from a host
  may keep each served message's digest and a `stripped` flag instead of its
  body, rebuild every read from the host's stored row, and serve it only when
  the rebuilt body's digest matches. Any other difference is refused
  `served_bytes_changed` (`errors::ServedBytesChangedDetail`, `{mid}`), and
  that message is served again only under a new lineage.
- Per-profile strip lists name the members a host rewrites after a message
  finished without changing what the model sees. `opencode-aisdk` leaves out
  a user message's `info.summary`; every other profile's list is empty.
  Messages served before a runner adopts the list keep the bytes they were
  served with (`stripped: false`).
- Add `served-bytes.json` and a `served_bytes_changed` row to `errors.json`.

## 0.7.36

- Add opt-in provider service levels, validated per-wire support in discovery,
  fixed per-run sends, and applied versus provider-confirmed served usage.
- Keep record levels open strings and request levels strict, with named
  unsupported-tier refusals. Export the wire API list for cross-crate drift checks.
- Preserve explicit standard on sends; only an absent request member is omitted.
  Absence means standard when starting a run and inherits a running run's tier.
  Callers that never set the field retain their bytes; older runners ignore it.
- Keep token-only `StepUsage` Copy; owned step tier metadata and a tier-aware
  aggregation helper retain only unanimous reported served values for a run.
- Specify cache-busting tier-change rides and the readers-first notice rollout.
  The closed step-finished bus event is unchanged; tiers live in usage rows.

## 0.7.35

- `role.describe` gains optional `step_hooks`: the step-transform hook call
  sites ([CONTRACT.md](CONTRACT.md) §11.2) a runner runs for every session,
  named as `step-transform-provider/v1` names them (`describe::step_hooks`).
  Previously §11.2 required every hook call site of every runner, and a plan
  composer couldn't tell which runners take step-transform items. The
  contract now requires a composer to add an item only when its
  subscriptions name at least one hook and the runner lists every hook they
  name (`RoleDescribe::serves_step_hooks`), leaving it out otherwise, and a
  runner to refuse a plan whose item subscribes an unlisted hook. Absent or
  empty advertises no hook. `RoleDescribe::with_step_hooks` builds the
  member, and `check_describe` reports a duplicate name as
  `duplicate_step_hook`. Additive: older versions of this crate ignore the
  member when decoding.
## 0.7.34

- `display::projects(profile)` says whether this crate has a display
  projection for a serializer profile: `anthropic-messages`, `opencode-aisdk`,
  `opencode-v2` and `pi`. CONTRACT.md §4.7 now states that the projected-row
  rule applies to those profiles only. For any other profile, such as the
  runner-owned profile, the runner supplies its own projection; the contract
  doesn't prescribe that profile's raw-body-to-row mapping, and its other
  display-row requirements still apply. Additive; no wire change.

## 0.7.33

- Correct two contract sentences and the `try_number_parts` docs, which said a
  dropped part is rendered as its `[dropped §N§]` placeholder. Under an
  applied view, a `drop: true` edit is left out of the request on every
  profile and for every part kind, as compaction-provider §7 already pinned;
  a counted part keeps its number and still counts. A runner-rendered
  placeholder comes from an applicable truncate edit, such as
  `truncate: "placeholder"`. Text only; no code or wire change.

## 0.7.32

- Add `tags::truncate_part`, non-exhaustive `TruncateMode`, `PartContainer`
  and `TruncateRefusal` for profile-exact runner-rendered compaction edits.
  Refuse unknown or inapplicable modes with `truncate_kind`; derive container
  context from stored rows, including Pi result blocks.
- Pin 184 reference vectors across all five profiles, attachment and error
  preservation, numbered/unnumbered placeholders and UTF-16 input boundaries.

## 0.7.31

- Pi (§9.6): a runner's compaction-marker checkpoint is the member
  `details.cortexkit_checkpoint` of its `compaction` entry, written in the
  same append. Neither Pi nor Oh My Pi copies anything from a compaction
  entry's `details` into model content. `details` may hold other members (an
  extension's record, a runner's private records, an early draft's
  `details.cortexkit`); a reader takes only this one, so none of them is
  ever an anchor. An offline move that adopts a Pi head writes the
  member on the in-effect compaction entry and rewrites only that entry's
  `firstKeptEntryId`, in one atomic replacement of the journal.
- Add `tags::PI_MARKER_CHECKPOINT_MEMBER` and
  `tags::pi_marker_checkpoint(entry, session)`. It returns `None` unless the
  entry is a `compaction` whose `details.cortexkit_checkpoint` decodes as a
  `MarkerCheckpoint` naming that session; every other member of `details` is
  ignored.
- `message-checkpoint.json` adds a `pi_marker` section: one compaction entry
  before and after a move's apply, the checkpoint it carries, and seven
  entries that are no anchor.

## 0.7.30

- OpenCode 1 (§4.8): a dead step, an assistant message with no parts, no
  `time.completed` and no `error`, is no longer counted or served by a
  runner declaring `message_checkpoint`. OpenCode 1 never sends a part-less
  message to the model, and never adds a part to a dead step. The rule
  applies to settled rows; a step that may still write to its assistant is
  unfinished. Other part-less messages, including a part-less assistant
  that finished with an `error`, still count, so no other row changes
  eligibility. A message's ordinal and `message_count` change wherever a
  dead step precedes it, so anything that counted dead steps recomputes
  from the predicate. `tags::opencode1_message_counts_with_parts` returns
  `false` for a dead step; the data-only `opencode1_message_counts` is
  unchanged. The `message-checkpoint.json` counting vector adds an
  uncounted `dead-step` between two counted messages and a counted
  `error-step`; `message_count` is now 7.
- Add `serializer_profile::opencode_v2_projected_content(row)`: one decoded
  served OpenCode 2 row's model-visible native units, including synthesized
  shell and working-directory text, so a codec computes part digests and tag
  text from that row alone. It refuses compaction rows and checks only the
  row. A test checks it against `projected_content` for every ordinal-bearing
  row in the recorded and synthetic `opencode-v2-session.json` cases.

## 0.7.29

- Add the opt-in `retract_own_send` describe group, which requires `retract`.
  A daemon-attested sender may withdraw its own pending submission on the
  same session, with the same answers and withdrawal semantics, including
  durability, as an owner's retract. On a session with a recorded owner,
  other non-owners and submissions without a recorded sender stay
  owner-only; request fields never supply the caller's identity.
- Runners that do not declare the group retain the owner-only retract rule
  on owner-protected sessions. On a session with no recorded attested owner, a
  runner may admit any reachable caller; that existing rule is unchanged.

## 0.7.28

- Add the compatible `opencode-v2` serializer profile for OpenCode 2's decoded
  native messages, with dense sequence-ordered ordinals, native-slot part
  counts and inclusive compaction boundaries. Never-sent rows retain ordinals.
- Report self-referencing runner cut markers separately from native cuts;
  the runner's own checkpoint determines their served range. Pin marker
  removal and fallback with recorded revert rows.
- Follow OpenCode 2.2's loader, with 2.0.x support best effort. Preserve
  recorded 2.0.26 stale fork references as named refusals, not repaired rows.
- Share session projection and display helpers. Notices keep their native
  roles; tool calls and outcomes share one native slot; images use descriptors.
- Ship extracted OpenCode 2.0.26 and 2.2.3 stored rows, a deterministic extractor,
  independent session/display expectations and labelled synthetic cases.
- Add `serializer_profile::pi_projected_content(row)`: one served Pi row's
  model-visible content, including synthesized shell text and branch
  summaries, so a codec computes part digests and tag text from the served
  row alone. A test checks it against `projected_content` for every
  projected entry in `pi-session.json`.

## 0.7.27

- Add `serializer_profile::pi_served_body(entry, PiEdit)`, the served body
  for one ordinal-bearing Pi entry given the active path's last context edit
  for it (`PiEdit::None`, `Removed` or `Replaced`). It shares its code with
  `pi_session_projection`, so a runner or reader that receives entries one
  at a time computes the same `served_body` without a second copy of the
  normalization, removal and string-to-text rules. It checks the entry and
  the replacement content only, not journal relationships. A test compares
  it with `served_body` for every projected entry of the recording and the
  synthetic journals in `pi-session.json`.

## 0.7.26

- Serve Pi rows with their context edits applied. `PiOrdinalEntry` gains
  `served_body`: the stored journal row as Pi's loader reads it, with the
  active path's last edit for it applied to its model-visible content.
  An entry no edit targets keeps its stored JSON value; legacy missing or
  null content is normalized as Pi's loader does. A null edit serves the
  row with nothing for the model: `content: []` for a message or custom
  message, an empty `summary` for a branch summary, and
  `excludeFromContext: true` added to a shell run. The row's digest and
  part count are computed over the served body, so a reader that has only
  served rows recounts the runner's parts.
- A late Pi context edit to an entry already served requires the runner to
  start a new lineage from that entry's ordinal. The contract said
  "permits"; this aligns it with the helper's documentation, which already
  said "requires".
- Inside the served window, history entries and display rows follow the
  served body. Only host-history pages below the window serve raw stored
  rows. A planner that reads Pi's journal directly uses
  `pi_session_projection` on the whole journal.
- `pi-session.json` pins every entry's served body, including the recorded
  edit, and adds a synthetic case for each removal shape.

## 0.7.25

- Complete the Pi profile: share durable active-path selection, edited part
  counts, ordinals and native cuts between runners and offline planners.
  Excluded shell runs and removed content retain zero-part ordinals.
- Add Pi display projection with runtime roles, shell command/output text,
  and image descriptors. Keep ordinary image parts and count shell images
  separately from shell text. Raw journal rows remain unchanged.
- Document template sends as visible custom messages, other sends as user
  entries, and late context edits as step-boundary lineage changes.
- Ship checksum-pinned Pi 1.3.0/1.4.0 recordings and independent expected
  session/display results, with clearly labelled synthetic edge cases.

## 0.7.24

- Clarify the runner's optional `history_edit_cost` notices and pre-render
  `chain_reset` rides. Deploy readers first: every compaction provider that
  receives a runner's notices must pin compaction-provider 0.7.9 (or a later
  release defining the header) before that runner sends it, or notice
  digests disagree. No runner wire types
  or behavior outside these optional signals change.

## 0.7.23

Text only; no type, wire shape or test vector changes.

- §9.13 names the `cortexkit-rich-ui-syntax` version this crate depends on
  (0.3.0 at this release) for `scan_references`, the same scanner
  `output_refs::Resolution` uses. It said 0.1.1, which this crate never used.
- The case table lists `held_calls_status_event_matches_run_status`, the
  conformance case added in kit 0.15.25, with its known limit: this document
  doesn't mark which control events are status events.
- Examples that named one implementation now describe the behaviour without
  naming it, and the closing section comparing one implementation with this
  document is removed. It was pinned to a release long superseded.
- `AMENDMENT-NOTES.md`, the review log of an earlier amendment, is no longer
  shipped in this repository. Its outcomes are recorded in `CONTRACT.md`.

## 0.7.22

- Text only: clarify that display `call_key` presence follows either
  `session.read` attribution (§5) or `run.tool_calls` (§6.3), whose keys have
  the same lifetime. No rule, wire shape or type changed.
- Document either reference in the `call_identity` conformance requirements.

## 0.7.21

- Spell out how `turn_system` renders on each provider route: an in-order
  developer input item on OpenAI Responses, a mid-conversation system message
  only on listed Anthropic models and at legal boundaries, and user-authority
  fall-through elsewhere. Keep stored entries at their recorded positions,
  using user authority when the later route cannot accept system text.
- Add six provider-shaped rendering vectors and a structural test for order,
  Anthropic placement and unsupported-route authority. No wire or type change.

## 0.7.20

- Add opt-in `run_cancel_by_interrupt`, requiring `run_cancel` and
  `delivery_order`: a session's currently interrupt-granted plan sender may
  cancel `now`, without starting another turn. Other callers and cancellation
  points remain refused; `session.retract` stays owner-only.
- Add opt-in `refresh_relaunch`, requiring `session_change` and
  `session.subscribe`, for a runner whose host fixes its tool set at start.
  Apply tool-set changes by relaunch at the rung's run boundary, preserving
  history, lineage and ordinals. Optional failures fall back to the old
  definitions while immediately gating removed tools; required failures end
  the run `host_relaunch_failed`. Failed changes remain pending, with an
  optional `Baseline.pending_failure` record and a durable owner control event,
  `session_refresh_failed`. Baseline decoding remains lenient for rollback.
- Preserve exhaustive `RefreshRequest` struct literals with additive strict,
  non-exhaustive `RelaunchRefreshRequest`, carrying optional `required` on the
  same wire body. The next breaking release folds `required` into
  `RefreshRequest` and marks that type non-exhaustive. Add a required request
  vector and old-shape baseline compatibility coverage.
- Make `surface_change` ride ordering explicit: after successful relaunch,
  before the first new-surface request, also for system-text changes without
  restart; no ride on unchanged-surface fallback. Runners declaring neither
  new group retain their existing behavior.

## 0.7.19

- Fix OpenCode 1's finished-summary test in `opencode1_message_counts` and
  `opencode1_message_counts_with_parts`: `summary` now matches JSON `true` or
  any number equal to 1, so a stored `1.0` is excluded like `1`. Before, a
  `{"summary": 1.0, "finish": "stop"}` row was counted. §4.8 states the rule,
  and the row-list vector adds that row as not counted.

## 0.7.18

- Exclude nonempty compaction-only OpenCode 1 messages from §4.8 counts
  and served reads so native cuts preserve §4.5's session-wide ordinals.
  Messages with compaction and any other part still count; empty-part
  messages retain their existing treatment.
- Add `opencode1_message_counts_with_parts`, taking the message row's data
  and the types from its separately stored part rows. Keep
  `opencode1_message_counts`'s existing finished-summary-only behavior for
  compatibility. Update the row-list vector to cover compaction-only,
  mixed compaction/text, and empty-part messages with separate message
  and part rows.

## 0.7.17

- Add opt-in `message_checkpoint` (requires `tag_checkpoint`), optional
  paired `message_count` / `head_cut` on Setup and native marker keys, and
  checked native `next_message_count`. Reuse `read::HeadCut` and its ordinary
  full inline digest (SHA-256 over JSON Canonicalization Scheme, RFC 8785,
  bytes) and Unix epoch millisecond timestamp.
- Pin adoption message numbering, distinct message and tag anchors, the
  after-folded-message anchor when the retained cut disappears, reload and
  missing-key behavior, and OpenCode 1 counted-message rules. Runners without
  the new group keep their existing rules. Add shared anchor and counting
  helpers with worked digest, backward-decoder and revert-table vectors.
- For `message_checkpoint` runners, uncounted host rows are never served on
  any read, on adoption and native lineages alike. Clarify for every runner
  that read stability includes host changes made while the runner was
  stopped: check frozen messages before the next model call and change
  lineage on any difference. No offline certificate format is prescribed.
- Require `message_checkpoint` runners to answer `session.head` during
  their own outstanding Setup without waiting on that Setup or its gates,
  using the newest complete in-effect marker key or earlier Setup checkpoint.

## 0.7.16

- Add the `best_effort` runner reason `host_unsupported` when the host cannot
  send a schema in a constrained form, regardless of route support. Consumers
  still decode reasons as open strings. Add a canonical result/status vector
  and a round-trip/well-formedness test.
- Add the optional `structured_output_per_session` describe group, requiring
  `structured_output`. Its first admitted send fixes the whole member, present
  or absent, for the session; later sends must also omit an omitted first
  member, or match a present first member's whole-member JCS bytes. Changes
  are refused `invalid_params` naming `structured_output` without writes.
  `check_describe` refuses the group alone by name. The default per-run rule
  is unchanged.
- Add the optional `submit_streamed_siblings` describe group, extending
  `session.send` and requiring `structured_output`; `check_describe` refuses
  the group alone with `submit_streamed_siblings_without_structured_output`.
- Contract §6 and §9.4 declare a variant for a runner whose host dispatches
  calls as they stream: earlier submit-step siblings may keep their normal
  dispatched results and are not skipped. Every later call, including later
  `submit_result` calls, is still never dispatched and receives a durable
  `skipped_after_submit` result. The first submitted value still ends the run
  `completed` and is validated. Without the group, the strict rule is unchanged.
- A caller requiring that no sibling ever runs must avoid `submit_tool` on
  such a runner, or offer no tools with side effects in that run.

## 0.7.15

- Text only. Contract §4.3 now says which message `session.head.cut` names
  for a cut a host made before the runner adopted the session: the last
  message the host's compaction folded away, never a message the host keeps
  visible after compacting, such as its compaction marker or the summary it
  shows. A consumer that drops everything up to `cut` therefore never drops
  that summary. `read::HeadCut`'s doc says the same. No type, wire shape or
  vector changes.

## 0.7.14

- Add the `rich_ui_stamp` describe group (contract §9.17), listing
  `session.read` and `session.head`. A runner declaring it copies the rich UI
  stamp `{dialect, catalog_digest}` verbatim from its frozen plan's fetched
  system-text answers (tool-provider 0.13.2's `system_text.rich_ui`) and serves
  it, fixed per run, on every assistant display row the run writes, on the
  run's `run_started`, on `session.head` as `last_run_rich_ui` while
  `last_run_state` names the run, and on the run's assistant `session.read`
  entries when the read opts in with `include_rich_ui: true`. Never on user,
  steered, tool, imported or adopted rows. Absent from such a runner means
  unstamped; from any other runner it says nothing.
- Two fetched system-text answers declaring different stamps are refused at
  admission `plan_stale`, writing nothing, with one `{kind: "rich_ui",
  provider, rich_ui}` difference per stamped answer.
- Add `rich_ui::RichUiStamp` (the same wire form and validation as
  tool-provider's type: a malformed stamp is refused naming
  `rich_ui.dialect` or `rich_ui.catalog_digest`), `rich_ui::plan_stamp` and
  `rich_ui::RichUiConflict`; optional `DisplayRow::rich_ui`,
  `RunStarted::rich_ui`, `ReadMessage::rich_ui` and
  `HeadMeta::last_run_rich_ui`, omitted when absent, with `with_*` setters;
  `ReadRequest::include_rich_ui`, omitted when false, with
  `ReadRequest::check_rich_ui` naming it for a runner without the group.
  `HeadMeta::lineage_consistent` refuses a last-run stamp without
  `last_run_state`. `LastRunState` is unchanged.
- Without the opt-in, `session.read` replies keep their bytes, and every
  existing vector is unchanged. New `rich-ui-stamp.json`.

## 0.7.13

- `reasoning-pruned-profiles.json`: the `owned-broca` `applied_edits`
  example is now a shape a served page carries. It was a `text_with_state`
  text edit, but a served `owned-broca` page serves text as plain `text`,
  because provider state never leaves the runner, so a compaction provider
  building part edits from served parts cannot produce one. It is now
  `tool_call_input_trimmed_keeps_signature`: an assistant `tool_call` with
  trimmed `input` and its `thought_signature`, before the prune and as
  `prune_edit_in` rewrites it (without `thought_signature`). No rule
  changed. The vectors README is updated, and both checksums with it.

## 0.7.12

- Pin that a prune also rewrites the runner's applied view (CONTRACT
  §9.14.1, new "Applied edits are pruned with their parts"). A keep-range
  part edit can re-serialize a part the runner later prunes, such as a drop
  placeholder on an `opencode-aisdk` tool part that still carries the
  call's `thoughtSignature`. When it prunes, the runner applies the same
  per-profile rule to every such edit, in the same commit as the prune, so
  nothing it sends afterwards carries pre-prune bytes. It never drops the
  edit, and it refuses to prune a message whose edit holds a pruned part
  in a form the rule cannot express.
- Add `archive_prunes_reasoning::prune_part_in` (a part's pruned form for
  a profile and kind), `prune_edit_in` (an edit's bytes after a prune of
  its message) and `PruneRefused`, whose `Inexpressible` variant is that
  refusal. Both functions are tested against every profile's `prunes`,
  `not_carried` and `edit_refusals` vectors.
- `reasoning-pruned-profiles.json` gains `applied_edits` per profile: for
  `owned-broca`, `opencode-aisdk` and `pi`, an applied edit before and
  after the prune; empty for `anthropic-messages`, which carries no
  `signature` content. Its checksum is updated.

## 0.7.11

- Correct the `owned-broca` prune rules, which are what
  `carries_pruned_content`, `restored_part` and `restored_by_edit` check.
  0.7.10's `text_with_state` rule looked for `provider_state.signature`,
  which matches no real stored part: a real `provider_state` is
  `{format, data}`. Under `signature`, the rule now goes by `format`
  (`provider_state_formats`). For `gemini` and `google_code_assist`,
  `data` is the JSON string `{"thoughtSignature": ...}`: it is emptied to
  `""`, and non-empty `data` counts as restored. For `open_ai_responses`
  and `open_ai_responses_chatgpt`, `data` is item state: it stays
  byte-identical and never counts. Any other format is not a signature,
  and must be classified in the contract before a runner prunes it. Also,
  0.7.10's `opaque_reasoning` ignored a `reasoning` part's `signature`; it
  now removes that optional signature and keeps `text` byte-identical,
  because on Claude the signature is the encrypted thinking and on Gemini
  it is the thought signature. The `text_with_state` cases in
  `archive-prunes-reasoning.json` and `reasoning-pruned.json` now use the
  real shape, with digests recomputed.
- Pin the runner's duty for requests after a prune (§9.14.1), for every
  profile. Drop any reasoning-type part whose signature or opaque payload
  a prune emptied or removed. Send any other pruned part without the
  emptied member. Never send an emptied member.
- Add per-profile archive-pruning rules (CONTRACT §9.14.1, new per-profile
  table). Until now the prune reference read only `owned-broca` shapes: it
  missed an `anthropic-messages` `thinking` block under `reasoning`, flagged
  its signature under `signature`, and found no parts at all in an
  `opencode-aisdk` (`parts`) or `pi` (`/message/content`) body. New
  `archive_prunes_reasoning::kinds_carried`, `carries_pruned_content_in`,
  `restored_part_in` and `restored_by_edit_in` take the serializer profile
  and read its own part container and members. A profile the table does not
  name answers `UnsupportedProfile`, never "nothing pruned". The functions
  without `_in` are documented as the `owned-broca` reference and answer
  as `_in(owned-broca)` does; their two corrections are in the entry
  above. Every row cites its source. `anthropic-messages` cites Anthropic's
  extended-thinking documentation (a `thinking` block's `signature` is the
  opaque payload, emptied by `opaque_reasoning`). `opencode-aisdk` cites
  OpenCode v1.18.35, which copies AI SDK `providerMetadata` verbatim into
  `part.metadata`. Only listed provider entries count (`anthropic`,
  `bedrock`, `google`, `vertex`, `openai`), plus OpenRouter
  `reasoning_details`, whose `reasoning.text`, `reasoning.encrypted` and
  `reasoning.summary` entries each kind prunes in place; an unlisted entry
  carries nothing until the table lists it. `pi` cites pi's public
  `packages/ai`: a `textSignature` that is OpenAI Responses
  `TextSignatureV1` item state (`{"v": 1, "id", "phase"?}`) stays
  byte-identical under `signature`, while a Google or Vertex thought
  signature is removed.
- Add `test-vectors/llm-runner-v1/reasoning-pruned-profiles.json`: per
  profile, its prunes in native shapes, parts a kind must not match, and a
  refused and an allowed replacement and part edit per carried kind.

## 0.7.10

- Add the session's prune state for runners that declare
  `archive_prunes_reasoning`: `reasoning_pruned: {generation,
  through_ordinal, at_ms}` (`archive_prunes_reasoning::ReasoningPruned`) on
  `session.head` (the authority) and on raw and model `session.read` pages.
  It is absent until the first prune; the generation is 1 after it and rises
  by one in the same commit as every later prune; `through_ordinal` is the
  highest ordinal any prune touched; `at_ms` is for display only. Every
  member is optional and omitted when absent, so existing bytes are
  unchanged (§4.2, §4.3, §8, §9.14.1).
- Pin the runner's duties after a prune of an enrolled session: call the
  provider's Setup, carrying `reasoning_pruned`, before any other provider
  call for a run; let a ready answer replace only `accepts` and, while no
  view has applied, `initial`; and refuse a view whose replace range would
  restore pruned content, `view_refused:<version>:pruned_reasoning_restored`,
  by the kind recorded for each pruned part. The rule is about content, not
  edit shape: it covers a replace range's bytes and a keep-range part edit's
  bytes (a drop restores nothing), from `view.get` and ride answers alike,
  and the bytes include a held part re-serialized inside an edit. The refusal is permanent for
  that view. State the brief head-index window after a prune as allowed
  (§9.14.1, §11.1).
- Add `PRUNED_REASONING_RESTORED`, `PrunedPartAt`,
  `carries_pruned_content`, `restored_part` (replacements) and
  `restored_by_edit` (part edits) as the reference check, and
  `test-vectors/llm-runner-v1/reasoning-pruned.json`: heads never pruned and
  pruned twice, pages repeating the head, an invalid generation 0, and
  refused and allowed replacements for each pruning kind, including a cut
  lineage's head range standing for ordinals below the cut, and keep-range
  part edits refused and allowed for each kind. Existing vector
  files are unchanged.
- Add the four new conformance cases to the §15 table.

## 0.7.9

- Widen the `owned-broca` error output's `module` member: it is now 1 to
  255 bytes of UTF-8 with no control character, instead of 1 to 128 bytes
  of printable ASCII. Readers used to refuse a whole history page over a
  module id with a space, non-ASCII text, or 129-255 bytes, even though
  such ids occur in real deployments; the member's only job is one line in
  the model's text, so the only property it needs is no line break. A
  reader that refuses less cannot break a producer that followed the
  narrower rule, so this change is compatible (§4.4, §13).
- Move the space, non-ASCII and 129-byte module samples from
  `invalid-error-outputs.json` to `valid-error-outputs.json`. Add a valid
  sample with a module of exactly 255 bytes spelled with multi-byte
  characters, so the limit is exercised in bytes, and invalid samples for
  a 256-byte module, a module with a newline, and one with a C1 control
  character. The tab sample stays invalid. `code`, `detail`, `retry` and
  `nothing_sent` are unchanged.

## 0.7.8

- Add the tool-outage members of an `owned-broca` error output: optional
  `module`, `code`, `detail`, `nothing_sent` and `retry` after `message`,
  each omitted when absent, never `null` and never empty. `module` is 1-128
  bytes of printable ASCII 0x21-0x7E, `code` matches
  `^[a-z][a-z0-9_]{0,63}$`, `detail` is one line of at most 1 KiB, `retry`
  one line of at most 256 bytes, and `nothing_sent` only the literal `true`.
  The member set is closed, and readers refuse every violation by member
  and rule. A plain error is unchanged byte for byte (§4.4, §13).
- Pin the runner-neutral rendered block every runner uses for a module
  outage, and the exact `nothing_sent` condition: a refusal at route open,
  or `module_reloading` before the send, never a timeout or a lost reply
  (§11.4).
- Add `serializer_profile::error_output`: `ErrorOutput` with `decode`,
  `check`, `render` and an encoder in the wire order, the non-exhaustive
  `ErrorOutputRule`, `ErrorOutputViolation`, `is_valid_module` and
  `is_valid_code`. Add `test-vectors/owned-broca-tool-outage/` with real
  producer captures, valid boundary samples and one refusal per rule.

## 0.7.7

- Include compaction-provider's `account_change` among the rewrite causes
  covered by `compaction_wait`; account-switch rides follow the same wait
  reporting rule as model-switch rides.

## 0.7.6

- Pin `input_tokens`, cache reads and cache writes as disjoint counts across
  run usage, per-model and session totals, and step events. Require provider
  normalization and deduplication, with separate cost pricing. Document that
  raw normalization belongs in each runner's parser tests, outside the kit's
  canonical scripted usage. Add a one-step disjoint-input usage vector.

## 0.7.5

- Add optional `read::HeadMeta::last_run_error`, its builder/accessor, and
  `read::LastRunError` with open classification and provider retry timing from
  the same run's `run.status`. Absence means not reported, never permanent;
  paused and interrupted runs carry no error summary. Omit text and diagnostics.
- Add `read::RetryAfterSecs`, a finite nonnegative fractional-seconds newtype
  encoded as a JSON number, preserving `HeadMeta: Eq`. Invalid delays are
  omitted from the head, not rounded or replaced with zero. Add an error-head
  vector without changing existing vector bytes.

## 0.7.4

- Add the declared `archive_prunes_reasoning` group, its three pruning kinds,
  and optional `pruned_reasoning` metadata on raw/model read and raw/display
  history pages. Pin native required-field preservation, write-time digests,
  reader replacement rules, at-rest exclusion and compaction Setup opt-in.
  Ship original/served native-format vectors with matching JCS identities.
- Clarify display `model`: runner-written assistant messages always carry
  their recorded model; imported messages without one may omit it. Absence
  means unknown, never the current model or a guess. Document reader rollout.

## 0.7.3

- Add the durable provider-attempt `attempt_id` to `step.finished.v1`, required
  without `harness_step_ref`, with a builder, producer check and decode check.
  Pin its grammar and restore-safe identity independently of display facts.

- Pin a tool result as one numbered part: prefix only its first non-empty
  exposed text block, ignoring empty text for classification and placement.
- Add `ToolResultMediaOnly`, `media_label` and `MEDIA_LABEL_TEXT` for results
  containing non-image media without text; preserve the image-only label.
- Add shared `ToolResultBlock`, `tool_result_kind` and `numbered_block_index`
  helpers. Empty and structured-value-only results do not count; JSON in a
  text block remains ordinary counted text. Add block-rendering vectors.

## 0.7.2

- Add the `call_identity` describe group (contract §9.16). A runner declaring
  it puts `call_key` (the key `session.read` and `run.tool_calls` expose for
  the call, once prepared or dispatched) and `schema_pin` (the
  `tool-provider/v1` pin of the definition the call was dispatched against,
  frozen at dispatch) on every display tool call and on the live
  `tool_started` and `tool_finished` events. A call never dispatched or one to
  a runner-native tool has no pin. `check_describe` refuses the group without
  `history_display` or `live_events` (`call_identity_without_display`).
- Add optional `call_key` and `schema_pin` to `display::ToolCallPart`,
  `live::ToolStarted` and `live::ToolFinished`, omitted when absent, with
  `with_call_key` and `with_schema_pin` setters, and
  `DisplayRow::tool_calls_mut` for filling them. Every existing vector keeps
  its bytes; the new `call-identity.json` pins both members, `call_key`
  only, and neither.

## 0.7.1

- Add default-omitted `min_hold_days` and `deletion_waits_for_readers` describe
  limits; reject a floor above `max_days`. Floors are minima, not additions.
- Add optional `HeadMeta::released` and typed release timestamps and refusal
  detail. Release remains pending and readable throughout the hold, including
  a zero-floor drain window. Existing constructors and absent-member bytes stay
  unchanged; the extended structs were already non-exhaustive.
- Pin same-computer reader-gated deletion and durable, caller-scoped
  `log-read-watermark/v1` progress. Export its capability/op/refusal names and
  strict request and number/null reply types, with new packaged vectors.

## 0.7.0

- Keep the per-session retention policy and live step event releases intact.
  Section 14.3 pins the event's session reference to the shared section 14.1
  derivation on the bare runner module id.
- Breaking: `session_ref(&SessionIdentity { runner, harness, session })` names a hosted session by
  its runner module id, harness and session, with no folder input. The shared
  helper hashes hand-ordered JCS fields exactly as given, without normalisation.
- Named fields make old three-string positional calls fail to compile instead
  of silently reusing the wrong inputs; a compile-fail doctest pins that fence.
  `runner` is the attested principal's bare module id, never `reserved:<id>`
  or any display-form prefix. A vector pair pins those strings as distinct.
- Keep deprecated `session_ref_v1(harness, project_root, session)` only for
  migrating stored refs: re-key live sessions once; ended rows keep v1 refs.
- Pin both derivations in packaged vectors, including runner separation,
  Unicode, escaping and empty-string edges for the new pure derivation.

## 0.6.11

- Additive release alongside `session_retention` from 0.6.10; its policy group
  and §9.14 remain unchanged.

- Omit folder paths from the closed live hint and refuse `project_root` as
  unknown content. Treat `session_ref` as the runner's opaque reference.
  Add `decode_step_finished`, which takes the publisher from the actual live
  subject and refuses a different body `runner`.

- Add the closed, content-free `step_events::StepFinished` body for plain
  `step.finished.v1` bus hints, native durable `StepRef`, and checked
  `role.describe.step_events` policy metadata. Publish only after durability;
  consumers subscribe/buffer before reading durable history and re-query after
  reconnect. Keep step/run usage types unchanged; copy per-step counters with
  `with_usage` and add optional TTL splits and reasoning inclusion facts.
- Add full/minimal vectors and named declaration/closed-decode refusals.

## 0.6.10

- Add the separate `session_retention` group: strict per-session policy on send
  and adopt, describe limits, frozen policy and source/limitation state on head,
  and session-bound owner release with durable pending deletion. Legacy §9.1
  retention and existing wire vectors remain unchanged.
- Pin activity clocks, release ownership independent of parent scopes, deletion
  and restore incarnation safety, backup refusal and best-effort request dumps.
  Add policy/release types, validation, refusal names and shared vectors.
- Additive: the extended public structs (`RoleDescribe`, `SendRequest`,
  `AdoptRequest`, `HeadMeta`) are non-exhaustive. New describe problem names use
  the existing `Undecodable` variant rather than extending the exhaustive enum.

## 0.6.9

- Use `cortexkit-rich-ui-syntax` 0.3.0, which pins `pulldown-cmark` exactly at 0.13.5 instead of 0.13.0, so dependent crates no longer have to downgrade the parser. Every sample parses as before; the runner API and wire are unchanged.

## 0.6.8

- Add `serializer_profile::OWNED_BROCA` and `PI`, and support their part containers in `top_level_part_count` and `ReadMessage::check_descriptor_rows(profile)`. Malformed containers are refused by profile name; existing profiles and wire types are unchanged.
- Pin the four supported profiles' part containers in the contract, with unit tests for message samples, descriptor shapes and malformed-container refusals.

## 0.6.7

- Update the tool-provider test dependency to 0.13.0 for the `tool-result/v1` format rename. Runtime dependencies and wire behavior are unchanged.

## 0.6.6

- Pin part keys as runner-defined opaque strings, not serializer-profile derivations; descriptors list exactly the complete keys served by the entry's tags rows, in the same order, preserving the existing tags Reads rule.
- Add provider-side `ReadMessage::check_descriptor_rows(profile)` for digest shapes, unique keys, profile-derived part counts and exact equality with tag-row keys. Missing tag rows are refused by name. Keep `check_descriptors(keys)` as the runner-side strict order check.
- Add `serializer_profile::top_level_part_count` for `anthropic-messages` and `opencode-aisdk`, refusing unknown profiles by name. Existing vector bytes are unchanged.

## 0.6.5

- Add the `system_text_default` describe group and typed accessor, plus the provider capability name without a runtime tool-provider dependency.
- Pin the joint composer rule and catalog admission check, with terminal `system_text_preset_required`, its typed provider detail, and describe/refusal vectors. Existing vector data is unchanged.
- Keep refusal codes open strings and unknown codes terminal; no refusal-code enum is introduced.

## 0.6.4

- Require cortexkit-rich-ui-syntax 0.2.0. The functions this crate calls
  behave as before, so nothing else changes.

## 0.6.3

Text and vectors only: no wire type or behaviour changes.

- Say what `media: "blocks"` returns: the stored message exactly as the
  runner stores it, including media bytes the runner's own schema keeps
  inline (a `data:` URL, for example). The group adds no member carrying
  bytes, and a stored message need not hold the media's sha256. The frame
  budget still applies: a stored message too large for one reply is refused
  `reply_too_large` in blocks mode, and descriptors mode is how a reader
  pages it.
- Clarify that `reasoning_tokens` is a breakdown of `output_tokens`, never an
  addition to it, so it never exceeds `output_tokens`. A consumer charges
  `output_tokens` once and never adds `reasoning_tokens` on top; a missing
  `reasoning_tokens` means not reported, not zero.

## 0.6.2

- Add the `head_sender` describe group for `session.head.sender`. With the
  group, absence means no grant for the caller; without it, absence means
  unknown, including on older runners. Declaring runners must report the
  owner's grant and every plan-named caller's grant.
- Add `HeadMeta::sender_grant` and non-exhaustive `read::SenderGrant` with
  `Granted`, `NoGrant` and `Unknown` outcomes. Model, usage and incarnation
  semantics and all existing vector bytes are unchanged.

## 0.6.1

- Add ungated `session.head.incarnation`, an optional opaque 1–128-byte log
  identity. Pin OS randomness/non-reuse and preservation across cuts, reverts,
  restarts, restores and exported moves; unknown means readers fall back to
  lineage-scoped claims. Add a vector and byte-length validation.

- Add optional `session.head.model` (`read::HeadModel`) for the runner's
  recorded next-send selection, independent of frozen plan bytes and with no
  describe gate. An absent model means unknown.
- Add the `session_usage` describe group and optional `session.head.usage`
  (`usage::SessionUsage`): flattened run-usage totals with required `since`
  run ID. Pin incremental, durable spend across runs, restarts, adopted turns,
  history versions and compactions; rewinds never subtract spend.
- Add head vectors for both optional members, including two `by_model`
  selections with and without a variant. Existing vector bytes are unchanged.
- Bound every session usage count, including `by_model`, to the exact JSON
  integer range 0 through 2^53 − 1; add accepted/rejected boundary vectors.
- Add ungated `session.head.sender` (`read::HeadSender`), the attested
  caller's delivery grant under the effective next-send plan, including the
  owner form. Absence means no grant, not unknown.
- Clarify `compaction_item.preset` is optional: only name catalog-listed
  presets, and preserve omission on provider calls. Plan items remain generic
  JSON; add a preset-less plan vector and admission/round-trip regression.

## 0.6.0

A breaking release. A runner could not always report a tool call's start
or finish time honestly: a call replayed from history stored before the
runner kept times has none, and the only choices were inventing one or
failing.

- `live::ToolStarted::started_at` and `live::ToolFinished::finished_at` are
  now `Option<u64>`, left out of the event when `None`. A present time keeps
  its exact bytes. `ToolStarted::new` and `ToolFinished::new` take the time
  as `Option<u64>`.
- CONTRACT §7.1: a runner reports the time it recorded, and leaves the
  member out only when it recorded none; it never invents, estimates or
  substitutes one (not now, not zero, not the message's time). A call the
  runner sends to its tool itself carries both. Readers accept a missing
  time and never reconstruct one.
- `live-events.json` adds a `tool_started` and a `tool_finished` replayed
  from history stored without times, and a `tool_times` section naming the
  times a reader gets from them (`tool_times_are_recorded_or_left_out`).
  Existing vectors keep their bytes; `SHA256SUMS` is refreshed.

## 0.5.5

- `output_refs`, requiring `tags`: immutable writing-request records, snapshots,
  descriptors, display metadata, paging and byte-range read shapes. Shared
  vectors pin the canonical JCS record encoding and digest.
- Use published `cortexkit-rich-ui-syntax` 0.1.1 for reply/program scanning and
  exact token slots; enforce reference and snapshot budgets across each set.
- `output_refs::ReferenceSlot` is a runner-owned, non-exhaustive wire type
  with a constructor and getters. Provider-slot byte compatibility is checked
  against the shared catalog vectors only in tests; tool-provider is not a
  runtime dependency.
- Clarify that delivery boundaries depend on host staging, not acceptance;
  staging remains pending, retractable and expiring until delivery.

## 0.5.4

- Add the optional `held_calls` describe group: typed `run::HeldCall` entries
  on run status and status events identify provider late-result waits with no
  deadline. Progress watchdogs leave these runs alone; owner cancellation is
  still allowed. Held reasons remain open, display-only strings.
- Pin late-result application and omission of empty lists, including exact
  status bytes and feature-gated vectors. No public enum variants added.

## 0.5.3

Additive `attachments` group (CONTRACT §9.12). Runners gain session-bound
chunked uploads, decoded-size and commit-integrity admission helpers, and a
shared media marker/text-result renderer. Callers can upload a photo or PDF
larger than one daemon frame, then name committed ids in optional ordered
`session.send.content` after the prompt. Absent content is omitted; existing
prompt-only sends keep their exact bytes. Callers must discover the group
before sending references, since older runners ignore unknown send members.

- New non-exhaustive upload and media-read types, constructors/accessors,
  `ContentPart::upload`, `SendRequest::with_content`, and open upload states.
  Every new refusal travels as a plain code string with a helper predicate,
  so a reader built before 0.5.3 decodes it as an unknown code instead of
  failing. An id from another session is indistinguishable from an unknown
  one.
- Default reads render media as text markers and multi-part tool results as
  ordered newline-joined text. `MediaMode::Blocks` opts in to stored blocks;
  descriptors keep `media_ref`. Message/part digests stay over stored content.
- `session.media_read` serves at most 2 MiB of decoded bytes per chunk, only
  for digests the bound session's history references. Zero-length requests
  probe full size/MIME without returning data. Upload status distinguishes
  lost open data after restart; committed media has pinned retention.
- Packaged vectors cover discovery, every new request/reply/refusal, legacy
  send bytes, marker renders, a text/image/text tool result, and cross-session
  status/commit refusals; `SHA256SUMS` pins their bytes.

## 0.5.2

An additive release. Applications can send through a plan-named sender
while the session owner continues sending independently. These additions
let the owner tell a person's turns from its own, let an app interrupt,
and say whose authority such a run uses. Every new wire member is optional
and left out when absent, so existing payloads keep their bytes; stored
message bodies and the default `session.read` entry gain nothing.

- New capability group `run_cause` (CONTRACT §3, §7.1,
  `capabilities::RUN_CAUSE`). On a runner declaring it, the live
  `run_started` event carries `send_id`, the send that started the run
  (`live::RunStarted::send_id`, `RunStarted::with_send_id`): a queued send's
  own `send_id` (never an id the runner made for its queue), the
  interrupting send for an interrupt (never the interrupted one), and
  nothing only for a turn the host started with no send, such as a person
  typing in the host on an adopted session (§9.5). It is never empty and
  never guessed. It is a group rather than a bare optional member because
  absence must mean something: from an older runner a missing `send_id`
  says nothing, while from a `run_cause` runner it means no send started
  the run. The owner then reads its own `send_id` as its own message, any
  other as an app's (a person's), and none as the person typing in the
  host. A runner that cannot name the causing send does not declare the
  group. `check_describe` refuses `run_cause` without `live_events` by name
  (`describe::problem_names::RUN_CAUSE_WITHOUT_LIVE_EVENTS`).
- The interrupt grant (§9.7). A plan `senders` entry may carry
  `interrupt: true` (`delivery_order::PlanSender::interrupt`,
  `PlanSender::with_interrupt`), frozen with the plan at admission. A named
  sender may send the `interrupt` delivery string only with that grant;
  otherwise it is refused `invalid_params {field: "delivery"}`, writing
  nothing. A granted interrupt behaves exactly as the owner's. `interrupt`
  stays a string; it is not a list mode. The new
  `delivery_order::admit_delivery` admits a string `delivery` from the
  caller: `queue` and `steer` as the lists they stand for (so a sender
  granted `idle_start` may send the string `queue`), `interrupt` on its
  grant. `PlanSender` is `#[non_exhaustive]`, so the new field breaks no
  caller; one that builds it uses `PlanSender::new` and the setters.
- Authority stays the owner's (§9, §9.7), for every runner: a run that a
  named sender's send starts or joins runs under the session owner's
  principal and scope, never the sender's, and its tool calls carry the
  owner's principal.
- A display row (§4.7) of a user message may carry `sender`, the attested
  module id of whoever sent it, where the runner recorded it
  (`display::DisplayRow::sender`, `DisplayRow::with_sender`). Like
  `client_message_id` it is kept beside the stored message, never in its
  body or in the default `session.read` entry, whose readers decode stored
  bodies strictly.
- Runner-owned waits are recognized by `deadline_ms`, not by `reason` (§6,
  §6.1, §7). A run in `active` or `paused` that carries `deadline_ms` is
  in a wait the runner owns and ends by itself, whatever its `reason`; a
  watchdog or owner must not nudge, stop or end it before `deadline_ms`,
  and once that time has passed the run counts as ordinary silence again.
  Callers should key on `deadline_ms` (the new
  `run::RunStatus::runner_wait_until` returns it for such a run), never on
  `reason`, which stays an open, display-only string, so a later wait kind
  needs no watchdog change. A runner sets `deadline_ms` only during such a
  wait, never on a run waiting for a caller, and never later than the
  wait's own bound. The context-ceiling wait is the first such wait.
- New known run `reason` `compaction_wait` (CONTRACT §6,
  `run::RUN_REASON_COMPACTION_WAIT`, `RunReason::CompactionWait`,
  `RunStatus::compaction_wait`). A runner holding a step for a rewrite ride
  (compaction-provider's `ttl_expired`, `model_change` or `surface_change`)
  reports it once the ride's answer has been pending for 1 s
  (`run::COMPACTION_WAIT_REPORT_AFTER_MS`): the run stays `active` with
  that reason and `deadline_ms`, the absolute time the ride's deadline
  ends, on `run.status` and on a durable control event when the wait
  starts; `session.head`'s run state, where served, carries the reason
  only. Both go when the ride
  resolves. A ride answered within 1 s is never reported. It is a
  runner-owned wait, so a watchdog keys on its `deadline_ms`. How long the
  ride may take is now the compaction provider's choice, within the
  runner's cap (compaction-provider 0.5.1, Setup's `ride_wait_max_ms` and
  `ride_wait_ms`). `context-ceiling.json` gains a `compaction_waiting`
  section.
- §9.7 gains informative caller guidance: a sender whose message only
  makes sense inside the run in flight sets `expires_at_ms`, so a send that
  cannot be delivered now does not land in a later run. It adds no runner
  obligation. CONTRACT defines the `[informative]` marker it uses.
- Vectors: `role-describe.json` accepts `run_cause` beside `live_events`
  and refuses it alone; `live-events.json` gains `run_started` with
  `send_id` and a `run_causes` section (a queued send, an interrupt, a host
  turn without `send_id`); `display-requests.json` gains a page whose user
  rows name their `sender`; `delivery-order.json` gains a sender granted
  `interrupt`, a plan refused for a grant that is not a boolean, and a
  `string_admission` section of send requests with a string `delivery`.
  `SHA256SUMS` is updated.

## 0.5.1

An additive release. Every new wire member is optional and left out when
absent, so existing payloads keep their bytes; stored message bodies and the
default `session.read` entry gain nothing. Three new capability groups gate
what an older runner does not serve.

- `session.history` takes `form: "display"` on a runner declaring the new
  `history_display` group (CONTRACT §4.7). Each entry then carries a
  canonical row (`display::DisplayRow`: role, text, parts in order, tool
  calls with their arguments, tool results, files described by refs, and
  `model`) in place of the stored body, on a `display::DisplayPage`.
- The new `display` module holds one pure projection per serializer
  profile, `display::anthropic_messages` and `display::opencode_aisdk`
  (and `display::project` by name). A runner calls it and fills what its
  body lacks with `DisplayRow::with_model` and
  `DisplayRow::with_client_message_id`.
- Caller-chosen cuts: `limits: {arguments_bytes, result_bytes,
  error_result_bytes}` (`display::Limits`) on the display read and on
  `session.subscribe`. A cut ends on a UTF-8 character boundary
  (`display::cut`) and sets `arguments_truncated` or `truncated`. Without
  `limits` nothing is cut. `display::APP_LIMITS` supplies convenience client
  bounds of 2,048, 16,384 and 65,536 bytes.
- `serializer_profile::OPENCODE_AISDK` names the `opencode-aisdk` profile
  and pins its body: OpenCode's stored message `{info, parts}` (§4.4).
- `session.subscribe` carries typed events on a runner declaring the new
  `live_events` group (§7.1, the `live` module): durable
  `message_started`, `message_finished`, `tool_started`, `tool_finished`,
  `run_started`, `run_finished` and `run_paused`, and display deltas in
  the published wire shape, with `mid` and `part` added. Every frame carries
  `seq`, from 1, rising across both lanes; a newly attached stream first
  gets `display_reset` and one coalesced delta per part of the step in
  flight. A reader decodes an unknown event type as `display_reset`.
  `live::LiveSubscribeRequest` is the request with `limits`.
- `session.send` takes `client_message_id` on a runner declaring the new
  `client_message_id` group (§9.11): 1 to 64 characters of `[A-Za-z0-9_-]`,
  shown on the user message's display row, never in `session.read`, and part
  of the send's identity (`SendRequest::with_client_message_id`,
  `client_message_id`, `same_client_message_id`).
- `session.head` may carry `input: {attachments, modalities?, mime_types?}`
  (`read::HeadInput`), what a send that names no model can carry. Absent
  means unknown.
- New vectors: `display-anthropic-messages.json`,
  `display-opencode-aisdk.json`, `display-requests.json` and
  `live-events.json`, pinned in `SHA256SUMS`.

## 0.5.0

A breaking release. A runner never does per-step work, or holds memory, in
proportion to a session's whole length; reads stay within the current
lineage, and the whole history moves to an on-demand op.

- Breaking: CONTRACT §14.2 (new) states the cost rule. Per step, a runner's
  work scales with the messages added since its previous step, plus a
  constant; it never re-reads, re-checks or re-renders the window. Writing
  the model request is excluded. Resident memory scales with the window
  since the latest cut. Acceptance is each runner's own benchmark: 150,000
  seeded messages against 1,000, median step time within 2× and memory
  flat.
- Breaking: a lineage is the readable history from the latest cut, and a
  cut starts a new lineage (§4.5). `lineage_id` changes at a cut, a revert
  and a recovery that drops or rewrites written messages, and at nothing
  else. Read stability holds within one lineage. Ordinals stay
  session-wide and never renumber.
- Breaking: `session.head` gains `first_ordinal`, the current lineage's first
  ordinal (`HeadMeta::first_ordinal`). It is present whenever `lineage_id`
  is, and `HeadMeta::lineage_consistent` now requires it and checks it is at
  most one above `last_ordinal`. `HeadMeta::new` takes it as a parameter.
- Breaking: `session.head` gains `cut: {mid, digest, written_at}`
  (`read::HeadCut`, `HeadMeta::cut`, `with_cut`): the message the latest
  cut folds last, by identity, never content. A lineage without a cut
  carries none and starts at ordinal 0; `lineage_consistent` requires a cut
  whenever `first_ordinal` is above 0. A cut the host made before the runner
  adopted the session may come with `first_ordinal` 0.
- Breaking: a revert that removes the latest cut's message undoes that cut.
  The new lineage starts at the newest cut whose message survives, and its
  first notice descends from the lineage the runner was on at that cut,
  only when the runner had one there; below every cut it starts at
  ordinal 0 with no cut and no descent. Setup runs again either way.
- Breaking: range and after-message reads, and `session.resolve`, refuse a
  position below `first_ordinal` with the new code `before_lineage_start`
  and `detail.first_ordinal` (`errors::BEFORE_LINEAGE_START`,
  `errors::BeforeLineageStartDetail`). The tail reads the newest page
  within the lineage. Resolve no longer answers numbers inside summarized
  history.
- Breaking: Setup runs once per lineage, before the lineage's first model
  call, for every new lineage, a cut's included; a runner may run a cut's
  Setup as soon as it prepares the view carrying the cut. Each tag
  checkpoint belongs to exactly one lineage (§9.6, §11.1). A checkpoint
  comes only on a Setup without `descends_from`; a cut lineage's Setup
  carries `descends_from` and its numbering continues from the old
  lineage's highest number, so a cut renumbers no part. A checkpoint on a
  descending Setup is a failed Setup with reason `checkpoint_on_descent`.
  A runner may refuse reads `transient` while a tag-rendering run waits for
  a Setup without descent, never during a cut's Setup.
- Breaking: `session.head` and every `session.history` page carry
  `history_version` (`HeadMeta::history_version`,
  `HistoryPage::history_version`): it rises at every lineage change but a
  cut (a revert, a rewriting recovery, a restart after lost state), never
  at a cut or an append, and never decreases. `lineage_consistent` and
  `HistoryPage::check` require it with a lineage.
- `session.history` gains ordinal seeks, `from_ordinal` and
  `before_ordinal` (`HistoryMode::FromOrdinal`, `BeforeOrdinal`,
  `read::fields::BEFORE_ORDINAL`), for ordinals the runner assigned; any
  other is refused with the new code `unknown_ordinal`
  (`errors::UNKNOWN_ORDINAL`).
- New group `host_history` with the op `session.history`
  (`ops::SESSION_HISTORY`, `capabilities::HOST_HISTORY`, the new `history`
  module): the session's whole surviving history, paged oldest first by
  opaque `older` and `newer` cursors, from the newest page, `from_mid` or
  `before_mid`. Entries carry `mid` and `written_at` always and `ordinal`
  only where the runner has one; window entries are exactly what
  `session.read` serves, and entries below `first_ordinal` carry no tags.
  A cursor survives a cut; one a revert invalidated is refused with the new
  code `cursor_expired`. A runner that is its own host must declare the
  group; a runner on a host may. The compaction lane never syncs from it.
- `read::fields` gains `CURSOR`, `FROM_MID` and `BEFORE_MID`.
- Vectors: `head.json` regenerated (every answer with a lineage now carries
  `first_ordinal`, and every one above 0 its `cut`; new consistent and
  inconsistent answers, a host cut with `first_ordinal` 0 among them); `errors.json`
  adds the two codes; new `history.json`. `SHA256SUMS` refreshed.

## 0.4.3

Contract text only; no code, wire or vector changes.

- §11.1: the ceiling's run state and `context_ceiling_wait` status apply
  wherever those surfaces are served. A runner that serves none of them,
  such as one without `run_ops` that fronts a host's own requests, reports
  the ceiling to its host, and the refused host request carries the window,
  the size and the cause.
- §11.1: Setup does not run again while the runner holds its recorded
  answer. A runner that no longer holds it, as when a detected restore
  starts a new lineage whose recorded answer did not survive or that the
  runner discards with the lost lineage, calls Setup again before its next
  model call.

## 0.4.2

- Correct the descriptor-mode resolve vector: it previously resolved a
  user-message image, which this contract never numbers. It now resolves an
  image-only tool result with its image ref nested in place; a test checks that
  the tool-result part gets a tag number.

## 0.4.1

Additive for 0.4.0 callers: no published signature changes.

- `session_change` (§10.2) has pinned shapes in the new `session_change`
  module. `session.refresh {plan, policy, generation}` (strict) fetches the
  plan's items as admission does and holds them as the pending change; it
  answers `{accepted_generation, pending, run_in_progress,
  applies_from_next_run}`, and an identical repeat gets the same answer.
  `session.refresh_policy {generation, policy, send_id}` answers `{pending}`
  and is idempotent on `send_id`; `session.flush_prefix {send_id}` answers
  `{pending_generation?}`. Refusals carry typed details:
  `rung_unsupported {surface, rung}`, `pending_superseded {generation,
  pending}`, `already_applied {generation, applied_by}`, and the new
  `generation_stale {accepted}` and `tool_outside_host_set {names}` (a tool
  outside the set the host fixed at start, or a changed definition under a
  kept name; `outside_host_set` decides membership). A refresh can also meet
  admission's `fetch_unavailable`, `plan_stale` and `tool_name_collision`.
- The next-run rule: a change never applies inside a running run; the
  earliest is the start of the next run, and `immediately` means from the
  next run. `session.flush_prefix` applies at the next run, never mid-run
  (it previously said the next step). While a change is pending, a send
  carrying the effective or the latest accepted plan is not drift
  (`check_send_drift`); `plan_drift` then names the latest accepted plan.
- `stop_when.max_steps` (§9.3.1): a run ends `max_steps` only when the step
  that reached the limit requested a tool call that would lead to another
  step. A limiting step with no tool call ends `completed` with its final
  message, directives and structured output, and one calling
  `submit_result` ends as `submit_result` always does.
- Reply bodies: every role reply is exactly `{"result": <answer>}`. New
  `wire::reply_body` builds one, and `wire::read_reply` refuses a bare
  answer or extra top-level keys by name (`ReplyShapeError`). Stream events
  stay bare; a refusal's fields other than `code` and `message`, `class`
  included, live inside `detail`. New `reply-envelope.json` vectors.
- `TRANSPORT_FRAME_LIMIT` (4,194,304 bytes, header included) names the
  limit `reply_too_large` reports; it equals the daemon's
  `MAX_DELIVERED_FRAME_LEN`.
- `tags::try_number_parts` refuses numbering that would pass `u64::MAX`
  with `NumberingOverflow {checkpoint, counted}` instead of repeating a
  number. `tags::number_parts`, which saturates, is deprecated.
  `tag-numbering.json` gains `overflow` vectors.

## 0.4.0

- In-process hosts clean the model's text at their save seam (the hook where
  the host stores a finished reply), by the frozen plan of the run that wrote
  it. The Claude Code gateway cleans on every exposure instead.
- Command cutoffs and expiry follow the same forwarded/never-forwarded distinction as
  crashes: `outcome_unknown` versus `failed`, retained and replayed unchanged.

- `session.read` and `session.resolve` accept strict `media: "inline" |
  "descriptors"` (inline by default). Descriptor reads replace byte-backed
  media and large text, arguments and reasoning payloads in place without
  losing tool pairing or signatures. `ResolveReply.content` is now JSON: the
  inline string is unchanged, while descriptors can be structured content.
  The shared `read::descriptors` primitives provide strict refs, UTF-8 heads,
  and a deterministic 3-MiB per-message budget with a largest-first fallback
  for smaller payloads. Only an over-budget non-payload envelope can still
  refuse `reply_too_large` in descriptors mode.
- `ReadMessage.digest` and `part_digests` carry full-inline content identities
  in descriptors mode, optional in inline mode and independent of tag rows.
  Compaction's existing JCS content-digest implementation moved here and is
  re-exported from the provider crate; payload SHA-256 remains a separate hash.
  New `read-descriptors.json` vectors cover the Anthropic content layouts,
  nested media, paired calls/results, a UTF-8 head crossing, and frame fallback.

Breaking. Tag numbers are no longer a stored, never-reused ledger: a number is
only the name a part shows the model, computed from the transcript, and
everything durable is keyed by the host's own identity (message id, part key,
content digest). CONTRACT.md §9.6 is rewritten around that.

- **Which parts count** (§9.6). A part gets a number if and only if it is
  rendered with one: user text (a steer stored as a user message included),
  a tool result's text (error text included), the model's text, and an
  image-only tool result, which renders a label `§N§ [image]`. Images and
  files in user messages, reasoning, tool calls, the history head, compaction
  markers, `turn_system` messages and empty text never count. One predicate,
  `tags::counts` over the new `tags::PartKind`, drives both counting and
  rendering. Earlier revisions let a runner tag reasoning and tool calls.
- **Numbers.** `checkpoint + position` in the order the runner renders the
  history from the cut, never storage order (`tags::number_parts`, with
  `tags::RenderedPart`). The cut is keyed on the field (`tail_start_id`, else
  the message holding the compaction part), and the anchor falls back from
  in-effect markers carrying a checkpoint for the session to the Setup
  checkpoint at its cut (`tags::anchor`, `tags::Marker`,
  `tags::MarkerCheckpoint`, `tags::SetupCheckpoint`). Gaps exist only behind
  the tail; a dropped part keeps its number as `[dropped §N§]`
  (`tags::dropped_placeholder`).
- **Lineage.** Renumbering a part a read exposed starts a new lineage, and a
  renumbering detected mid-step takes effect at the next step boundary, never
  before that step's tool calls run. That is why `session.resolve` keeps its
  shape with no anchor: it answers the current lineage, and a number no part
  of it shows is `unknown_tag`. Numbers may repeat across lineages.
- **Scope.** Numbering and rendering apply only to sessions whose plan sets
  `render_tags: true`; elsewhere rows carry keys and no numbers. Earlier
  revisions numbered every session of a `tags` runner.
- **Cleaning the model's own tag notation.** The shared functions port the tag
  cleaning in standalone Magic Context, the plugin that manages context inside
  OpenCode and Pi (`tag-content-primitives.ts`, `text-complete.ts`).
  `tags::clean_model_text`, `tags::strip_leading_tag_notation` and
  `tags::render_counted_text` apply on every exposure of text a tag-rendering
  run wrote (`tags::exposed_model_text`,
  `tags::TextWriter`). Untagged runs' text and a structured-output run's final
  text are never cleaned; nor are signed thinking, encrypted reasoning or
  tool-call arguments. In 0.3, rendering left a model's text as written when
  its text part carried provider state (a Gemini thought signature or
  ChatGPT's `phase`). Cleaning now applies on every provider. Earlier revisions
  stored and answered model-written `§N§` byte for byte.
- Descriptor fallback sizing serializes the whole message once, adjusts its
  encoded size by each replacement's exact compact-JSON size difference, then
  checks the final full encoding. A mixed-size vector pins largest-first
  selection and a tie at the cut, alongside the equal-size vector.
- **Freeze and switching.** The rules are frozen per run under
  `runner-tags/v2` (`tags::RULES_FEATURE`). A runner moving from a stored
  ledger switches at its next run or user turn, keeps every stored number,
  takes the ledger's high-water as its starting checkpoint and stays on the
  same lineage; a detected restore starts a new lineage.
- **New describe group `tag_checkpoint`** (requires `compaction`; refused as
  `tag_checkpoint_without_compaction` otherwise): the runner honours a
  compaction provider's Setup checkpoint `{tag_checkpoint, cut}`.
- **New terminal refusals** in `errors::CODES`: `fork_unsupported`
  (`errors::ForkUnsupportedDetail {parent?}`) on `session.send` and
  `session.adopt` for a session the runner knows was forked from a managed
  session, and `template_part_gone` (`errors::TemplatePartGoneDetail {slot}`).
- **Template slots** (§9.7). The `tag` slot type is replaced by `part_tag`,
  whose value is `{mid, part}` (`delivery_order::PartRef`), never a number;
  the runner renders the number the carrying request shows. A part not shown
  refuses the send `template_part_gone` at admission, or ends a queued send in
  the new terminal send state `template_part_gone` (`send::states`,
  `SendReply::slot`). `delivery_order::render` now takes a `shown` lookup
  instead of an `assigned` predicate. **`template_digest` changes** for every
  template with a tag slot: the slot is spelled differently, and a template
  still declaring `tag` no longer decodes, so senders regenerate their
  catalogs.
- **Person-started turns are runs** (§9.5): on an `adopt` session every turn
  the host starts has a `run_id`, appears on `session.subscribe`, and answers
  `run.status` and `run.result`. It carries no `send_id`.
- Every public enum this release adds or extends is `#[non_exhaustive]`
  (`tags::PartKind`, `tags::Anchor`, `tags::TextWriter`, and the extended
  `send::SendState`, `delivery_order::Slot` and
  `delivery_order::TemplateProblem`): a later variant is additive, and a
  `match` on one outside this crate needs a `_` arm.
- Removed: `tags::next_after`, `tags::RenderKind` and `tags::render_text`
  (replaced by `tags::render_part`).
- Vectors: new `tag-cleaning.json` (generated by running standalone's own
  functions, with its test cases and this crate's own), `tag-numbering.json`
  and `tag-checkpoint-describe.json`; `tags.json`, `delivery-order.json` and
  `errors.json` follow the new rules; `SHA256SUMS` regenerated.

## 0.3.10

- Persist user-command invocation records and the terminal `outcome_unknown`
  answer/status after a crash, timeout or lost reply. Retries and status reads
  replay the stored outcome without forwarding again; callers must not retry it
  automatically and must tell the person it may have run. Add `is_outcome_unknown`
  helpers for the open user-command state strings and a status vector without
  changing wire members.

## 0.3.9

- Keep the role independent of tool-provider at runtime. Runner-owned command
  and reply types are checked against tool-provider vectors through a dev-only
  dependency; `unknown_user_command` carries `{command}` detail on both roles.

- Add the independent `user_commands` group, frozen provider-qualified
  baseline commands, owner invoke/status shapes and refusals, and the plan's
  optional boolean `interactive`. Absent baseline bytes stay unchanged.
- Pin history isolation, once-per-invocation forwarding, bounded ordered
  progress, retention and the 2–10 s pull rhythm. Host menus are optional:
  only hosts with out-of-history replies may list commands; built-in or
  already-registered names are qualified by module. Keys use the host's id or
  a shim id minted once and reused on retry. Add packaged vectors.

## 0.3.8

- Add optional `RoleDescribe.delivery_order_modes` and `with_delivery_order_modes` so a runner can name only the list modes it can ever land. Absence keeps the existing group mapping. Presence only narrows it; `steer` still requires `steer`, and `idle_start` still requires `queue`. Legacy string deliveries are unchanged.
- Add `Mode::is_declared_by` for describe-aware decisions; keep `is_declared` as the absent-member mapping. `check_describe` rejects unknown or duplicate mode names, an empty list, missing mode groups, or the member without `delivery_order`. Packaged vectors cover each refusal and a runner advertising only `steer`.
- A list containing only undeclared modes, including modes excluded by this member, is refused immediately as `delivery_unsupported` with the original array in `detail.delivery`, rather than waiting for a boundary it can never reach. The `steer` group does not require `run_ops`: a runner may steer turns it does not own.

## 0.3.7

- Name a third interrupted-run reason, `host_exited` (`run::interrupt_reasons::HOST_EXITED`): the harness host the runner drives exited while the runner itself stayed up. Consumers can match it without a runner's private string.

## 0.3.6

- A delivered steer reports the run's `active` or `finished` state, while `step` belongs only to `delivered.as`. Its stored-message `ref` is always present; `run_id` is present only when the runner declares `run_ops`. A caller without that run capability stops following a delivered `step` with no `run_id`, treating it as neither an error nor a reason to poll `run.status`. The same reply rule covers durable re-sends and `send.status`.
- A `delivery_order` send still waiting for its next possible boundary is a queued send. A runner declaring `retract` answers it `pending` with a `submission_id`, and `session.retract` withdraws it until delivery; a `guaranteed` steer already accepted into its run is not pending and is not withdrawn.
- A `delivery_order` list with no declared mode is refused immediately as `delivery_unsupported`, with the original array in `detail.delivery` and no writes. A list with one declared mode remains accepted; its undeclared members can never be chosen. `delivery-order.json` and the conformance case cover a `steer`-only list against a runner that declares `queue` but not `steer`.
- A stored `turn_system` entry keeps its bytes and role after a model switch. If the next provider cannot accept turn-scoped system messages, the runner sends the same text at user authority instead of dropping the entry or failing the request; `session.read` stays unchanged.
- Add a packaged `send.json` reply for a runner without `run_ops`, alongside the existing delivered-step reply with `run_id`.

## 0.3.5

- Add the independent `turn_directives` group (§9.9), opt-in frozen `directives: ["wake"]`, typed `SendRequest` accessors/builders, and optional `RunResult::directives` / `RunStatus::directives`. Existing sends and results without the group keep their wire bytes.
- Add the stable shared `directives::parse_trailing` parser: completed runs evaluate stored final text only, outside fenced code, without rewriting it. Packaged vectors cover durations, notes, `off` and each parser error. Consumers decode directive names and error reasons as open strings, so a later name or reason still decodes. Range policy (how soon or late a wake may be) stays with the caller.
- `send.status` never acts. Even where a re-send would re-drive a run paused for authentication, it reports `paused` with `pause_reason` and leaves resuming to the caller.
- Pin `run.tool_calls`' requesting-message `ordinal`; add optional `position: u32` and `result_ordinal: u64` plus builders. `position` is the call's 0-based index among its requesting message's tool-call blocks; `result_ordinal` is the `session.read` ordinal of the entry holding its result. From this release a runner declaring `run_tool_calls` MUST send `position` on every entry and `result_ordinal` on every finished call. Consumers match `(ordinal, position)` and locate stored results through result_ordinal, not model ids, list order or profile-specific layouts. Vectors cover both result layouts and repeated model ids across sibling positions.
- Add `interrupt_reason` with durable, open `reason` values on interrupted seals, known `runner_shutdown` and `runner_crash` constants, and result/status/head decode vectors. An interrupted run sealed without a recorded reason (for example, before the runner adopted the group) reports none; consumers never guess one.

## 0.3.4

- Add three independent describe groups, `max_steps`, `max_output_tokens` and `no_tools`, each requiring `session.send`, with matching `capabilities` constants. Callers send each member only after its group is declared; undeclared members retain the existing honour-or-refuse-by-name rule.
- CONTRACT §9.3.1 pins positive `stop_when.max_steps` (one model response per step, ending `max_steps` under §6's atomic hard-stop rule), positive per-response `generation.max_output_tokens` (frozen at admission, capped to the lesser of request and model maximum, never refused for a lower model maximum), and `tools: []` (no plan tools or host built-ins). Non-empty tool lists stay runner-specific; a plan session refuses any later `tools` member. Joining steers retain §9's first-differing-field refusal rule.
- Add `SendRequest::{max_steps,max_output_tokens,no_tools}` accessors that name malformed field paths and matching `with_*` builders. All values remain in `runner_params` at their existing wire positions; limit builders preserve sibling members. `no_tools()` returns `None` for absence, `Some(true)` for an empty list and `Some(false)` for a runner-specific non-empty list.
- Add packaged `run-parameters.json` and `run-parameters-describe.json` vectors, byte-for-byte raw-parameter round-trip and malformed-value tests. No existing wire shapes or vector JSON bytes change.

## 0.3.3

- `session.resolve` answers about the session's current lineage (CONTRACT §9.6). A tag whose part is in the current lineage resolves with that part's current `ordinal` and `mid`, including a part carried across a lineage change that kept its tag. A well-formed tag that no part of the current lineage carries is refused `unknown_tag`, terminal: one the session never assigned, and one assigned only under a lineage the session has left (a fork, a §14 shape-(a) drop, a retention expiry), since tags are never reused and a left lineage never returns. This replaces "a well-formed tag the session never assigned" in §9.6, in the §12.1 error table and on `errors::UNKNOWN_TAG`.
- Following a queued send (§9, §9.7). Once a send answered `pending` with a `submission_id` is delivered, a re-send of its `send_id` answers `delivered: {as: "step", ref}` (`ref` the stored row) with `run_id` the run it joined when it went in as a steer, `{as: "turn", ref}` with `run_id` the run it started when it started one, and `{as: "unknown"}` with `run_id` the run it was handed to, when known, when delivery cannot be confirmed. These answers are durable, §9's "final" rule made explicit for queued sends: a restart never turns them back into `pending` or absent, and `unknown` stays `unknown` even if delivery is later proven. A caller MUST NOT derive a run id from a `submission_id`, which is opaque; `run.status` on an id that names no run answers `{state: "unknown"}` (§6.1). `SendReply::submission_id` and `SendReply::delivered` say so.
- New `send_status` describe group (`capabilities::SEND_STATUS`, §3 and the new §9.8) with the op `send.status` (`ops::SEND_STATUS`), checked by `check_describe` for that op. New `send_status` module: `SendStatusRequest {send_id}`, strict (an unknown field is refused `invalid_params` naming it), and `SendStatusReply`, an alias of `SendReply`. It answers exactly what a re-send of that `send_id` would, from the runner's durable send record, writes nothing and dispatches nothing. A `send_id` the session has no record of for the caller is refused the new terminal code `unknown_send` (`errors::UNKNOWN_SEND`, in `errors::CODES`, not retryable). A caller sends it only to a runner declaring the group and otherwise re-sends the full body.
- Vectors: `send-status.json` (requests, refused requests, replies for `pending`, `step` before and after a restart, `turn` and `unknown`, and the `unknown_send` refusal) and `send-status-describe.json`, listed in `vectors::FILES` and `SHA256SUMS`; `errors.json` lists `unknown_send`, so its bytes and checksum change.
- §15 lists the new conformance cases: `tags_resolve_left_lineage_refused`, `delivery_order_steer_receipt_durable_across_restart`, `send_status_answers_as_a_resend_after_restart` and `send_status_unknown_send_refused`.
- Patch release: every addition is a new item (a module, constants, a group, an error code) or text; no existing type changes shape.

## 0.3.2

- CONTRACT §14 property 4 now names the two valid shapes of a seal around a written but never-dispatched tool call (a run cut after its step was durable but before the call's dispatch intent). (a) Drop the call, which rewrites a written message and so moves the session to a new lineage whose old reads are refused `lineage_changed` (the existing text). (b) Keep the call and append a never-executed result for it in the same durable commit as the run's `interrupted` terminal state, directly after the message carrying the call: the shape the hard-stop rule (§6) already gives every pending, undispatched call (`max_steps`, `stop_when`, `budget_exhausted`, `context_ceiling`), with no dispatch intent recorded. In shape (b) the call is never dispatched and never reported indeterminate, `run.tool_calls` (§6.3) lists it with `outcome: not_executed`, no later model request carries it without its result, the follow-up writes no second result, and every message already read keeps its bytes, so the lineage stays the same.
- Read stability (§4.2) stays absolute: its paragraph now says that a recovery that only appends, such as shape (b), keeps the lineage because no written byte changes. §15's `crash_at_StepRecorded` row lists both shapes.
- Text only: no type, constant or vector changes.

## 0.3.1

- Add per-run token usage, behind the new `run_usage` describe group (`capabilities::RUN_USAGE`, checked by `check_describe` for `run.result`, the op whose answer it extends): `run.result` and `run.status` gain an optional `usage` (`RunResult::usage`, `RunStatus::usage`, `with_usage`), standardizing an existing runner usage shape. A runner declaring the group includes it on every ended run's `run.result`, and on `run.status` once a step has completed (it may send `steps: 0` earlier). An absent `usage`, or an absent total, means not known, never zero.
- New `usage` module: `RunUsage` `{steps, unreported_steps, input_tokens?, cached_input_tokens?, cache_write_tokens?, output_tokens?, reasoning_tokens?, by_model}` and `ModelUsage` (one `by_model` entry per provider, model and variant, in order of first use), both non-exhaustive with constructors; `StepUsage` and `RunUsage::record_step` accumulate a run's steps as §6.4 counts them (a step reporting any field, even a zero, is reported; a total stays absent until a step reports it), and `RunUsage::consistent` checks that `by_model` sums to the totals. `by_model` decodes as empty when absent, which a zero-step usage may be, and always encodes. `run` re-exports the three types.
- Vectors: `run_status.usage_plain.json`, `run_status.usage_unreported_step.json`, `run_status.usage_model_switch.json` and `run_status.usage_reasoning.json`, representative run-status fixtures. Each `usage` round-trips byte for byte, its `by_model` sums to its totals, and absent totals decode as `None`. The adjacent `final_step_finish_reason` and `retries_used` fields remain runner-specific.
- The role's vectors move from the repository's top-level `test-vectors/llm-runner-v1/` into this crate's own `test-vectors/llm-runner-v1/` (same file names and bytes, plus the four above), so they ship in the package. The new `test-vectors` feature makes `vectors` a public module: `FILES` (every file as name and contents), `SHA256SUMS`, `README` and `file(name)`, so a runner pinning this crate by version tests against the same bytes without a checkout. A test checks every file on disk is listed with its exact bytes and its SHA-256. Anyone who read the old top-level path (by checkout or `include_str!`) reads `crates/cortexkit-role-llm-runner/test-vectors/llm-runner-v1/` or `vectors::file` instead.
- CONTRACT gains §6.4 for `run_usage` and its opening paragraph names the new vector location; §3 lists the group, §6 and §6.1 add `usage?` to the answers (§6.1 no longer lists `usage` as a runner member), and §15 lists the conformance case.
- Patch release: `RunResult` and `RunStatus` are already non-exhaustive, so the new field is additive; every other addition is a new item.

## 0.3.0

Breaking: compaction-provider 0.3.0 is async only, so the synchronous compaction interface is removed here too, and the deferred `RunState` change lands. What callers lose or must change:

- Removed `ops::COMPACTION_READY` (`compaction.ready`), `compaction::CompactionReady` and `compaction::ReadyOutcome`, the error code `errors::NOT_SESSION_COMPACTION_PROVIDER` (`not_session_compaction_provider`) and the provider code `errors::provider_codes::COMPACTION_WAIT_EXCEEDED` (`compaction_wait_exceeded`), with the `compaction-ready.json` and `fence.json` vectors. `compaction` keeps only the plan admission check (`PLAN_COMPACTION_ITEM`, `PLAN_COMPACTION_ITEM_FIELD`, `plan_compaction_provider`, `check_plan_compaction`).
- The `compaction` describe group is redefined: a runner listing it implements the runner half of compaction-provider 0.3.0 §3 (Setup, advance notices, views applied at step boundaries, rides, the ceiling, native markers), with `tags`, `context_ceiling` and the `context_ceiling_wait` status. Its ops are now `session.read` and `session.resolve`, and `check_describe` refuses an answer declaring `compaction` without `tags` (`problem_names::COMPACTION_WITHOUT_TAGS`, through `DescribeProblem::Undecodable`). CONTRACT §11.1 describes only that runner half; the per-step status, cursor, request fence, `WAIT` and `compaction.ready` rules are gone, and the `CompactionApplied` kill point now means a fetched view recorded in the write-ahead log.
- `SendRequest.prompt` is now `Option<String>`: a template send carries no `prompt` member, and every other send carries a non-empty one, which a runner checks with the new `SendRequest::check_prompt` (refusing either mismatch `invalid_params {field: "template"}`). A decode no longer fails on a missing `prompt`, so a runner that relied on that must call `check_prompt`; code reading `request.prompt` as a `String` reads `prompt_text()` or the `Option`. `SendRequest::new(prompt, send_id)` is unchanged; `SendRequest::template(send_id, &order)` builds a template send.
- `RunState` is `#[non_exhaustive]` and gains `BudgetExhausted` and `ContextCeiling`, so those states no longer decode as `RunState::Other`; a `match` needs a catch-all arm, and code matching `Other("budget_exhausted")` must match the variant. `RunState::as_str` is new; `is_budget_exhausted`, `is_context_ceiling` and `is_terminal` keep working. The top-level constants `RUN_STATE_BUDGET_EXHAUSTED` and `RUN_STATE_CONTEXT_CEILING` are removed; use `run::states::BUDGET_EXHAUSTED` and `run::states::CONTEXT_CEILING`.

Added, unchanged from the never-published 0.2.7 draft:

- Add runner-owned tags behind the new `tags` describe group (checked by `check_describe` for `session.read` and `session.resolve`). Every exposed part gets a stable key, and every text-bearing part (and any other the runner tags) a durable, never-reused `§N§` per session, assigned before storage or at the runner's first ingest of a part its host stored, recorded in the runner's ledger by (message, part); a fork continues after its parent's highest number. The model's output is stored byte for byte: a model-written `§N§` is never a tag, is never rewritten in storage, and stays as written in signed thinking, encrypted reasoning and tool-call arguments. Correcting one in the model's text is allowed only in the rendering, only where the provider's text part carries no provider state, and only if fixed at the runner's first render of that message.
- `ReadMessage` gains optional `tags: [{part, tag?}]` (`tags::PartTag`, non-exhaustive, `tagged`/`untagged`): one row per exposed part, so every part's stable key is readable, `tag` absent on untagged parts such as images. With `render_tags` on, the exact rendering is the tag, one space, then the text, on user text, a tool result's first text block and stateless assistant text only (`tags::render_text`, `RenderKind`, `RENDER_SEPARATOR`). It also gains the envelope members `role` (`read::role`) and `written_at` (Unix epoch milliseconds), and `delivered_as` (below). CONTRACT §4.2 now pins the read envelope: runner-neutral facts ride beside the opaque body, never only inside it. Message origins and attestation are not in this release.
- New op `session.resolve {tag, range?}` (`tags::ResolveRequest`, strict; `tags::CharRange` counts Unicode scalar values) answering `{tag, ordinal, mid, part, content, range?}` (`tags::ResolveReply`, lenient) with the part's exact stored content. A malformed tag or an out-of-range range is `invalid_params` naming `tag` or `range`; an unassigned tag is the new terminal `unknown_tag`.
- Tag rendering is the fetch plan's optional `render_tags` member (`tags::plan_render_tags`, `tags::check_plan`, `SendRequest::check_render_tags`); absent means off, and tags exist either way. A non-boolean, or `true` to a runner without `tags`, is refused `invalid_params {field: "plan.render_tags"}`.
- Add `delivery_order` behind the new group of that name: `delivery` on `session.send` is now a string or an ordered list, `delivery: [tool_result | turn_system | steer | idle_start]`, decoded once (`SendRequest` gains the field `delivery_order: Option<Vec<delivery_order::Mode>>`, set when the wire `delivery` is a list; read with the members as `SendRequest::delivery_order()`, written with `with_delivery_order`). At each boundary the first possible mode wins (`choose`, `Boundary`); a list without `idle_start` never starts a run. A string keeps its meaning: `queue` (or absent) = `[idle_start]`, `steer` = `[steer, idle_start]`, `interrupt` has no list form (`legacy_equivalent`). The overload fails closed: a runner without the group refuses a list `invalid_params {field: "delivery"}` (`SendRequest::check_delivery_order`), as an older runner's strict decode already does. The members `dedupe_key`, `expires_at_ms` and `template` are valid only beside a list (`delivery_order::MEMBERS`); on a group runner, any of them with a string or absent `delivery` is refused naming the member.
- `dedupe_key` replaces a queued, undelivered send from the same sender (`replaces`), which ends in the new terminal send state `superseded`; `expires_at_ms` drops an undelivered send as `expired` (`send::states`, `SendState::Superseded`/`Expired`, observed by re-sending the `send_id`). A delivered send is an entry carrying `delivered_as: {mode, call_key?}` (`EntryDelivery`); `tool_result` never changes the stored tool result.
- `turn_system` is possible only for a plan template's rendering under the sender, matching its JCS SHA-256 digest (`template_digest`), with typed slots validated by the runner (`render`, `Slot`: integer with min/max, percentage, tag, enum; no string slots). The plan's new `senders: [{module, idle_start?, templates?}]` (`PlanSender`, `Template`, `plan_senders`, `check_plan`) names the non-owner senders; on a `delivery_order` runner any other non-owner is refused `scope_owner_mismatch`, matched on the attested principal (`admit`), and a sender may list `idle_start` only with its plan grant.
- A template send carries `template: {id, digest, slots}` and no `prompt`, and has one text, the runner's rendering, whatever mode carries it (`SendRequest::template` builds one); a template beside a `prompt`, empty or not, or a send with neither a template nor a non-empty `prompt`, is refused naming `template` (`SendRequest::check_prompt`), and a template that cannot render (unknown id, digest mismatch, a missing, undeclared or invalid slot) refuses the send naming `template`. Only a rendered template that cannot go out as `turn_system` falls through, as the same text at user authority.
- `session.read` pins three runner obligations (CONTRACT §4.2): only finished messages are entries; an entry's bytes, part keys and tags never change under its lineage (a host change that reaches the model, or a crash recovery that drops or rewrites a written message, starts a new lineage; §14 property 4 now says so); and host records a runner writes for its own compaction bookkeeping are outside the transcript.
- Add `run.tool_calls` behind the new `run_tool_calls` group: a run's calls in dispatch order, `{tool_call_id, call_key?, name, args, outcome, result_bytes?, dispatched_to?, ordinal}` (`tool_calls::RunToolCall`; `outcome` open, `tool_calls::outcomes`), paged by count and bytes like `session.read` with an opaque `after`/`next` cursor and `limit`. `args` is never truncated; a single call too large for a frame is `reply_too_large` with the new `ReplyTooLargeSubject::ToolCall {run_id, tool_call_id, call_key?}`. An unknown run is `unknown_run`.
- Add the terminal refusal `context_ceiling` with `errors::ContextCeilingDetail {window, size, cause}` (non-exhaustive; causes `view_timeout`, `provider_unavailable`, `over_window` in `errors::context_ceiling_causes`, decoded open). A send that would start or join a run at or over the ceiling is refused and writes nothing; a run reaching it at a step boundary ends in the new non-error terminal state `context_ceiling` (`RunState::ContextCeiling`, `RunState::is_context_ceiling`, recognised by `is_terminal`), with the detail on `RunResult`/`RunStatus` (`context_ceiling`, new optional members) and pending calls given the never-executed result `tool_result_reasons::CONTEXT_CEILING`. A provider's own overflow still ends `error` with `context_overflow`.
- A run held at the ceiling waiting for a view stays `active` with the new waiting reason `context_ceiling_wait` (`RUN_REASON_CONTEXT_CEILING_WAIT`, `RunReason::ContextCeilingWait`, a new variant of the non-exhaustive enum) on `run.status`, `session.head` and its stream event, and `RunStatus` gains `deadline_ms` (`RunStatus::context_ceiling_wait`), so a watchdog does not take it for a stall. The wait ends in progress or in `context_ceiling`. It reuses the state-plus-`reason` shape `paused` uses, not `paused` itself, whose send rules differ.
- Define the `anthropic-messages` serializer profile (new module `serializer_profile`, CONTRACT §4.4): an entry body is the message as the client sent it in its Messages request, with `cache_control` removed only at top-level content blocks and in `text`, `image` and `document` blocks nested in a `tool_result` (`strip_cache_control`), never inside `tool_use` input or unknown blocks; the first-ingested form is served (`ingest`); compaction view bytes for such a session use this format. Vector `serializer-anthropic-messages.json`.
- Vectors `tags.json`, `tags-describe.json`, `delivery-order.json`, `delivery-order-describe.json`, `run-tool-calls.json`, `run-tool-calls-describe.json` and `context-ceiling.json`; `errors.json` lists the two new codes. CONTRACT gains §6.3, §9.6 and §9.7, and §1, §3, §4.2, §6, §6.1, §9, §10.1, §12, §13 and §15 list the new ops, groups, fields, states and codes.

## 0.2.6

- Add `session.adopt {send_id, plan}`, behind the new `adopt` describe group (checked by `check_describe` for `session.adopt`): the session's owner takes over a session the host started with a plan already applied, without a prompt. It binds the owner and frozen scope to the plan as owner admission does, so `session.baseline` answers the same afterwards; it starts no run, writes no message, and neither interrupts nor refuses a run in progress. The reply is `{owner_bound, applied_plan_digest, last_ordinal?}`.
- Admission reuses §9's owner rule; checks run caller (`scope_owner_mismatch`), then `send_id` (exact repeat replays the original reply; another plan is `send_id_reuse` naming `plan`), then drift: a plan other than the one applied at host start is the existing terminal `plan_drift {frozen, sent}`, whose fields are the two plans' digests (never plan content), with `frozen` absent when no plan was applied. Refusals write nothing. The same owner re-adopting with the same plan succeeds; adopt never takes over another owner's session.
- New `adopt` module: `AdoptRequest` (strict, so a request naming its session is refused) and `AdoptReply` (lenient), both non-exhaustive with constructors; `AdoptRequest::reused_field` and `check_drift`. `ops::SESSION_ADOPT`, `capabilities::ADOPT` and its `GROUPS` entry. `PlanDriftDetail` gains a `new(frozen, sent)` constructor. No new error code: `plan_drift`, `send_id_reuse` and `scope_owner_mismatch` already exist.
- Vectors: `adopt.json` covers a first adoption, an exact replay, `send_id_reuse`, `plan_drift`, adoption during a run, another owner's attempt and the same owner re-adopting; `adopt-describe.json` covers describe with and without the group. CONTRACT gains §9.5 for `session.adopt`; §1, §3, §9, §10.1, §12.1, §13 and §15 now list the op, its group and the codes it reuses.
- Patch release: every addition is a new item or a non-exhaustive type; `PlanDriftDetail` keeps its public fields and stays exhaustive.

## 0.2.5

- Add structured output to `session.send`, behind the new `structured_output` describe group (checked by `check_describe` for `session.send`). Modes `final_text` and `submit_tool`; the reserved `submit_result` tool; per-run JCS-frozen schemas; refusals at admission for an external `$ref`/`$dynamicRef` (runners never fetch), a schema over 65,536 JCS bytes, another `$schema` dialect, `final_text` with tools, and an admitted tool named `submit_result`. Validation is draft 2020-12 with `format` as an annotation and unknown keywords ignored. Enforcement and its reason are decided at admission from the runner's own per-family subset profile and fixed for the run.
- `structured_output` stays inside `SendRequest.runner_params` as `budget` does; read it with `SendRequest::structured_output()` (returns the offending field path) and write it with `with_structured_output(...)`. No typed field is added to `SendRequest`. New `StructuredOutput` and `structured_output::Mode` are non-exhaustive.
- `RunResult` and `RunStatus`, already non-exhaustive, gain an optional `structured_output` (`StructuredOutputResult`, non-exhaustive): enforcement and its closed-for-runners, open-for-consumers `reason`, validation, the value, `errors` bounded to 32 entries of 256 bytes with `errors_truncated`, and `skipped_siblings`. `well_formed()` names a broken member rule.
- Siblings of `submit_result` are never dispatched; they get the hard-stop never-executed result with the new `tool_result_reasons::SKIPPED_AFTER_SUBMIT`. `ReplyTooLargeSubject` (non-exhaustive) gains `Run { run_id }` for a run answer made too large by its value.
- Patch release: every new member sits in a non-exhaustive struct or rides in the existing flattened map. Adds a `serde_jcs` dependency.

## 0.2.4

- Add discovery-gated, durable, lower-only `budget.max_input_tokens`, budget/nudge closed-member checks, budget-exhaustion detail and cause constants, and the `budget_exhausted` result code. Cache reads/writes count at face value across all session episodes; missing usage fails closed.
- Keep `budget` in `SendRequest.runner_params` unchanged for existing consumers. The typed `budget()` accessor parses a copy and returns the offending field path on malformed data; `with_budget(...)` replaces that raw map entry, avoiding duplicate wire keys. No typed `SendRequest.budget` field is added.
- When a run ends at `max_steps`, `stop_when` or `budget_exhausted`, every tool call the model asked for that has not run gets a never-executed result, written in the same commit as the run's end state, so a transcript never holds a tool call without a result. The result uses the runner's own format; the contract adds no shared tool-result body.
- Keep states open. The exhaustive public `RunState` enum retains `Other(String)` for `budget_exhausted`; `RUN_STATE_BUDGET_EXHAUSTED`, `is_budget_exhausted()` and `is_terminal()` recognize it without breaking downstream exhaustive matches. At the next breaking release, make `RunState` non-exhaustive and promote this state to a variant.
- Patch release: new fields are confined to already non-exhaustive run reply structs with constructors; send budgets remain in the existing flattened map. New `Budget` and `BudgetExhaustedDetail` are non-exhaustive from introduction.

## 0.2.3

- Add the terminal `reply_too_large` refusal and safe size/subject detail. Bound whole-message and atomic model-view-group replies by the 4,194,304-byte transport frame limit; replies that exceed it are refused, never truncated.

## 0.2.2

- Add optional `run.cancel.at` (`now` by default, or `step_boundary`) and open-string constants. Pin discovery gating, whole-step/tool-batch completion, paused cancellation, escalation, idempotence, terminal races and unchanged owner-only admission.
- Add optional `RoleDescribe.run_cancel` metadata with a non-exhaustive `RunCancel` struct and builders. Refuse metadata without the group, empty lists, missing `now` and duplicates by name through the existing `DescribeProblem::Undecodable` variant, without adding variants that would break exhaustive downstream matches; unknown advertised values remain forward-compatible.
- Add cancellation and discovery vectors without changing existing vector bytes.
- `RunCancelRequest` gains the optional `at` field and becomes `#[non_exhaustive]`; build it with `RunCancelRequest::new(run_id)` and `.with_at(...)`. Strictly, adding a field to the exhaustive struct breaks struct-literal construction and exhaustive destructuring. A search of every CortexKit repository found no use of the type outside this crate, so this ships as a patch, and marking it non-exhaustive now keeps later fields additive.
- `DescribeProblem` becomes `#[non_exhaustive]` at the next breaking release; the four run_cancel refusals then get their own variants.

## 0.2.1

- Add `session_ref(harness, project_root, session)`, the session reference from contract section 14.1, so every module that keeps state for a runner session derives the same value. It is checked against `test-vectors/llm-runner-v1/session-ref.json`.

## 0.1.1

- Clarify that compaction conformance accepts runner-driven recovery or an interrupted run resumed by a sender's new send; runtime rules are unchanged.
