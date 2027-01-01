//! Reads SQLite's write-ahead log without SQLite.
//!
//! SQLite reads a `-wal` up to the first entry whose checksum doesn't fit and
//! says nothing about what follows. That is right after a power cut, where the
//! last transaction reached the disk in part. It hides damage in the middle:
//! commits that were safely on the disk are gone, and the next checkpoint
//! removes the last trace of them.
//!
//! An entry ("frame") is a 24-byte header and one page. Its checksum continues
//! that of the entry before it, whose value is stored in that entry's header, so
//! the entries behind a damaged one can still be checked.
//!
//! SQLite doesn't shrink the file when it begins again at its start, so most of
//! a large one can be left over from earlier rounds. Behind the first entry that
//! doesn't fit, only the headers are read, and a page only where the header
//! belongs to this round.

use std::{collections::HashMap, io, ops::Range, path::Path};

use super::files::{self, Source};

const HEADER: usize = 32;
pub(crate) const FRAME_HEADER: usize = 24;
const MAGIC: u32 = 0x377f_0682;
/// The only version of the format that there is.
const FORMAT: u32 = 3_007_000;
/// A file below this size holds no entry, not even with the smallest pages.
pub(crate) const SMALLEST: u64 = (HEADER + FRAME_HEADER + 512) as u64;

/// What a `-wal` file holds.
#[derive(Debug, Default)]
pub(crate) struct Wal {
    pub(crate) page_size: u32,
    /// For each page in a committed transaction, where its newest content
    /// starts in the file. Empty unless the scan was asked for it.
    pub(crate) pages: HashMap<u32, u64>,
    /// The database's size in pages after the last commit. `None` when the file
    /// holds no commit.
    pub(crate) database_pages: Option<u32>,
    /// Set when commits are missing.
    pub(crate) lost: Option<Lost>,
    /// Why commits may be missing although `lost` doesn't say so: a commit
    /// follows the damage and may belong to a later transaction. An entry whose
    /// header is damaged can have ended the first one. It can also be a part of
    /// the same transaction, which a power cut tore.
    pub(crate) doubt: Option<Lost>,
    /// Places that the disk couldn't read, as far as the file was read.
    pub(crate) unreadable: Vec<Range<u64>>,
}

/// Committed transactions that SQLite no longer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lost {
    /// What is damaged, in English.
    pub(crate) detail: String,
    /// What shows it: the header of a later commit. It holds the round's random
    /// numbers and a checksum over everything before it, so the same bytes at
    /// the same place are the same loss.
    pub(crate) evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Evidence {
    pub(crate) offset: u64,
    pub(crate) bytes: [u8; FRAME_HEADER],
}

/// Read the `-wal` at `path`; `None` when there is none. `index` asks for
/// [`Wal::pages`].
pub(crate) fn read(path: &Path, index: bool) -> io::Result<Option<Wal>> {
    let Some(source) = Source::open_if_present(path)? else {
        return Ok(None);
    };
    let mut wal = Wal::default();
    let mut unreadable = Vec::new();
    if source.len >= SMALLEST {
        let mut file = Window::new(&source, &mut unreadable);
        if let Some(round) = Round::begin(&mut file, &mut wal) {
            let behind = round.read_sound(&mut file, &mut wal, index);
            if let Some(broken) = behind {
                round.look_behind(broken, &mut file, &mut wal);
            }
        }
    }
    wal.unreadable = unreadable;
    Ok(Some(wal))
}

/// The part of the file that is in memory, so that a large one is read once and
/// never held as a whole.
struct Window<'a> {
    source: &'a Source,
    unreadable: &'a mut Vec<Range<u64>>,
    buf: Vec<u8>,
    start: u64,
}

impl<'a> Window<'a> {
    fn new(source: &'a Source, unreadable: &'a mut Vec<Range<u64>>) -> Self {
        Self {
            source,
            unreadable,
            buf: Vec::new(),
            start: 0,
        }
    }

    /// `len` bytes from `offset`, or `None` when the file ends before. What the
    /// disk can't read is zeros. Reads at least `ahead` bytes at once.
    fn get(&mut self, offset: u64, len: usize, ahead: usize) -> Option<&[u8]> {
        let end = offset.checked_add(len as u64)?;
        if end > self.source.len {
            return None;
        }
        if offset < self.start || end > self.start + self.buf.len() as u64 {
            let have = usize::try_from(self.source.len - offset).unwrap_or(usize::MAX);
            self.buf.resize(len.max(ahead).min(have), 0);
            self.start = offset;
            self.source
                .read_or_zero(offset, &mut self.buf, self.unreadable);
        }
        let at = usize::try_from(offset - self.start).ok()?;
        self.buf.get(at..at + len)
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

type Checksum = (u32, u32);

/// SQLite's checksum of a `-wal`: over pairs of 32-bit words, in the byte order
/// that the file's magic number names. `bytes` is a multiple of 8 long.
fn checksum(big_endian: bool, start: Checksum, bytes: &[u8]) -> Checksum {
    let (mut a, mut b) = start;
    let word = |bytes: &[u8]| {
        let word = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if big_endian {
            u32::from_be_bytes(word)
        } else {
            u32::from_le_bytes(word)
        }
    };
    for pair in bytes.as_chunks::<8>().0 {
        a = a.wrapping_add(word(&pair[..4])).wrapping_add(b);
        b = b.wrapping_add(word(&pair[4..])).wrapping_add(a);
    }
    (a, b)
}

/// What every entry that SQLite has written since it last began at the start of
/// the file has in common.
struct Round {
    page_size: usize,
    big_endian: bool,
    salt: (u32, u32),
    /// The checksum that the first entry continues.
    checksum: Checksum,
}

/// The first entry that doesn't fit, where SQLite stops.
struct Broken {
    /// Counted from 1.
    entry: u64,
    offset: u64,
    /// The checksum that it should have continued.
    before: Checksum,
}

/// What an entry's header says.
struct Entry {
    page: u32,
    /// The database's size in pages when this entry ends a transaction, and
    /// otherwise 0.
    commit: u32,
    /// Written in this round. Entries of an earlier one stay in the file until
    /// they are overwritten; they carry other salts.
    this_round: bool,
    stored: Checksum,
}

impl Round {
    /// Read the file's header. `None` when SQLite ignores the file as a whole.
    fn begin(file: &mut Window<'_>, wal: &mut Wal) -> Option<Self> {
        let bytes = file.get(0, HEADER, files::CHUNK)?;
        let magic = u32_at(bytes, 0);
        let page_size = u32_at(bytes, 8);
        let big_endian = magic & 1 == 1;
        let stored = (u32_at(bytes, 24), u32_at(bytes, 28));
        let sound = magic & !1 == MAGIC
            && u32_at(bytes, 4) == FORMAT
            && page_size.is_power_of_two()
            && (512..=65536).contains(&page_size)
            && checksum(big_endian, (0, 0), &bytes[..24]) == stored;
        if sound {
            wal.page_size = page_size;
            return Some(Self {
                page_size: page_size as usize,
                big_endian,
                salt: (u32_at(bytes, 16), u32_at(bytes, 20)),
                checksum: stored,
            });
        }
        // SQLite syncs the header before it writes the first entry, and a disk
        // writes these 32 bytes in one piece, so a power cut doesn't leave
        // entries behind a broken header. A file that holds
        // nothing but zeros is one whose space was reserved and never written.
        if let Some(evidence) = first_content(file) {
            wal.lost = Some(Lost {
                detail: "the header of the -wal is damaged".into(),
                evidence,
            });
        }
        None
    }

    fn size(&self) -> usize {
        FRAME_HEADER + self.page_size
    }

    fn entry(&self, bytes: &[u8]) -> Entry {
        let page = u32_at(bytes, 0);
        Entry {
            page,
            commit: u32_at(bytes, 4),
            this_round: page != 0 && (u32_at(bytes, 8), u32_at(bytes, 12)) == self.salt,
            stored: (u32_at(bytes, 16), u32_at(bytes, 20)),
        }
    }

    /// The checksum of a whole entry behind one whose checksum is `before`.
    fn checksum(&self, before: Checksum, bytes: &[u8]) -> Checksum {
        let header = checksum(self.big_endian, before, &bytes[..8]);
        checksum(self.big_endian, header, &bytes[FRAME_HEADER..])
    }

    /// Read the entries that fit, as SQLite does. Returns the first that doesn't.
    fn read_sound(&self, file: &mut Window<'_>, wal: &mut Wal, index: bool) -> Option<Broken> {
        // Pages of the transaction that hasn't been committed yet.
        let mut open: Vec<(u32, u64)> = Vec::new();
        let mut running = self.checksum;
        let mut offset = HEADER as u64;
        for nth in 1.. {
            let bytes = file.get(offset, self.size(), files::CHUNK)?;
            let entry = self.entry(bytes);
            if !entry.this_round || self.checksum(running, bytes) != entry.stored {
                return Some(Broken {
                    entry: nth,
                    offset,
                    before: running,
                });
            }
            running = entry.stored;
            if index {
                open.push((entry.page, offset + FRAME_HEADER as u64));
            }
            if entry.commit != 0 {
                wal.pages.extend(open.drain(..));
                wal.database_pages = Some(entry.commit);
            }
            offset += self.size() as u64;
        }
        None
    }

    /// Look for commits behind the entry that doesn't fit.
    ///
    /// The entries of the last transaction can reach the disk in any order, so a
    /// power cut can leave a valid commit behind a missing entry of the same
    /// transaction. The one after it is different: SQLite wrote it only when the
    /// earlier one was on the disk. (With `synchronous = NORMAL`, or on a drive
    /// that lies about flushes, even that isn't certain. The file can't tell.)
    /// So a loss is a whole later transaction: every entry of it fits, from the
    /// one that continues the commit before it.
    ///
    /// Two kinds of leftovers aren't one. A transaction too large for the cache
    /// is written before its commit; when it is rolled back, its entries stay,
    /// and the next transaction overwrites only the first of them. And after a
    /// torn transaction, the next one can overwrite a part of it and leave its
    /// commit. Such leftovers don't continue what lies before them.
    fn look_behind(&self, broken: Broken, file: &mut Window<'_>, wal: &mut Wal) {
        let at = broken.entry;
        // Whether the commit of the damaged entry's transaction has been seen,
        // in its own header or in a later entry's.
        let mut own_commit = false;
        // Whether every entry since the last commit fits.
        let mut whole = false;
        // Whether an entry since the last commit doesn't say for certain that it
        // isn't a commit itself: its header is damaged, or its checksum doesn't fit.
        // The checksum covers the field that would say it.
        let mut unsure = false;
        // The checksums that the next entry can continue: the one that the entry
        // before it stores, and the one that its content has, in case the stored
        // one is what is damaged. Empty behind an entry that isn't of this round.
        let mut before = vec![broken.before];
        let mut offset = broken.offset;
        for nth in at.. {
            let Some(header) = file.get(offset, FRAME_HEADER, FRAME_HEADER) else {
                return;
            };
            let entry = self.entry(header);
            if !entry.this_round {
                unsure = true;
                whole = false;
                before.clear();
                offset += self.size() as u64;
                continue;
            }
            let mut evidence = Evidence {
                offset,
                bytes: [0; FRAME_HEADER],
            };
            evidence.bytes.copy_from_slice(header);
            let Some(bytes) = file.get(offset, self.size(), self.size()) else {
                return;
            };
            let mut computed: Vec<Checksum> = before
                .iter()
                .map(|before| self.checksum(*before, bytes))
                .collect();
            if computed.contains(&entry.stored) {
                computed.clear();
            } else {
                whole = false;
                unsure |= entry.commit == 0;
            }
            computed.push(entry.stored);
            // One damaged checksum needs two. More come from more damage.
            computed.drain(..computed.len().saturating_sub(4));
            before = computed;

            if entry.commit != 0 {
                if own_commit && whole {
                    wal.lost = Some(Lost {
                        detail: format!(
                            "entry {at} of the -wal is damaged, and a later transaction ends at \
                             entry {nth}"
                        ),
                        evidence,
                    });
                    return;
                }
                if (own_commit || unsure) && wal.doubt.is_none() {
                    wal.doubt = Some(Lost {
                        detail: format!(
                            "entry {at} of the -wal is damaged, and entry {nth}, which ends a \
                             transaction, may belong to a later one"
                        ),
                        evidence,
                    });
                }
                own_commit = true;
                whole = true;
                unsure = false;
            }
            offset += self.size() as u64;
        }
    }
}

/// The first bytes behind the header that aren't zeros.
fn first_content(file: &mut Window<'_>) -> Option<Evidence> {
    let len = file.source.len;
    let mut offset = HEADER as u64;
    while offset < len {
        let take = files::CHUNK.min(usize::try_from(len - offset).unwrap_or(files::CHUNK));
        let part = file.get(offset, take, take)?;
        if let Some(at) = part.iter().position(|byte| *byte != 0) {
            let offset = (offset + at as u64).min(len - FRAME_HEADER as u64);
            let mut bytes = [0; FRAME_HEADER];
            bytes.copy_from_slice(file.get(offset, FRAME_HEADER, FRAME_HEADER)?);
            return Some(Evidence { offset, bytes });
        }
        offset += take as u64;
    }
    None
}

/// A sound `-wal` with empty pages, from the page and the commit of each entry.
#[cfg(all(test, feature = "repair"))]
pub(crate) fn written(page_size: u32, entries: &[(u32, u32)]) -> Vec<u8> {
    let words = |words: &[u32]| -> Vec<u8> {
        let bytes = words.iter().flat_map(|word| word.to_be_bytes());
        bytes.collect()
    };
    let mut file = words(&[MAGIC | 1, FORMAT, page_size, 0, 7, 8]);
    let mut running = checksum(true, (0, 0), &file);
    file.extend(words(&[running.0, running.1]));
    let content = vec![0; page_size as usize];
    for (page, commit) in entries {
        let head = words(&[*page, *commit]);
        running = checksum(true, checksum(true, running, &head), &content);
        file.extend(head);
        file.extend(words(&[7, 8, running.0, running.1]));
        file.extend(&content);
    }
    file
}
