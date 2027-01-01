//! The pages of a database file with its write-ahead log, read without SQLite.
//!
//! SQLite can't be asked for this. It refuses a file that is cut short, it
//! doesn't say which pages a missing row was on, and it can't tell two trees
//! that claim one page from each other. Nothing here trusts what it reads:
//! every number is checked before it is used as a size, an offset or a page.

use std::{io, ops::Range, path::Path};

use crate::damage::{
    files::Source,
    wal::{self, Wal},
};

/// Why a page has no content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageFault {
    /// No such page: number 0, or behind the end of the database.
    NoSuchPage,
    /// The disk can't read it, or the file ends before it.
    Unreadable,
}

/// The fields of the first 100 bytes that a repair needs.
#[derive(Debug, Clone)]
pub(super) struct Header {
    pub(super) page_size: u32,
    pub(super) reserved: u8,
    pub(super) freelist: u32,
    pub(super) freelist_pages: u32,
    pub(super) schema_format: u32,
    pub(super) largest_root: u32,
    pub(super) encoding: u32,
    pub(super) user_version: i32,
    pub(super) incremental_vacuum: bool,
    pub(super) application_id: i32,
}

pub(super) struct Pages {
    database: Source,
    log: Option<Source>,
    pub(super) wal: Wal,
    /// Places in the database that the disk couldn't read. In a copy they are
    /// zeros, which would pass for content inside a long value.
    lost: Vec<Range<u64>>,
    pub(super) header: Header,
    /// The page size without the bytes that are reserved for extensions.
    pub(super) usable: usize,
    /// The number of pages the database should have.
    pub(super) count: u32,
}

pub(super) fn u16_at(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at..at + 2) {
        Some(two) => usize::from(u16::from_be_bytes([two[0], two[1]])),
        None => 0,
    }
}

pub(super) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    match bytes.get(at..at + 4) {
        Some(four) => u32::from_be_bytes([four[0], four[1], four[2], four[3]]),
        None => 0,
    }
}

impl Pages {
    /// Open a database file and its `-wal`, if there is one. The inner error
    /// says why the first page isn't that of a database.
    pub(super) fn open(
        source: Source,
        wal_path: &Path,
        lost: Vec<Range<u64>>,
    ) -> io::Result<Result<Self, String>> {
        let wal = wal::read(wal_path, true)?;
        let log = match &wal {
            Some(_) => Some(Source::open(wal_path)?),
            None => None,
        };
        let wal = wal.unwrap_or_default();
        let mut first = [0; 100];
        let read = match (wal.pages.get(&1), &log) {
            (Some(offset), Some(log)) => log.read_exact_at(*offset, &mut first),
            _ => source.read_exact_at(0, &mut first),
        };
        if read.is_err() {
            return Ok(Err("the first page can't be read".into()));
        }
        let (header, pages_in_header) = match read_header(&first) {
            Ok(header) => header,
            Err(why) => return Ok(Err(why)),
        };
        // The first page can be in the log, and the log can be another database's:
        // then the file itself says so.
        let mut physical = [0; 100];
        let in_file = source
            .read_exact_at(0, &mut physical)
            .ok()
            .and_then(|()| read_header(&physical).ok());
        let in_file = in_file.map_or(header.page_size, |(header, _)| header.page_size);
        if wal.database_pages.is_some()
            && (wal.page_size != header.page_size || wal.page_size != in_file)
        {
            return Ok(Err(
                "the -wal has another page size than the database".into()
            ));
        }
        // A page of the free list names at most this many others, and those don't
        // have to be anywhere in the files. Everything else does. A log that
        // claims more would ask for memory and time without end.
        let named = u64::from(header.page_size / 4);
        let in_files = source.len / u64::from(header.page_size) + wal.pages.len() as u64;
        if wal
            .database_pages
            .is_some_and(|pages| u64::from(pages) > (in_files + 1) * named)
        {
            return Ok(Err(
                "the -wal claims far more pages than the files can have".into(),
            ));
        }
        // SQLite uses the number in the header only when the change counter
        // says that it is current. A file that is shorter than that was cut.
        let count = wal.database_pages.or(pages_in_header).unwrap_or_else(|| {
            u32::try_from(source.len / u64::from(header.page_size)).unwrap_or(u32::MAX)
        });
        let usable = header.page_size as usize - usize::from(header.reserved);
        Ok(Ok(Self {
            database: source,
            log,
            wal,
            lost,
            header,
            usable,
            count,
        }))
    }

    /// The last page that one of the files has. A damaged header can claim far
    /// more, so whatever grows with the number of pages goes by this.
    pub(super) fn held(&self) -> u32 {
        let in_file = self.database.len / u64::from(self.header.page_size);
        let in_file = u32::try_from(in_file).unwrap_or(u32::MAX);
        let in_log = self.wal.pages.keys().copied().max().unwrap_or(0);
        self.count.min(in_file.max(in_log))
    }

    pub(super) fn bytes(&self) -> u64 {
        u64::from(self.held()) * u64::from(self.header.page_size)
    }

    /// Read a page into `buf`.
    pub(super) fn read(&self, page: u32, buf: &mut Vec<u8>) -> Result<(), PageFault> {
        buf.resize(self.header.page_size as usize, 0);
        self.read_start(page, buf)
    }

    /// Read the beginning of a page, as much as `buf` takes.
    pub(super) fn read_start(&self, page: u32, buf: &mut [u8]) -> Result<(), PageFault> {
        if page == 0 || page > self.count {
            return Err(PageFault::NoSuchPage);
        }
        let size = u64::from(self.header.page_size);
        let (source, offset, lost) = match (self.wal.pages.get(&page), &self.log) {
            (Some(offset), Some(log)) => (log, *offset, &[][..]),
            _ => (
                &self.database,
                u64::from(page - 1) * size,
                self.lost.as_slice(),
            ),
        };
        if offset + size > source.len
            || lost
                .iter()
                .any(|lost| lost.start < offset + size && offset < lost.end)
        {
            return Err(PageFault::Unreadable);
        }
        source
            .read_exact_at(offset, buf)
            .map_err(|_| PageFault::Unreadable)
    }

    /// The page that holds SQLite's lock bytes. It is never used for data.
    fn lock_page(&self) -> u32 {
        0x4000_0000 / self.header.page_size + 1
    }

    /// Whether the page maps other pages to their parents. Only a database with
    /// `auto_vacuum` has such pages.
    fn is_pointer_map(&self, page: u32) -> bool {
        if self.header.largest_root == 0 || page < 2 {
            return false;
        }
        let each = u32::try_from(self.usable / 5 + 1).unwrap_or(u32::MAX);
        let mut map = (page - 2) / each * each + 2;
        if map == self.lock_page() {
            map += 1;
        }
        map == page
    }

    /// Whether SQLite uses this page for itself, so that no tree may claim it.
    pub(super) fn is_reserved(&self, page: u32) -> bool {
        page == self.lock_page() || self.is_pointer_map(page)
    }
}

fn read_header(first: &[u8; 100]) -> Result<(Header, Option<u32>), String> {
    if &first[..16] != b"SQLite format 3\0" {
        return Err("the file doesn't begin like an SQLite database".into());
    }
    let page_size = match u16_at(first, 16) {
        1 => 65536,
        size if size.is_power_of_two() && size >= 512 => size as u32,
        size => return Err(format!("the page size {size} is impossible")),
    };
    let reserved = first[20];
    if page_size - u32::from(reserved) < 480 || first[21..24] != [64, 32, 32] {
        return Err("the header of the first page is damaged".into());
    }
    let pages = u32_at(first, 28);
    let current = pages != 0 && first[24..28] == first[92..96];
    Ok((
        Header {
            page_size,
            reserved,
            freelist: u32_at(first, 32),
            freelist_pages: u32_at(first, 36),
            schema_format: u32_at(first, 44),
            largest_root: u32_at(first, 52),
            encoding: u32_at(first, 56),
            user_version: u32_at(first, 60) as i32,
            incremental_vacuum: u32_at(first, 64) != 0,
            application_id: u32_at(first, 68) as i32,
        },
        current.then_some(pages),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_that_claims_endless_pages_is_refused() {
        let folder = std::env::temp_dir().join(format!("store-pages-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (database, log) = (folder.join("x.db"), folder.join("x.db-wal"));
        let conn = rusqlite::Connection::open(&database).unwrap();
        conn.execute_batch("PRAGMA page_size = 512; CREATE TABLE x (y)")
            .unwrap();
        drop(conn);
        let mut opened = Vec::new();
        for last in [3, u32::MAX] {
            std::fs::write(&log, wal::written(512, &[(last, last)])).unwrap();
            let database = Source::open(&database).unwrap();
            opened.push(Pages::open(database, &log, Vec::new()).unwrap());
        }
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(opened[0].as_ref().map(Pages::held).ok(), Some(3));
        assert!(opened[1].is_err());
    }
}
