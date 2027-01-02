use super::*;

pub(super) const READY_WALL: ConfineWall = ConfineWall::Platform;

#[derive(Debug)]
pub(super) struct Child;

impl Child {
    pub(super) fn wait(&mut self, _: Instant) -> io::Result<Option<ConfinedHelperExit>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub(super) fn start(
    _: &Path,
    _: &[&OsStr],
    _: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, ConfineStartError> {
    ready()?;
    unreachable!()
}

pub(super) fn ready() -> Result<bool, ConfineStartError> {
    Err(ConfineStartError::new(
        READY_WALL,
        io::ErrorKind::Unsupported.into(),
    ))
}

pub(super) fn readable(_: &File, _: Instant) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
