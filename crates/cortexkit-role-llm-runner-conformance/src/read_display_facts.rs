//! Read-envelope facts must not become message content or default output.

use crate::{
    cases::{Case, Ending},
    drive::{call, expect_error, expect_field, expect_ok},
    route::RunnerRoute,
    send_helpers::send_and_wait,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};
use cortexkit_role_llm_runner::{
    capabilities as groups, display, errors, ops,
    read::{ReadMessage, ReadRequest, ToolTime},
};
use serde_json::{json, Value};

async fn page<R: RunnerRoute>(route: &R, include: bool) -> Result<Value, String> {
    expect_ok(
        "session.read",
        call(
            route,
            ops::SESSION_READ,
            serde_json::to_value(
                ReadRequest::range(0)
                    .with_limit(100)
                    .with_include_display_facts(include),
            )
            .unwrap(),
        )
        .await?,
    )
}

pub async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let describe = case.checked_describe().await?;
    let negative = name == "read_display_facts_undeclared_refused";
    if describe.declares(groups::READ_DISPLAY_FACTS) == negative {
        return Ok(Ending::Inapplicable(
            "describe groups do not support this question".into(),
        ));
    }
    if name == "read_display_facts_completed_at" {
        return completed_at(case).await;
    }
    if name == "read_display_facts_created_at" {
        return created_at(case).await;
    }
    if name.starts_with("read_display_facts_display_reasoning_") {
        return display_reasoning_case(case, name).await;
    }
    let calls: Vec<_> = (0..3)
        .map(|index| case.mint.call(&format!("display-call-{index}")))
        .collect();
    let mut session = case
        .open(
            "read-facts",
            Script {
                turns: vec![
                    ScriptedTurn::new(calls.iter().cloned().map(ScriptedPart::ToolCall).collect()),
                    ScriptedTurn::new(vec![case.mint.text("done").0]),
                ],
            },
        )
        .await?;
    if negative {
        let error = expect_error(
            "undeclared display facts",
            call(
                &session.route,
                ops::SESSION_READ,
                json!({"include_display_facts":true}),
            )
            .await?,
        )?;
        expect_field(
            "undeclared display facts",
            &error,
            errors::INVALID_PARAMS,
            "include_display_facts",
        )?;
        return Ok(Ending::Passed);
    }
    let expected = vec![
        ToolTime::new(&calls[0].tool_call_id)
            .with_started_at(100)
            .with_finished_at(150),
        ToolTime::new(&calls[1].tool_call_id)
            .with_started_at(101)
            .with_unanswered("future_reason"),
        ToolTime::new(&calls[2].tool_call_id),
    ];
    let prompt = case.mint.next("client-prompt");
    let client_id = "phone_read_facts_1";
    let extra = json!({"client_message_id":client_id})
        .as_object()
        .unwrap()
        .clone();
    send_and_wait(case, &mut session, None, &prompt, &extra).await?;
    if !case
        .subject
        .seed_read_tool_times(&session.name, &expected)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter cannot seed stored read tool times".into(),
        ));
    }
    let default = page(&session.route, false).await?;
    let entries = default["messages"]
        .as_array()
        .ok_or("read page has no messages array")?;
    if name == "read_display_facts_default_absent" {
        if entries.iter().any(|entry| {
            entry.get("client_message_id").is_some()
                || entry.get("sender").is_some()
                || entry.get("send_id").is_some()
                || entry.get("tool_times").is_some()
                || entry.get("host_parts").is_some()
                || entry.get("model_fallback").is_some()
                || entry.get("reply_model").is_some()
                || entry.get("part_orders").is_some()
                || entry.get(crate::joined_sends::LIVE_ID).is_some()
                || entry.get(crate::joined_sends::JOINED_SENDS).is_some()
                || entry.get("completed_at").is_some()
                || entry.get("created_at").is_some()
                || entry.get("reasoning_summaries").is_some()
                || entry.get("display_reasoning").is_some()
        }) {
            return Err("default read exposed display facts without opt-in".into());
        }
        return Ok(Ending::Passed);
    }
    let decorated = page(&session.route, true).await?;
    let shown = decorated["messages"]
        .as_array()
        .ok_or("opt-in read has no messages array")?;
    if entries.len() != shown.len() {
        return Err("display facts changed the read's message count".into());
    }
    let mut user_found = false;
    let mut calls_found = false;
    let profile = case.subject.serializer_profile(&session.name);
    let mut host_keys_unknown = false;
    let mut fallback_role_unknown = false;
    let mut reply_model_role_unknown = false;
    for (plain, entry) in entries.iter().zip(shown) {
        let read: ReadMessage = serde_json::from_value(entry.clone())
            .map_err(|error| format!("read display facts do not decode: {error}"))?;
        if read.model_fallback.is_some() {
            let projected = profile
                .as_deref()
                .filter(|profile| display::projects(profile))
                .map(|profile| display::project(profile, &read.message, None))
                .transpose()
                .map_err(|error| error.to_string())?;
            match read
                .role
                .as_deref()
                .or_else(|| projected.as_ref().map(|row| row.role.as_str()))
            {
                Some(role) => read.check_model_fallback(role).map_err(str::to_owned)?,
                None => fallback_role_unknown = true,
            }
        }
        if read.reply_model.is_some() {
            let projected = profile
                .as_deref()
                .filter(|profile| display::projects(profile))
                .map(|profile| display::project(profile, &read.message, None))
                .transpose()
                .map_err(|error| error.to_string())?;
            match read
                .role
                .as_deref()
                .or_else(|| projected.as_ref().map(|row| row.role.as_str()))
            {
                Some(role) => read.check_reply_model(role).map_err(str::to_owned)?,
                None => reply_model_role_unknown = true,
            }
        }
        if !read.host_parts.is_empty() {
            if read
                .role
                .as_deref()
                .is_some_and(|role| !matches!(role, "user" | "assistant" | "synthetic"))
            {
                return Err(
                    "host_parts are allowed only on a user, assistant or synthetic entry".into(),
                );
            }
            let projected = profile
                .as_deref()
                .filter(|profile| display::projects(profile))
                .map(|profile| display::project(profile, &read.message, None))
                .transpose()
                .map_err(|error| error.to_string())?;
            let role = read
                .role
                .as_deref()
                .or_else(|| projected.as_ref().map(|row| row.role.as_str()));
            let keys = read.served_part_keys().or_else(|| {
                projected
                    .as_ref()
                    .map(|row| row.parts.iter().map(display::DisplayPart::part).collect())
            });
            match (role, keys) {
                (Some(role), Some(keys)) => {
                    read.check_host_parts(role, &keys).map_err(str::to_owned)?
                }
                _ => host_keys_unknown = true,
            }
        }
        if !read.display_reasoning.is_empty() {
            read.check_display_reasoning().map_err(str::to_owned)?;
        }
        if plain["mid"] != entry["mid"]
            || serde_json::to_vec(&plain["message"]).unwrap()
                != serde_json::to_vec(&entry["message"]).unwrap()
        {
            return Err("display facts changed mid or message bytes".into());
        }
        if plain["message"].to_string().contains(&prompt) {
            user_found = true;
            if entry["client_message_id"] != client_id {
                return Err("sent user entry omitted or changed client_message_id".into());
            }
            if entry.get("tool_times").is_some() {
                return Err("user entry with no calls carried tool_times".into());
            }
        } else if entry.get("client_message_id").is_some() {
            return Err("client id appeared on a different entry".into());
        }
        if calls
            .iter()
            .all(|call| plain["message"].to_string().contains(&call.tool_call_id))
        {
            calls_found = true;
            if entry["tool_times"] != serde_json::to_value(&expected).unwrap() {
                return Err(
                    "tool_times missing, reordered, invented or different from stored facts".into(),
                );
            }
        }
        let mut stripped = entry.clone();
        stripped
            .as_object_mut()
            .ok_or("read entry is not an object")?
            .remove("client_message_id");
        stripped.as_object_mut().unwrap().remove("tool_times");
        stripped.as_object_mut().unwrap().remove("host_parts");
        stripped.as_object_mut().unwrap().remove("model_fallback");
        stripped.as_object_mut().unwrap().remove("reply_model");
        stripped.as_object_mut().unwrap().remove("part_orders");
        stripped.as_object_mut().unwrap().remove("sender");
        stripped.as_object_mut().unwrap().remove("send_id");
        stripped.as_object_mut().unwrap().remove("completed_at");
        stripped.as_object_mut().unwrap().remove("created_at");
        stripped
            .as_object_mut()
            .unwrap()
            .remove("reasoning_summaries");
        stripped
            .as_object_mut()
            .unwrap()
            .remove("display_reasoning");
        // The default-read case reports a leak of these two, so it isn't taken
        // for a change here.
        let mut plain = plain.clone();
        for entry in [&mut stripped, &mut plain] {
            let entry = entry.as_object_mut().ok_or("read entry is not an object")?;
            entry.remove(crate::joined_sends::LIVE_ID);
            entry.remove(crate::joined_sends::JOINED_SENDS);
        }
        if stripped != plain {
            return Err("opt-in changed other envelope members".into());
        }
    }
    if !user_found || !calls_found {
        return Err("fixture did not expose the sent user message and call batch".into());
    }
    if host_keys_unknown {
        return Ok(Ending::Inapplicable(
            "host_parts key membership needs a known role and stored keys or a shared serializer profile".into(),
        ));
    }
    if fallback_role_unknown {
        return Ok(Ending::Inapplicable(
            "model_fallback validation needs a known role or a shared serializer profile".into(),
        ));
    }
    if reply_model_role_unknown {
        return Ok(Ending::Inapplicable(
            "reply_model validation needs a known role or a shared serializer profile".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn created_at<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let (answer, marker) = case.mint.text("created-assistant");
    let mut session = case
        .open(
            "read-created",
            Script {
                turns: vec![ScriptedTurn::new(vec![answer])],
            },
        )
        .await?;
    let prompt = case.mint.next("creation-user");
    send_and_wait(case, &mut session, None, &prompt, &serde_json::Map::new()).await?;
    let initial = page(&session.route, true).await?;
    let entries = initial["messages"]
        .as_array()
        .ok_or("read page has no messages")?;
    let mut expected = Vec::new();
    for (label, text) in [("user", &prompt), ("assistant", &marker)] {
        let entry = entries
            .iter()
            .find(|entry| entry["message"].to_string().contains(text))
            .ok_or_else(|| format!("creation fixture did not expose the {label} entry"))?;
        let mid = entry["mid"].as_str().ok_or("read entry has no mid")?;
        // Three separated candidates ensure neither of the two other timestamps
        // can be mistaken for the seeded host fact, even near u64 boundaries.
        let created = [120_000_u64, 240_000, 360_000]
            .into_iter()
            .find(|candidate| {
                ["written_at", "completed_at"].iter().all(|field| {
                    entry[*field]
                        .as_u64()
                        .is_none_or(|time| candidate.abs_diff(time) >= 60_000)
                })
            })
            .ok_or("could not separate the seeded creation time from other timestamps")?;
        if !case
            .subject
            .seed_host_created_at(&session.name, mid, created)
            .await
            .map_err(|e| e.to_string())?
        {
            return Ok(Ending::Inapplicable(
                "adapter could not seed a host creation time via seed_host_created_at".into(),
            ));
        }
        expected.push((mid.to_owned(), created));
    }
    let plain = page(&session.route, false).await?;
    if plain["messages"]
        .as_array()
        .ok_or("default read page has no messages")?
        .iter()
        .any(|entry| entry.get("created_at").is_some())
    {
        return Err("default read exposed created_at without opt-in".into());
    }
    let decorated = page(&session.route, true).await?;
    let shown = decorated["messages"]
        .as_array()
        .ok_or("opt-in read page has no messages")?;
    for (mid, created) in expected {
        let entry = shown
            .iter()
            .find(|entry| entry["mid"] == mid)
            .ok_or("creation fixture entry disappeared after seeding")?;
        if entry["created_at"].as_u64() != Some(created) {
            return Err(format!(
                "entry {mid} omitted or changed created_at: expected seeded host time {created}, got {}",
                entry["created_at"]
            ));
        }
    }
    Ok(Ending::Passed)
}

async fn completed_at<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    if !case.subject.reports_read_completed_at() {
        return Ok(Ending::Inapplicable(
            "adapter cannot report host assistant finishes".into(),
        ));
    }
    let (answer, marker) = case.mint.text("finished-assistant");
    let mut session = case
        .open(
            "read-completed",
            Script {
                turns: vec![ScriptedTurn::new(vec![answer])],
            },
        )
        .await?;
    let prompt = case.mint.next("completion-user");
    send_and_wait(case, &mut session, None, &prompt, &serde_json::Map::new()).await?;
    let decorated = page(&session.route, true).await?;
    let mut assistant = false;
    let mut user = false;
    for entry in decorated["messages"]
        .as_array()
        .ok_or("read page has no messages")?
    {
        let body = entry["message"].to_string();
        if body.contains(&marker) {
            assistant = true;
            entry["completed_at"]
                .as_u64()
                .ok_or("finished assistant entry omitted completed_at")?;
        }
        if body.contains(&prompt) || entry["role"] == "user" {
            user = true;
            if entry.get("completed_at").is_some() {
                return Err("user entry carried completed_at".into());
            }
        }
    }
    if !assistant || !user {
        return Err("completion fixture did not expose both assistant and user entries".into());
    }
    Ok(Ending::Passed)
}

// ---- `display_reasoning` display facts ----
// In `cortexkit-role-llm-runner/CONTRACT.md` §4.2 and §4.7, reasoning a reply's
// body doesn't hold rides beside the entry only with `include_display_facts`
// and only on a reply, with non-empty `text`, distinct non-index `part` keys
// that no stored part has, and non-decreasing `before` within the stored part
// count. Display rows place each block as `reasoning` before stored part
// `before` (the next shown part, or the end) without changing message bytes,
// digests or part keys.

/// The cases checking the `display_reasoning` display fact.
pub(crate) const DISPLAY_REASONING_CASES: &[&str] = &[
    "read_display_facts_display_reasoning_opt_in",
    "read_display_facts_display_reasoning_reply_only",
    "read_display_facts_display_reasoning_non_empty",
    "read_display_facts_display_reasoning_part_key",
    "read_display_facts_display_reasoning_unique_part",
    "read_display_facts_display_reasoning_before_order",
    "read_display_facts_display_reasoning_before_bound",
    "read_display_facts_display_reasoning_projection",
    "read_display_facts_display_reasoning_identity",
];

async fn display_reasoning_case<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    match name {
        "read_display_facts_display_reasoning_opt_in" => display_reasoning_opt_in(case).await,
        "read_display_facts_display_reasoning_reply_only" => {
            display_reasoning_reply_only(case).await
        }
        "read_display_facts_display_reasoning_non_empty" => display_reasoning_non_empty(case).await,
        "read_display_facts_display_reasoning_part_key" => display_reasoning_part_key(case).await,
        "read_display_facts_display_reasoning_unique_part" => {
            display_reasoning_unique_part(case).await
        }
        "read_display_facts_display_reasoning_before_order" => {
            display_reasoning_before_order(case).await
        }
        "read_display_facts_display_reasoning_before_bound" => {
            display_reasoning_before_bound(case).await
        }
        "read_display_facts_display_reasoning_projection" => {
            display_reasoning_projection(case).await
        }
        "read_display_facts_display_reasoning_identity" => display_reasoning_identity(case).await,
        other => Err(format!("unknown display_reasoning case {other}")),
    }
}

/// One prompt and one reply carrying scripted reasoning. The label starts
/// with `display` (`cf-display-reasoning-…`), so an adapter that chooses a
/// shared profile for display-labelled sessions names it in `serializer_profile`.
async fn display_reasoning_session<S>(
    case: &Case<'_, S>,
) -> Result<crate::cases::Session<S::Route>, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let script = Script {
        turns: vec![ScriptedTurn::new(vec![
            ScriptedPart::Reasoning("An invented reply thought outside the body.".into()),
            case.mint.text("display-reasoning-answer").0,
        ])],
    };
    let mut session = case.open("display-reasoning", script).await?;
    let prompt = format!(
        "About the sample door {}",
        case.mint.next("display-reasoning-prompt")
    );
    send_and_wait(case, &mut session, None, &prompt, &serde_json::Map::new()).await?;
    Ok(session)
}

/// Every `session.read` message as raw JSON across pages, with the page's
/// `history_version` (checked constant across the walk).
pub(crate) async fn read_values<R: RunnerRoute>(
    route: &R,
    include_display_facts: bool,
) -> Result<(u64, Vec<Value>), String> {
    let mut from = 0;
    let mut out = Vec::new();
    let mut version = None;
    for _ in 0..crate::drive::MAX_PAGES {
        let request = ReadRequest::range(from)
            .with_limit(50)
            .with_include_display_facts(include_display_facts);
        let page = expect_ok(
            "session.read",
            call(
                route,
                ops::SESSION_READ,
                serde_json::to_value(request).expect("read request serializes"),
            )
            .await?,
        )?;
        let history_version = page["history_version"]
            .as_u64()
            .ok_or("read page omitted history_version")?;
        if version.is_some_and(|seen| seen != history_version) {
            return Err("history_version changed within one session.read walk".into());
        }
        version = Some(history_version);
        let messages = page["messages"]
            .as_array()
            .ok_or("read page has no messages array")?;
        out.extend(messages.iter().cloned());
        match page.get("next_from_ordinal").and_then(Value::as_u64) {
            Some(next) => from = next,
            None => return Ok((history_version, out)),
        }
    }
    Err("session.read walk did not finish".into())
}

/// Raw `session.history` entries as JSON, walked by `older` cursors.
pub(crate) async fn raw_history_values<R: RunnerRoute>(route: &R) -> Result<Vec<Value>, String> {
    let mut params = json!({"limit": 50});
    let mut out = Vec::new();
    for _ in 0..crate::drive::MAX_PAGES {
        let page = expect_ok(
            "session.history",
            call(route, ops::SESSION_HISTORY, params.clone()).await?,
        )?;
        let messages = page["messages"]
            .as_array()
            .ok_or("history page omitted messages")?;
        out.extend(messages.iter().cloned());
        match page.get("older").and_then(Value::as_str) {
            Some(cursor) => params["cursor"] = json!(cursor),
            None => return Ok(out),
        }
    }
    Err("session.history walk did not finish".into())
}

fn decode_entries(values: &[Value]) -> Result<Vec<ReadMessage>, String> {
    values
        .iter()
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|error| {
                format!("read entry with display_reasoning does not decode: {error}")
            })
        })
        .collect()
}

async fn display_reasoning_opt_in<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, plain) = read_values(&session.route, false).await?;
    if plain.is_empty() {
        return Err("display_reasoning fixture produced no read entries".into());
    }
    for entry in &plain {
        if entry.get("display_reasoning").is_some() {
            return Err(format!(
                "default session.read served display_reasoning without include_display_facts on {:?}",
                entry["mid"]
            ));
        }
    }
    if case.declared.contains(&Capability::HostHistory)
        || case.declared.contains(&Capability::HistoryDisplay)
    {
        for entry in raw_history_values(&session.route).await? {
            if entry.get("display_reasoning").is_some() {
                return Err(
                    "raw session.history served display_reasoning without include_display_facts"
                        .into(),
                );
            }
        }
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_reply_only<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let profile = case.subject.serializer_profile(&session.name);
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut role_unknown = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        let projected_role = || {
            profile
                .as_deref()
                .filter(|p| display::projects(p))
                .and_then(|p| display::project(p, &read.message, None).ok())
                .map(|row| row.role)
        };
        let role = read.role.clone().or_else(projected_role);
        match role.as_deref() {
            Some("assistant") => {}
            Some(other) => {
                return Err(format!(
                    "display_reasoning served on a {other} entry; only a reply carries it (mid {})",
                    read.mid
                ))
            }
            None => role_unknown = true,
        }
    }
    if role_unknown {
        return Ok(Ending::Inapplicable(
            "display_reasoning role check needs entry role or a shared serializer profile".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_non_empty<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut found = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        found = true;
        for block in &read.display_reasoning {
            if block.text.is_empty() {
                return Err(format!(
                    "display_reasoning text is empty on entry {}",
                    read.mid
                ));
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_part_key<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut found = false;
    let mut keys_unknown = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        found = true;
        let keys = read.served_part_keys();
        if keys.is_none() {
            keys_unknown = true;
        }
        for block in &read.display_reasoning {
            if let Some(keys) = &keys {
                if keys.contains(&block.part.as_str()) {
                    return Err(format!(
                        "display_reasoning part {:?} is a stored part key of entry {}",
                        block.part, read.mid
                    ));
                }
            }
            if !block.part.is_empty() && block.part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!(
                    "display_reasoning part {:?} is a bare number index on entry {}",
                    block.part, read.mid
                ));
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    if keys_unknown {
        return Ok(Ending::Inapplicable(
            "display_reasoning stored-key membership needs part_keys or part_digests".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_unique_part<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut found = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        found = true;
        let mut seen = std::collections::HashSet::new();
        for block in &read.display_reasoning {
            if !seen.insert(block.part.as_str()) {
                return Err(format!(
                    "display_reasoning repeats part key {:?} on entry {}",
                    block.part, read.mid
                ));
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_before_order<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut found = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        found = true;
        for pair in read.display_reasoning.windows(2) {
            if pair[1].before < pair[0].before {
                return Err(format!(
                    "display_reasoning before falls from {} to {} on entry {}",
                    pair[0].before, pair[1].before, read.mid
                ));
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_before_bound<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (_, decorated) = read_values(&session.route, true).await?;
    let entries = decode_entries(&decorated)?;
    let mut found = false;
    let mut checked_with_keys = false;
    for read in entries
        .iter()
        .filter(|read| !read.display_reasoning.is_empty())
    {
        found = true;
        if let Some(keys) = read.served_part_keys() {
            checked_with_keys = true;
            for block in &read.display_reasoning {
                if block.before as usize > keys.len() {
                    return Err(format!(
                        "display_reasoning before {} is past the {} stored parts of entry {}",
                        block.before,
                        keys.len(),
                        read.mid
                    ));
                }
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    if !checked_with_keys {
        return Ok(Ending::Inapplicable(
            "display_reasoning before bound needs served part_keys or part_digests".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_projection<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let Some(profile) = case.subject.serializer_profile(&session.name) else {
        return Ok(Ending::Inapplicable(
            "the adapter names no serializer profile for the session's bodies".into(),
        ));
    };
    if !display::projects(&profile) {
        return Ok(Ending::Inapplicable(format!(
            "{profile} has no shared display projection in llm-runner"
        )));
    }
    let raw = crate::host_history::walk_older(&session.route).await?;
    let (_, read_values) = read_values(&session.route, true).await?;
    let read_entries = decode_entries(&read_values)?;
    let call_outcomes = case
        .checked_describe()
        .await?
        .declares(groups::CALL_OUTCOMES);
    let mut found = false;
    for limits in [None, Some(display::APP_LIMITS)] {
        let what = match limits {
            None => "without limits",
            Some(_) => "with the apps' limits",
        };
        let shown = crate::display::display_walk(&session.route, limits).await?;
        crate::display::same_entries(what, &raw, &shown)?;
        for (raw, shown) in raw.iter().zip(&shown) {
            let read = read_entries.iter().find(|read| read.mid == raw.mid);
            let blocks = read
                .map(|read| read.display_reasoning.as_slice())
                .unwrap_or(&[]);
            if !blocks.is_empty() {
                found = true;
            }
            let context = format!("{what}, entry {}", raw.mid);
            crate::display::check_row_against_projection(
                &profile,
                &raw.message,
                limits.as_ref(),
                blocks,
                &shown.row,
                call_outcomes,
                &context,
            )?;
            if let Some(read) = read {
                if read.message != raw.message {
                    return Err(format!(
                        "display_reasoning changed message between session.read and raw session.history on {}",
                        raw.mid
                    ));
                }
                crate::display::check_row_against_projection(
                    &profile,
                    &read.message,
                    limits.as_ref(),
                    blocks,
                    &shown.row,
                    call_outcomes,
                    &format!("{context} (projected from session.read)"),
                )?;
            }
        }
    }
    if !found {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn display_reasoning_identity<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = display_reasoning_session(case).await?;
    let (plain_version, plain_values) = read_values(&session.route, false).await?;
    let (opted_version, opted_values) = read_values(&session.route, true).await?;
    let plain = decode_entries(&plain_values)?;
    let opted = decode_entries(&opted_values)?;
    if !opted.iter().any(|read| !read.display_reasoning.is_empty()) {
        return Ok(Ending::Inapplicable(
            "the runner served no display_reasoning blocks".into(),
        ));
    }
    if plain_version != opted_version {
        return Err(format!(
            "serving display_reasoning moved history_version from {plain_version} to {opted_version}"
        ));
    }
    if plain.len() != opted.len() {
        return Err("asking for display_reasoning changed the read's message count".into());
    }
    for (plain_entry, opted_entry) in plain.iter().zip(&opted) {
        if plain_entry.mid != opted_entry.mid {
            return Err("asking for display_reasoning changed entry order or ids".into());
        }
        if plain_entry.message != opted_entry.message
            || serde_json::to_vec(&plain_entry.message).unwrap()
                != serde_json::to_vec(&opted_entry.message).unwrap()
        {
            return Err(format!(
                "display_reasoning changed served message bytes on {}",
                opted_entry.mid
            ));
        }
        if plain_entry.digest != opted_entry.digest
            || plain_entry.part_digests != opted_entry.part_digests
            || plain_entry.part_keys != opted_entry.part_keys
        {
            return Err(format!(
                "display_reasoning changed digest, part digests or part keys on {}",
                opted_entry.mid
            ));
        }
    }
    Ok(Ending::Passed)
}
