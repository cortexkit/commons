//! Finds out where in its file system a directory really is.
//!
//! A bind mount gives a folder a second path that has nothing in common with the
//! first. Linux lists every mount with the folder of the file system that it
//! shows, so two paths can be translated into that file system and compared
//! there.

#![forbid(unsafe_code)]

use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// One line of `/proc/self/mountinfo`.
struct Mount {
    id: Vec<u8>,
    parent: Vec<u8>,
    device: Vec<u8>,
    /// The folder of the file system that is mounted.
    root: PathBuf,
    /// Where it is mounted.
    point: PathBuf,
    /// What was mounted, such as a partition or a server's folder.
    source: Vec<u8>,
}

/// A folder of one file system, whatever path leads to it.
struct Tree<'a> {
    mount: &'a Mount,
    folder: PathBuf,
}

/// Whether some file can be reached below both `a` and `b`, which must be
/// absolute and without links. Fails if `table`, the content of
/// `/proc/self/mountinfo`, can't settle that.
pub fn share_files(table: &[u8], a: &Path, b: &Path) -> io::Result<bool> {
    let mounts: Vec<Mount> = table
        .split(|byte| *byte == b'\n')
        .filter_map(parse)
        .collect();
    let mut comparable = true;
    let others = trees(&mounts, b)?;
    for one in trees(&mounts, a)? {
        for other in &others {
            if one.mount.device != other.mount.device {
                continue;
            }
            if one.mount.source != other.mount.source {
                // Two exports of one server can be the same file system, but
                // each is listed as if it began at `/`.
                comparable = false;
            } else if one.folder.starts_with(&other.folder) || other.folder.starts_with(&one.folder)
            {
                return Ok(true);
            }
        }
    }
    if comparable {
        Ok(false)
    } else {
        Err(io::Error::other(
            "they are on one file system, mounted from different sources",
        ))
    }
}

/// Everything that is visible at and below `path`: a folder of the file system it
/// is on, and whatever is mounted further down.
fn trees<'a>(mounts: &'a [Mount], path: &Path) -> io::Result<Vec<Tree<'a>>> {
    let unlisted = || io::Error::other("the mount they are on isn't listed");
    let mount = mount_of(mounts, path).ok_or_else(unlisted)?;
    let below = path.strip_prefix(&mount.point).map_err(io::Error::other)?;
    let mut trees = vec![Tree {
        mount,
        folder: mount.root.join(below),
    }];
    for mount in mounts {
        let visible = || mount_of(mounts, &mount.point).is_some_and(|top| top.id == mount.id);
        if mount.point != path && mount.point.starts_with(path) && visible() {
            trees.push(Tree {
                mount,
                folder: mount.root.clone(),
            });
        }
    }
    Ok(trees)
}

/// The mount that `path` is on. Goes from mount to mount as the kernel does: the
/// longest matching path alone could belong to a mount that a later one hides.
fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    let mut mount = mounts.iter().find(|mount| {
        let has_parent = |other: &Mount| other.id == mount.parent && other.id != mount.id;
        mount.point == Path::new("/") && !mounts.iter().any(has_parent)
    })?;
    while let Some(next) = mounts
        .iter()
        .filter(|next| {
            next.parent == mount.id && next.id != mount.id && path.starts_with(&next.point)
        })
        .min_by_key(|next| next.point.as_os_str().len())
    {
        mount = next;
    }
    Some(mount)
}

/// Fields as proc(5) lists them: id, parent, device, root, mount point, options,
/// any number of optional fields, `-`, type, source, options.
fn parse(line: &[u8]) -> Option<Mount> {
    let mut fields = line.split(|byte| *byte == b' ');
    let id = fields.next()?.to_vec();
    let parent = fields.next()?.to_vec();
    let device = fields.next()?.to_vec();
    let root = unescape(fields.next()?).into();
    let point = unescape(fields.next()?).into();
    fields.find(|field| *field == b"-")?;
    let source = fields.nth(1)?.to_vec();
    Some(Mount {
        id,
        parent,
        device,
        root,
        point,
        source,
    })
}

/// The kernel writes blanks, line ends and backslashes in paths as `\` and three
/// octal digits.
fn unescape(field: &[u8]) -> OsString {
    let mut path = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let code = after
            .get(..3)
            .and_then(|digits| u8::from_str_radix(OsStr::from_bytes(digits).to_str()?, 8).ok());
        match code {
            Some(code) if byte == b'\\' => {
                path.push(code);
                rest = &after[3..];
            }
            _ => path.push(byte),
        }
    }
    OsString::from_vec(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
21 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
30 21 8:1 /project/docs /shared-docs rw - ext4 /dev/sda1 rw
31 21 8:1 /project/two\\040words /two\\040words rw - ext4 /dev/sda1 rw
32 21 8:2 / /project/data rw - ext4 /dev/sdb1 rw
33 21 8:2 /old /old-data rw - ext4 /dev/sdb1 rw
34 21 8:1 /project /hidden/below rw - ext4 /dev/sda1 rw
35 21 0:40 / /hidden rw - tmpfs tmpfs rw
36 21 0:50 / /home rw - nfs4 server:/home rw
37 21 0:50 / /scratch rw - nfs4 server:/scratch rw
";

    fn share(a: &str, b: &str) -> io::Result<bool> {
        let there = share_files(TABLE.as_bytes(), Path::new(a), Path::new(b));
        let back = share_files(TABLE.as_bytes(), Path::new(b), Path::new(a));
        assert_eq!(there.as_ref().ok(), back.as_ref().ok(), "{a} {b}");
        there
    }

    #[test]
    fn a_folder_is_recognized_under_the_path_of_another_mount() {
        for (a, b) in [
            ("/project", "/shared-docs/notes"),
            ("/project", "/shared-docs"),
            ("/project/docs/notes", "/shared-docs"),
            ("/project", "/two words/new"),
            // Another disk that is mounted inside the project.
            ("/project", "/old-data/file"),
        ] {
            assert!(share(a, b).unwrap(), "{a} {b}");
        }
    }

    #[test]
    fn separate_folders_of_one_file_system_are_told_apart() {
        for (a, b) in [
            ("/project", "/project-copy"),
            ("/project/src", "/shared-docs/notes"),
            ("/elsewhere", "/old-data"),
            // The mount of the project below `/hidden` can't be reached: another
            // file system has been mounted over it.
            ("/project", "/hidden/below"),
            ("/home/a", "/home/b"),
        ] {
            assert!(!share(a, b).unwrap(), "{a} {b}");
        }
    }

    #[test]
    fn what_the_table_does_not_settle_is_an_error() {
        assert!(share("/home/project", "/scratch/work").is_err());
        assert!(share_files(b"", Path::new("/a"), Path::new("/b")).is_err());
    }
}
