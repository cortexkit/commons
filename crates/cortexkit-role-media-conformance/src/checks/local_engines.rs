//! What only an engine on this computer may do: come before online engines, and take a
//! job with bias although it can't use any.

use super::{
    call, describe, engines, err, job_mode_engines, request, require, result, script, submit,
};
use crate::subject::{MediaSubject, ScriptStep, SubjectError};
use cortexkit_role_media::{
    bias::drop_bias,
    describe::{check_describe_value, Describe, Engine, Kind, PreferredEngine},
};
use serde_json::json;

pub(super) const PREFERRED: &str = "describe_preferred_matches_declaration";
pub(super) const BIAS: &str = "bias_local_without_limit";
pub(super) const BIAS_SAYS_SO: &str = "bias_local_sends_preferred";
pub(super) const CASES: [&str; 3] = [PREFERRED, BIAS, BIAS_SAYS_SO];

/// A reason in the answer means that the provider has nothing to check here.
pub(super) async fn run<S: MediaSubject>(s: &S, name: &str) -> Result<Option<String>, String> {
    if name == PREFERRED {
        preferred(s).await
    } else {
        bias(s, name).await
    }
}

async fn preferred<S: MediaSubject>(s: &S) -> Result<Option<String>, String> {
    let mut configured = job_mode_engines(s, engines());
    let mut better = configured
        .iter()
        .find(|engine| engine.kind == Kind::Transcribe && engine.model == "local")
        .cloned()
        .ok_or("the fixture has no local transcribe engine")?;
    better.model = "local-better".into();
    configured.push(better);
    s.configure_engines(configured).await.map_err(err)?;
    let entry = |model: &str| PreferredEngine::new(Kind::Transcribe, "local".into(), model.into());
    // The best one is declared last, so a list in the order of `engines` is wrong.
    for (step, list) in [
        ("two", vec![entry("local-better"), entry("local")]),
        ("one taken out", vec![entry("local")]),
        ("none", vec![]),
        ("one put back", vec![entry("local-better")]),
    ] {
        if let Err(error) = s.configure_preferred(list.clone()).await {
            if error.message == SubjectError::unsupported("configure_preferred").message {
                return Ok(Some(format!(
                    "the provider lists no preferred engines: {error}"
                )));
            }
            return Err(err(error));
        }
        let answer = call(s, "alice", "role.describe", json!({})).await?;
        check_describe_value(&answer).map_err(err)?;
        require(
            answer["engines"]
                .as_array()
                .is_some_and(|all| all.iter().all(|engine| engine.get("preferred").is_none())),
            "preferred is a member of an engine",
        )?;
        let described: Describe = serde_json::from_value(answer).map_err(err)?;
        let described = described.preferred.unwrap_or_default();
        let declared = s.preferred_declaration().await.map_err(err)?;
        require(
            described == list && declared == list,
            &format!("{step}: expected {list:?}, describe has {described:?}, the declaration {declared:?}"),
        )?;
    }
    Ok(None)
}

async fn bias<S: MediaSubject>(s: &S, name: &str) -> Result<Option<String>, String> {
    let declared = describe(s).await?;
    let unlimited = |engine: &&Engine| {
        engine.kind == Kind::Transcribe && engine.local && engine.bias_limit.is_none()
    };
    let Some(engine) = declared.engines.iter().find(unlimited) else {
        return Ok(Some(
            "describe declares no local transcribe engine without bias_limit".into(),
        ));
    };
    let member_declared = if name == BIAS_SAYS_SO {
        match s.declares_preferred().await {
            Ok(declared) => declared,
            Err(error)
                if error.message == SubjectError::unsupported("declares_preferred").message =>
            {
                return Ok(Some(format!(
                    "the adapter can't tell whether the declaration has `preferred`: {error}"
                )));
            }
            Err(error) => return Err(err(error)),
        }
    } else {
        false
    };
    let bias = json!({
        "terms":[{"text":"one","weight":1.0},{"text":"two","weight":0.5}],
        "prompt":"never forwarded",
    });
    script(
        s,
        &engine.model,
        vec![ScriptStep::Output(super::transcript("words"))],
    )
    .await?;
    let mut req = request("local-biased", "transcribe");
    req["model"] = json!(engine.model);
    if let Some(format) = engine.formats.first() {
        req["input"]["audio"]["mime"] = json!(format);
    }
    req["input"]["bias"] = bias.clone();
    let id = submit(s, req).await?;
    let out = result(s, &id).await?;
    if name == BIAS_SAYS_SO {
        let answer = call(s, "alice", "role.describe", json!({})).await?;
        require(
            answer.get("preferred").is_some(),
            "describe has no `preferred`, although the provider takes bias for a local engine without bias_limit",
        )?;
        // The router reads the declaration, never describe.
        require(
            member_declared,
            "the declaration has no `preferred`, so a router sends no bias to this provider's local engines",
        )?;
        return Ok(None);
    }
    let inputs = s.engine_inputs(&engine.model).await.map_err(err)?;
    require(
        inputs.len() == 1,
        "the engine did not get exactly one input",
    )?;
    // Whether the engine sees no bias at all or an empty one is the provider's choice.
    let forwarded = inputs[0].get("bias").filter(|bias| !bias.is_null());
    require(
        forwarded.is_none_or(|bias| bias["terms"] == json!([]) && bias.get("prompt").is_none()),
        "bias reached an engine without bias_limit",
    )?;
    let bias = serde_json::from_value(bias).map_err(err)?;
    require(
        out["bias_applied"] == serde_json::to_value(drop_bias(&bias)).map_err(err)?,
        "bias_applied doesn't report every term as dropped",
    )?;
    Ok(None)
}
