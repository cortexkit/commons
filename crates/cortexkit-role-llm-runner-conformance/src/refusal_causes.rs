//! A refusal adds a published cause without changing its code or message.

use cortexkit_role_llm_runner::{causes::LIST, ops};

use crate::{
    cases::{Case, Ending},
    drive::{decode, expect_error, prepare_send, request, send_params},
    subject::LlmRunnerSubject,
    RunnerRoute,
};

pub(crate) const NAME: &str = "causes_refused_send";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let session = case.mint.next("causes-refusal");
    let (control, opted_in) = case
        .subject
        .causes_refusal_routes(case.handle.inner(), &session)
        .await
        .map_err(|error| format!("preparing causes refusal: {error}"))?;
    let params = send_params(
        case.subject,
        &session,
        true,
        &case.mint.next("prompt"),
        &case.mint.next("send"),
        None,
    );
    let params = prepare_send(&control, params).await?;
    let plain = expect_error(
        "control send without causes/v1",
        request(&control, ops::SESSION_SEND, params.clone()).await?,
    )?;
    let opted_in = expect_error(
        "send with causes/v1",
        request(&opted_in, ops::SESSION_SEND, params).await?,
    )?;

    // Read the first wire entry, not the first one a lenient reader keeps.
    let first = opted_in
        .detail
        .as_ref()
        .and_then(|detail| detail.get("causes"))
        .and_then(|causes| causes.as_array())
        .and_then(|entries| entries.first())
        .ok_or("send with causes/v1: missing first detail.causes entry")?;
    if first.get("module").and_then(|module| module.as_str()) != Some("llm-runner") {
        return Err(
            "send with causes/v1: first detail.causes entry must name module llm-runner".into(),
        );
    }
    let cause = decode("first detail.causes entry", first.clone())?;
    LIST.to_list().allows(&cause).map_err(|error| {
        format!("send with causes/v1: first detail.causes entry is not allowed by the llm-runner list: {error}")
    })?;
    cause
        .check()
        .map_err(|error| format!("first detail.causes entry is invalid: {error}"))?;
    if opted_in.code != plain.code {
        return Err(format!(
            "causes/v1 changed the outer code from {:?} to {:?}",
            plain.code, opted_in.code
        ));
    }
    if opted_in.message != plain.message {
        return Err(format!(
            "causes/v1 changed the outer message from {:?} to {:?}",
            plain.message, opted_in.message
        ));
    }
    Ok(Ending::Passed)
}
