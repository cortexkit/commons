//! Optional tool-catalog fixture. Catalog outcomes live outside the fake's
//! state root; the optional item's requested configuration and fetched answer
//! live in its replayed log.

use super::*;
use cortexkit_role_llm_runner_conformance::{
    wire::{baseline::AbsentItem, session_change::ToolDefinition},
    KeptItemsCatalog, KeptItemsFixture,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptItemsFault {
    DropOnSilence,
    KeepOnRefetch,
    KeepAfterWithdrawal,
    NoFixture,
}

pub(super) struct Catalog {
    fixture: KeptItemsFixture,
    outcome: KeptItemsCatalog,
}

pub(super) fn configure(
    subject: &FakeSubject,
    session: &str,
    outcome: KeptItemsCatalog,
) -> Option<KeptItemsFixture> {
    if subject.defects.kept_items == Some(KeptItemsFault::NoFixture) {
        return None;
    }
    let world = subject.world();
    let mut catalogs = world.kept_items.lock().unwrap();
    let catalog = catalogs.entry(session.to_owned()).or_insert_with(|| {
        let provider = subject.tool_provider_module();
        let mut fields = subject.send_fields(session, true);
        fields.insert(
            "plan".into(),
            json!({
                "tool_items": [{"provider": provider, "preset": "echo", "optional": true}],
            }),
        );
        Catalog {
            fixture: KeptItemsFixture::new(provider, fields),
            outcome,
        }
    });
    catalog.outcome = outcome;
    Some(catalog.fixture.clone())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Item {
    provider: String,
    wish: Value,
    answer: Answer,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
enum Answer {
    Catalog(Vec<ToolDefinition>),
    Absent {
        reason: String,
        provider_code: Option<String>,
    },
}

impl Item {
    pub(super) fn from_record(record: &Value) -> Option<Self> {
        serde_json::from_value(record["optional_tool_item"].clone()).unwrap()
    }

    pub(super) fn definitions(&self) -> &[ToolDefinition] {
        match &self.answer {
            Answer::Catalog(definitions) => definitions,
            Answer::Absent { .. } => &[],
        }
    }

    pub(super) fn baseline(&self, baseline: &mut Baseline) {
        baseline.items.retain(|item| item.provider != self.provider);
        baseline
            .absent_items
            .retain(|item| item.provider != self.provider);
        if let Answer::Catalog(definitions) = &self.answer {
            baseline.items.push(BaselineItem::new(
                &self.provider,
                content_digest(&json!(definitions)),
            ));
        } else {
            baseline.absent_items.extend(self.absence());
        }
    }

    pub(super) fn absence(&self) -> Option<AbsentItem> {
        let Answer::Absent {
            reason,
            provider_code,
        } = &self.answer
        else {
            return None;
        };
        Some(AbsentItem {
            provider: self.provider.clone(),
            kind: "tool".into(),
            reason: reason.clone(),
            provider_code: provider_code.clone(),
        })
    }
}

pub(super) fn fetch(
    module: &Module,
    session: &str,
    plan: &Map<String, Value>,
    earlier: [Option<&Item>; 2],
    refetch: Option<&[String]>,
) -> Result<Option<Item>, Reply> {
    use KeptItemsCatalog::*;
    let catalogs = module.world.kept_items.lock().unwrap();
    let Some(catalog) = catalogs.get(session) else {
        return Ok(None);
    };
    let provider = &catalog.fixture.provider;
    let Some(tool_item) = plan
        .get("tool_items")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().find(|item| item["provider"] == *provider))
    else {
        return Ok(None);
    };
    let outcome = catalog.outcome;
    if outcome != UnknownModule {
        catalog.fixture.record_fetch();
    }
    let wish = json!({"item": tool_item, "composition": plan.get("composition")});
    let old = earlier.into_iter().flatten().find(|item| {
        item.provider == *provider && item.wish == wish && matches!(item.answer, Answer::Catalog(_))
    });
    let fault = module.world.defects.kept_items;
    let no_answer = matches!(outcome, StoreDamaged | Timeout);
    let fresh = refetch.is_some_and(|providers| providers.contains(provider));
    if fresh && no_answer && fault != Some(KeptItemsFault::KeepOnRefetch) {
        return Err(refuse(
            errors::FETCH_UNAVAILABLE,
            Some(json!({"provider": provider, "retryable": true})),
        ));
    }
    if let Some(old) = old {
        if (no_answer && fault != Some(KeptItemsFault::DropOnSilence))
            || (outcome == WithoutTool && fault == Some(KeptItemsFault::KeepAfterWithdrawal))
        {
            return Ok(Some(old.clone()));
        }
    }
    let absent = |reason: &str, code: Option<&str>| Answer::Absent {
        reason: reason.into(),
        provider_code: code.map(str::to_owned),
    };
    let answer = match outcome {
        Available => Answer::Catalog(
            session_change::host_tools()
                .into_iter()
                .filter(|tool| tool.name == SCRIPTED_TOOL)
                .collect(),
        ),
        WithoutTool => Answer::Catalog(vec![]),
        StoreDamaged => absent("refused", Some("store_damaged")),
        RefusePreset => absent("refused", Some("invalid_params")),
        Timeout => absent("timeout", None),
        UnknownModule => absent("unknown_module", None),
        _ => unreachable!("every catalog outcome in this fixture is scripted"),
    };
    Ok(Some(Item {
        provider: provider.clone(),
        wish,
        answer,
    }))
}
