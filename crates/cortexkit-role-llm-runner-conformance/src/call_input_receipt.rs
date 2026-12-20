use cortexkit_role_llm_runner::{
    call_input_receipt::{CallInputReceiptReply, CallInputReceiptRequest},
    errors, ops, vectors,
};
use serde_json::Value;

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_code, expect_error, expect_ok},
    route::RunnerRoute,
    subject::{LlmRunnerSubject, Script, ScriptedTurn},
};

const UNKNOWN: &str = "call_input_receipt_unknown_pair";
const INVALID: &str = "call_input_receipt_invalid_params";
const OWNER_ONLY: &str = "call_input_receipt_owner_only";
const OP: &str = ops::SESSION_CALL_INPUT_RECEIPT;

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let stamps = case.subject.scoped_session_start_stamps();
    if name == OWNER_ONLY && stamps.is_none() {
        return Ok(Ending::Inapplicable(
            "the adapter has no plain-scope owner and carrier fixture".into(),
        ));
    }
    let script = Script {
        turns: vec![ScriptedTurn::new(vec![
            case.mint.text("receipt-opening-answer").0,
        ])],
    };
    let session = if let Some((_, owner)) = &stamps {
        let name = case.mint.next(name);
        case.subject
            .install_script(&name, script)
            .await
            .map_err(|error| error.to_string())?;
        let route = case
            .subject
            .session_route(case.handle.inner(), &name, owner)
            .await
            .map_err(|error| error.to_string())?;
        Session {
            name,
            route,
            first: None,
        }
    } else {
        case.open(name, script).await?
    };
    let opening = case.params(
        &session,
        &case.mint.next("receipt-opening-prompt"),
        &case.mint.next("receipt-opening-send"),
        None,
    );
    expect_ok(
        "admitting the head for the call input receipt lookup",
        call(&session.route, ops::SESSION_SEND, opening).await?,
    )?;

    let request = CallInputReceiptRequest::new(
        case.mint.next("unrecognized-call"),
        case.mint.next("unrecognized-send"),
    );
    let params = serde_json::to_value(request).expect("serializes");
    match name {
        UNKNOWN => expect_unknown(&session.route, params).await?,
        INVALID => {
            let file: Value = serde_json::from_str(
                vectors::file("call-input-receipt.json").expect("receipt vectors are shipped"),
            )
            .expect("receipt vectors are JSON");
            for case in file["refused_requests"]
                .as_array()
                .expect("refusal samples")
            {
                let label = case["name"].as_str().expect("sample name");
                let reply = call(&session.route, OP, case["request"].clone()).await?;
                expect_code(label, &expect_error(label, reply)?, errors::INVALID_PARAMS)?;
            }
        }
        OWNER_ONLY => {
            expect_unknown(&session.route, params.clone()).await?;
            let (carrier, _) = stamps.expect("scoped fixture checked above");
            let route = case
                .subject
                .session_route(case.handle.inner(), &session.name, &carrier)
                .await
                .map_err(|error| error.to_string())?;
            let label = "non-owner call input receipt lookup";
            let reply = call(&route, OP, params).await?;
            expect_code(
                label,
                &expect_error(label, reply)?,
                errors::SCOPE_OWNER_MISMATCH,
            )?;
        }
        _ => return Err(format!("unknown call input receipt case {name}")),
    }
    Ok(Ending::Passed)
}

async fn expect_unknown<R: RunnerRoute>(route: &R, params: Value) -> Result<(), String> {
    let what = "receipt for an unrecognized call and send";
    let reply: CallInputReceiptReply =
        decode(what, expect_ok(what, call(route, OP, params).await?)?)?;
    if reply != CallInputReceiptReply::Unknown {
        return Err(format!("{what} answered {reply:?}, expected Unknown"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
