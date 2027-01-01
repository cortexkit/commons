//! Reading files that a dying disk may refuse to read.

use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

use super::{live, points};

/// How much is read at once.
pub(crate) const CHUNK: usize = 1 << 20;
/// The smallest piece that is given up when the disk can't read it. Drives
/// report a bad sector for 4 KiB at a time.
const BLOCK: usize = 4096;

/// A file opened for reading, which tells unreadable places from an early end.
pub(crate) struct Source {
    file: Arc<File>,
    path: PathBuf,
    pub(crate) len: u64,
}

impl Source {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::of(Arc::new(File::open(path)?), path)
    }

    /// Open a file of this crate, as [`open_plain`] does. `None` when there is none,
    /// or something else has its name.
    pub(crate) fn plain(path: &Path) -> io::Result<Option<Self>> {
        match open_plain(path)? {
            Plain::File(file) => Self::of(Arc::new(file), path).map(Some),
            Plain::Missing | Plain::Odd => Ok(None),
        }
    }

    /// Open the database file that is in its place. Only this may do that, see
    /// [`live`].
    pub(crate) fn live(path: &Path) -> io::Result<Self> {
        Self::of(live::open(path)?, path)
    }

    /// Open a file that is also written to, through [`Source::file`].
    pub(crate) fn open_to_write(path: &Path) -> io::Result<Self> {
        let file = File::options().read(true).write(true).open(path)?;
        Self::of(Arc::new(file), path)
    }

    pub(crate) fn of(file: Arc<File>, path: &Path) -> io::Result<Self> {
        let mut source = Self {
            file,
            path: path.to_path_buf(),
            len: 0,
        };
        source.measure()?;
        Ok(source)
    }

    pub(crate) fn file(&self) -> &File {
        &self.file
    }

    /// Whether this is the same file as another, whatever their names are now.
    pub(crate) fn is_same_file(&self, other: &Self) -> io::Result<bool> {
        live::is_same(&self.file, &other.file)
    }

    /// Ask for the file's length again.
    pub(crate) fn measure(&mut self) -> io::Result<()> {
        self.len = self.file.metadata()?.len();
        Ok(())
    }

    /// [`Source::open`], with `None` for a file that doesn't exist.
    pub(crate) fn open_if_present(path: &Path) -> io::Result<Option<Self>> {
        match Self::open(path) {
            Ok(source) => Ok(Some(source)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Fill `buf` from `offset`. The range must lie within the file.
    pub(crate) fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if points::unreadable(&self.path, offset, buf.len()) {
            return Err(io::Error::other("made unreadable by a test"));
        }
        points::read(buf.len());
        // Two threads can share the descriptor, so its position isn't used.
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_exact_at(&*self.file, buf, offset);
        #[cfg(not(unix))]
        {
            use std::io::{Seek, SeekFrom};
            let mut file = &*self.file;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(buf)
        }
    }

    /// Fill `buf` from `offset` with what the file has. The rest of `buf` stays
    /// as it is: what lies behind the end of the file. What can't be read
    /// becomes zeros.
    pub(crate) fn read_what_is_there(&self, offset: u64, buf: &mut [u8]) {
        let have = usize::try_from(self.len.saturating_sub(offset)).unwrap_or(usize::MAX);
        let have = have.min(buf.len());
        self.read_or_zero(offset, &mut buf[..have], &mut Vec::new());
    }

    /// Fill `buf` from `offset`. A block that the disk can't read becomes zeros,
    /// and its place in the file is added to `lost`.
    pub(crate) fn read_or_zero(&self, offset: u64, buf: &mut [u8], lost: &mut Vec<Range<u64>>) {
        if self.read_exact_at(offset, buf).is_ok() {
            return;
        }
        let mut at = offset;
        for block in buf.chunks_mut(BLOCK) {
            if self.read_exact_at(at, block).is_err() {
                block.fill(0);
                let end = at + block.len() as u64;
                match lost.last_mut() {
                    Some(last) if last.end == at => last.end = end,
                    _ => lost.push(at..end),
                }
            }
            at += block.len() as u64;
        }
    }

    /// Pass the whole file on, piece by piece, with zeros for what can't be
    /// read. Returns the places that can't be read.
    pub(crate) fn read_all(
        &self,
        mut piece: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<Range<u64>>> {
        let mut lost = Vec::new();
        let mut buf = vec![0; CHUNK];
        let mut at = 0;
        while at < self.len {
            let take = CHUNK.min(usize::try_from(self.len - at).unwrap_or(CHUNK));
            let part = &mut buf[..take];
            self.read_or_zero(at, part, &mut lost);
            piece(part)?;
            at += take as u64;
        }
        Ok(lost)
    }

    /// What the file holds, and the places that can't be read. They count as
    /// zeros, as in a copy made by [`copy`].
    pub(crate) fn facts(&self) -> io::Result<(Facts, Vec<Range<u64>>)> {
        let mut hasher = Hasher::default();
        let lost = self.read_all(|part| {
            hasher.add(part);
            Ok(())
        })?;
        Ok((hasher.finish(), lost))
    }

    /// The same, with an error when any place can't be read.
    pub(crate) fn strict_facts(&self) -> io::Result<Facts> {
        match self.facts()? {
            (facts, lost) if lost.is_empty() => Ok(facts),
            _ => Err(io::Error::other(format!(
                "the disk can't read all of {}",
                self.path.display()
            ))),
        }
    }
}

/// A file's size and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) size: u64,
    pub(crate) sha256: String,
}

/// Counts and hashes what passes through.
#[derive(Default)]
pub(crate) struct Hasher {
    size: u64,
    sha256: Sha256,
}

impl Hasher {
    pub(crate) fn add(&mut self, bytes: &[u8]) {
        self.size += bytes.len() as u64;
        self.sha256.update(bytes);
    }

    pub(crate) fn finish(self) -> Facts {
        Facts {
            size: self.size,
            sha256: hex(&self.sha256.finalize()),
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String");
    }
    text
}

/// The reverse of [`hex`].
pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?))
        .collect()
}

/// Copy a file to the new owner-only file `to` and sync it. Returns
/// what the copy holds and the places that the disk couldn't read, which are
/// zeros in the copy.
pub(crate) fn copy(
    source: &Source,
    to: &Path,
    mut progress: impl FnMut(u64),
) -> io::Result<(Facts, Vec<Range<u64>>)> {
    let mut copy = cortexkit_lease::create_private_file(to)?;
    let mut hasher = Hasher::default();
    let lost = source.read_all(|part| {
        copy.write_all(part)?;
        hasher.add(part);
        progress(part.len() as u64);
        Ok(())
    })?;
    sync(&copy, to)?;
    Ok((hasher.finish(), lost))
}

/// Remove a file that may already be gone. Returns whether it was there.
pub(crate) fn remove_if_present(path: &Path) -> io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            points::did("remove", path);
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Write a file to the disk.
pub(crate) fn sync(file: &File, path: &Path) -> io::Result<()> {
    file.sync_all()?;
    points::did("sync", path);
    Ok(())
}

/// Write to the disk which names a folder has.
pub(crate) fn sync_folder(path: &Path) -> io::Result<()> {
    cortexkit_lease::sync_dir(path)?;
    points::did("sync folder", path);
    Ok(())
}

/// Give a file or a folder another name on the same file system, in one step,
/// also when a file has that name already. The caller syncs the file before and
/// the folders afterwards.
///
/// `cortexkit_lease::durable_replace` does all of it, but within one folder only.
pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let begun = Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => break,
            // Windows refuses while somebody has one of them open, which often
            // lasts only as long as one look at it: a virus scanner, a backup.
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32 | 1224))
                    && begun.elapsed() < Duration::from_secs(1) =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
    points::did("rename to", to);
    Ok(())
}

/// What `path` leads to, or `None` when nothing is there. Any other failure stays
/// an error: a disk that didn't answer hasn't said that a file is missing, and
/// acting as if it had can cost the file.
pub(crate) fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    known(path, std::fs::metadata(path))
}

/// The same for the name itself, which can be a link.
pub(crate) fn symlink_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    known(path, std::fs::symlink_metadata(path))
}

fn known(path: &Path, answer: io::Result<Metadata>) -> io::Result<Option<Metadata>> {
    points::may_look(path)?;
    match answer {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the file system has answered that nothing can have this name, because it
/// is too long.
pub(crate) fn is_too_long(error: &io::Error) -> bool {
    #[cfg(unix)]
    return error.raw_os_error() == Some(libc::ENAMETOOLONG);
    // ERROR_INVALID_NAME, which Windows says of a part of a path that is too long,
    // and ERROR_FILENAME_EXCED_RANGE.
    #[cfg(not(unix))]
    matches!(error.raw_os_error(), Some(123 | 206))
}

/// Whether anything has this name, a dangling link included.
pub(crate) fn exists(path: &Path) -> io::Result<bool> {
    Ok(symlink_metadata(path)?.is_some())
}

/// What a name holds that this crate gives to files of its own.
pub(crate) enum Plain<T> {
    Missing,
    /// Not a file of this crate: a link, a pipe, a folder, or far too large.
    Odd,
    File(T),
}

/// Open an ordinary file for reading. A link isn't followed, and a pipe doesn't
/// make the caller wait for somebody to write into it.
pub(crate) fn open_plain(path: &Path) -> io::Result<Plain<File>> {
    match symlink_metadata(path)? {
        None => return Ok(Plain::Missing),
        Some(metadata) if !metadata.is_file() => return Ok(Plain::Odd),
        Some(_) => {}
    }
    let mut options = File::options();
    options.read(true);
    // Something else can have taken the name since.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Plain::Missing),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => return Ok(Plain::Odd),
        Err(error) => return Err(error),
    };
    Ok(match file.metadata()?.is_file() {
        true => Plain::File(file),
        false => Plain::Odd,
    })
}

/// Larger than any marker, note or record of this crate.
const SMALL: u64 = 64 * 1024;

/// Read a small file of this crate.
pub(crate) fn read_small(path: &Path) -> io::Result<Plain<Vec<u8>>> {
    let file = match open_plain(path)? {
        Plain::File(file) => file,
        Plain::Missing => return Ok(Plain::Missing),
        Plain::Odd => return Ok(Plain::Odd),
    };
    let mut content = Vec::new();
    file.take(SMALL + 1).read_to_end(&mut content)?;
    Ok(match content.len() as u64 > SMALL {
        true => Plain::Odd,
        false => Plain::File(content),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_too_long_is_told_from_other_errors() {
        let folder = std::env::temp_dir();
        let error = std::fs::symlink_metadata(folder.join("n".repeat(300))).unwrap_err();
        assert!(is_too_long(&error), "{error:?}");
        let error = std::fs::symlink_metadata(folder.join("cortexkit-nothing")).unwrap_err();
        assert!(!is_too_long(&error), "{error:?}");
        assert!(!is_too_long(&io::ErrorKind::PermissionDenied.into()));
    }
}
