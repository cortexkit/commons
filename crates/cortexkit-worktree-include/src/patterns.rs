use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::{is_link, ListError};

pub(crate) struct Patterns {
    matcher: Gitignore,
    /// The folders that patterns name literally, and whether one of these patterns
    /// can match something further down than directly in the folder.
    prefixes: BTreeMap<Vec<u8>, bool>,
}

impl Patterns {
    pub(crate) fn read(path: &Path) -> Result<Option<Self>, ListError> {
        let read_error = |source| ListError::Read {
            path: path.to_path_buf(),
            source,
        };
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A named pipe must not block the open before its file type is checked.
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let mut file = match options.open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(read_error(source)),
        };
        let metadata = file.metadata().map_err(read_error)?;
        if is_link(&metadata) || !metadata.is_file() {
            return Err(read_error(io::Error::other(
                "expected a regular, non-symlink file",
            )));
        }
        let mut content = Vec::new();
        file.read_to_end(&mut content).map_err(read_error)?;
        let mut builder = GitignoreBuilder::new(".");
        builder.allow_unclosed_class(false);
        let mut prefixes = BTreeMap::new();
        for (index, raw) in content.split(|byte| *byte == b'\n').enumerate() {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            let invalid = |message| ListError::InvalidLine {
                line_number: index + 1,
                line: String::from_utf8_lossy(raw).into_owned(),
                message,
            };
            let line = std::str::from_utf8(raw).map_err(|err| invalid(err.to_string()))?;
            let line = if index == 0 {
                line.strip_prefix('\u{feff}').unwrap_or(line)
            } else {
                line
            };
            if line.contains('\0') {
                return Err(invalid("NUL is not allowed".into()));
            }
            builder
                .add_line(None, line)
                .map_err(|err| invalid(err.to_string()))?;
            if let Some((prefix, deep)) = literal_prefix(line) {
                if !prefix.is_empty() {
                    *prefixes.entry(prefix.into_bytes()).or_insert(false) |= deep;
                }
            }
        }
        let matcher = builder
            .build()
            .map_err(|err| read_error(io::Error::other(err)))?;
        Ok((matcher.num_ignores() > 0).then_some(Self { matcher, prefixes }))
    }

    pub(crate) fn matches_leaf(&self, relative: &Path) -> bool {
        self.matcher
            .matched_path_or_any_parents(relative, false)
            .is_ignore()
    }

    pub(crate) fn reaches_into(&self, relative: &Path, directory: &[u8]) -> bool {
        if self.prefixes.contains_key(directory)
            || self
                .matcher
                .matched_path_or_any_parents(relative, true)
                .is_ignore()
        {
            return true;
        }
        if directory.iter().enumerate().any(|(index, &byte)| {
            byte == b'/' && self.prefixes.get(&directory[..index]) == Some(&true)
        }) {
            return true;
        }
        let mut below = directory.to_vec();
        below.push(b'/');
        self.prefixes
            .range(below.clone()..)
            .next()
            .is_some_and(|(prefix, _)| prefix.starts_with(&below))
    }
}

// Pruning must be conservative: only a root-relative pattern with plain
// leading components can exclude branches. The matcher decides eligibility.
// Also tells whether to look further down than directly below the prefix.
fn literal_prefix(line: &str) -> Option<(String, bool)> {
    if line.starts_with(['#', '!']) || line.trim_end().is_empty() {
        return None;
    }
    let line = if line.ends_with("\\ ") {
        line
    } else {
        line.trim_end()
    };
    let body = line.trim_end_matches('/');
    if !line.starts_with('/') && !body.contains('/') {
        return Some((String::new(), true));
    }
    let components: Vec<_> = body.strip_prefix('/').unwrap_or(body).split('/').collect();
    let names: Vec<_> = components
        .iter()
        .map_while(|component| literal_component(component))
        .collect();
    // If only the last component is a wildcard, as in `cache/*.txt`, it matches
    // names directly in the folder. A large `cache/build` next to them would only
    // use up the entry limit. The matcher itself recognizes a folder whose own
    // name matches.
    let deep = match components[names.len()..] {
        [last] => last.contains("**") || last.contains(['[', '{']),
        _ => true,
    };
    Some((names.join("/"), deep))
}

// The name a component stands for, or `None` if it can match several names.
// The matcher reads a backslash as "the next character stands for itself".
fn literal_component(component: &str) -> Option<String> {
    let mut name = String::new();
    let mut characters = component.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => name.push(characters.next()?),
            '*' | '?' | '[' | ']' | '{' | '}' => return None,
            _ => name.push(character),
        }
    }
    (!name.is_empty()).then_some(name)
}
