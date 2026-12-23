//! The provider's own enforcement of the person's media rule
//! (`media.privacy.enforced`).

use super::*;
use cortexkit_role_media::{bias::MediaPrivacy, errors::PRIVACY_LOCAL_ONLY};

pub(super) const JOB: &str = "privacy_remote_job_refused";
pub(super) const ACCEPTED_JOB: &str = "privacy_accepted_job_repeat_and_queue";
pub(super) const STREAM: &str = "privacy_remote_stream_refused";
pub(super) const TOKEN: &str = "privacy_remote_token_refused";

const REALTIME_MODEL: &str = "realtime-a";
const KINDS: [Kind; 6] = [
    Kind::Transcribe,
    Kind::Synthesize,
    Kind::Image,
    Kind::Video,
    Kind::StreamTranscribe,
    Kind::Realtime,
];

/// Realtime fixtures for the token case. The `openai_live` model is added only
/// for adapters that declare one, because only there does the kit see the
/// provider's vendor call.
pub(super) fn realtime_engines(openai_live_model: Option<&str>) -> Vec<Engine> {
    match openai_live_model {
        Some(model) => openai_live::engines(model),
        None => vec![gemini_live::engine(REALTIME_MODEL)],
    }
}

/// Everything a refusal must leave alone.
#[derive(PartialEq)]
struct Seen {
    routing_calls: usize,
    usage: Value,
    live_sessions: Vec<crate::peers::LiveSession>,
}

struct Privacy<'a, S> {
    s: &'a S,
    routing: &'a RecordingRoutingPeer,
    vendor: &'a RecordingVendor,
}

impl<S: MediaSubject> Privacy<'_, S> {
    /// Keep `local` on the person's devices and allow remote engines for every
    /// other kind, so a provider that consults another kind's rule is caught.
    async fn keep_local(&self, local: Option<Kind>) -> Result<(), String> {
        for kind in KINDS {
            let rule = if local.as_ref() == Some(&kind) {
                MediaPrivacy::LocalOnly
            } else {
                MediaPrivacy::RemoteAllowed
            };
            self.s.configure_media_rule(kind, rule).await.map_err(err)?;
        }
        Ok(())
    }

    async fn seen(&self) -> Result<Seen, String> {
        Ok(Seen {
            routing_calls: self.routing.calls().len(),
            usage: feed(self.s).await?,
            live_sessions: self.vendor.live_sessions(),
        })
    }

    async fn untouched(&self, before: &Seen) -> Result<(), String> {
        require(
            self.seen().await? == *before,
            "a request refused for privacy reached routing, wrote usage or called the vendor",
        )
    }

    async fn job(&self, model: &str, local_model: Option<&str>) -> Result<(), String> {
        let submit_op = "media.submit";
        self.keep_local(Some(Kind::Transcribe)).await?;
        let before = self.seen().await?;
        let mut req = request("kept-local", "transcribe");
        req["model"] = json!(model);

        let mut invalid = req.clone();
        invalid.as_object_mut().unwrap().remove("decision_id");
        refusal(
            self.s,
            "alice",
            submit_op,
            invalid,
            "invalid_params",
            Some("decision_id"),
        )
        .await?;
        let mut unsupported = req.clone();
        unsupported["model"] = json!("absent-privacy-model");
        refusal(
            self.s,
            "alice",
            submit_op,
            unsupported,
            "unsupported",
            Some("model"),
        )
        .await?;

        let body = refusal(
            self.s,
            "alice",
            submit_op,
            req.clone(),
            PRIVACY_LOCAL_ONLY,
            None,
        )
        .await?;
        privacy_refusal(&body)?;
        self.untouched(&before).await?;
        require(
            self.s.engine_inputs(model).await.map_err(err)?.is_empty(),
            "a job refused for privacy reached the engine",
        )?;
        if let Some(local_model) = local_model {
            let mut local = request("runs-local", "transcribe");
            local["model"] = json!(local_model);
            submit(self.s, local).await?;
        }

        // A different request under the refused id proves that nothing was stored.
        self.keep_local(None).await?;
        script(self.s, model, vec![ScriptStep::Output(transcript("sent"))]).await?;
        req["decision_id"] = json!("later-decision");
        let id = submit(self.s, req).await?;
        expect_status(self.s, &id, "done").await.map(|_| ())
    }

    async fn accepted_job(&self, model: &str) -> Result<(), String> {
        self.keep_local(None).await?;
        script(self.s, model, vec![ScriptStep::Output(transcript("sent"))]).await?;
        self.s.hold_engine(model).await.map_err(err)?;
        let mut req = request("already-accepted", "transcribe");
        req["model"] = json!(model);
        let id = submit(self.s, req.clone()).await?;
        expect_status(self.s, &id, "queued").await?;
        self.keep_local(Some(Kind::Transcribe)).await?;
        require(
            submit(self.s, req.clone()).await? == id,
            "a repeat of an accepted job did not return that job",
        )?;
        self.s.release_engine(model).await.map_err(err)?;
        let status = expect_status(self.s, &id, "failed").await?;
        require(
            status["failure"]["code"] == PRIVACY_LOCAL_ONLY
                && status["failure"]["class"] == "permanent",
            &format!("queued job did not fail with permanent {PRIVACY_LOCAL_ONLY}: {status}"),
        )?;
        require(
            self.s.engine_inputs(model).await.map_err(err)?.is_empty()
                && events(self.routing, "admission_started").is_empty()
                && records(self.s).await?.is_empty(),
            "a queued job stopped for privacy ran or wrote usage",
        )?;
        require(
            submit(self.s, req).await? == id,
            "a repeat of an accepted job did not return that job",
        )
    }

    async fn stream(&self, engine: &Engine) -> Result<(), String> {
        let id = "kept-local-stream";
        let open = json!({"stream_id":id,"model":engine.model,"decision_id":"decision",
            "format":engine.formats.iter().find(|f| f.starts_with("audio/L16")).unwrap_or(&engine.formats[0])});
        self.keep_local(Some(Kind::StreamTranscribe)).await?;
        let before = self.seen().await?;
        let body = self
            .s
            .open_stream("alice", open.clone())
            .await
            .err()
            .ok_or("stream was opened with a remote engine")?
            .refusal
            .ok_or("stream open did not give a wire refusal")?;
        privacy_refusal(&body)?;
        self.untouched(&before).await?;
        self.keep_local(None).await?;
        self.s
            .open_stream("alice", open)
            .await
            .map_err(|e| format!("refused stream could not reopen: {e}; {:?}", e.refusal))?;
        self.s.close_stream("alice", id).await.map_err(err)
    }

    async fn token(&self, model: &str, live: bool) -> Result<(), String> {
        let op = "realtime.token";
        self.s
            .configure_voice_front("agent", None)
            .await
            .map_err(err)?;
        for (purpose, kind) in [
            ("dictation", Kind::StreamTranscribe),
            ("voice_front", Kind::Realtime),
        ] {
            // The kit has no `openai_live` dictation request.
            if live && purpose == "dictation" {
                continue;
            }
            let mut req = json!({"call_id":format!("kept-local-{purpose}-{live}"),"agent_id":"agent",
                "purpose":purpose,"model":model,"decision_id":"decision"});
            if live {
                req["protocols"] = json!(["openai_live"]);
                req["offer_sdp"] = json!(openai_live::offer("1"));
            }
            self.keep_local(Some(kind.clone())).await?;
            let before = self.seen().await?;
            let mut unknown = req.clone();
            unknown["agent_id"] = json!("unknown-agent");
            refusal(self.s, "alice", op, unknown, "unknown_agent", None).await?;
            let body = refusal(self.s, "alice", op, req.clone(), PRIVACY_LOCAL_ONLY, None).await?;
            privacy_refusal(&body)?;
            self.untouched(&before).await?;

            // The refusal did not consume the call_id, and a repeat under a rule
            // that changed since is refused without ending what already runs.
            self.keep_local(None).await?;
            call(self.s, "alice", op, req.clone()).await?;
            self.keep_local(Some(kind)).await?;
            let before = self.seen().await?;
            let body = refusal(self.s, "alice", op, req, PRIVACY_LOCAL_ONLY, None).await?;
            privacy_refusal(&body)?;
            self.untouched(&before).await?;
            require(
                self.vendor.live_sessions().iter().all(|v| !v.closed),
                "the changed rule ended a running call",
            )?;
        }
        Ok(())
    }
}

/// The refusal is permanent and has no members, so it can't tell a caller more
/// than that the person keeps this kind local.
fn privacy_refusal(body: &Value) -> Result<(), String> {
    require(
        body["code"] == PRIVACY_LOCAL_ONLY && body["detail"] == json!({"class":"permanent"}),
        &format!("expected a permanent {PRIVACY_LOCAL_ONLY} without members, got {body}"),
    )
}

fn engine<'a>(
    declared: &'a Describe,
    kind: &Kind,
    preferred: &str,
    accept: impl Fn(&Engine) -> bool,
) -> Option<&'a Engine> {
    let mut found = declared
        .engines
        .iter()
        .filter(|e| e.kind == *kind && accept(e));
    found
        .clone()
        .find(|e| e.model == preferred)
        .or_else(|| found.next())
}

/// Returns why the case doesn't apply, if it doesn't.
pub(super) async fn run<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    name: &str,
) -> Result<Option<String>, String> {
    // Adapters written before this hook existed can't set the rule. That makes
    // the cases inapplicable, but any other hook error is a failure.
    if let Err(error) = s
        .configure_media_rule(Kind::Transcribe, MediaPrivacy::RemoteAllowed)
        .await
    {
        if error.refusal.is_none()
            && error.message == SubjectError::unsupported("configure_media_rule").message
        {
            return Ok(Some(format!(
                "the person's media rule can't be set: {error}"
            )));
        }
        return Err(err(error));
    }
    let declared = describe(s).await?;
    let checks = Privacy { s, routing, vendor };
    let kind = match name {
        JOB | ACCEPTED_JOB => Kind::Transcribe,
        STREAM => Kind::StreamTranscribe,
        _ => Kind::Realtime,
    };
    let none = || {
        Ok(Some(format!(
            "describe declares no remote {} engine",
            kind.as_str()
        )))
    };
    match name {
        JOB | ACCEPTED_JOB => {
            let Some(remote) = engine(&declared, &kind, "transcribe", |e| !e.local) else {
                return none();
            };
            if name == ACCEPTED_JOB {
                checks.accepted_job(&remote.model).await?;
            } else {
                let local = engine(&declared, &kind, "local", |e| e.local);
                checks
                    .job(&remote.model, local.map(|e| e.model.as_str()))
                    .await?;
            }
        }
        STREAM => {
            let Some(remote) = engine(&declared, &kind, "stream", |e| !e.local) else {
                return none();
            };
            checks.stream(remote).await?;
        }
        TOKEN => {
            let capabilities = s.capabilities();
            let gemini = capabilities.gemini_live_model;
            let live = capabilities.openai_live_model;
            let plain = engine(&declared, &kind, REALTIME_MODEL, |e| {
                Some(&e.model) != gemini.as_ref() && Some(&e.model) != live.as_ref()
            });
            if plain.is_none() && live.is_none() {
                return none();
            }
            if let Some(plain) = plain {
                checks.token(&plain.model, false).await?;
            }
            if let Some(live) = &live {
                checks.token(live, true).await?;
            }
        }
        _ => return Err("unrecognized privacy case".into()),
    }
    Ok(None)
}
