//! One plan for bubblewrap, and the plan for its second and last try.
//!
//! A plan names files, and bubblewrap opens them only later. If another program
//! replaces or deletes one of them in between, bubblewrap ends before it has
//! started anything. The launcher then plans anew, with all the checks of the
//! first plan, and compares the two: the profile was checked and reported for
//! the first plan, so the second may lose what has vanished but gain nothing.

use super::mounts::{missing, Mount, Snapshot};
use super::{
    canonicalize_mount_profile, canonicalize_rules, handoff, plan, prepare_inner,
    write_inner_launch, Fault, LaunchArgs, LaunchProfile, ReasonDelivery, Rejected, SessionDirs,
};
use crate::SandboxProfile;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::FileType;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// bubblewrap's own exit code for every error during its setup.
const SETUP_ERROR: i32 = 1;

pub(super) struct Plan {
    launch: LaunchProfile,
    executable: PathBuf,
    snapshot: Snapshot,
    /// What was at each name that the sandbox opens or covers.
    kinds: BTreeMap<PathBuf, Kind>,
}

pub(super) struct Ended {
    pub failure: handoff::SetupFailure,
    /// Neither the target nor the re-entered launcher with its hooks has run.
    pub nothing_ran: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Absent,
    Is(FileType),
    /// The name can't be inspected, so nothing can be compared with it.
    Unknown,
}

impl Kind {
    fn of(path: &Path) -> Self {
        match path.symlink_metadata() {
            Ok(metadata) => Self::Is(metadata.file_type()),
            Err(error) if missing(&error) => Self::Absent,
            Err(_) => Self::Unknown,
        }
    }

    fn may_become(self, now: Self) -> bool {
        match (self, now) {
            (_, Self::Absent) => true,
            (Self::Is(before), Self::Is(now)) => before == now,
            // The plan's own checks decide about a file that is there again.
            (Self::Absent, Self::Is(now)) => !now.is_symlink(),
            _ => false,
        }
    }
}

impl Plan {
    pub(super) fn take(launch: LaunchProfile, executable: PathBuf) -> Result<Self, Rejected> {
        let LaunchProfile { profile, rules } = &launch;
        let read_only_files = rules
            .as_ref()
            .map_or(&[][..], |rules| rules.read_only_files.as_slice());
        let session = rules
            .as_ref()
            .filter(|rules| rules.deny_app_launch)
            .map(|_| SessionDirs::of_launcher());
        let mut snapshot =
            Snapshot::take_with_rules(profile, &executable, read_only_files, session.as_ref())
                .map_err(Rejected::rule)?;
        if let Some(rules) = rules {
            snapshot.add_user_owned_files(profile, &rules.user_owned_files);
        }
        let kinds = opened_names(&launch, &executable, &snapshot)
            .map(|path| (path.to_owned(), Kind::of(path)))
            .collect();
        Ok(Self {
            launch,
            executable,
            snapshot,
            kinds,
        })
    }

    /// Start bubblewrap with this plan. If the target starts, exit with its
    /// status and never return. All descriptors made here are closed on return.
    pub(super) fn run(
        &self,
        args: &LaunchArgs,
        reentry_prefix: &[OsString],
        reasons: ReasonDelivery,
    ) -> Result<Ended, Fault> {
        let LaunchProfile { profile, rules } = &self.launch;
        let inner = prepare_inner(profile.clone(), &self.snapshot, rules.as_ref());
        let handoff = handoff::Handoff::new().map_err(Rejected::rule)?;
        let profile_fd = write_inner_launch(inner, handoff.payload_signals())?;
        let inputs = plan::MountInputs::new(&self.snapshot).map_err(Rejected::rule)?;
        let reentry = plan::Reentry {
            executable: &self.executable,
            prefix: reentry_prefix,
            target: &args.command,
            profile_fd: profile_fd.as_raw_fd(),
            setup_fd: handoff.writer_fd(),
            mount_args_fd: inputs.args_fd(),
            keep_fds: &args.keep_fds,
            reasons,
        };
        let mut command = plan::command(profile.network, profile.die_with_parent, &reentry, |_| {});
        #[cfg(test)]
        test_hook::reached(test_hook::Moment::Planned);
        let failure = handoff.supervise(
            &mut command,
            args.failure_fd,
            profile.network,
            &args.keep_fds,
            reasons,
        )?;
        Ok(Ended {
            // The closed pipe excludes the target. The other two also exclude
            // the re-entered launcher, whose hooks must not run twice.
            nothing_ran: failure.silent
                && failure.exit_code() == Some(SETUP_ERROR)
                && inputs.command_never_started(),
            failure,
        })
    }

    /// Plan anew after a try that has started nothing. Starts from the resolved
    /// paths of this plan, so that a name which leads elsewhere now is noticed
    /// and not followed.
    pub(super) fn again(mut self, defer_mount_assertions: bool) -> Result<Self, Rejected> {
        #[cfg(test)]
        test_hook::reached(test_hook::Moment::NothingRan);
        // Close the copies: the second plan makes its own.
        let copied: Vec<_> = std::mem::take(&mut self.snapshot.user_owned_files)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        self.refuse_replaced_names()?;
        let profile =
            canonicalize_mount_profile(self.launch.profile.clone(), defer_mount_assertions)?;
        if defer_mount_assertions {
            profile
                .validate_deferred_mount_assertions()
                .map_err(Rejected::invalid)?;
        }
        let mut rules = self.launch.rules.clone();
        canonicalize_rules(&profile, &mut rules)?;
        if rules != self.launch.rules || !same_but_vanished(&self.launch.profile, &profile) {
            return Err(Rejected::rule(
                "a path in the sandbox profile led somewhere else while the sandbox was starting, so the command was not started",
            ));
        }
        let second = Self::take(LaunchProfile { profile, rules }, self.executable.clone())?;
        refuse_more_than(&self.snapshot, &copied, &second.snapshot)?;
        // Once more, for what happened while planning.
        self.refuse_replaced_names()?;
        Ok(second)
    }

    /// Paths and mounts can be the same although a file has become a folder,
    /// and an exception for the file would then show everything in the folder.
    fn refuse_replaced_names(&self) -> Result<(), Rejected> {
        for (path, kind) in &self.kinds {
            if !kind.may_become(Kind::of(path)) {
                return Err(changed(path));
            }
        }
        Ok(())
    }
}

fn changed(path: &Path) -> Rejected {
    Rejected::rule(format!(
        "{} changed while the sandbox was starting, so the command was not started",
        path.display()
    ))
}

/// The names that bubblewrap mounts, that Landlock opens as single files or
/// folders, or that are copied. Fields that accept only folders are checked
/// when the profile is resolved.
fn opened_names<'a>(
    launch: &'a LaunchProfile,
    executable: &'a Path,
    snapshot: &'a Snapshot,
) -> impl Iterator<Item = &'a Path> {
    let LaunchProfile { profile, rules } = launch;
    let data = &profile.data_policy;
    profile
        .read_allow
        .iter()
        .chain(&profile.writable_files)
        .chain(&data.read_allow)
        .chain(&data.read_files)
        .chain(&data.write_allow)
        .chain(rules.iter().flat_map(|rules| &rules.user_owned_files))
        .chain(snapshot.mounts.keys())
        .map(PathBuf::as_path)
        .chain([executable])
}

/// Whether resolving the first plan's profile again gave the same profile,
/// except for read grants whose file is gone.
fn same_but_vanished(first: &SandboxProfile, second: &SandboxProfile) -> bool {
    if first == second {
        return true;
    }
    let mut expected = first.clone();
    for (paths, now) in [
        (&mut expected.read_allow, &second.read_allow),
        (&mut expected.read_allow_listed, &second.read_allow_listed),
    ] {
        // Both lists are sorted when the profile is resolved.
        paths.retain(|path| now.binary_search(path).is_ok() || Kind::of(path) != Kind::Absent);
    }
    expected == *second
}

/// Refuse a second plan that shows or opens anything the first one didn't, or
/// that leaves out a mount although its path still exists. `copied` lists the
/// first plan's user-owned files. A new mount that only hides or write-protects
/// is fine: a scan for credential files can find another one.
fn refuse_more_than(
    first: &Snapshot,
    copied: &[PathBuf],
    second: &Snapshot,
) -> Result<(), Rejected> {
    for (path, mount) in &second.mounts {
        let accepted = match first.mounts.get(path) {
            Some(before) => before == mount,
            None => !matches!(
                mount,
                Mount::ReadException | Mount::WriteException | Mount::RuntimeEntry
            ),
        };
        if !accepted {
            return Err(changed(path));
        }
    }
    for (path, mount) in &first.mounts {
        if second.mounts.contains_key(path) {
            continue;
        }
        match Kind::of(path) {
            Kind::Absent => {}
            // A guard only holds the folders above another mount in place. If
            // that mount is missing too, its own path is checked here.
            Kind::Is(now) if *mount == Mount::Guard && now.is_dir() => {}
            _ => return Err(changed(path)),
        }
    }
    let new_name = second
        .user_owned_files
        .iter()
        .map(|(path, _)| path)
        .find(|path| !copied.contains(path))
        .or_else(|| {
            let new = |link: &&(PathBuf, PathBuf)| !first.links.contains(link);
            second.links.iter().find(new).map(|(path, _)| path)
        })
        .or_else(|| {
            let bind = second.executable_bind.as_ref();
            bind.filter(|_| second.executable_bind != first.executable_bind)
                .map(|(_, alias)| alias)
        });
    new_name.map_or(Ok(()), |path| Err(changed(path)))
}

/// Lets a test change files at the moments when another program could.
#[cfg(test)]
pub(super) mod test_hook {
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(in super::super) enum Moment {
        /// The plan is made, and bubblewrap has not started to mount it.
        Planned,
        /// bubblewrap has started nothing, and the second plan is not made yet.
        NothingRan,
    }

    type Hook = Box<dyn FnMut(Moment)>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(in super::super) fn set(hook: impl FnMut(Moment) + 'static) {
        HOOK.with_borrow_mut(|slot| *slot = Some(Box::new(hook)));
    }

    pub(in super::super) fn reached(moment: Moment) {
        HOOK.with_borrow_mut(|slot| {
            if let Some(hook) = slot {
                hook(moment);
            }
        });
    }
}

#[cfg(test)]
#[path = "second_try_tests.rs"]
mod tests;
