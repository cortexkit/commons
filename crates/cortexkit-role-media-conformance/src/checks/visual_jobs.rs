use super::{
    calls, describe, err, expect_status, media, records, refusal, request, require, script, submit,
    Engine, Kind, MediaSubject, RecordingRoutingPeer, ScriptStep,
};
use serde_json::{json, Value};

fn first(list: &Option<Vec<String>>) -> Option<&str> {
    list.as_ref()?.first().map(String::as_str)
}

pub(super) async fn run<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    name: &str,
) -> Result<Option<String>, String> {
    let declared = describe(s).await?;
    let kind = if name.starts_with("submit_image_") {
        Kind::Image
    } else {
        Kind::Video
    };
    let mut engines = declared.engines.iter().filter(|engine| engine.kind == kind);
    if name == "submit_video_with_aspect_ratio_and_audio" {
        let mut exercised = false;
        for capable in [false, true] {
            if let Some(engine) = engines.clone().find(|e| {
                (e.audio == Some(true)) == capable
                    && first(&e.aspect_ratios).is_some()
                    && e.max_duration_ms.is_none_or(|limit| limit >= 1_000)
            }) {
                exercised = true;
                for audio in [false, true].into_iter().filter(|audio| !audio || capable) {
                    let id = format!("{name}-{capable}-{audio}");
                    accept(
                        s,
                        engine,
                        &id,
                        json!({
                            "prompt":"a shape", "duration_s":1,
                            "aspect_ratio":first(&engine.aspect_ratios).unwrap(), "audio":audio
                        }),
                    )
                    .await?;
                }
            }
        }
        return Ok((!exercised).then(|| "no video engine declares usable aspect ratios".into()));
    }

    let selected = match name {
        "submit_image_with_size" => engines.find(|e| first(&e.sizes).is_some()),
        "submit_image_with_aspect_ratio" => engines
            .clone()
            .find(|e| first(&e.aspect_ratios).is_some() && first(&e.resolutions).is_some())
            .or_else(|| engines.find(|e| first(&e.aspect_ratios).is_some())),
        _ => engines.next(),
    };
    let Some(engine) = selected else {
        return Ok(Some(format!(
            "no applicable {} engine in describe",
            kind.as_str()
        )));
    };
    let mut input = json!({"prompt":"a shape"});
    if name == "submit_image_with_size" {
        input["size"] = json!(first(&engine.sizes).unwrap());
        accept(s, engine, name, input).await?;
        return Ok(None);
    }
    if name == "submit_image_with_aspect_ratio" {
        input["aspect_ratio"] = json!(first(&engine.aspect_ratios).unwrap());
        accept(s, engine, name, input.clone()).await?;
        if let Some(resolution) = first(&engine.resolutions) {
            input["resolution"] = json!(resolution);
            accept(s, engine, &format!("{name}-resolution"), input).await?;
        }
        return Ok(None);
    }

    let size = first(&engine.sizes).unwrap_or("small");
    let field = match name {
        "submit_image_refuses_neither_size_nor_aspect_ratio" => "input.size",
        "submit_image_refuses_size_and_aspect_ratio" => {
            input["size"] = json!(size);
            input["aspect_ratio"] = json!(first(&engine.aspect_ratios).unwrap_or("16:9"));
            "input.size"
        }
        "submit_image_refuses_resolution_with_size" => {
            input["size"] = json!(size);
            input["resolution"] = json!(first(&engine.resolutions).unwrap_or("1k"));
            "input.resolution"
        }
        "submit_image_refuses_bad_aspect_ratio" | "submit_video_refuses_bad_aspect_ratio" => {
            input["aspect_ratio"] = json!("0:9");
            if kind == Kind::Video {
                input["duration_s"] = json!(1);
            }
            "input.aspect_ratio"
        }
        _ => unreachable!("unknown visual job case: {name}"),
    };
    refusal(
        s,
        "alice",
        "media.submit",
        visual_request(engine, name, input),
        "invalid_params",
        Some(field),
    )
    .await?;
    require(
        s.engine_inputs(&engine.model)
            .await
            .map_err(err)?
            .is_empty(),
        "refused work ran the engine",
    )?;
    require(records(s).await?.is_empty(), "refused work wrote usage")?;
    require(
        calls(routing, "route.account_for").is_empty(),
        "refused work was admitted",
    )?;
    Ok(None)
}

fn visual_request(engine: &Engine, id: &str, input: Value) -> Value {
    let mut req = request(id, engine.kind.as_str());
    req["model"] = json!(engine.model);
    req["input"] = input;
    req
}

async fn accept<S: MediaSubject>(
    s: &S,
    engine: &Engine,
    id: &str,
    input: Value,
) -> Result<(), String> {
    let format = engine
        .formats
        .first()
        .ok_or("declared engine has no formats")?;
    let mut output = media(b"scripted visual output", format);
    output["width"] = json!(16);
    output["height"] = json!(9);
    let output = if engine.kind == Kind::Image {
        json!({"images":[output]})
    } else {
        output["duration_ms"] = json!(1_000);
        json!({"video":output})
    };
    script(s, &engine.model, vec![ScriptStep::Output(output)]).await?;
    let job = submit(s, visual_request(engine, id, input)).await?;
    expect_status(s, &job, "done").await?;
    Ok(())
}
