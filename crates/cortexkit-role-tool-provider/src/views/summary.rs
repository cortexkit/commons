//! Provider-supplied words for a call's activity summary.

use cortexkit_role_tool_display::{schema::validate_plain_text, InvalidParams};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{deserialize_present, FieldKind, RecordSchema};

/// Ordered cases; apps use the first case that matches the call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
#[non_exhaustive]
pub struct Summary {
    pub cases: Vec<SummaryCase>,
}

impl Summary {
    pub fn new(cases: Vec<SummaryCase>) -> Self {
        Self { cases }
    }

    /// Validate the words a provider may send and the record facts they name.
    pub fn validate_for(&self, schema: &RecordSchema) -> Result<(), InvalidParams> {
        self.validate_with(schema, true)
    }

    pub(super) fn check_reader(&self, schema: &RecordSchema) -> Result<(), InvalidParams> {
        self.validate_with(schema, false)
    }

    fn validate_with(&self, schema: &RecordSchema, writer: bool) -> Result<(), InvalidParams> {
        if !(1..=32).contains(&self.cases.len()) {
            return Err(InvalidParams::new("summary"));
        }
        schema.validate()?;
        for (index, case) in self.cases.iter().enumerate() {
            case.check(schema, writer)
                .map_err(|field| InvalidParams::new(format!("summary[{index}].{field}")))?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SummaryCase {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub when: Option<SummaryWhen>,
    pub verb: String,
    pub now: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub one: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub many: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub same: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub kind: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub what: Option<SummaryWhat>,
}

impl SummaryCase {
    pub fn new(verb: impl Into<String>, now: impl Into<String>) -> Self {
        Self {
            when: None,
            verb: verb.into(),
            now: now.into(),
            one: None,
            many: None,
            same: None,
            kind: None,
            what: None,
        }
    }

    /// The kind for display, without changing an unknown value on the wire.
    pub fn display_kind(&self) -> &str {
        self.kind
            .as_deref()
            .filter(|kind| is_known_kind(kind))
            .unwrap_or("other")
    }

    fn check(&self, schema: &RecordSchema, writer: bool) -> Result<(), &'static str> {
        for (field, text) in [
            ("verb", Some(self.verb.as_str())),
            ("now", Some(self.now.as_str())),
            ("one", self.one.as_deref()),
            ("many", self.many.as_deref()),
        ] {
            if text.is_some_and(|text| !validate_plain_text(text, 40)) {
                return Err(field);
            }
        }
        match (&self.one, &self.many) {
            (Some(_), None) => return Err("many"),
            (None, Some(_)) => return Err("one"),
            _ => {}
        }
        if writer
            && self
                .kind
                .as_deref()
                .is_some_and(|kind| !is_known_kind(kind))
        {
            return Err("kind");
        }
        if let Some(when) = &self.when {
            let kind = schema
                .fields
                .get(&when.field)
                .filter(|kind| **kind != FieldKind::Label)
                .ok_or("when.field")?;
            let valid = match &when.is {
                Value::Array(values) => {
                    (1..=16).contains(&values.len())
                        && values.iter().all(|value| kind.validate_scalar(value))
                }
                value => kind.validate_scalar(value),
            };
            if !valid {
                return Err("when.is");
            }
        }
        if self
            .same
            .as_ref()
            .is_some_and(|field| !schema.fields.contains_key(field))
        {
            return Err("same");
        }
        if let Some(what) = &self.what {
            let kind = schema.fields.get(&what.field).ok_or("what.field")?;
            if !matches!(
                kind,
                FieldKind::Code
                    | FieldKind::Id
                    | FieldKind::AgentId
                    | FieldKind::ProjectPath
                    | FieldKind::WebOrigin
                    | FieldKind::AppId
                    | FieldKind::Label
            ) {
                return Err("what.field");
            }
            if what.form == Some(SummaryForm::FileName) && *kind != FieldKind::ProjectPath {
                return Err("what.form");
            }
        }
        Ok(())
    }
}

fn is_known_kind(kind: &str) -> bool {
    matches!(
        kind,
        "command" | "edit" | "read" | "worker" | "message" | "housekeeping" | "other"
    )
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SummaryWhen {
    pub field: String,
    pub is: Value,
}

impl SummaryWhen {
    pub fn new(field: impl Into<String>, is: Value) -> Self {
        Self {
            field: field.into(),
            is,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SummaryWhat {
    pub field: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present"
    )]
    pub form: Option<SummaryForm>,
}

impl SummaryWhat {
    pub fn new(field: impl Into<String>, form: Option<SummaryForm>) -> Self {
        Self {
            field: field.into(),
            form,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SummaryForm {
    Text,
    FileName,
}
