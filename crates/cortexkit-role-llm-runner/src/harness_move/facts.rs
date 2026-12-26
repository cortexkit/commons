//! What `session.read` serves beside a message, carried on its package entry
//! (CONTRACT §9.29.6, `harness_move.entry_facts`).

use std::fmt;

use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::package::{Entry, OriginalSlot, Part, Role};
use crate::read::{role, ReadMessage};

// One list of the carried members gives the struct and both conversions.
// `from_read` names every other member of `ReadMessage` as well, so a member
// added there doesn't compile until somebody decides whether a move carries it.
macro_rules! entry_facts {
    (
        $(#[$meta:meta])*
        $name:ident
        optional { $($optional:ident: $optional_ty:ty,)* }
        flags { $($flag:ident,)* }
        lists { $($list:ident: $list_ty:ty,)* }
        left_out { $($left_out:ident,)* }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize)]
        #[non_exhaustive]
        pub struct $name {
            $(
                #[serde(skip_serializing_if = "Option::is_none")]
                pub $optional: Option<$optional_ty>,
            )*
            $(
                #[serde(skip_serializing_if = "std::ops::Not::not")]
                pub $flag: bool,
            )*
            $(
                #[serde(skip_serializing_if = "Vec::is_empty")]
                pub $list: Vec<$list_ty>,
            )*
        }

        impl $name {
            fn take(row: ReadMessage) -> Self {
                let ReadMessage {
                    $($optional,)* $($flag,)* $($list,)* $($left_out: _,)*
                } = row;
                Self { $($optional,)* $($flag,)* $($list,)* }
            }

            /// Put the facts beside the message of a read row, replacing the
            /// ones it has. The row keeps what a package entry doesn't carry
            /// as a fact: message, number, id, role, digests, part keys and
            /// originals.
            ///
            /// The part names still are the package entry's. An importer whose
            /// store gives the parts other ids or positions renames them first.
            pub fn apply_to(self, mut row: ReadMessage) -> ReadMessage {
                $(row.$optional = self.$optional;)*
                $(row.$flag = self.$flag;)*
                $(row.$list = self.$list;)*
                row
            }
        }
    };
}

entry_facts! {
    /// The facts of one listed message, with the types of the read reply.
    ///
    /// A string `part` is a part id of the entry. A numeric `part` is a
    /// zero-based position in the message's original layout, which
    /// [`super::DecodedEntry::slots`] holds. The facts are for display and
    /// reads only.
    ///
    /// Decoding is strict. A value that this type would not write again is
    /// refused: an unknown member at any depth, and also `null`, `false` or an
    /// empty list where the encoder leaves the member out. Otherwise writing
    /// the entry again would lose something without telling anybody.
    EntryFacts
    optional {
        run: crate::read::RunAttribution,
        written_at: u64,
        delivered_as: crate::delivery_order::EntryDelivery,
        rich_ui: crate::rich_ui::RichUiStamp,
        reply_method: crate::reply_method::ReplyMethod,
        turn_end_word: crate::turn_end_stamp::TurnEndStamp,
        client_message_id: String,
        sender: String,
        send_id: String,
        speaks_for: crate::message_marks::SpeaksFor,
        created_at: u64,
        completed_at: u64,
        attribution: crate::attribution::Attribution,
        host_frame: crate::attribution::HostFrame,
        host_frames: Vec<crate::attribution::HostFrame>,
        model_fallback: crate::display::ModelFallback,
        reply_model: crate::read::ReplyModel,
        live_id: String,
        runner_entry: crate::display::RunnerEntry,
    }
    flags {
        notice,
        keep,
    }
    lists {
        tool_calls: crate::read::ToolCallAttribution,
        reasoning_summaries: crate::read::ReasoningSummary,
        notices: crate::read::NoticeFact,
        tool_times: crate::read::ToolTime,
        host_parts: crate::read::HostPart,
        part_orders: crate::read::PartOrder,
        joined_sends: crate::read::JoinedSend,
        changed_by: String,
        file_names: crate::read::FileName,
    }
    left_out {
        ordinal,
        mid,
        role,
        message,
        digest,
        part_digests,
        part_keys,
        originals,
        // Blocks of display_reasoning travel inside the package entry's own
        // `parts` (harness_move.display_reasoning), never beside them.
        display_reasoning,
    }
}

impl EntryFacts {
    /// The facts of a message as `session.read` serves it with every display
    /// fact asked for. `None` when the row has no fact, because an entry
    /// carries no empty `facts`.
    ///
    /// The part names are taken as they are. A runner whose read rows name
    /// parts differently from its package entry renames them first;
    /// [`super::Encoder::write_entry`] refuses a name that the entry lacks.
    pub fn from_read(row: ReadMessage) -> Option<Self> {
        let facts = Self::take(row);
        (!facts.is_empty()).then_some(facts)
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    // Decode through the read row itself, so the package accepts exactly the
    // values that the read reply accepts, then compare with what this type
    // writes. The shared types ignore unknown members, and here that would
    // drop them.
    fn decode(members: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let mut row = members.clone();
        row.insert("ordinal".into(), 1.into());
        row.insert("mid".into(), "".into());
        row.insert("message".into(), Value::Null);
        let facts = Self::take(ReadMessage::deserialize(Value::Object(row))?);
        if !holds(&serde_json::to_value(&facts)?, &Value::Object(members)) {
            return Err(serde_json::Error::custom(
                "facts has a member that the read reply doesn't have",
            ));
        }
        Ok(facts)
    }

    /// Whether a reader decodes the same facts again. Public fields can hold
    /// values that decoding refuses, such as a malformed module id.
    pub(super) fn is_readable(&self) -> bool {
        serde_json::to_value(self)
            .and_then(Self::deserialize)
            .is_ok_and(|facts| facts == *self)
    }

    /// Check the facts against their entry and its original layout. What the
    /// facts allow by themselves is checked when they are decoded.
    pub(super) fn check(&self, entry: &Entry, slots: &[OriginalSlot]) -> bool {
        if self.is_empty() {
            return false;
        }
        let role = match entry.role {
            Role::User => role::USER,
            Role::Assistant => role::ASSISTANT,
            Role::Tool => role::TOOL,
            Role::System => role::SYSTEM,
        };
        let ids: Vec<&str> = entry.parts.iter().map(Part::id).collect();
        let row = self
            .clone()
            .apply_to(ReadMessage::new(entry.source_entry, "", Value::Null));
        row.check_model_fallback(role).is_ok()
            && row.check_reply_model(role).is_ok()
            && (row.joined_sends.is_empty() || role == role::USER)
            && row.check_changed_by(role).is_ok()
            && row.check_host_parts(role, &ids).is_ok()
            && row.check_part_orders(role, &ids).is_ok()
            && self.check_positions(entry, slots)
    }

    fn check_positions(&self, entry: &Entry, slots: &[OriginalSlot]) -> bool {
        let slot = |position: u32| slots.get(position as usize);
        let frames = self
            .host_frame
            .iter()
            .chain(self.host_frames.iter().flatten());
        let mut parts = (self.attribution.iter().map(|fact| fact.part))
            .chain(frames.map(|fact| fact.part))
            .chain(self.reasoning_summaries.iter().map(|fact| fact.part))
            .chain(self.file_names.iter().map(|fact| fact.part))
            .chain(self.joined_sends.iter().map(|item| item.part));
        // A notice went out with a tool result. That is a slot of its own in
        // the message that stores the result, or the call's part when the
        // result is stored with the call.
        let mut notices = self.notices.iter().map(|fact| slot(fact.part));
        parts.all(|part| matches!(slot(part), Some(OriginalSlot::Part(_))))
            && notices.all(|slot| match slot {
                Some(OriginalSlot::Result(_)) => true,
                Some(OriginalSlot::Part(index)) => matches!(&entry.parts[*index],
                    Part::Tool(tool) if tool.result_entry.is_none()),
                None => false,
            })
    }
}

impl<'de> Deserialize<'de> for EntryFacts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Unique::deserialize(d)?.0 {
            Value::Object(members) => Self::decode(members).map_err(D::Error::custom),
            _ => Err(D::Error::custom("facts must be an object")),
        }
    }
}

/// Whether `kept` holds everything that `given` says. `kept` may say more,
/// because an encoder writes a default that a decoder lets out.
fn holds(kept: &Value, given: &Value) -> bool {
    match (kept, given) {
        (Value::Object(kept), Value::Object(given)) => given
            .iter()
            .all(|(name, given)| kept.get(name).is_some_and(|kept| holds(kept, given))),
        (Value::Array(kept), Value::Array(given)) => {
            kept.len() == given.len() && kept.iter().zip(given).all(|(k, g)| holds(k, g))
        }
        _ => kept == given,
    }
}

/// A JSON value without repeated member names. `Value` itself keeps the last
/// one, which would hide the others from the comparison in `decode`.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = Unique;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_str<E>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_string<E>(self, value: String) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
                let mut items = Vec::new();
                while let Some(Unique(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Unique(items.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
                let mut members = Map::new();
                while let Some((name, Unique(value))) = map.next_entry::<String, _>()? {
                    if members.insert(name, value).is_some() {
                        return Err(A::Error::custom("facts repeats a member"));
                    }
                }
                Ok(Unique(members.into()))
            }
        }
        d.deserialize_any(UniqueVisitor)
    }
}
