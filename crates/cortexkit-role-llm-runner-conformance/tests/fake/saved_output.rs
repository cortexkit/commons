//! Saved tool outputs in the fake runner. It writes the file with plain file
//! calls instead of the shared writer, so the kit's cases judge the folder and
//! not that writer. [`SaveFault`] breaks one rule, in one case's sessions.

use super::*;
use cortexkit_role_llm_runner::{
    saved_output::{self, SavedOutput},
    tool_result_limit::{cut_note, cut_note_saved, FinishedResult, HookedResult},
};
use cortexkit_role_llm_runner_conformance::SavedOutputPlace;
use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};
use std::time::SystemTime;

const RUNNER_MODULE: &str = "fake-runner";
const HARNESS: &str = "fake-harness";

/// One rule of saved outputs that a deliberately incorrect runner breaks.
#[allow(
    dead_code,
    reason = "constructed by the library's own saved-output tests"
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SaveFault {
    /// Declares the group and saves nothing.
    NoFile,
    /// Saves what the cut keeps.
    CutText,
    /// Saves the file and doesn't name it.
    NoNote,
    /// Leaves the file readable for other accounts.
    OpenRights,
    /// Saves beside the session's folder.
    OtherFolder,
    /// Saves the tool's text as it came, before the hooks.
    BeforeHooks,
    /// Leaves a file that is already there as it is.
    KeepsEarlierFile,
    /// Takes a new name when the file is already there.
    NumbersFiles,
    /// Saves every result, whatever the rules say.
    Always,
    /// Names a file that doesn't exist.
    NamesNoFile,
}

pub(super) struct State {
    fault: Option<(SaveFault, &'static str)>,
    /// Sessions whose plan has a tool with `output.read/v1`.
    readers: Mutex<BTreeSet<String>>,
}

impl State {
    pub(super) fn new(fault: Option<(SaveFault, &'static str)>) -> Self {
        Self {
            fault,
            readers: Mutex::default(),
        }
    }

    fn breaks(&self, session: &str, fault: SaveFault) -> bool {
        self.fault.is_some_and(|(broken, case)| {
            broken == fault && session.contains(&format!("saved_output_{case}-"))
        })
    }
}

fn place(module: &Module, session: &str) -> SavedOutputPlace {
    let root = module.log.parent().expect("the log lies in the root");
    SavedOutputPlace::new(root.join("data"), RUNNER_MODULE, HARNESS, session)
}

/// Whether the session's plan has a reader and its rows outlive the run.
fn may_save(module: &Module, session: &str) -> bool {
    let kept = module.sessions.lock().unwrap()[session]
        .sends
        .values()
        .filter_map(|send| send.retention_policy.as_ref())
        .all(|policy| json!(policy)["keep"] != "none");
    let readers = module.world.saved_output.readers.lock().unwrap();
    kept && readers.contains(session)
}

fn path_of(module: &Module, session: &str, key: &str) -> PathBuf {
    let place = place(module, session);
    saved_output::folder(&place.data_folder, RUNNER_MODULE, HARNESS, session)
        .unwrap()
        .join(saved_output::file_name(key))
}

fn save(module: &Module, session: &str, key: &str, text: &str) -> Option<SavedOutput> {
    let breaks = |fault| module.world.saved_output.breaks(session, fault);
    let mut path = path_of(module, session, key);
    if breaks(SaveFault::NoFile) {
        return None;
    }
    if breaks(SaveFault::OtherFolder) {
        path = path.parent().unwrap().with_extension("d").join("whole.txt");
    }
    if breaks(SaveFault::NumbersFiles) && path.exists() {
        path.set_extension("2.txt");
    }
    let mut folders = std::fs::DirBuilder::new();
    folders.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folders, 0o700);
    folders.create(path.parent().unwrap()).unwrap();
    if !(breaks(SaveFault::KeepsEarlierFile) && path.exists()) {
        let part = path.with_extension("part");
        std::fs::write(&part, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if breaks(SaveFault::OpenRights) {
                0o644
            } else {
                0o600
            };
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        std::fs::rename(&part, &path).unwrap();
    }
    SavedOutput::new(path, SystemTime::now())
}

/// Finish a result after its last hook, with a file where the rules want one.
pub(super) fn finish(
    module: &Module,
    session: &str,
    key: &str,
    raw: &ToolResult,
    result: HookedResult,
) -> FinishedResult {
    let (failed, succeeded) = (
        module.world.host_limit.as_ref(),
        module.world.host_success_limit.as_ref(),
    );
    let breaks = |fault| module.world.saved_output.breaks(session, fault);
    let plain = result.clone().finish_for_host(failed, succeeded);
    if !module.world.serves(groups::SAVED_OUTPUT) {
        return plain;
    }
    let texts = |result: &ToolResult| -> String {
        result
            .content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    };
    if breaks(SaveFault::Always) {
        save(module, session, key, &texts(raw));
        return plain;
    }
    if breaks(SaveFault::NamesNoFile) {
        let mut finished = plain;
        let cut = finished.cut.expect("the case's output is over the limits");
        let path = path_of(module, session, key);
        let until = SystemTime::now() + saved_output::KEEP;
        let named = cut_note_saved(&cut, path.to_str().unwrap(), until, false);
        if let Some(ContentPart::Text { text }) = finished.result.content.last_mut() {
            *text = text.replace(&cut_note(&cut), &named);
        }
        return finished;
    }
    if !may_save(module, session) {
        return plain;
    }
    let finished = result.finish_for_host_saving(failed, succeeded, |text| {
        let text = if breaks(SaveFault::CutText) {
            text[..51_200].to_owned()
        } else if breaks(SaveFault::BeforeHooks) {
            texts(raw)
        } else {
            text.to_owned()
        };
        save(module, session, key, &text)
    });
    if breaks(SaveFault::NoNote) {
        return plain;
    }
    finished
}

impl FakeSubject {
    pub(super) fn offer_reader(&self, session: &str) -> bool {
        let world = self.world();
        let mut readers = world.saved_output.readers.lock().unwrap();
        readers.insert(session.into());
        self.save_views.0
    }

    pub(super) fn place_of(&self, handle: &FakeHandle, session: &str) -> Option<SavedOutputPlace> {
        self.save_views.1.then(|| place(&handle.0, session))
    }
}
