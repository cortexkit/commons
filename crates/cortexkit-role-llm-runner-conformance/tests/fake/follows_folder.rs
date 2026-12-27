//! A scope owner with a test filesystem and an independent run-start observation.

use super::*;
use cortexkit_role_llm_runner::{errors::WorkdirMissingDetail, send::REASON_START_REFUSED};
use cortexkit_role_llm_runner_conformance::FollowsFolderScenario as Scenario;

pub(super) struct Fixture {
    root: tempfile::TempDir,
    original: PathBuf,
    live: PathBuf,
    seen: Option<PathBuf>,
    owner_silent: bool,
    queued_epoch: Option<PathBuf>,
    runs: BTreeMap<String, PathBuf>,
}

fn io_error(error: std::io::Error) -> HarnessError {
    HarnessError::new(format!("workdir fixture: {error}"))
}

pub(super) fn arrange(
    subject: &FakeSubject,
    session: &str,
    scenario: Scenario,
) -> Result<Option<String>, HarnessError> {
    if !subject.defects.follows_folder_fixture
        || !subject.capabilities.contains(&Capability::FollowsFolder)
    {
        return Ok(None);
    }
    let world = subject.world();
    let mut fixtures = world.folders.lock().unwrap();
    if scenario == Scenario::Initial {
        let modules = subject.modules.lock().unwrap();
        let module = modules.last().expect("the suite spawned its runner");
        let root = tempfile::tempdir_in(module.log.parent().unwrap()).map_err(io_error)?;
        let original = root.path().join("orchard");
        std::fs::create_dir(&original).map_err(io_error)?;
        let path = original.display().to_string();
        fixtures.insert(
            session.into(),
            Fixture {
                root,
                live: original.clone(),
                original,
                seen: None,
                owner_silent: false,
                queued_epoch: None,
                runs: BTreeMap::new(),
            },
        );
        return Ok(Some(path));
    }
    let fixture = fixtures
        .get_mut(session)
        .ok_or_else(|| HarnessError::new("no initial workdir fixture"))?;
    let path = match scenario {
        Scenario::Moved => {
            let path = fixture.root.path().join("orchard-renamed");
            std::fs::create_dir(&path).map_err(io_error)?;
            fixture.live = path.clone();
            path
        }
        Scenario::Missing => {
            fixture.live = fixture.root.path().join("absent");
            fixture.live.clone()
        }
        Scenario::File => {
            let path = fixture.root.path().join("not-a-directory");
            std::fs::write(&path, b"a regular file").map_err(io_error)?;
            fixture.live = path.clone();
            path
        }
        Scenario::MissingBeforeQueuedStart => {
            let path = fixture.root.path().join("absent-at-queued-start");
            fixture.queued_epoch = Some(path.clone());
            path
        }
        Scenario::OwnerSilent => {
            fixture.owner_silent = true;
            fixture.live.clone()
        }
        _ => return Ok(None),
    };
    Ok(Some(path.display().to_string()))
}

fn fault(world: &World) -> Option<&'static str> {
    let (case, fault) = world.defects.follows_folder?;
    (*world.current_case.lock().unwrap() == Some(case)).then_some(fault)
}

pub(super) fn choose(
    world: &World,
    session: &str,
    queued: bool,
) -> Result<Option<PathBuf>, String> {
    let mut fixtures = world.folders.lock().unwrap();
    let Some(fixture) = fixtures.get_mut(session) else {
        return Ok(None);
    };
    let fault = fault(world);
    if queued {
        if let Some(path) = fixture.queued_epoch.take() {
            fixture.live = path;
        }
    }
    if !fixture.owner_silent {
        fixture.seen = Some(fixture.live.clone());
    }
    let workdir = if fault == Some("uses_original")
        || (fixture.owner_silent && fault == Some("forgets_latest_epoch"))
        || (queued && fault == Some("skips_queued_check"))
    {
        &fixture.original
    } else {
        fixture
            .seen
            .as_ref()
            .expect("the fake sees a live epoch before the owner can go silent")
    };
    let usable = if fault == Some("accepts_file") {
        workdir.exists()
    } else {
        std::fs::read_dir(workdir).is_ok()
    };
    if usable {
        Ok(Some(workdir.clone()))
    } else {
        Err(workdir.display().to_string())
    }
}

pub(super) fn detail(world: &World, path: &str) -> Value {
    let mut detail = json!(WorkdirMissingDetail::new(path));
    if fault(world) == Some("drops_path") {
        detail.as_object_mut().unwrap().remove("path");
    }
    detail
}

pub(super) fn record_run(world: &World, session: &str, run: &str, path: Option<PathBuf>) {
    if let Some(path) = path {
        world
            .folders
            .lock()
            .unwrap()
            .get_mut(session)
            .unwrap()
            .runs
            .insert(run.into(), path);
    }
}

pub(super) fn observed(world: &World, session: &str, run: &str) -> Result<String, HarnessError> {
    world
        .folders
        .lock()
        .unwrap()
        .get(session)
        .and_then(|fixture| fixture.runs.get(run))
        .map(|path| path.display().to_string())
        .ok_or_else(|| HarnessError::new("no workdir observed at run start"))
}

pub(super) fn refuse_queued(
    module: &Module,
    session: &str,
    id: &str,
    queued: &Queued,
    run: &str,
    path: &str,
) -> Result<(), Killed> {
    module.commit(
        session,
        json!({"kind":"order_end", "id":id, "state":"not_delivered",
        "run_id":run, "reason":REASON_START_REFUSED}),
    )?;
    module.commit(
        session,
        json!({"kind":"send", "send_id":format!("order:{id}"),
        "prompt":queued.text, "delivery":groups::QUEUE, "run_id":run,
        "cause":queued.send_id, "sender":queued.sender, "hold_before_chat":true}),
    )?;
    module.commit(
        session,
        json!({"kind":"terminal", "run_id":run, "state":"error",
        "reason":"provider_error", "error":{"class":"permanent", "message":"Workdir is unavailable",
        "provider_code":errors::INVALID_PARAMS, "detail":detail(&module.world, path)}}),
    )
}

pub(super) fn queued_answer(world: &World, session: &str, queued: &Queued) -> Option<Reply> {
    if queued.state != send_states::NOT_DELIVERED
        || !world.folders.lock().unwrap().contains_key(session)
    {
        return None;
    }
    let delivery = queued.delivery.as_ref()?;
    let reason = queued.not_delivered_reason.as_deref()?;
    Some(respond(
        SendReply::new(send_states::NOT_DELIVERED)
            .with_run_id(&delivery.run_id)
            .with_reason(reason),
    ))
}
