//! `live_id` and `joined_sends` (`cortexkit-role-llm-runner` CONTRACT §4.2 and
//! §4.7): what an opted-in read serves, and that display rows agree with it.
//!
//! `live_id` is the id a reply's words were streamed under before its host stored
//! and named the message. `joined_sends` lists the sent messages that a host wrote
//! into one stored message. The kit can't make a host do either. It checks what
//! the runner serves, so a runner that serves neither passes.

use std::collections::{BTreeMap, BTreeSet};

use cortexkit_role_llm_runner::{
    capabilities as groups, display, live::validate_live_id, read::ReadMessage,
};
use serde_json::Value;

use crate::{
    cases::{Case, Ending, Session},
    read_display_facts::{raw_history_values, read_values},
    send_helpers::send_and_wait,
    subject::{LlmRunnerSubject, Script, ScriptedTurn},
    RunnerRoute,
};

pub(crate) const LIVE_ID: &str = "live_id";
pub(crate) const JOINED_SENDS: &str = "joined_sends";

pub(crate) const CASES: &[&str] = &[
    "read_display_facts_live_id",
    "read_display_facts_joined_sends",
    "read_display_facts_live_id_and_joined_sends_on_rows",
];

pub(crate) async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    match name {
        "read_display_facts_live_id" => live_id(case).await,
        "read_display_facts_joined_sends" => joined_sends(case).await,
        "read_display_facts_live_id_and_joined_sends_on_rows" => rows_agree(case).await,
        other => Err(format!("unknown live_id or joined_sends case {other}")),
    }
}

/// One prompt and one reply. The label starts with `display`, so an adapter that
/// chooses a shared profile for display-labelled sessions names one here too.
async fn session<S>(case: &Case<'_, S>, label: &str) -> Result<Session<S::Route>, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let script = Script {
        turns: vec![ScriptedTurn::new(vec![case.mint.text(label).0])],
    };
    let mut session = case.open(label, script).await?;
    let prompt = case.mint.next(label);
    send_and_wait(case, &mut session, None, &prompt, &serde_json::Map::new()).await?;
    Ok(session)
}

fn mid(entry: &Value) -> Result<&str, String> {
    entry["mid"]
        .as_str()
        .ok_or_else(|| "a read entry has no mid".into())
}

async fn live_id<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = session(case, "display-live-id").await?;
    let (_, entries) = read_values(&session.route, true).await?;
    let mids: BTreeSet<&str> = entries.iter().map(mid).collect::<Result<_, _>>()?;
    let mut served = BTreeMap::new();
    for entry in &entries {
        let Some(live_id) = entry.get(LIVE_ID) else {
            continue;
        };
        let mid = mid(entry)?;
        let live_id = live_id
            .as_str()
            .ok_or_else(|| format!("live_id on {mid} is not a string"))?;
        validate_live_id(live_id).map_err(|error| format!("live_id on {mid}: {error}"))?;
        if mids.contains(live_id) {
            return Err(format!("live_id on {mid} is the mid of a stored message"));
        }
        if let Some(other) = served.insert(live_id, mid) {
            return Err(format!("{other} and {mid} carry the same live_id"));
        }
    }
    if served.is_empty() {
        return Ok(Ending::Passed);
    }
    if !case.checked_describe().await?.declares(groups::LIVE_IDS) {
        return Err("the runner serves live_id but does not declare live_ids".into());
    }
    let (_, again) = read_values(&session.route, true).await?;
    for (live_id, mid) in served {
        let entry = again.iter().find(|entry| entry["mid"] == mid);
        if entry.and_then(|entry| entry.get(LIVE_ID)) != Some(&Value::from(live_id)) {
            return Err(format!(
                "a later read of {mid} lost or changed its live_id: a runner keeps it with the message"
            ));
        }
    }
    Ok(Ending::Passed)
}

async fn joined_sends<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = session(case, "display-joined-sends").await?;
    let profile = case
        .subject
        .serializer_profile(&session.name)
        .filter(|profile| display::projects(profile));
    let (_, entries) = read_values(&session.route, true).await?;
    if entries
        .iter()
        .any(|entry| entry.get(JOINED_SENDS).is_some())
        && !case
            .checked_describe()
            .await?
            .declares(groups::MESSAGE_SENDERS)
    {
        return Err("the runner serves joined_sends but does not declare message_senders".into());
    }
    let mut texts_unknown = false;
    for entry in &entries {
        if entry.get(JOINED_SENDS).is_none() {
            continue;
        }
        let read = decode(entry)?;
        let Some(profile) = &profile else {
            texts_unknown = true;
            if read.role.as_deref().is_some_and(|role| role != "user") {
                return Err(format!(
                    "{} is not a user entry but has joined_sends",
                    read.mid
                ));
            }
            continue;
        };
        let texts =
            display::stored_part_texts(profile, &read.message).map_err(|e| e.to_string())?;
        let role = match &read.role {
            Some(role) => role.clone(),
            None => {
                display::project(profile, &read.message, None)
                    .map_err(|e| e.to_string())?
                    .role
            }
        };
        read.check_joined_sends(&role, &texts)
            .map_err(|reason| format!("{}: {reason}", read.mid))?;
    }
    if texts_unknown {
        return Ok(Ending::Inapplicable(
            "joined_sends ranges need a shared serializer profile for the texts of the parts"
                .into(),
        ));
    }
    Ok(Ending::Passed)
}

async fn rows_agree<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = session(case, "display-joined-rows").await?;
    let (_, entries) = read_values(&session.route, true).await?;
    let entries = entries.iter().map(decode).collect::<Result<Vec<_>, _>>()?;
    let shown = crate::display::display_walk(&session.route, None).await?;
    for entry in &shown {
        let read = entries
            .iter()
            .find(|read| read.mid == entry.mid)
            .ok_or_else(|| format!("the opted-in read has no entry for row {}", entry.mid))?;
        if read.live_id != entry.row.live_id {
            return Err(format!(
                "live_id of {} is {:?} on the read entry and {:?} on the display row",
                entry.mid, read.live_id, entry.row.live_id
            ));
        }
        if read.joined_sends != entry.row.joined_sends {
            return Err(format!(
                "joined_sends of {} differ between the read entry and the display row",
                entry.mid
            ));
        }
        if !entry.row.joined_sends.is_empty()
            && entry
                .row
                .joined_send_words(entry.part_keys.as_deref())
                .is_none()
        {
            return Err(format!(
                "the display row of {} doesn't hold the words of every one of its joined_sends",
                entry.mid
            ));
        }
    }
    for entry in raw_history_values(&session.route).await? {
        for member in [LIVE_ID, JOINED_SENDS] {
            if entry.get(member).is_some() {
                return Err(format!(
                    "raw session.history serves {member}, which needs include_display_facts"
                ));
            }
        }
    }
    Ok(Ending::Passed)
}

fn decode(entry: &Value) -> Result<ReadMessage, String> {
    serde_json::from_value(entry.clone())
        .map_err(|error| format!("read entry {} does not decode: {error}", entry["mid"]))
}
