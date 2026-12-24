//! A user message on its way through the `pre_user` hooks that the user
//! allowed to change it (CONTRACT §11.2, group `pre_user_replace`), and
//! `changed_by`, which afterwards names the modules that did.

use serde::{Deserialize, Deserializer};

use crate::{read::role, tool_result_limit::NoSuchBlock};

/// Check a `changed_by` list as an entry, row or event carries it: at least
/// one module id, none of them empty and none twice. An unchanged message has
/// no `changed_by` at all, so an empty list is malformed on the wire.
pub fn check_changed_by<S: AsRef<str>>(modules: &[S]) -> Result<(), &'static str> {
    if modules.is_empty() {
        return Err("changed_by must name at least one module");
    }
    for (index, module) in modules.iter().enumerate() {
        let module = module.as_ref();
        if module.is_empty() {
            return Err("changed_by must not name an empty module id");
        }
        if modules[..index].iter().any(|m| m.as_ref() == module) {
            return Err("changed_by must name each module once");
        }
    }
    Ok(())
}

/// The rule for an entry of `role`: only a user message can have been changed.
pub(crate) fn check_entry(modules: &[String], entry_role: &str) -> Result<(), &'static str> {
    if modules.is_empty() {
        return Ok(());
    }
    if entry_role != role::USER {
        return Err("changed_by is allowed only on a user entry");
    }
    check_changed_by(modules)
}

/// Decode a present `changed_by`. An absent one never reaches this.
pub(crate) fn deserialize_changed_by<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let modules = Vec::<String>::deserialize(deserializer)?;
    check_changed_by(&modules).map_err(serde::de::Error::custom)?;
    Ok(modules)
}

/// A user message while the granted `pre_user` providers answer, before it is
/// written anywhere (CONTRACT §11.2, "Hooks first, then the store").
///
/// It works on the message in the runner's own form: `P` is one part of it,
/// and `text_of` gives a part's text when it is a text part and `None` for
/// every other one. A picture between two texts stays where it is, untouched.
/// A message that is one string is `vec![text]` with `|text| Some(text)`.
///
/// 1. Build it from the message as it arrived.
/// 2. For each provider with a user grant for `pre_user`, in the order of the
///    step-transform crate's `hook_order`, send [`Self::blocks_for_hook`].
///    Check the answer, then apply its operations with [`Self::prepend`],
///    [`Self::append`] and [`Self::replace`]; that crate's
///    `answer::apply_to_message` does this in one call. A provider that is
///    unavailable under `pass` changes nothing. Under `refuse` the message is
///    not accepted: drop this value and write nothing.
/// 3. Continue only with what [`Self::finish`] returns: the providers without
///    a grant are asked about that text, stores, queues and events get it, and
///    an entry's `originals` (the values from before a hook, CONTRACT §4.2)
///    go back to it and no further.
///
/// Each change overwrites the text before it, and there is no way to ask for
/// an earlier one, so a runner has none left that it could keep by mistake.
/// While this value exists nothing of the message may be stored, logged or
/// shown. Its [`Debug`] output names no text for that reason. The only thing
/// made from the message as it arrived that may stay is a digest to recognise
/// a repeated `send_id`, and that is never served.
pub struct HookedMessage<P> {
    parts: Vec<P>,
    text_of: fn(&mut P) -> Option<&mut String>,
    reduction_owner: Option<String>,
    changed_by: Vec<String>,
    replaced: bool,
}

impl<P> std::fmt::Debug for HookedMessage<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookedMessage")
            .field("parts", &self.parts.len())
            .field("changed_by", &self.changed_by)
            .field("replaced", &self.replaced)
            .finish_non_exhaustive()
    }
}

impl<P> HookedMessage<P> {
    /// The message as it arrived. `reduction_owner` is the session's compaction
    /// provider ([`crate::session_change::HookPlan::reduction_owner`]), which
    /// `changed_by` never names, also when it has a grant.
    pub fn new(
        parts: Vec<P>,
        text_of: fn(&mut P) -> Option<&mut String>,
        reduction_owner: Option<&str>,
    ) -> Self {
        Self {
            parts,
            text_of,
            reduction_owner: reduction_owner.map(str::to_owned),
            changed_by: Vec::new(),
            replaced: false,
        }
    }

    fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        self.parts.iter_mut().filter_map(self.text_of)
    }

    /// The `blocks` of the next hook request: the text parts, in order, as
    /// the providers before it left them.
    pub fn blocks_for_hook(&mut self) -> Vec<String> {
        self.texts().map(|text| text.clone()).collect()
    }

    /// How many text blocks the message has. An operation's `block` must be
    /// lower.
    pub fn block_count(&mut self) -> usize {
        self.texts().count()
    }

    fn block(&mut self, block: usize) -> Result<&mut String, NoSuchBlock> {
        self.texts().nth(block).ok_or(NoSuchBlock)
    }

    /// Put `text` before a block, before anything earlier providers put there.
    /// This alone doesn't put the provider into `changed_by`.
    pub fn prepend(&mut self, block: usize, text: &str) -> Result<(), NoSuchBlock> {
        self.block(block)?.insert_str(0, text);
        Ok(())
    }

    /// Put `text` after a block. This alone doesn't put the provider into
    /// `changed_by`.
    pub fn append(&mut self, block: usize, text: &str) -> Result<(), NoSuchBlock> {
        self.block(block)?.push_str(text);
        Ok(())
    }

    /// `provider` replaces a block's text. When `value` differs from the text
    /// that was there, `changed_by` names the provider, once and in the order
    /// of the first change.
    pub fn replace(
        &mut self,
        provider: &str,
        block: usize,
        value: impl Into<String>,
    ) -> Result<(), NoSuchBlock> {
        let value = value.into();
        let text = self.block(block)?;
        if *text == value {
            return Ok(());
        }
        *text = value;
        self.replaced = true;
        if self.reduction_owner.as_deref() != Some(provider)
            && !self.changed_by.iter().any(|module| module == provider)
        {
            self.changed_by.push(provider.to_owned());
        }
        Ok(())
    }

    /// The message after the last granted provider: the only form of it that
    /// a runner stores, queues, shows or hands to another hook.
    pub fn finish(self) -> FinishedMessage<P> {
        FinishedMessage {
            parts: self.parts,
            changed_by: self.changed_by,
            replaced: self.replaced,
        }
    }
}

/// A user message after the granted `pre_user` providers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FinishedMessage<P> {
    /// The message's parts, as many as before and in the same order.
    pub parts: Vec<P>,
    /// The `changed_by` to store with the message and to serve wherever it is
    /// served. Empty means that the member is absent.
    pub changed_by: Vec<String>,
    /// Whether a `replace` changed the text. It can be `true` with an empty
    /// `changed_by`, when only the reduction owner changed it. If so, overwrite
    /// every copy of the message that had to be stored before the hooks ran.
    pub replaced: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn text_of(part: &mut Value) -> Option<&mut String> {
        if part["type"] != "text" {
            return None;
        }
        match part.get_mut("text")? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    fn message() -> Vec<Value> {
        vec![
            json!({"type": "text", "text": "call 555-0100"}),
            json!({"type": "image", "ref": "sha256:aa", "text": "555-0100"}),
            json!({"type": "text", "text": "or mail"}),
        ]
    }

    #[test]
    fn a_picture_between_two_texts_stays_and_only_the_final_text_is_left() {
        let mut held = HookedMessage::new(message(), text_of, Some("fold"));
        assert_eq!(held.block_count(), 2);
        assert_eq!(held.blocks_for_hook(), ["call 555-0100", "or mail"]);
        held.replace("hide-phones", 0, "call [phone]").unwrap();
        assert_eq!(held.blocks_for_hook(), ["call [phone]", "or mail"]);
        held.append(1, " me").unwrap();
        held.prepend(1, "- ").unwrap();
        assert!(!format!("{held:?}").contains("phone]"));
        let finished = held.finish();
        assert_eq!(finished.changed_by, ["hide-phones"]);
        assert!(finished.replaced);
        assert_eq!(
            finished.parts,
            [
                json!({"type": "text", "text": "call [phone]"}),
                message()[1].clone(),
                json!({"type": "text", "text": "- or mail me"}),
            ]
        );
    }

    #[test]
    fn changed_by_lists_who_changed_it_in_order_and_never_the_reduction_owner() {
        let mut held = HookedMessage::new(vec!["one".to_owned()], |t| Some(t), Some("fold"));
        held.replace("same", 0, "one").unwrap();
        held.append(0, "!").unwrap();
        held.replace("second", 0, "two").unwrap();
        held.replace("fold", 0, "three").unwrap();
        held.replace("first", 0, "four").unwrap();
        held.replace("second", 0, "five").unwrap();
        assert_eq!(held.finish().changed_by, ["second", "first"]);

        let mut owner = HookedMessage::new(vec!["one".to_owned()], |t| Some(t), Some("fold"));
        owner.replace("fold", 0, "two").unwrap();
        let finished = owner.finish();
        assert!(finished.changed_by.is_empty() && finished.replaced);
    }

    #[test]
    fn a_block_that_is_not_there_changes_nothing() {
        let mut held = HookedMessage::new(message(), text_of, None);
        assert_eq!(held.replace("m", 2, "x"), Err(NoSuchBlock));
        assert_eq!(held.append(2, "x"), Err(NoSuchBlock));
        assert_eq!(held.prepend(2, "x"), Err(NoSuchBlock));
        let finished = held.finish();
        assert_eq!(finished.parts, message());
        assert!(finished.changed_by.is_empty() && !finished.replaced);
    }

    #[test]
    fn a_list_on_the_wire_names_each_module_once() {
        assert_eq!(check_changed_by(&["a", "b"]), Ok(()));
        for wrong in [&[][..], &[""], &["a", "b", "a"]] {
            assert!(check_changed_by(wrong).is_err(), "{wrong:?}");
        }
        assert!(check_entry(&["a".into()], role::ASSISTANT).is_err());
        assert_eq!(check_entry(&[], role::ASSISTANT), Ok(()));
    }
}
