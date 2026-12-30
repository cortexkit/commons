//! A scope owner with a test filesystem and an independent run-start observation.

use super::*;
use cortexkit_role_harness::ScopeStamp;
use cortexkit_role_llm_runner::{errors::WorkdirMissingDetail, send::REASON_START_REFUSED};
use cortexkit_role_llm_runner_conformance::{
    FollowsFolderEmptyScope as EmptyScope, FollowsFolderScenario as Scenario,
};

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct Epoch {
    number: u64,
    workdir: Option<PathBuf>,
}

enum Hold {
    Armed(bool),
    Checked(bool, Option<PathBuf>),
    Released(bool, Option<PathBuf>),
}

pub(super) struct Fixture {
    root: tempfile::TempDir,
    original: PathBuf,
    live: Epoch,
    seen: Option<Epoch>,
    foreign: bool,
    empty_scope: Option<EmptyScope>,
    hold: Option<Hold>,
    owner_silent: bool,
    queued_epoch: Option<PathBuf>,
    runs: BTreeMap<String, Option<PathBuf>>,
}

fn io_error(error: std::io::Error) -> HarnessError {
    HarnessError::new(format!("workdir fixture: {error}"))
}

impl Fixture {
    fn new(root: tempfile::TempDir) -> Result<Self, HarnessError> {
        let original = root.path().join("orchard");
        std::fs::create_dir(&original).map_err(io_error)?;
        Ok(Self {
            root,
            live: Epoch {
                number: 1,
                workdir: Some(original.clone()),
            },
            original,
            seen: None,
            foreign: false,
            empty_scope: None,
            hold: None,
            owner_silent: false,
            queued_epoch: None,
            runs: BTreeMap::new(),
        })
    }

    fn stamp(&self, session: &str) -> RouteStamp {
        RouteStamp {
            principal: "reserved:owner".into(),
            scope: Some(ScopeStamp {
                owner: "reserved:owner".into(),
                scope_ref: session.into(),
                scope_epoch: self.live.number,
            }),
        }
    }

    fn publish(&mut self, workdir: Option<PathBuf>) {
        self.live = Epoch {
            number: self.live.number + 1,
            workdir,
        };
    }
}

fn enabled(subject: &FakeSubject) -> bool {
    subject.defects.follows_folder_fixture
        && subject.capabilities.contains(&Capability::FollowsFolder)
}

fn module(subject: &FakeSubject) -> Arc<Module> {
    subject
        .modules
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|module| module.alive.load(Ordering::SeqCst))
        .expect("the suite spawned its runner")
        .clone()
}

fn new_fixture(module: &Module) -> Result<Fixture, HarnessError> {
    Fixture::new(tempfile::tempdir_in(module.log.parent().unwrap()).map_err(io_error)?)
}

pub(super) fn arrange(
    subject: &FakeSubject,
    session: &str,
    scenario: Scenario,
) -> Result<Option<String>, HarnessError> {
    if !enabled(subject) {
        return Ok(None);
    }
    let world = subject.world();
    let mut fixtures = world.folders.lock().unwrap();
    if scenario == Scenario::Initial {
        let fixture = new_fixture(&module(subject))?;
        let path = fixture.original.display().to_string();
        fixtures.insert(session.into(), fixture);
        return Ok(Some(path));
    }
    let fixture = fixtures
        .get_mut(session)
        .ok_or_else(|| HarnessError::new("no initial workdir fixture"))?;
    let path = match scenario {
        Scenario::Moved => {
            let path = fixture.root.path().join("orchard-renamed");
            std::fs::create_dir(&path).map_err(io_error)?;
            fixture.publish(Some(path.clone()));
            path
        }
        Scenario::Missing => {
            let path = fixture.root.path().join("absent");
            fixture.publish(Some(path.clone()));
            path
        }
        Scenario::File => {
            let path = fixture.root.path().join("not-a-directory");
            std::fs::write(&path, b"a regular file").map_err(io_error)?;
            fixture.publish(Some(path.clone()));
            path
        }
        Scenario::MissingBeforeQueuedStart => {
            let path = fixture.root.path().join("absent-at-queued-start");
            fixture.queued_epoch = Some(path.clone());
            path
        }
        Scenario::OwnerSilent => {
            fixture.owner_silent = true;
            fixture
                .live
                .workdir
                .clone()
                .expect("owner goes silent after naming a folder")
        }
        _ => return Ok(None),
    };
    Ok(Some(path.display().to_string()))
}

pub(super) fn prepare_epoch(
    subject: &FakeSubject,
    session: &str,
    previous: Option<&RouteStamp>,
    describe_available: bool,
) -> Result<Option<(RouteStamp, String)>, HarnessError> {
    if !enabled(subject) {
        return Ok(None);
    }
    let module = module(subject);
    let mut fixtures = module.world.folders.lock().unwrap();
    if previous.is_none() {
        fixtures.insert(session.into(), new_fixture(&module)?);
    }
    let fixture = fixtures.get_mut(session).unwrap();
    if let Some(previous) = previous {
        assert_eq!(&fixture.stamp(session), previous);
        let path = fixture
            .root
            .path()
            .join(format!("orchard-{}", fixture.live.number + 1));
        std::fs::create_dir(&path).map_err(io_error)?;
        fixture.publish(Some(path));
    }
    fixture.owner_silent = !describe_available;
    Ok(Some((
        fixture.stamp(session),
        fixture.live.workdir.as_ref().unwrap().display().to_string(),
    )))
}

pub(super) fn prepare_empty(
    subject: &FakeSubject,
    session: &str,
    state: EmptyScope,
) -> Result<Option<RouteStamp>, HarnessError> {
    if !enabled(subject) {
        return Ok(None);
    }
    let module = module(subject);
    let mut fixtures = module.world.folders.lock().unwrap();
    if state != EmptyScope::PreviouslyLocal {
        let mut fixture = new_fixture(&module)?;
        fixture.live.workdir = None;
        fixtures.insert(session.into(), fixture);
    } else {
        fixtures.get_mut(session).unwrap().publish(None);
    }
    let fixture = fixtures.get_mut(session).unwrap();
    fixture.empty_scope = Some(state);
    let stamp = fixture.stamp(session);
    drop(fixtures);
    if matches!(state, EmptyScope::Head | EmptyScope::Unknown) {
        let kind = if state == EmptyScope::Head {
            "start"
        } else {
            "import"
        };
        module
            .commit(
                session,
                json!({"kind":kind,"owner":stamp.principal,"lineage":session,"messages":[]}),
            )
            .map_err(|Killed| {
                HarnessError::new("runner was killed while seeding an idle session")
            })?;
    }
    Ok(Some(stamp))
}

pub(super) fn prepare_foreign(
    subject: &FakeSubject,
    session: &str,
) -> Result<Option<RouteStamp>, HarnessError> {
    if !enabled(subject) {
        return Ok(None);
    }
    let module = module(subject);
    let mut fixture = new_fixture(&module)?;
    fixture.foreign = true;
    fixture.owner_silent = true;
    fixture.seen = Some(fixture.live.clone());
    // The local route has no directory to contribute. Only the import has one.
    fixture.live.workdir = None;
    let stamp = fixture.stamp(session);
    module
        .commit(
            session,
            json!({"kind":"import","owner":stamp.principal,"lineage":session,"messages":[]}),
        )
        .map_err(|Killed| HarnessError::new("runner was killed during import"))?;
    module
        .world
        .folders
        .lock()
        .unwrap()
        .insert(session.into(), fixture);
    Ok(Some(stamp))
}

fn fault(world: &World) -> Option<&'static str> {
    let (case, fault) = world.defects.follows_folder?;
    (*world.current_case.lock().unwrap() == Some(case)).then_some(fault)
}

pub(super) enum Start {
    Ready(Option<PathBuf>),
    Missing(String),
    Waiting,
    Held,
}

pub(super) fn choose(
    module: &Module,
    session: &str,
    queued: bool,
    stamp: Option<&RouteStamp>,
) -> Start {
    let world = &module.world;
    let mut fixtures = world.folders.lock().unwrap();
    let Some(fixture) = fixtures.get_mut(session) else {
        return Start::Ready(None);
    };
    if matches!(&fixture.hold, Some(Hold::Checked(kind, _)) if *kind == queued) {
        return Start::Held;
    }
    if matches!(&fixture.hold, Some(Hold::Released(kind, _)) if *kind == queued) {
        let Some(Hold::Released(_, workdir)) = fixture.hold.take() else {
            unreachable!()
        };
        return Start::Ready(workdir);
    }
    let fault = fault(world);
    let defect = world.defects.follows_folder_rule;
    if queued
        && fixture.empty_scope.is_some()
        && fixture.live.workdir.is_some()
        && defect == Some("never_retries_waiting_send")
    {
        return Start::Waiting;
    }
    if queued {
        if let Some(path) = fixture.queued_epoch.take() {
            fixture.publish(Some(path));
        }
    }
    if !fixture.owner_silent {
        fixture.seen = Some(fixture.live.clone());
    }
    let acknowledged = module.folder_epochs.lock().unwrap().get(session).cloned();
    let use_old_stamp = defect == Some("old_stamp_wins")
        && stamp
            .and_then(|stamp| stamp.scope.as_ref())
            .zip(acknowledged.as_ref())
            .is_some_and(|(stamp, acknowledged)| stamp.scope_epoch < acknowledged.number);
    let heard = fixture
        .seen
        .as_ref()
        .filter(|_| !fixture.foreign || defect == Some("uses_foreign"));
    let newest = heard
        .into_iter()
        .chain(acknowledged.as_ref())
        .max_by_key(|epoch| epoch.number);
    let workdir = if use_old_stamp
        || fault == Some("uses_original")
        || (fixture.owner_silent && fault == Some("forgets_latest_epoch"))
        || (queued && fault == Some("skips_queued_check"))
    {
        Some(&fixture.original)
    } else {
        newest.and_then(|epoch| epoch.workdir.as_ref())
    };
    let path = match workdir {
        Some(path) => {
            let usable = if fault == Some("accepts_file") {
                path.exists()
            } else {
                std::fs::read_dir(path).is_ok()
            };
            if !usable {
                return Start::Missing(path.display().to_string());
            }
            Some(path.clone())
        }
        None => match (fixture.empty_scope, defect) {
            (Some(EmptyScope::KnownFolderless), Some("blocks_known_folderless"))
                if !fixture.runs.is_empty() =>
            {
                return Start::Waiting
            }
            (Some(EmptyScope::KnownFolderless), _)
            | (Some(EmptyScope::Head), Some("ignores_head_kind"))
            | (Some(EmptyScope::Unknown), Some("guesses_unknown_folderless")) => None,
            (Some(EmptyScope::PreviouslyLocal), Some("uses_previous_when_empty")) => {
                Some(fixture.original.clone())
            }
            _ => return Start::Waiting,
        },
    };
    if matches!(&fixture.hold, Some(Hold::Armed(kind)) if *kind == queued) {
        fixture.hold = Some(Hold::Checked(queued, path));
        return Start::Held;
    }
    Start::Ready(path)
}

pub(super) fn head_held(route: &FakeRoute) -> bool {
    route.module.world.defects.follows_folder_rule != Some("head_hides_checked_start")
        && route
            .module
            .world
            .folders
            .lock()
            .unwrap()
            .get(&route.session)
            .is_some_and(|fixture| matches!(fixture.hold, Some(Hold::Checked(..))))
}

pub(super) fn acknowledge(route: &FakeRoute) -> Result<(), Killed> {
    let module = &route.module;
    let session = &route.session;
    let Some(stamp) = &route.stamp.scope else {
        return Ok(());
    };
    let epoch = module
        .world
        .folders
        .lock()
        .unwrap()
        .get(session)
        .filter(|fixture| {
            stamp.scope_ref == *session
                && stamp.scope_epoch == fixture.live.number
                && !fixture.foreign
        })
        .map(|fixture| fixture.live.clone());
    if let Some(epoch) =
        epoch.filter(|_| module.world.defects.follows_folder_rule != Some("drops_head_epoch"))
    {
        module.commit(session, json!({"kind":"folder_epoch","epoch":epoch}))?;
    }
    Ok(())
}

pub(super) fn arm(subject: &FakeSubject, session: &str, queued: bool) -> bool {
    if !enabled(subject) {
        return false;
    }
    subject
        .world()
        .folders
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .hold = Some(Hold::Armed(queued));
    true
}

pub(super) fn checked(world: &World, session: &str, queued: Option<bool>) -> bool {
    world.folders.lock().unwrap().get(session).is_some_and(|fixture| {
        matches!(&fixture.hold, Some(Hold::Checked(kind, _)) if queued.is_none_or(|queued| queued == *kind))
    })
}

pub(super) fn release(subject: &FakeSubject, session: &str) -> Result<bool, HarnessError> {
    if !enabled(subject) {
        return Ok(false);
    }
    let module = module(subject);
    let queued = {
        let mut fixtures = module.world.folders.lock().unwrap();
        let fixture = fixtures.get_mut(session).unwrap();
        if let Some(Hold::Checked(queued, path)) = fixture.hold.take() {
            fixture.hold = Some(Hold::Released(queued, path));
            queued
        } else {
            false
        }
    };
    if queued {
        module
            .deliver_idle(session)
            .map_err(|Killed| HarnessError::new("runner was killed releasing queued start"))?;
    }
    Ok(true)
}

pub(super) fn retry_pending(module: &Module) {
    let sessions: Vec<_> = module
        .world
        .folders
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, fixture)| fixture.empty_scope.is_some() && fixture.live.workdir.is_some())
        .map(|(session, _)| session.clone())
        .collect();
    for session in sessions {
        let _ = module.deliver_idle(&session);
    }
}

pub(super) fn detail(world: &World, path: &str) -> Value {
    let mut detail = json!(WorkdirMissingDetail::new(path));
    if fault(world) == Some("drops_path") {
        detail.as_object_mut().unwrap().remove("path");
    }
    let folder = match fault(world) {
        Some("names_it_in_causes") => path,
        Some("another_folder_in_causes") => "/another/folder",
        _ => return detail,
    };
    detail["causes"] = json!([
        {"module": "fake-runner", "code": "folder_missing", "group": "not_found",
         "values": {"folder": folder}}
    ]);
    detail
}

pub(super) fn record_run(world: &World, session: &str, run: &str, path: Option<PathBuf>) {
    if let Some(fixture) = world.folders.lock().unwrap().get_mut(session) {
        fixture.runs.insert(run.into(), path);
    }
}

pub(super) fn observed(world: &World, session: &str, run: &str) -> Result<String, HarnessError> {
    world
        .folders
        .lock()
        .unwrap()
        .get(session)
        .and_then(|fixture| fixture.runs.get(run))
        .and_then(Option::as_ref)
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
