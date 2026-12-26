use super::{
    calls, err, events, media, records, request, require, script, status, submit, transcript,
    Instant, Kind, MediaSubject, RecordingRoutingPeer, RecordingVendor, ScriptStep, POLL_INTERVAL,
    STATUS_POLL_TIMEOUT,
};
use serde_json::{json, Value};

pub(super) const RESTART: &str = "restart_with_vendor_job_ends_once";

/// The provider restarts while the vendor works on a job that it has accepted, and then
/// the vendor finishes. The provider may give the attempt up as `module_restarted`, or go
/// on with it; either way the person pays for no more work than was admitted, and the
/// attempt ends once.
///
/// What an adapter has to offer: `Capabilities::vendor_job_kind`, and a vendor that plays
/// `ScriptStep::VendorJob` through the `RecordingVendor`. `start_job` stands for the request
/// that starts work and `job_output` for a question about work that already runs, so the
/// kit can tell the two apart. The vendor keeps its jobs over the provider's `restart`.
/// The provider may ask on its own clock or in real time: the case moves both on.
pub(super) async fn run<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    kind: &Kind,
) -> Result<(), String> {
    let kind = kind.as_str();
    let output = match kind {
        "transcribe" => transcript("finished at the vendor"),
        "synthesize" => json!({"audio": media(b"audio", "audio/wav")}),
        "image" => {
            let mut image = media(b"image", "image/png");
            image["width"] = json!(1);
            image["height"] = json!(1);
            json!({ "images": [image] })
        }
        "video" => {
            let mut video = media(b"video", "video/mp4");
            video["width"] = json!(1);
            video["height"] = json!(1);
            video["duration_ms"] = json!(1_000);
            json!({ "video": video })
        }
        other => return Err(format!("vendor_job_kind {other} is not a job kind")),
    };
    script(s, kind, vec![ScriptStep::VendorJob]).await?;
    let id = submit(s, request("vendor-job", kind)).await?;
    let started = Instant::now();
    while vendor.jobs().is_empty() {
        require(
            started.elapsed() < STATUS_POLL_TIMEOUT,
            "the provider never started the vendor's job",
        )?;
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    s.restart().await.map_err(err)?;
    let started = Instant::now();
    let ended = loop {
        vendor.finish_jobs(&output);
        let now = status(s, &id).await?;
        if !matches!(now["status"].as_str(), Some("queued" | "running")) {
            break now;
        }
        require(
            started.elapsed() < STATUS_POLL_TIMEOUT,
            "the job never ended although the vendor had finished",
        )?;
        s.advance_clock(100).await.map_err(err)?;
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    // A second end or a late start would come from a timer that is still running.
    s.advance_clock(2_000).await.map_err(err)?;

    let records: Vec<Value> = records(s)
        .await?
        .into_iter()
        .filter(|record| record["job_id"] == id)
        .collect();
    let first = records.first().ok_or("the attempt wrote no usage record")?;
    let given_up = first["failure"]["code"] == "module_restarted";
    let attempts = calls(routing, "route.account_for")
        .iter()
        .filter(|call| call["mode"] != "renew")
        .count();
    if given_up {
        // With `jobs_survive_restart` a newly admitted next attempt may follow.
        require(
            attempts == 1 || s.capabilities().jobs_survive_restart,
            "a new attempt followed without jobs_survive_restart",
        )?;
        require(
            attempts > 1
                || ended["status"] == "failed" && ended["failure"]["code"] == "module_restarted",
            "the job's status differs from its given-up attempt",
        )?;
    } else {
        require(
            attempts == 1,
            "an attempt that goes on asked routing for another admission",
        )?;
        require(
            ended["status"] == "done" && first["status"] == "done",
            &format!("the vendor finished, but the job ended {ended}"),
        )?;
        require(
            first["decision_id"] == "decision",
            "the attempt that goes on is no longer the first",
        )?;
    }
    require(
        vendor.jobs().len() == attempts,
        &format!(
            "{} starts at the vendor for {attempts} admitted attempts",
            vendor.jobs().len()
        ),
    )?;
    require(
        records.len() == attempts,
        &format!(
            "{} usage records for {attempts} admitted attempts",
            records.len()
        ),
    )?;
    for event in ["admission_started", "run_finished"] {
        let named: Vec<_> = events(routing, event)
            .iter()
            .map(|call| call["admission_id"].clone())
            .collect();
        let expected: Vec<_> = (1..=attempts).map(|n| json!(format!("{id}/{n}"))).collect();
        require(
            named == expected,
            &format!("{event} was sent for {named:?}, expected {expected:?}"),
        )?;
    }
    Ok(())
}
