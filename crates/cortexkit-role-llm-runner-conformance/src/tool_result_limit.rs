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
    tool_result_limit::{
        cut_legacy_for_host, cut_note, cut_refusal_for_host_rendered, HostErrorLimit, ResultCut,
        MAX_MODEL_VISIBLE_BYTES,
    },
};
use cortexkit_role_tool_provider::result::ContentPart;
use serde_json::{json, Value};

pub(crate) mod program_data;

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
/// The shared-limit refusal case, which a runner cutting to its host's limit
/// can't pass.
const REFUSAL: &str = "tool_result_cut_refusal";
/// The host-limit case for a legacy failed body.
const HOST_LEGACY_ERROR: &str = "tool_result_cut_host_legacy_error";
/// The host-limit case for a refusal as the runner renders it for its host.
const HOST_REFUSAL_RENDERED: &str = "tool_result_cut_host_refusal_rendered";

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
    /// An error result with any code or none: a legacy failed body has no
    /// code of its own.
    Failed,
    /// An error whose code is the provider's own, never the discard's.
    NotTooLarge,
}

pub async fn cut<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let mut fixture = match name {
        HOST_LEGACY_ERROR | HOST_REFUSAL_RENDERED => return host_cut(case, name).await,
        REFUSAL if case.declared.contains(&Capability::ToolResultHostLimit) => {
            return Ok(Ending::Inapplicable(format!(
                "the runner declares tool_result_host_limit, so it cuts this refusal to its \
                 host's limit instead of 51,200 bytes; {HOST_REFUSAL_RENDERED} checks its \
                 refusals"
            )));
        }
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
        REFUSAL => CutFixture {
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
    if let (Some(text), Some(limit)) = (fixture.result.as_str(), case.subject.host_success_limit())
    {
        if let Some((kept, cut)) =
            program_data::successful_host_cut(text, &fixture.kept, &limit, true)
        {
            fixture.kept = text[..kept].into();
            fixture.lines_omitted = cut.lines_omitted;
            fixture.bytes_omitted = cut.bytes_omitted;
        }
    }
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
        let newline = if fixture.kept.is_empty() || fixture.kept.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let expected = format!(
            "{newline}{}",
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
    check_counts(fixture, observed)?;
    let note = cut_note(&ResultCut::new(
        fixture.lines_omitted,
        fixture.bytes_omitted,
    ));
    check_cut_text(&observed.text, &fixture.kept, &note, fixture.join)?;
    check_error_code(fixture, observed)
}

fn check_cut_text(
    text: &str,
    kept: &str,
    note: &str,
    expected_join: Option<&str>,
) -> Result<(), String> {
    let Some(rest) = text.strip_prefix(kept) else {
        return Err(format!(
            "the stored text doesn't start with the {} bytes the cut keeps (the start of the \
             output, up to the last complete line that fits, or a UTF-8 boundary within the \
             byte budget); it has {} bytes",
            kept.len(),
            text.len()
        ));
    };
    let Some(join) = rest.strip_suffix(note) else {
        return Err(format!(
            "the stored text doesn't end with exactly the note {note:?}; after the kept text it \
             has {} bytes",
            rest.len()
        ));
    };
    let join_ok = match expected_join {
        Some(exact) => join == exact,
        None => {
            // The note part carries its own `\n` after kept text that doesn't
            // end a line; what remains is the runner's join of the parts.
            let runner_join = if kept.is_empty() || kept.ends_with('\n') {
                join
            } else {
                join.strip_suffix('\n').ok_or_else(|| {
                    "after kept text that doesn't end with a line break, the note part starts \
                     with its own \\n"
                        .to_owned()
                })?
            };
            runner_join.len() <= 2 && runner_join.bytes().all(|b| b == b'\n' || b == b'\r')
        }
    };
    if !join_ok {
        return Err(format!(
            "the cut keeps nothing more of the output between the kept text and the note{}",
            match expected_join {
                Some(exact) => format!(", and a cut message puts the note after {exact:?}"),
                None => String::new(),
            }
        ));
    }
    Ok(())
}

/// The stored result keeps the state and code the fixture expects.
fn check_error_code(
    fixture: &CutFixture,
    observed: &ToolResultCutObservation,
) -> Result<(), String> {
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
        ErrorCode::Failed if !observed.is_error => Err(
            "a cut legacy failed body became a success; the cut keeps the result's state".into(),
        ),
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

/// The runner recorded the fixture's cut facts.
fn check_counts(fixture: &CutFixture, observed: &ToolResultCutObservation) -> Result<(), String> {
    if (observed.lines_omitted, observed.bytes_omitted)
        != (fixture.lines_omitted as u64, fixture.bytes_omitted as u64)
    {
        return Err(format!(
            "the runner recorded lines_omitted {} and bytes_omitted {}, expected {} and {}: \
             each is the measured count minus what the cut kept",
            observed.lines_omitted,
            observed.bytes_omitted,
            fixture.lines_omitted,
            fixture.bytes_omitted
        ));
    }
    Ok(())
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

/// The host-limit cases (llm-runner §11.3.1, "A host's own limit for failed
/// results"): a legacy failed body and a rendered refusal, each over the
/// host's limit but within the shared limits, so a runner that applies only
/// the shared limits stores them whole and fails.
async fn host_cut<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let limit = case.subject.host_error_limit().ok_or(
        "the subject declares tool_result_host_limit, but host_error_limit returns None: report \
         the host's limit the runner cuts failed results to",
    )?;
    // Every line has a character outside the BMP, which counts two UTF-16
    // units, and ends with a line break; enough lines to pass the host's
    // limit by two lines.
    let line = format!("{}\u{1F600}\n", "e".repeat(60));
    let lines = limit.max / limit.unit.measure(&line).max(1) + 2;
    let output = line.repeat(lines);
    let outcome = match name {
        HOST_LEGACY_ERROR => ScriptedToolOutcome::LegacyErrorResult {
            body: json!({"output": &output, "isError": true}),
        },
        _ => ScriptedToolOutcome::ProviderError {
            message: refusal_full_of_escapes(&limit),
        },
    };
    let id = case.mint.next("host-cut-call");
    let args = json!({"marker":case.mint.next("host-cut-args")});
    let call = ScriptedToolCall {
        tool_call_id: id.clone(),
        tool: SCRIPTED_TOOL.into(),
        arguments: args.clone(),
        result: Value::Null,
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
    if let Err(error) = case
        .subject
        .set_scripted_tool_outcome(&session.name, &args, outcome.clone())
        .await
    {
        return Ok(Ending::Inapplicable(format!(
            "the adapter can't script this provider answer: {error}"
        )));
    }
    case.run_prompt(&mut session, "run the scripted call once")
        .await?;
    let (_, entries) = read_all(&session.route).await?;
    let observed = entries
        .iter()
        .find_map(|entry| case.subject.cut_tool_result(&entry.message, &id))
        .ok_or(
            "the native transcript has no cut result for the call: a failed result over the \
             host's limit is cut to it even within the shared limits",
        )?;
    let fixture = match outcome {
        ScriptedToolOutcome::LegacyErrorResult { .. } => {
            check_host_legacy_error(&output, &limit, &observed)?
        }
        ScriptedToolOutcome::ProviderError { message } => {
            check_host_refusal(case.subject, &message, &limit, &observed)?
        }
        other => return Err(format!("unexpected scripted outcome {other:?}")),
    };
    if case.declared.contains(&Capability::HistoryDisplay) {
        check_display_cut(&session, &id, &fixture).await?;
    }
    Ok(Ending::Passed)
}

/// A refusal over the host's limit made of lines full of what a rendering
/// may escape (a quote, a backslash and a control character), each with a
/// character outside the BMP and ending in a line break. The cut keeps whole
/// lines, so a cut measured on the plain message keeps more lines than one
/// measured on the message as the runner renders it. The line count stays
/// within the shared byte limit, so the case checks the host's limit and not
/// the shared one even when the host counts UTF-8 bytes and its limit is
/// close to the shared limit.
fn refusal_full_of_escapes(limit: &HostErrorLimit) -> String {
    let line = format!("q\"\\\u{1}\u{1F600}{}\n", "r".repeat(40));
    let lines =
        (limit.max / limit.unit.measure(&line) + 50).min(MAX_MODEL_VISIBLE_BYTES / line.len());
    line.repeat(lines)
}

/// A legacy failed body cuts only the selected output string and stays failed.
fn check_host_legacy_error(
    output: &str,
    limit: &HostErrorLimit,
    observed: &ToolResultCutObservation,
) -> Result<CutFixture, String> {
    let (reply, cut) = cut_legacy_for_host(&json!(output), limit)
        .ok_or("the scripted output fits the host's limit; this case needs output over it")?;
    let texts: Vec<&str> = reply
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let host_text = texts.join(&limit.joiner);
    if limit.unit.measure(&host_text) > limit.max {
        return Err(format!(
            "the cut of the legacy body is {} units joined the host's way, over the host's \
             limit of {}",
            limit.unit.measure(&host_text),
            limit.max
        ));
    }
    let kept = texts[..texts.len() - 1].concat();
    let fixture = CutFixture {
        result: Value::Null,
        outcome: None,
        kept,
        join: None,
        lines_omitted: cut.lines_omitted,
        bytes_omitted: cut.bytes_omitted,
        error_code: ErrorCode::Failed,
    };
    check_cut(&fixture, observed)?;
    Ok(fixture)
}

/// A refusal is stored as exactly the message `cut_refusal_for_host_rendered`
/// gives with the adapter's rendering, stays a refusal, and its rendering
/// fits the host's limit.
fn check_host_refusal<S: LlmRunnerSubject>(
    subject: &S,
    message: &str,
    limit: &HostErrorLimit,
    observed: &ToolResultCutObservation,
) -> Result<CutFixture, String> {
    let render = |message: &str| {
        subject
            .render_refusal_for_host(message)
            .unwrap_or_else(|| message.to_owned())
    };
    let mut expected = message.to_owned();
    let cut = cut_refusal_for_host_rendered(&mut expected, limit, render)
        .ok_or("the scripted refusal fits the host's limit; this case needs one over it")?;
    let fixture = CutFixture {
        result: Value::Null,
        outcome: None,
        kept: String::new(),
        join: None,
        lines_omitted: cut.lines_omitted,
        bytes_omitted: cut.bytes_omitted,
        error_code: ErrorCode::NotTooLarge,
    };
    let rendered = limit.unit.measure(&render(&observed.text));
    if observed.text != expected {
        return Err(format!(
            "the stored refusal message is {} bytes ({} units rendered for the host), expected \
             the {} bytes tool_result_limit::cut_refusal_for_host_rendered gives ({} units \
             rendered): the message is cut with the host budget lowered by the rendering's \
             overhead, rendered and measured again, so the host receives it within its limit \
             of {} with the note exact for what is kept",
            observed.text.len(),
            rendered,
            expected.len(),
            limit.unit.measure(&render(&expected)),
            limit.max
        ));
    }
    if rendered > limit.max {
        return Err(format!(
            "the stored refusal renders to {rendered} units for the host, over its limit of {}",
            limit.max
        ));
    }
    check_counts(&fixture, observed)?;
    check_error_code(&fixture, observed)?;
    Ok(fixture)
}
