//! Compare selected legacy tool output at model ingress, with and without
//! program data. The expected text, note and counts come from the fixtures,
//! not from decoding or cutting the scripted reply.

use super::{check_cut_text, read_all};
use crate::{
    cases::{Case, Ending},
    route::RunnerRoute,
    subject::{
        Capability, LlmRunnerSubject, ModelToolResultObservation, Script, ScriptedPart,
        ScriptedToolCall, ScriptedToolOutcome, ScriptedTurn,
    },
    SCRIPTED_TOOL,
};
use cortexkit_role_llm_runner::{
    errors::tool_result_reasons::{OUTCOME_UNKNOWN, TOOL_RESULT_TOO_LARGE},
    tool_result_limit::{HostErrorLimit, ResultCut},
};
use serde_json::{json, Value};

const EMPTY_CASE: &str = "tool_result_cut_program_data_empty";

fn empty_text_part() -> Value {
    json!([{"type": "text", "text": ""}])
}

struct Fixture {
    label: &'static str,
    content: Option<Value>,
    expected: String,
    cut: Option<ExpectedCut>,
    outcome_is_failed: bool,
    model_is_error: bool,
    include_status: bool,
    invalid: bool,
}

struct ExpectedCut {
    note: String,
    lines: u64,
    bytes: u64,
}

impl Fixture {
    fn text(label: &'static str, text: String) -> Self {
        Self {
            label,
            content: Some(json!([{"type": "text", "text": &text}])),
            expected: text,
            cut: None,
            outcome_is_failed: false,
            model_is_error: false,
            include_status: true,
            invalid: false,
        }
    }

    fn invalid(label: &'static str, content: Option<Value>) -> Self {
        Self {
            label,
            content,
            expected: "Tool returned no model-facing content.".into(),
            cut: None,
            outcome_is_failed: false,
            model_is_error: true,
            include_status: true,
            invalid: true,
        }
    }

    fn native_empty_content(&self) -> Option<&Value> {
        let content = self.content.as_ref()?;
        if self.invalid
            || self.outcome_is_failed
            || self.model_is_error
            || !self.include_status
            || self.cut.is_some()
            || !self.expected.is_empty()
        {
            return None;
        }
        (content.as_array()?.is_empty() || content == &empty_text_part()).then_some(content)
    }

    fn apply_host_success_limit(&mut self, limit: &HostErrorLimit) {
        if self.model_is_error {
            return;
        }
        let Some(text) = self
            .content
            .as_ref()
            .and_then(|parts| parts[0]["text"].as_str())
        else {
            return;
        };
        if let Some((kept, cut)) =
            successful_host_cut(text, &self.expected, limit, self.cut.is_some())
        {
            self.expected.truncate(kept);
            self.cut = Some(ExpectedCut {
                note: expected_note(cut),
                lines: cut.lines_omitted as u64,
                bytes: cut.bytes_omitted as u64,
            });
        }
    }
}

fn expected_note(cut: ResultCut) -> String {
    let (lines, bytes) = (cut.lines_omitted, cut.bytes_omitted);
    let unit = if bytes == 1 { "byte" } else { "bytes" };
    let (item, verb) = if lines == 1 {
        ("line", "was")
    } else {
        ("lines", "were")
    };
    format!("[The runner cut this result: {lines} more {item} ({bytes} {unit}) {verb} left out.]")
}

/// Find the longest fitting prefix of the kit's ASCII fixtures (one long
/// line or complete CRLF lines). Enumerate prefix lengths, independently of
/// the cutter's algorithm for reserving note space.
pub(super) fn successful_host_cut(
    original: &str,
    shared_kept: &str,
    host: &HostErrorLimit,
    shared_cut: bool,
) -> Option<(usize, ResultCut)> {
    debug_assert!(original.is_ascii());
    if !shared_cut && original.len() <= host.max {
        return None;
    }
    let count_newlines = |s: &str| s.bytes().filter(|b| *b == b'\n').count();
    let newlines = count_newlines(original);
    let lines = newlines + usize::from(!original.is_empty() && !original.ends_with('\n'));
    let join = host.unit.measure(&host.joiner);
    let fit = |keep: usize, kept_lines: usize, lead: usize| {
        let cut = ResultCut::new(lines - kept_lines, original.len() - keep);
        (keep + join + lead + expected_note(cut).len() <= host.max).then_some((keep, cut))
    };
    let shared_lines = count_newlines(shared_kept);
    for (i, (at, _)) in shared_kept.rmatch_indices('\n').enumerate() {
        if let Some(cut) = fit(at + 1, shared_lines - i, 0) {
            return Some(cut);
        }
    }
    let first_line_end = original.find('\n').unwrap_or(original.len());
    let max_prefix = shared_kept
        .len()
        .min(first_line_end)
        .min(host.max.saturating_sub(join));
    for keep in (1..=max_prefix).rev() {
        if original.as_bytes()[keep - 1] == b'\r' && original.as_bytes().get(keep) == Some(&b'\n') {
            continue;
        }
        if let Some(cut) = fit(keep, 1, 1) {
            return Some(cut);
        }
    }
    Some((0, ResultCut::new(lines, original.len())))
}

fn fixtures(name: &str) -> Result<Vec<Fixture>, String> {
    Ok(match name {
        "tool_result_cut_program_data_short" => {
            vec![Fixture::text("short text", "hello world".into())]
        }
        "tool_result_cut_program_data_bytes" => vec![
            Fixture::text("at byte limit", "x".repeat(51_200)),
            Fixture {
                expected: "x".repeat(51_200),
                cut: Some(ExpectedCut {
                    note: "[The runner cut this result: 0 more lines (1 byte) were left out.]"
                        .into(),
                    lines: 0,
                    bytes: 1,
                }),
                ..Fixture::text("over byte limit", "x".repeat(51_201))
            },
        ],
        "tool_result_cut_program_data_lines" => vec![
            Fixture::text("at line limit", "ab\r\n".repeat(2_000)),
            Fixture {
                expected: "ab\r\n".repeat(2_000),
                cut: Some(ExpectedCut {
                    note: "[The runner cut this result: 1 more line (4 bytes) was left out.]"
                        .into(),
                    lines: 1,
                    bytes: 4,
                }),
                ..Fixture::text("over line limit", "ab\r\n".repeat(2_001))
            },
        ],
        "tool_result_cut_program_data_error" => vec![Fixture {
            outcome_is_failed: true,
            model_is_error: true,
            ..Fixture::text("failed reply", "hello world".into())
        }],
        EMPTY_CASE => vec![
            Fixture {
                content: Some(json!([])),
                ..Fixture::text("empty content array", String::new())
            },
            Fixture::text("empty text part", String::new()),
        ],
        "tool_result_cut_program_data_invalid" => vec![
            Fixture::invalid("missing content", None),
            Fixture {
                include_status: false,
                ..Fixture::invalid("no content or status fields", None)
            },
            Fixture::invalid(
                "malformed content",
                Some(json!([{"type": "text", "text": 42}])),
            ),
        ],
        other => return Err(format!("unknown program-data case {other}")),
    })
}

struct NativeEmptyControl<'a> {
    original: &'a Value,
    text: String,
    normalized_text: Option<String>,
}

impl NativeEmptyControl<'_> {
    async fn expected_text<S: LlmRunnerSubject>(
        &mut self,
        subject: &S,
        submitted: &Value,
    ) -> Result<&str, String> {
        if submitted == self.original {
            return Ok(&self.text);
        }
        if self.original != &json!([]) || submitted != &empty_text_part() {
            return Err(
                "the native tool-result handoff changed the empty content to an unexpected shape"
                    .into(),
            );
        }
        if self.normalized_text.is_none() {
            self.normalized_text = Some(
                native_empty_text(subject, submitted)
                    .await?
                    .unwrap_or_default(),
            );
        }
        Ok(self
            .normalized_text
            .as_deref()
            .expect("control text was set"))
    }
}

async fn native_empty_text<S: LlmRunnerSubject>(
    subject: &S,
    content: &Value,
) -> Result<Option<String>, String> {
    subject
        .native_empty_control(SCRIPTED_TOOL, content)
        .await
        .map_err(|_| "could not obtain the native empty control".into())
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    for mut fixture in fixtures(name)? {
        if let Some(limit) = case.subject.host_success_limit() {
            fixture.apply_host_success_limit(&limit);
        }
        let mut native_empty = match fixture.native_empty_content() {
            Some(content) if name == EMPTY_CASE => native_empty_text(case.subject, content)
                .await
                .map_err(|reason| format!("{}: {reason}", fixture.label))?
                .map(|text| NativeEmptyControl {
                    original: content,
                    text,
                    normalized_text: None,
                }),
            _ => None,
        };
        let mut baseline = None;
        for (variant, size) in [
            ("absent", None),
            ("small", Some(80)),
            ("60 KiB", Some(61_440)),
        ] {
            let result = trial(case, name, &fixture, size, native_empty.as_mut())
                .await
                .map_err(|reason| {
                    format!("{} ({variant} program data): {reason}", fixture.label)
                })?;
            let sample = match result {
                Trial::Inapplicable(reason) => return Ok(Ending::Inapplicable(reason.into())),
                Trial::Observed(sample) => sample,
            };
            if let Some(baseline) = &baseline {
                if baseline != &sample {
                    return Err(format!(
                        "{} ({variant} program data): model-facing text or error status/code \
                         differs from the reply without program data",
                        fixture.label
                    ));
                }
            } else {
                baseline = Some(sample);
            }
        }
    }
    Ok(Ending::Passed)
}

enum Trial {
    Observed(ModelToolResultObservation),
    Inapplicable(&'static str),
}

async fn trial<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    fixture: &Fixture,
    size: Option<usize>,
    native_empty: Option<&mut NativeEmptyControl<'_>>,
) -> Result<Trial, String>
where
    S::Route: RunnerRoute,
{
    let marker = case.mint.next("program-data-marker");
    let target = case.mint.next("mixed-result");
    let control = case.mint.next("plain-result");
    let args = json!({"marker": &target});
    let mut body = json!({});
    if fixture.include_status {
        body["isError"] = json!(fixture.outcome_is_failed);
    }
    if let Some(content) = &fixture.content {
        body["content"] = content.clone();
    }
    if let Some(size) = size {
        body["structuredContent"] =
            json!({"payload": format!("{marker}{}", "p".repeat(size - marker.len()))});
    }
    let call = |id: &str, arguments, result| {
        ScriptedTurn::new(vec![ScriptedPart::ToolCall(ScriptedToolCall {
            tool_call_id: id.into(),
            tool: SCRIPTED_TOOL.into(),
            arguments,
            result,
            hold: false,
        })])
    };
    let mut session = case
        .open(
            name,
            Script {
                turns: vec![
                    call(&control, json!({"marker": &control}), json!("control")),
                    call(
                        &target,
                        args.clone(),
                        if fixture.outcome_is_failed {
                            Value::Null
                        } else {
                            body.clone()
                        },
                    ),
                    ScriptedTurn::new(vec![ScriptedPart::Text("finished".into())]),
                ],
            },
        )
        .await
        .map_err(|_| "could not open the scripted session")?;
    if fixture.outcome_is_failed
        && case
            .subject
            .set_scripted_tool_outcome(
                &session.name,
                &args,
                ScriptedToolOutcome::LegacyErrorResult { body },
            )
            .await
            .is_err()
    {
        return Ok(Trial::Inapplicable(
            "the adapter can't script a raw legacy failed reply",
        ));
    }
    // Adapter and route errors can echo replied data. Never print them here.
    case.run_prompt(&mut session, "run the scripted calls once")
        .await
        .map_err(|_| "the scripted run did not finish")?;

    if let Ok(raw) = case.subject.raw_model_requests(&session.name).await {
        for request in raw {
            let body: Value = serde_json::from_slice(&request.body)
                .map_err(|_| "the raw captured request isn't JSON")?;
            if body.to_string().contains(&marker) {
                return Err("program-data marker reached the raw model request".into());
            }
        }
    }
    let requires_handoff = native_empty.is_some();
    let expected_text = if let Some(native_empty) = native_empty {
        let submitted = case
            .subject
            .native_tool_result_content(&session.name, &target)
            .await
            .map_err(|_| "could not observe the native tool-result handoff")?;
        native_empty.expected_text(case.subject, &submitted).await?
    } else {
        &fixture.expected
    };
    let requests = match case.subject.model_requests(&session.name).await {
        Ok(requests)
            if requests
                .iter()
                .any(|request| !request.tool_results.is_empty()) =>
        {
            requests
        }
        _ if requires_handoff || case.declared.contains(&Capability::RunToolCalls) => {
            return Err("the adapter did not record tool results at model ingress".into());
        }
        _ => {
            return Ok(Trial::Inapplicable(
                "the adapter does not report tool results at model ingress",
            ))
        }
    };
    if !requests
        .iter()
        .flat_map(|request| &request.tool_results)
        .any(|result| {
            result.tool_call_id == control && !result.is_error && result.text == "control"
        })
    {
        return Err("the model did not receive the plain control result".into());
    }
    let reports_status = case.subject.model_reports_tool_result_status();
    let mut sample = None;
    for request in requests {
        if request
            .rendered
            .iter()
            .chain(request.tool_results.iter().map(|result| &result.text))
            .any(|text| text.contains(&marker))
        {
            return Err("program-data marker reached model input".into());
        }
        let mut results = request
            .tool_results
            .into_iter()
            .filter(|result| result.tool_call_id == target);
        if let Some(mut result) = results.next() {
            if results.next().is_some() {
                return Err("the model received duplicate results for one call".into());
            }
            check_model(fixture, expected_text, &result, reports_status)?;
            // Call IDs differ between the paired sessions; they aren't reply data.
            result.tool_call_id.clear();
            if sample.as_ref().is_some_and(|earlier| earlier != &result) {
                return Err("the model-facing result changed between requests".into());
            }
            sample = Some(result);
        }
    }
    let sample = sample.ok_or("the model did not receive the mixed-envelope result")?;
    let (_, entries) = read_all(&session.route)
        .await
        .map_err(|_| "could not read the stored result")?;
    if !reports_status {
        let mut statuses = entries.iter().filter_map(|entry| {
            case.subject
                .stored_tool_result_is_error(&entry.message, &target)
        });
        let status = statuses
            .next()
            .ok_or("no native stored error status for the mixed-envelope result")?;
        if statuses.next().is_some() {
            return Err(
                "multiple native stored error statuses for the mixed-envelope result".into(),
            );
        }
        if status != fixture.model_is_error {
            return Err(
                "the native stored error status does not match the mixed-envelope result".into(),
            );
        }
    }
    let stored = entries
        .iter()
        .find_map(|entry| case.subject.cut_tool_result(&entry.message, &target));
    match (stored, &fixture.cut) {
        (None, None) => {}
        (Some(observed), Some(expected))
            if observed.lines_omitted == expected.lines
                && observed.bytes_omitted == expected.bytes =>
        {
            if let Some(part) = observed.note_part {
                let newline = if fixture.expected.is_empty() || fixture.expected.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                if part != format!("{newline}{}", expected.note) {
                    return Err(
                        "the stored note part does not match the selected output cut".into(),
                    );
                }
            }
        }
        _ => {
            return Err(
                "the stored cut facts do not match omissions from the selected output".into(),
            )
        }
    }
    Ok(Trial::Observed(sample))
}

fn check_model(
    fixture: &Fixture,
    expected_text: &str,
    observed: &ModelToolResultObservation,
    reports_status: bool,
) -> Result<(), String> {
    if ((reports_status || !fixture.model_is_error) && observed.is_error != fixture.model_is_error)
        || (!fixture.model_is_error && observed.code.is_some())
        || observed.code.as_deref() == Some(TOOL_RESULT_TOO_LARGE)
    {
        return Err("the model received the wrong tool-result error state or code".into());
    }
    if let Some(cut) = &fixture.cut {
        check_cut_text(&observed.text, &fixture.expected, &cut.note, None)?;
    } else if observed.text != expected_text
        && !(fixture.invalid
            && documented_invalid_text(&observed.text, observed.code.as_deref(), reports_status))
    {
        return Err("the model did not receive exactly the expected uncut text".into());
    }
    Ok(())
}

fn documented_invalid_text(text: &str, code: Option<&str>, reports_status: bool) -> bool {
    if code != Some(OUTCOME_UNKNOWN) && (reports_status || code.is_some()) {
        return false;
    }
    const CAUTION: &str = "Tool returned no model-facing content. Check before trying again.";
    const UNCERTAIN: &str = concat!(
        "outcome_unknown: this tool call was sent and may have run, but no usable result was ",
        "received: Tool returned no model-facing content. Check before trying again."
    );
    let message = text.strip_suffix("\ncode: outcome_unknown").unwrap_or(text);
    matches!(
        message,
        "Tool returned no model-facing content." | CAUTION | UNCERTAIN
    )
}
