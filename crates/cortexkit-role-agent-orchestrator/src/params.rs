//! Closed request params and their structural bounds. The implementer checks
//! authority and item lifecycle using the authenticated route and stored state.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize};

use crate::errors::{Code, Refusal};
use crate::object::Object;

// Use the same fields for serialization and a map-only, closed reader.
macro_rules! closed_params {
    ($(#[$model_attr:meta])* $name:ident { $($(#[$field_attr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
        $(#[$model_attr])*
        pub struct $name {
            $($(#[$field_attr])* pub $field: $ty,)*
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Wire {
                    $($(#[$field_attr])* $field: $ty,)*
                }

                let Wire { $($field,)* } = Wire::deserialize(Object(deserializer))?;
                Ok(Self { $($field,)* })
            }
        }
    };
}

fn invalid(field: &str, reason: &str) -> Refusal {
    Refusal::new(Code::InvalidParams, format!("{field}: {reason}"))
}

fn validate_instance(instance: &str) -> Result<(), Refusal> {
    if !(1..=64).contains(&instance.chars().count())
        || !instance
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(invalid(
            "instance",
            "must be 1 to 64 ASCII letters, digits, '-' or '_'",
        ));
    }
    Ok(())
}

fn validate_opaque_id(field: &str, value: &str, maximum: usize) -> Result<(), Refusal> {
    if !(1..=maximum).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(invalid(
            field,
            &format!("must be 1 to {maximum} printable ASCII characters without spaces"),
        ));
    }
    Ok(())
}

fn validate_key(field: &str, key: &str) -> Result<(), Refusal> {
    validate_opaque_id(field, key, 128)
}

fn validate_module_id(field: &str, module_id: &str) -> Result<(), Refusal> {
    if !(1..=64).contains(&module_id.len())
        || !module_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || module_id.starts_with('-')
        || module_id.ends_with('-')
    {
        return Err(invalid(
            field,
            "must be 1 to 64 lowercase ASCII letters, digits or '-', starting and ending with a letter or digit",
        ));
    }
    Ok(())
}

fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

closed_params! {
    #[non_exhaustive]
    OpenParams {
        instance: String,
        key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<String>,
    }
}

impl OpenParams {
    /// Required params; `card_id` starts absent. Use
    /// [`Self::with_card_id`] when the work waits on an approval card.
    pub fn new(
        instance: impl Into<String>,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            instance: instance.into(),
            key: key.into(),
            label: label.into(),
            card_id: None,
        }
    }

    /// Record the approval card this work waits on. Display data only.
    pub fn with_card_id(mut self, card_id: impl Into<String>) -> Self {
        self.card_id = Some(card_id.into());
        self
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_instance(&self.instance)?;
        validate_key("key", &self.key)?;
        if !(1..=200).contains(&self.label.chars().count())
            || self
                .label
                .chars()
                .any(|c| c.is_control() || is_line_break(c))
        {
            return Err(invalid(
                "label",
                "must be 1 to 200 characters on one line without control characters",
            ));
        }
        if let Some(card_id) = &self.card_id {
            validate_key("card_id", card_id)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
}

closed_params! {
    /// A display-only reference to a record stored by the calling module.
    #[non_exhaustive]
    NoticeRecord {
        writer: String,
        id: String,
    }
}

impl NoticeRecord {
    pub fn new(writer: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            writer: writer.into(),
            id: id.into(),
        }
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_module_id("notice_record.writer", &self.writer)?;
        validate_opaque_id("notice_record.id", &self.id, 256)
    }
}

closed_params! {
    #[non_exhaustive]
    FinishParams {
        instance: String,
        key: String,
        outcome: Outcome,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice_record: Option<NoticeRecord>,
    }
}

impl FinishParams {
    /// Required params; `more` and `notice_record` start absent.
    pub fn new(
        instance: impl Into<String>,
        key: impl Into<String>,
        outcome: Outcome,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            instance: instance.into(),
            key: key.into(),
            outcome,
            summary: summary.into(),
            more: None,
            notice_record: None,
        }
    }

    /// Hint at where the full result is, shown on one line.
    pub fn with_more(mut self, more: impl Into<String>) -> Self {
        self.more = Some(more.into());
        self
    }

    /// Display-only reference to a record stored by the calling module.
    pub fn with_notice_record(mut self, notice_record: NoticeRecord) -> Self {
        self.notice_record = Some(notice_record);
        self
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_instance(&self.instance)?;
        validate_key("key", &self.key)?;
        if self.summary.chars().count() > 2000 {
            return Err(invalid("summary", "must be at most 2000 characters"));
        }
        if self.more.as_ref().is_some_and(|more| {
            !(1..=200).contains(&more.chars().count()) || more.chars().any(is_line_break)
        }) {
            return Err(invalid("more", "must be 1 to 200 characters on one line"));
        }
        if let Some(notice_record) = &self.notice_record {
            notice_record.validate()?;
        }
        Ok(())
    }
}

closed_params! {
    #[non_exhaustive]
    ProgressParams {
        instance: String,
        key: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice_record: Option<NoticeRecord>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<String>,
    }
}

impl ProgressParams {
    /// Required params; `notice_record` and `card_id` start absent. Sending
    /// a `progress` without `card_id` clears the item's card.
    pub fn new(
        instance: impl Into<String>,
        key: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            instance: instance.into(),
            key: key.into(),
            text: text.into(),
            notice_record: None,
            card_id: None,
        }
    }

    /// Display-only reference to a record stored by the calling module.
    pub fn with_notice_record(mut self, notice_record: NoticeRecord) -> Self {
        self.notice_record = Some(notice_record);
        self
    }

    /// Set the item's approval card. Display data only.
    pub fn with_card_id(mut self, card_id: impl Into<String>) -> Self {
        self.card_id = Some(card_id.into());
        self
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_instance(&self.instance)?;
        validate_key("key", &self.key)?;
        if !(1..=2000).contains(&self.text.chars().count()) {
            return Err(invalid("text", "must be 1 to 2000 characters"));
        }
        if let Some(notice_record) = &self.notice_record {
            notice_record.validate()?;
        }
        if let Some(card_id) = &self.card_id {
            validate_key("card_id", card_id)?;
        }
        Ok(())
    }
}

closed_params! {
    #[non_exhaustive]
    CancelParams {
        instance: String,
        key: String,
    }
}

impl CancelParams {
    pub fn new(instance: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            instance: instance.into(),
            key: key.into(),
        }
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_instance(&self.instance)?;
        validate_key("key", &self.key)
    }
}

closed_params! {
    #[non_exhaustive]
    SyncParams {
        instance: String,
        open: Vec<String>,
    }
}

impl SyncParams {
    /// `open` names every item of this module that is still running.
    pub fn new(instance: impl Into<String>, open: Vec<String>) -> Self {
        Self {
            instance: instance.into(),
            open,
        }
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        validate_instance(&self.instance)?;
        if self.open.len() > 4096 {
            return Err(invalid("open", "must have at most 4096 keys"));
        }
        let mut seen = HashSet::with_capacity(self.open.len());
        for key in &self.open {
            validate_key("open", key)?;
            if !seen.insert(key) {
                return Err(invalid("open", "must not contain duplicate keys"));
            }
        }
        Ok(())
    }
}

closed_params! {
    #[derive(Default)]
    #[non_exhaustive]
    ListParams {}
}

impl ListParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn validate(&self) -> Result<(), Refusal> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_decoded_on_their_own_are_closed_objects() {
        assert!(serde_json::from_str::<ListParams>("{}").is_ok());
        assert!(serde_json::from_str::<ListParams>("[]").is_err());
        assert!(serde_json::from_str::<ListParams>(r#"{"extra":1}"#).is_err());
        assert!(serde_json::from_str::<CancelParams>(r#"["demo-1","work-1"]"#).is_err());
    }

    #[test]
    fn open_label_upper_bound_counts_unicode_scalars() {
        let mut params = OpenParams::new("demo-1", "work-1", "é".repeat(200));
        params.validate().expect("200 scalars are allowed");
        params.label.push('é');
        let refusal = params.validate().expect_err("201 scalars must be refused");
        assert_eq!(refusal.code, Code::InvalidParams);
        assert!(refusal.message.starts_with("label:"));
    }
}
