use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;

use crate::{EntryBudget, ListError};

fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args(["--no-pager", "--work-tree=.", "-c", "core.fsmonitor=false"]);
    // Callers may themselves be running inside a different Git operation.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_OBJECT_DIRECTORY",
        "GIT_GRAFT_FILE",
        "GIT_SHALLOW_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    ] {
        command.env_remove(name);
    }
    // An ignore file in a partial clone may refer to a blob Git does not have.
    // Do not let reading it trigger a fetch or run a configured transport helper.
    command
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "");
    command
}

pub(crate) fn listed(root: &Path, budget: &mut EntryBudget) -> Result<Vec<Vec<u8>>, ListError> {
    const OPERATION: &str = "ls-files";
    let mut child = git(root)
        .args([
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| git_error(OPERATION, source))?;
    let mut stdout = BufReader::new(child.stdout.take().expect("ls-files stdout is piped"));
    let mut stderr = child.stderr.take().expect("ls-files stderr is piped");
    let (paths, status, errors) = thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).map(|_| bytes)
        });
        let paths = (|| {
            let mut paths = Vec::new();
            loop {
                let mut record = Vec::new();
                if stdout
                    .read_until(0, &mut record)
                    .map_err(|source| git_error(OPERATION, source))?
                    == 0
                {
                    return Ok(paths);
                }
                budget.examine()?;
                if record.pop() != Some(0) || record.is_empty() {
                    return Err(git_error(
                        OPERATION,
                        io::Error::new(io::ErrorKind::InvalidData, "invalid NUL-delimited path"),
                    ));
                }
                paths.push(record);
            }
        })();
        if paths.is_err() {
            // Stop Git if the entry limit was reached instead of draining its output.
            let _ = child.kill();
        }
        drop(stdout);
        (
            paths,
            child.wait(),
            reader.join().expect("Git error reader panicked"),
        )
    });
    let paths = paths?;
    let status = status.map_err(|source| git_error(OPERATION, source))?;
    let errors = errors.map_err(|source| git_error(OPERATION, source))?;
    if !status.success() {
        return Err(bad_exit(OPERATION, status, &errors));
    }
    Ok(paths)
}

pub(crate) fn ignored<'a>(
    root: &Path,
    paths: impl Iterator<Item = &'a [u8]> + Send,
) -> Result<HashSet<Vec<u8>>, ListError> {
    const OPERATION: &str = "check-ignore";
    let mut paths = paths.peekable();
    if paths.peek().is_none() {
        return Ok(HashSet::new());
    }
    let mut child = git(root)
        .args(["check-ignore", "--stdin", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| git_error(OPERATION, source))?;
    let mut stdin = child.stdin.take().expect("check-ignore stdin is piped");
    // Read output while writing input: either pipe can fill on a large list.
    let (output, write_result) = thread::scope(|scope| {
        let writer = scope.spawn(move || -> io::Result<()> {
            let mut input = io::BufWriter::new(&mut stdin);
            for path in paths {
                // The prefix keeps Git from treating a leading colon as pattern syntax.
                input.write_all(b"./")?;
                input.write_all(path)?;
                input.write_all(b"\0")?;
            }
            input.flush()
        });
        (
            child.wait_with_output(),
            writer.join().expect("Git input writer panicked"),
        )
    });
    let output = output.map_err(|source| git_error(OPERATION, source))?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(bad_exit(OPERATION, output.status, &output.stderr));
    }
    write_result.map_err(|source| git_error(OPERATION, source))?;
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| path.strip_prefix(b"./").map(<[u8]>::to_vec))
        .collect())
}

fn git_error(operation: &'static str, source: io::Error) -> ListError {
    ListError::Git { operation, source }
}

fn bad_exit(operation: &'static str, status: ExitStatus, stderr: &[u8]) -> ListError {
    git_error(
        operation,
        io::Error::other(format!(
            "{}: {}",
            status,
            String::from_utf8_lossy(stderr).trim_end()
        )),
    )
}
