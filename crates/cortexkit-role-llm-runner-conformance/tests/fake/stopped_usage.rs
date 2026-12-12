use super::*;
use cortexkit_role_llm_runner::run::ModelUsage;

/// Estimate from the sent prompt and streamed parts, not the held answer.
pub(super) fn estimate(module: &Module, session: &str) -> Option<Value> {
    let in_flight = module.world.in_flight.lock().unwrap();
    let (_, parts) = in_flight.get(session)?;
    if parts.is_empty() {
        return None;
    }
    let requests = module.world.model_requests.lock().unwrap();
    let sent = requests.get(session)?.last()?;
    let mut output_chars = 0;
    let mut reasoning_chars = 0;
    for part in parts {
        output_chars += match part {
            ScriptedPart::Text(text) => text.chars().count(),
            ScriptedPart::Reasoning(text) => {
                let count = text.chars().count();
                reasoning_chars += count;
                count
            }
            ScriptedPart::ToolCall(call) => call.arguments.to_string().chars().count(),
        };
    }
    let mut usage = json!({"input_tokens": serde_json::to_string(&sent.rendered).unwrap().chars().count().div_ceil(4)});
    if output_chars > 0 {
        usage["output_tokens"] = json!(output_chars.div_ceil(4));
    }
    if reasoning_chars > 0 {
        usage["reasoning_tokens"] = json!(reasoning_chars.div_ceil(4));
    }
    let names = usage
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    usage["estimated"] = json!(names);
    Some(usage)
}

pub(super) fn add_to_run(usage: &mut RunUsage, stopped: &Value) {
    *usage.stopped_steps.get_or_insert(0) += 1;
    let entry = if let Some(index) = usage.by_model.iter().position(|entry| {
        entry.provider == FAKE_PROVIDER && entry.model == FAKE_MODEL && entry.variant.is_none()
    }) {
        &mut usage.by_model[index]
    } else {
        usage
            .by_model
            .push(ModelUsage::new(FAKE_PROVIDER, FAKE_MODEL));
        usage.by_model.last_mut().unwrap()
    };
    *entry.stopped_steps.get_or_insert(0) += 1;
    // The stopped step did not measure a cache-write lifetime split.
    usage.cache_write_5m_tokens = None;
    usage.cache_write_1h_tokens = None;
    entry.cache_write_5m_tokens = None;
    entry.cache_write_1h_tokens = None;
    for (name, total, model) in [
        (
            "input_tokens",
            &mut usage.input_tokens,
            &mut entry.input_tokens,
        ),
        (
            "output_tokens",
            &mut usage.output_tokens,
            &mut entry.output_tokens,
        ),
        (
            "reasoning_tokens",
            &mut usage.reasoning_tokens,
            &mut entry.reasoning_tokens,
        ),
    ] {
        if let Some(value) = stopped[name].as_u64() {
            *total.get_or_insert(0) += value;
            *model.get_or_insert(0) += value;
            for names in [&mut usage.estimated, &mut entry.estimated] {
                let names = names.get_or_insert_with(Vec::new);
                if !names.iter().any(|existing| existing == name) {
                    names.push(name.to_owned());
                }
            }
        }
    }
}
