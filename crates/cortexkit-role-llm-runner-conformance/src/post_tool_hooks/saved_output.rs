//! The file with the whole text of a cut result (llm-runner §11.3.1, "The
//! saved output").
//!
//! The kit reads the runner's folder itself. It takes the folder's name and the
//! note from the role crate, whose samples pin them, and none of the crate's
//! file code.

use super::*;
use cortexkit_role_llm_runner::saved_output::{self, Opens, SavedOutput};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, ErrorKind},
    path::PathBuf,
    time::SystemTime,
};

pub(crate) const PREFIX: &str = "saved_output_";

/// Where the runner under test saves the outputs of one session, as the
/// adapter reports it ([`LlmRunnerSubject::saved_output_place`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedOutputPlace {
    /// The CortexKit data folder this runner uses, absolute.
    pub data_folder: PathBuf,
    /// The runner's own module id.
    pub runner_module: String,
    /// The harness of the session's routes.
    pub harness: String,
    /// The session of the session's routes, which may differ from the name the
    /// kit gave it.
    pub session: String,
}

impl SavedOutputPlace {
    pub fn new(
        data_folder: impl Into<PathBuf>,
        runner_module: impl Into<String>,
        harness: impl Into<String>,
        session: impl Into<String>,
    ) -> Self {
        Self {
            data_folder: data_folder.into(),
            runner_module: runner_module.into(),
            harness: harness.into(),
            session: session.into(),
        }
    }

    fn root(&self) -> PathBuf {
        self.data_folder.join(saved_output::FOLDER)
    }

    fn folder(&self) -> Check<PathBuf> {
        saved_output::folder(
            &self.data_folder,
            &self.runner_module,
            &self.harness,
            &self.session,
        )
        .ok_or_else(|| {
            format!(
                "the runner's module id {:?} can't be a folder name",
                self.runner_module
            )
        })
    }
}

/// Everything below `folder` that isn't a folder, links included.
fn files_below(folder: &Path, files: &mut BTreeSet<PathBuf>) -> io::Result<()> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files_below(&entry.path(), files)?;
        } else {
            files.insert(entry.path());
        }
    }
    Ok(())
}

fn list(place: &SavedOutputPlace) -> Check<BTreeSet<PathBuf>> {
    let mut files = BTreeSet::new();
    files_below(&place.root(), &mut files)
        .map_err(|e| format!("reading {}: {e}", place.root().display()))?;
    Ok(files)
}

/// One call whose result the runner may save.
struct Setup {
    reply: ToolReply,
    hooks: Vec<ScriptedPostToolHook>,
    /// The plan offers a tool that can open the file.
    reader: bool,
    policy: Option<Value>,
    /// Put a file where this call's file belongs while its hook is asked, as
    /// an earlier attempt of the same call would have left it.
    earlier_file: bool,
}

impl Setup {
    fn new(reply: ToolReply) -> Self {
        Self {
            reply,
            hooks: Vec::new(),
            reader: true,
            policy: None,
            earlier_file: false,
        }
    }

    fn with_hooks(mut self, hooks: Vec<ScriptedPostToolHook>) -> Self {
        self.hooks = hooks;
        self
    }
}

struct Ran {
    session: String,
    id: String,
    place: SavedOutputPlace,
    /// The files that weren't there before the call.
    files: Vec<PathBuf>,
    /// `None` only when the runner no longer has the session.
    stored: Option<StoredToolResult>,
    /// The clock before the send and after the run's end.
    clock: [SystemTime; 2],
}

const EARLIER: &str = "what an earlier attempt of this call left";

/// Put [`EARLIER`] into the file of the call that `hook` was asked about.
/// `None` when the request doesn't name the call's key.
fn leave_earlier_file(
    place: &SavedOutputPlace,
    hook: &ScriptedPostToolHook,
) -> Check<Option<PathBuf>> {
    let requests = hook.requests();
    let call: HookCall =
        serde_json::from_value(requests[0].clone()).map_err(|e| format!("a hook request: {e}"))?;
    let Subject::PostTool {
        call_key: Some(key),
        ..
    } = call.subject
    else {
        return Ok(None);
    };
    let folder = place.folder()?;
    let path = folder.join(saved_output::file_name(&key));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&folder)
        .and_then(|()| fs::write(&path, EARLIER))
        .and_then(|()| close_to_others(&path))
        .map_err(|e| format!("putting a file at {}: {e}", path.display()))?;
    Ok(Some(path))
}

async fn run_call<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    setup: &Setup,
) -> Check<Result<Ran, Ending>> {
    let tool = scripted_call(case, &setup.reply);
    let mut session = case.open(label, script(case, &tool)).await?;
    if setup.reader
        && !case
            .subject
            .offer_output_read(&session.name)
            .await
            .map_err(|e| format!("offer_output_read: {e}"))?
    {
        return Err(
            "the subject declares saved_output, but offer_output_read puts no tool with \
             output.read/v1 into the session's plan"
                .into(),
        );
    }
    if let Some(ending) = install(case, &session.name, &setup.hooks).await? {
        return Ok(Err(ending));
    }
    let place = case
        .subject
        .saved_output_place(case.handle.inner(), &session.name)
        .await
        .map_err(|e| format!("saved_output_place: {e}"))?
        .ok_or(
            "the subject declares saved_output, but saved_output_place doesn't say where the \
             runner saves",
        )?;
    let before = list(&place)?;
    let started = SystemTime::now();
    if setup.earlier_file {
        setup.hooks[0].hold();
    }
    let mut extra = Map::new();
    if let Some(policy) = &setup.policy {
        extra.insert("retention_policy".into(), policy.clone());
    }
    let prompt = case.mint.next("prompt");
    let sent = send_helpers::send(case, &mut session, None, &prompt, &extra).await?;
    let mut earlier = None;
    if setup.earlier_file {
        let left = async {
            wait_for_request(case, &setup.hooks[0]).await?;
            leave_earlier_file(&place, &setup.hooks[0])
        }
        .await;
        setup.hooks[0].release();
        earlier = left?;
    }
    if setup.policy.is_some() {
        // Such a session may be gone as soon as its run ends.
        crate::session_retention::wait_end_or_gone(case.subject, &session.route).await?;
    } else {
        wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    }
    if setup.earlier_file && earlier.is_none() {
        return Ok(Err(Ending::Inapplicable(
            "the runner's hook requests don't name the call_key, so the kit can't tell which \
             file belongs to the call"
                .into(),
        )));
    }
    let stored = match stored(case, case.handle.inner(), &session.name, &tool.tool_call_id).await? {
        None if setup.policy.is_none() => {
            return Err(
                "the adapter found no stored result for the call (stored_tool_result)".into(),
            )
        }
        stored => stored,
    };
    let files: Vec<PathBuf> = list(&place)?.difference(&before).cloned().collect();
    if let Some(earlier) = &earlier {
        if files != [earlier.clone()] {
            return Err(format!(
                "the same call again replaces its own file {}; found {files:?}",
                earlier.display()
            ));
        }
    }
    Ok(Ok(Ran {
        session: session.name,
        id: tool.tool_call_id,
        place,
        files,
        stored,
        clock: [started, SystemTime::now()],
    }))
}

/// The one file of a cut result: where it belongs, closed to others, and named
/// in the stored note. Returns its text.
async fn check_saved<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    setup: &Setup,
    ran: &Ran,
) -> Check<String> {
    let [path] = ran.files.as_slice() else {
        return Err(format!(
            "a cut result has one file with its whole text; the call left {:?}",
            ran.files
        ));
    };
    let folder = ran.place.folder()?;
    let place = &ran.place;
    if path.parent() != Some(&*folder)
        || saved_output::opens(&place.data_folder, &place.harness, &place.session, path)
            != Opens::Yes
    {
        return Err(format!(
            "{} isn't a file in the session's folder {}",
            path.display(),
            folder.display()
        ));
    }
    check_rights(path)?;
    let text = fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;

    let stored = ran.stored.as_ref().ok_or("no result is stored")?;
    let mut mismatch = String::new();
    // The date in the note comes from the runner's clock during the call.
    for saved_at in ran.clock {
        let (_, hooked) = after_hooks(&setup.reply, &setup.hooks)?;
        let mut whole = String::new();
        let finished = hooked.finish_for_host_saving(
            failed_limit(case).as_ref(),
            case.subject.host_success_limit().as_ref(),
            |text| {
                whole = text.to_owned();
                SavedOutput::new(path.clone(), saved_at)
            },
        );
        if finished.saved.is_none() {
            return Err(
                "the note that names the file doesn't fit the host's limit, so there is \
                 no file"
                    .into(),
            );
        }
        if text != whole {
            return Err(format!(
                "the file holds {} bytes, expected the {} bytes of the whole text as the last \
                 hook left it",
                text.len(),
                whole.len()
            ));
        }
        match check_stored(stored, &finished.result, finished.cut) {
            Ok(()) => {
                check_model(case, &ran.session, &ran.id, &finished.result).await?;
                return Ok(text);
            }
            Err(error) => mismatch = error,
        }
    }
    Err(format!(
        "{mismatch}; the note names {} and the day seven days after the call",
        path.display()
    ))
}

/// Give the kit's own file the rights a runner's file has.
#[cfg(unix)]
fn close_to_others(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
}

#[cfg(not(unix))]
fn close_to_others(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The file and the three folders above it are closed to other accounts.
#[cfg(unix)]
fn check_rights(file: &Path) -> Check {
    use std::os::unix::fs::PermissionsExt;

    for path in file.ancestors().take(4) {
        let mode = fs::symlink_metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            return Err(format!(
                "{} has mode {mode:o}; a saved output belongs to the person alone",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Access lists need Windows' own calls; the shared writer's tests check them.
#[cfg(not(unix))]
fn check_rights(_: &Path) -> Check {
    Ok(())
}

/// The call left no file, and its result is the one a runner without saved
/// outputs stores.
async fn check_not_saved<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    setup: &Setup,
    ran: &Ran,
) -> Check<Ending> {
    if !ran.files.is_empty() {
        return Err(format!(
            "the call left {:?}, but its output must not be saved",
            ran.files
        ));
    }
    let expected = expected(case, &setup.reply, &setup.hooks)?.finished;
    if let Some(stored) = &ran.stored {
        check_stored(stored, &expected.result, expected.cut)?;
    }
    check_model(case, &ran.session, &ran.id, &expected.result).await?;
    let seen_by_model = case.subject.model_requests(&ran.session).await.is_ok();
    Ok(if ran.stored.is_some() || seen_by_model {
        Ending::Passed
    } else {
        Ending::PassedWithInapplicableRule(
            "the session was gone before the kit could read its result, and the adapter shows no \
             model requests, so only the folder was checked"
                .into(),
        )
    })
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let hook = |script| ScriptedPostToolHook::new(case, script);
    let long = || ToolReply::Text(lines(60_000));
    let mut hidden = None;
    let (setup, saves) = match name.strip_prefix(PREFIX).unwrap_or_default() {
        "whole_text" => (Setup::new(long()), true),
        "text_after_hooks" => {
            let key = key(case);
            let text = ToolReply::Text(text_with_key(case, &key)?);
            let hooks = vec![
                hook(HookScript::Hide { find: key.clone() }),
                hook(HookScript::Append(
                    "[a line that the kit's hook adds]".into(),
                )),
            ];
            hidden = Some(key);
            (Setup::new(text).with_hooks(hooks), true)
        }
        "same_call_replaces" => {
            let mut setup = Setup::new(long()).with_hooks(vec![hook(HookScript::Pass)]);
            setup.earlier_file = true;
            (setup, true)
        }
        "none_when_uncut" => (Setup::new(ToolReply::Text(lines(1_000))), false),
        "none_without_reader" => {
            let mut setup = Setup::new(long());
            setup.reader = false;
            (setup, false)
        }
        "none_for_unkept_session" => {
            let mut setup = Setup::new(long());
            setup.policy = Some(json!({"keep": "none", "archive_after_days": 0,
                "backup": false, "request_dumps": false}));
            (setup, false)
        }
        "none_after_hook_bound" => {
            let reply = ToolReply::Text(lines(1_500_000));
            (
                Setup::new(reply).with_hooks(vec![hook(HookScript::Pass)]),
                false,
            )
        }
        _ => return Err(format!("unknown case {name}")),
    };
    let ran = match run_call(case, name, &setup).await? {
        Ok(ran) => ran,
        Err(ending) => return Ok(ending),
    };
    if !saves {
        return check_not_saved(case, &setup, &ran).await;
    }
    if let Some(key) = hidden {
        // First, because it says more than a different length does.
        let texts = ran
            .files
            .iter()
            .map(|path| fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|e| format!("reading a saved output: {e}"))?;
        let files = Surfaces {
            texts: texts
                .into_iter()
                .map(|text| ("the saved output", text))
                .collect(),
            missing: Vec::new(),
        };
        files.hold_no_piece(&key)?;
    }
    check_saved(case, &setup, &ran).await?;
    Ok(Ending::Passed)
}

#[cfg(test)]
mod tests;
