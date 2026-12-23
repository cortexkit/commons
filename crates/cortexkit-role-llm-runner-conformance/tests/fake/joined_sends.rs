//! `live_id` and `joined_sends` of the fake's messages, and their faults.

use cortexkit_role_llm_runner::{
    capabilities as groups,
    display::{self as display_rows, DisplayRow},
    read::{JoinedSend, ReadMessage},
};
use serde_json::{json, Value};

use super::{display::profiled, Module, Msg, Ordering};

impl Module {
    /// The mode in force for `session`. `valid` serves both facts everywhere. A
    /// fault serves them only in the session of the case that checks for it.
    fn joined_mode(&self, session: &str) -> Option<&'static str> {
        let mode = self.world.defects.joined_sends?;
        let label = match mode {
            "valid" => "",
            "default_leak" => "read-facts",
            mode if mode.starts_with("live_id_") => "display-live-id",
            mode if mode.starts_with("row_") || mode == "raw_history_leak" => "display-joined-rows",
            _ => "display-joined-sends",
        };
        session.contains(label).then_some(mode)
    }

    fn facts(
        &self,
        session: &str,
        m: &Msg,
        body: &Value,
    ) -> Option<(&'static str, Option<String>, Vec<JoinedSend>)> {
        let mode = self.joined_mode(session)?;
        if m.body["role"] == "assistant" {
            let live_id = match mode {
                "live_id_bad_form" => format!("live {}", m.ordinal),
                "live_id_is_mid" => m.mid.clone(),
                _ => format!("live-{}", m.ordinal),
            };
            return Some((mode, Some(live_id), Vec::new()));
        }
        // Split a prompt after its first character, as if the host had put two
        // sends into one message without anything between them.
        let text = self.first_text(session, body);
        let first = text.chars().next().map_or(1, char::len_utf8) as u64;
        let end = (text.len() as u64).max(first + 1);
        let Some(sender) = m.sender.as_ref() else {
            return Some((mode, None, Vec::new()));
        };
        let mut own = JoinedSend::new(0, 0, first, sender);
        own.client_message_id = m.client_message_id.clone();
        own.send_id = self.send_id_fact(m, false);
        if self.world.serves(groups::MESSAGE_MARKS) {
            own.speaks_for = m.marks.speaks_for.clone();
            own.notice = m.marks.notice;
        }
        let other = JoinedSend::new(0, first, end, "notes-app").with_send_id("send-other");
        Some((mode, None, vec![own, other]))
    }

    fn first_text(&self, session: &str, body: &Value) -> String {
        if !profiled(session) {
            return body.to_string();
        }
        let defects = &self.world.defects;
        let profile = if defects.display_pi_profile {
            "pi"
        } else if defects.display_opencode_v2_profile {
            "opencode-v2"
        } else if defects.display_gemini_steps_profile {
            "gemini-steps"
        } else {
            "anthropic-messages"
        };
        display_rows::stored_part_texts(profile, body)
            .ok()
            .and_then(|texts| texts.into_iter().flatten().next())
            .unwrap_or_default()
    }

    pub(super) fn add_joined_facts(
        &self,
        session: &str,
        m: &Msg,
        include_display_facts: bool,
        entry: &mut ReadMessage,
    ) {
        let Some((mode, live_id, mut items)) = self.facts(session, m, &entry.message) else {
            return;
        };
        if !include_display_facts && mode != "default_leak" {
            return;
        }
        entry.live_id = live_id;
        if entry.live_id.is_some() {
            match mode {
                "live_id_repeated" => entry.live_id = Some("live-same".into()),
                "live_id_lost_later"
                    if self.world.joined_reads.fetch_add(1, Ordering::SeqCst) > 0 =>
                {
                    entry.live_id = None;
                }
                "not_user" => {
                    items = vec![
                        JoinedSend::new(0, 0, 1, "notes-app"),
                        JoinedSend::new(0, 1, 2, "notes-app"),
                    ];
                }
                _ => {}
            }
        }
        if let [own, other] = items.as_mut_slice() {
            match mode {
                // The user message gets the reply's id as well.
                "live_id_repeated" => entry.live_id = Some("live-same".into()),
                "overlap" => other.start -= 1,
                "past_text" => other.end += 1,
                "names_no_send" => own.send_id = Some("send-third".into()),
                "one_item" => items.truncate(1),
                _ => {}
            }
        }
        entry.joined_sends = items;
    }

    pub(super) fn add_joined_facts_to_row(
        &self,
        session: &str,
        m: &Msg,
        body: &Value,
        row: &mut DisplayRow,
    ) {
        let Some((mode, live_id, items)) = self.facts(session, m, body) else {
            return;
        };
        if !matches!(mode, "valid" | "raw_history_leak") && !mode.starts_with("row_") {
            return;
        }
        row.live_id = live_id.filter(|_| mode != "row_drops_live_id");
        match mode {
            "row_drops_joined_sends" => return,
            "row_other_text" => {
                if let Some(display_rows::DisplayPart::Text(text)) = row.parts.first_mut() {
                    text.text.truncate(1);
                }
            }
            _ => {}
        }
        row.joined_sends = items;
        if mode == "row_other_range" {
            if let [own, other] = row.joined_sends.as_mut_slice() {
                own.end += 1;
                other.start += 1;
            }
        }
    }

    /// Raw history entries have no such members, so the fault adds one to the wire.
    pub(super) fn leak_into_raw_history(&self, session: &str, page: &mut Value) {
        if self.joined_mode(session) == Some("raw_history_leak") {
            for entry in page["messages"].as_array_mut().unwrap() {
                entry["live_id"] = json!("live-leak");
            }
        }
    }
}
