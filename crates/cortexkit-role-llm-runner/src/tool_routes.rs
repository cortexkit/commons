//! Per-argument dispatch routing for plan tool items (CONTRACT §9.25).
//! Admission runs before writes; rendering may run once at admission or on each
//! request. These helpers do not send calls or own durable dispatch intents.

use std::collections::BTreeSet;

use cortexkit_role_tool_provider::catalog::CatalogTool;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One argument value and the provider it selects on the agent's own route.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RouteValue {
    pub value: String,
    pub provider: String,
}

impl RouteValue {
    pub fn new(value: impl Into<String>, provider: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            provider: provider.into(),
        }
    }
}

/// The optional `routes` member of one plan tool item.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolRoutes {
    pub argument: String,
    pub description: String,
    pub values: Vec<RouteValue>,
}

/// Routed-only display facts, alongside the existing `dispatched_to` string.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolRoute {
    pub argument: String,
    pub value: String,
}

impl ToolRoute {
    pub fn new(argument: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            argument: argument.into(),
            value: value.into(),
        }
    }
}

impl ToolRoutes {
    pub fn new(
        argument: impl Into<String>,
        description: impl Into<String>,
        values: Vec<RouteValue>,
    ) -> Self {
        Self {
            argument: argument.into(),
            description: description.into(),
            values,
        }
    }

    /// Shape only; the refusal names the whole indexed `routes` member.
    pub fn valid(&self) -> bool {
        let bytes = self.argument.as_bytes();
        let mut values = BTreeSet::new();
        (1..=32).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
            && !self.description.is_empty()
            && self.description.len() <= 512
            && (1..=32).contains(&self.values.len())
            && self.values.iter().all(|entry| {
                !entry.value.is_empty()
                    && entry.value.len() <= 64
                    && values.insert(&entry.value)
                    && valid_provider(&entry.provider)
            })
    }

    /// Whether this catalog tool gains the routing argument.
    pub fn offered(&self, tool: &CatalogTool) -> bool {
        tool.remote
    }

    /// Check a tool that gains the routing argument according to [`Self::offered`].
    /// An existing property clashes even if its schema matches the new property.
    pub fn check_schema(&self, schema: &Value, index: usize) -> Result<(), String> {
        if schema
            .get("properties")
            .and_then(|properties| properties.get(&self.argument))
            .is_some()
        {
            return Err(field(index));
        }
        Ok(())
    }

    /// Add the optional routing string after shape and clash checks. The route
    /// values (for example, the computers a tool can run on) can change without
    /// changing the schema or the prompt cache, so the property lists none of
    /// them; the description tells the model where to find valid values.
    pub fn offer(&self, schema: &Value) -> Value {
        let mut schema = schema.clone();
        if schema.get("properties").is_none() {
            schema["properties"] = json!({});
        }
        schema["properties"][&self.argument] = json!({
            "type": "string",
            "description": self.description
        });
        schema
    }

    /// Model-facing error for an argument outside the configured values.
    pub fn unknown_value_text(&self, value: &Value) -> String {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        let values = self
            .values
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Unknown {} \"{value}\". Use one of: {values}.",
            self.argument
        )
    }

    /// Attribution text for a call that ran on a different provider: the last
    /// text part of a parts result, or the end of the message of an error the
    /// target answered (CONTRACT.md §9.25).
    pub fn ran_on_text(value: &str) -> String {
        format!("Ran on {value}.")
    }

    /// Resolve the chosen provider and strip only the routing argument.
    /// A selection that names the default provider has no routing fact.
    /// An error is a call error result before dispatch, not a plan refusal.
    /// The transcript retains the original `arguments`; persist this return
    /// value and target in the dispatch intent before sending at most once.
    pub fn dispatch(
        &self,
        default: &str,
        arguments: &Value,
    ) -> Result<(String, Value, Option<ToolRoute>), &'static str> {
        let mut stripped = arguments.clone();
        let Some(value) = arguments.get(&self.argument) else {
            return Ok((default.to_owned(), stripped, None));
        };
        let value = value.as_str().ok_or("invalid routing value")?;
        let target = self
            .values
            .iter()
            .find(|entry| entry.value == value)
            .ok_or("invalid routing value")?;
        if let Some(object) = stripped.as_object_mut() {
            object.remove(&self.argument);
        }
        Ok((
            target.provider.clone(),
            stripped,
            (target.provider != default).then(|| ToolRoute::new(&self.argument, value)),
        ))
    }
}

fn valid_provider(provider: &str) -> bool {
    // A module id is opaque, including federated ids with colons; route labels
    // are non-empty and contain no whitespace or control characters.
    !provider.is_empty()
        && !provider
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
}

pub fn field(index: usize) -> String {
    format!("plan.tool_items[{index}].routes")
}

/// Validate declaration and shape for each present member before fetching items
/// or writing anything, even when the item is optional.
pub fn check_plan(plan: &Value, declared: bool) -> Result<(), String> {
    if let Some(items) = plan.get("tool_items").and_then(Value::as_array) {
        for (index, item) in items.iter().enumerate() {
            if let Some(value) = item.get("routes") {
                let routes = serde_json::from_value::<ToolRoutes>(value.clone());
                if !declared || !routes.is_ok_and(|routes| routes.valid()) {
                    return Err(field(index));
                }
            }
        }
    }
    Ok(())
}
