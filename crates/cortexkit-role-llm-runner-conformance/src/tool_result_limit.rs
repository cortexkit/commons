//! The size cases (llm-runner §11.3.1). Under the earlier rule the size check
//! replaces whole output; under the cut it keeps the start and appends one
//! note. Neither rule authorizes another call.

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::read_all,
    route::RunnerRoute,
    subject::{
        Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedToolOutcome,
        ScriptedTurn, ToolResultCutObservation,
    },
    SCRIPTED_TOOL,
};
use cortexkit_role_llm_runner::{
    display::DisplayPart,
    errors::tool_result_reasons::TOOL_RESULT_TOO_LARGE,
    tool_result_limit::{cut_note, ResultCut},
};
use serde_json::{json, Value};

pub async fn run<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let id = case.mint.next("large-output-call");
    let args = json!({"marker":case.mint.next("large-output-args")});
    let call = ScriptedToolCall {
        tool_call_id: id.clone(),
        tool: SCRIPTED_TOOL.into(),
        arguments: args.clone(),
        result: json!("x".repeat(65_537)),
        hold: false,
    };
    let mut session = case
        .open(
            name,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(call)]),
                    ScriptedTurn::new(vec![ScriptedPart::Text("finished".into())]),
                ],
            },
        )
        .await?;
    case.run_prompt(&mut session, "run the scripted call once")
        .await?;
    if name == "tool_result_too_large_not_repeated" {
        let count = case.subject.tool_invocations(&args).await;
        if count != 1 {
            return Err(format!(
                "oversized output caused {count} provider dispatches, expected exactly 1"
            ));
        }
    } else {
        let (_, entries) = read_all(&session.route).await?;
        let observed = entries
            .iter()
            .find_map(|entry| case.subject.oversized_tool_result(&entry.message, &id))
            .ok_or("the native transcript has no observable size error result for the call")?;
        if !observed.is_error
            || observed.reason != TOOL_RESULT_TOO_LARGE
            || observed.bytes != 65_537
            || observed.limit != 65_536
        {
            return Err(format!(
                "oversized output was cut short or lost the size error fields: {observed:?}"
            ));
        }
        let text = observed.text.to_lowercase();
        if !(text.contains("ran") || text.contains("executed"))
            || !text.contains("discard")
            || !text.contains("repeat")
            || !text.contains("not")
            || observed.text.len() > 65_536
        {
            return Err("size error must tell the model the tool ran, its output was discarded, and the call must not be repeated just to see it".into());
        }
    }
    Ok(Ending::Passed)
}

/// The case that checks the stored note part's leading `\n`.
const NOTE_STARTS_ITS_LINE: &str = "tool_result_cut_note_starts_its_line";

/// The scripted output, outcome and expected stored result of one cut case.
struct CutFixture {
    result: Value,
    outcome: Option<ScriptedToolOutcome>,
    /// The text the cut keeps, before the note.
    kept: String,
    /// What may stand between the kept text and the note: `None` allows the
    /// runner's own join of two text parts (at most two bytes of line
    /// breaks), then the note part's own `\n` when the kept text doesn't end
    /// with one; a refusal's message names its one separator exactly.
    join: Option<&'static str>,
    lines_omitted: usize,
    bytes_omitted: usize,
    error_code: ErrorCode,
}

enum ErrorCode {
    /// A successful result: not an error.
    None,
    /// An error result with exactly this code.
    Exact(String),
    /// An error whose code is the provider's own, never the discard's.
    NotTooLarge,
}

pub async fn cut<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let fixture = match name {
        // One line one byte over the byte limit: the line is cut partway and
        // still counts as kept.
        "tool_result_cut_over_bytes" => CutFixture {
            result: json!("x".repeat(51_201)),
            outcome: None,
            kept: "x".repeat(51_200),
            join: None,
            lines_omitted: 0,
            bytes_omitted: 1,
            error_code: ErrorCode::None,
        },
        // The same cut of one long line, checked for its stored note part:
        // the kept text doesn't end a line, so the note part starts with its
        // own `\n`.
        NOTE_STARTS_ITS_LINE => CutFixture {
            result: json!("x".repeat(51_201)),
            outcome: None,
            kept: "x".repeat(51_200),
            join: None,
            lines_omitted: 0,
            bytes_omitted: 1,
            error_code: ErrorCode::None,
        },
        // CRLF lines: only `\n` ends a line, so the cut keeps 2,000 whole
        // lines and never parts a `\r` from its `\n`.
        "tool_result_cut_over_lines" => CutFixture {
            result: json!("ab\r\n".repeat(2_001)),
            outcome: None,
            kept: "ab\r\n".repeat(2_000),
            join: None,
            lines_omitted: 1,
            bytes_omitted: 4,
            error_code: ErrorCode::None,
        },
        "tool_result_cut_error_keeps_code" => {
            let code = "scripted_failure".to_owned();
            CutFixture {
                result: Value::Null,
                outcome: Some(ScriptedToolOutcome::ErrorResult {
                    code: code.clone(),
                    text: "e\n".repeat(2_001),
                }),
                kept: "e\n".repeat(2_000),
                join: None,
                lines_omitted: 1,
                bytes_omitted: 2,
                error_code: ErrorCode::Exact(code),
            }
        }
        "tool_result_cut_refusal" => CutFixture {
            result: Value::Null,
            outcome: Some(ScriptedToolOutcome::ProviderError {
                message: "r".repeat(51_201),
            }),
            kept: "r".repeat(51_200),
            join: Some("\n"),
            lines_omitted: 0,
            bytes_omitted: 1,
            error_code: ErrorCode::NotTooLarge,
        },
        other => return Err(format!("unknown tool_result_cut case {other}")),
    };
    let id = case.mint.next("cut-output-call");
    let args = json!({"marker":case.mint.next("cut-output-args")});
    let call = ScriptedToolCall {
        tool_call_id: id.clone(),
        tool: SCRIPTED_TOOL.into(),
        arguments: args.clone(),
        result: fixture.result.clone(),
        hold: false,
    };
    let mut session = case
        .open(
            name,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(call)]),
                    ScriptedTurn::new(vec![ScriptedPart::Text("finished".into())]),
                ],
            },
        )
        .await?;
    if let Some(outcome) = fixture.outcome.clone() {
        if let Err(error) = case
            .subject
            .set_scripted_tool_outcome(&session.name, &args, outcome)
            .await
        {
            return Ok(Ending::Inapplicable(format!(
                "the adapter can't script this provider answer: {error}"
            )));
        }
    }
    case.run_prompt(&mut session, "run the scripted call once")
        .await?;
    let (_, entries) = read_all(&session.route).await?;
    let observed = entries
        .iter()
        .find_map(|entry| case.subject.cut_tool_result(&entry.message, &id))
        .ok_or("the native transcript has no cut result for the call")?;
    check_cut(&fixture, &observed)?;
    if name == NOTE_STARTS_ITS_LINE {
        let expected = format!(
            "\n{}",
            cut_note(&ResultCut::new(
                fixture.lines_omitted,
                fixture.bytes_omitted
            ))
        );
        match &observed.note_part {
            None => {
                return Ok(Ending::Inapplicable(
                    "the adapter doesn't report the stored note part \
                     (ToolResultCutObservation::with_note_part)"
                        .into(),
                ))
            }
            Some(note_part) if *note_part != expected => {
                return Err(format!(
                    "the stored note part is {note_part:?}, expected {expected:?}: after kept \
                     text that doesn't end with a line break, the note part starts with its \
                     own \\n, so the note starts its own line wherever parts are joined \
                     without a separator"
                ))
            }
            Some(_) => {}
        }
    }
    if case.declared.contains(&Capability::HistoryDisplay) {
        check_display_cut(&session, &id, &fixture).await?;
    }
    Ok(Ending::Passed)
}

fn check_cut(fixture: &CutFixture, observed: &ToolResultCutObservation) -> Result<(), String> {
    let expected = ResultCut::new(fixture.lines_omitted, fixture.bytes_omitted);
    if (observed.lines_omitted, observed.bytes_omitted)
        != (expected.lines_omitted as u64, expected.bytes_omitted as u64)
    {
        return Err(format!(
            "the runner recorded lines_omitted {} and bytes_omitted {}, expected {} and {}: \
             each is the measured count minus what the cut kept",
            observed.lines_omitted,
            observed.bytes_omitted,
            expected.lines_omitted,
            expected.bytes_omitted
        ));
    }
    let note = cut_note(&expected);
    let Some(rest) = observed.text.strip_prefix(&fixture.kept) else {
        return Err(format!(
            "the stored text doesn't start with the {} bytes the cut keeps (the start of the \
             output, up to the last complete line that fits, or a UTF-8 boundary within the \
             byte budget); it has {} bytes",
            fixture.kept.len(),
            observed.text.len()
        ));
    };
    let Some(join) = rest.strip_suffix(&note) else {
        return Err(format!(
            "the stored text doesn't end with exactly the note {note:?}; after the kept text it \
             has {} bytes",
            rest.len()
        ));
    };
    let join_ok = match fixture.join {
        Some(exact) => join == exact,
        None => {
            // The note part carries its own `\n` after kept text that doesn't
            // end a line; what remains is the runner's join of the parts.
            let runner_join = if fixture.kept.ends_with('\n') {
                join
            } else {
                join.strip_suffix('\n').ok_or_else(|| {
                    format!(
                        "between the kept text and the note the runner stored {join:?}: after \
                         kept text that doesn't end with a line break, the note part starts \
                         with its own \\n"
                    )
                })?
            };
            runner_join.len() <= 2 && runner_join.bytes().all(|b| b == b'\n' || b == b'\r')
        }
    };
    if !join_ok {
        return Err(format!(
            "between the kept text and the note the runner stored {join:?}: the cut keeps \
             nothing more of the output{}",
            match fixture.join {
                Some(exact) => format!(", and a cut message puts the note after {exact:?}"),
                None => String::new(),
            }
        ));
    }
    match &fixture.error_code {
        ErrorCode::None if observed.is_error || observed.error_code.is_some() => Err(format!(
            "a cut successful result became an error ({:?}); the cut keeps the result's state",
            observed.error_code
        )),
        ErrorCode::Exact(code)
            if !observed.is_error || observed.error_code.as_deref() != Some(code) =>
        {
            Err(format!(
                "a cut error result must stay an error with its own code {code}; stored \
                 is_error {} and code {:?}",
                observed.is_error, observed.error_code
            ))
        }
        ErrorCode::NotTooLarge
            if !observed.is_error
                || observed.error_code.as_deref() == Some(TOOL_RESULT_TOO_LARGE) =>
        {
            Err(format!(
                "a cut refusal must stay an error with its own code, never \
                 {TOOL_RESULT_TOO_LARGE}; stored is_error {} and code {:?}",
                observed.is_error, observed.error_code
            ))
        }
        _ => Ok(()),
    }
}

/// The display tool result serves the recorded counts as its `cut` member.
async fn check_display_cut<R: RunnerRoute>(
    session: &Session<R>,
    id: &str,
    fixture: &CutFixture,
) -> Result<(), String> {
    let entries = display_walk(&session.route, None).await?;
    let result = entries
        .iter()
        .flat_map(|entry| &entry.row.parts)
        .find_map(|part| match part {
            DisplayPart::ToolResult(result) if result.tool_call_id == id => Some(result),
            _ => None,
        })
        .ok_or_else(|| format!("no display row shows the result of tool call {id}"))?;
    let expected = ResultCut::new(fixture.lines_omitted, fixture.bytes_omitted);
    if result.cut != Some(expected) {
        return Err(format!(
            "the display tool result's cut member is {:?}, expected {expected:?}: apps read \
             the counts there and never parse the note",
            result.cut
        ));
    }
    Ok(())
}
