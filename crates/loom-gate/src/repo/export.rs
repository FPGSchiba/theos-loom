//! Writes every file a commit tracks into a folder, byte for byte (R10 scans the folder).
//!
//! The files are read as git objects (`git ls-tree`, then one `git cat-file --batch`), never
//! through `git archive` or a checkout: `.gitattributes` (`export-ignore`, `export-subst`, `eol`,
//! `working-tree-encoding`, filters) can neither leave a file out nor change its bytes. A
//! symbolic link is written as a file holding its target; a submodule has no files here.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::checkout::{Checkout, check_rev};
use crate::GateError;

/// One file of the tree: its blob and its repo-relative path.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    id: String,
    path: String,
}

impl Checkout {
    /// Writes every file `commit` tracks into `into`, with the bytes git stores, whatever the
    /// repository's `.gitattributes` say.
    ///
    /// # Errors
    /// [`GateError`] when git fails, a tracked path is not a relative path that stays inside
    /// `into`, two tracked paths are one file on this file system, or a file can't be written.
    pub async fn export_tree(&self, commit: &str, into: &Path) -> Result<(), GateError> {
        check_rev(commit)?;
        let listing = self
            .git_bytes(&["ls-tree", "-r", "-z", "--full-tree", commit, "--"])
            .await?;
        let entries = parse_listing(&listing)?;
        if entries.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        let batch = self.cat_blobs(&ids).await?;
        let mut rest = batch.as_slice();
        for entry in &entries {
            let (content, after) = next_blob(rest, &entry.id)?;
            rest = after;
            let target = target_path(into, &entry.path)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(io(parent))?;
            }
            write_new(&target, &entry.path, content)?;
        }
        Ok(())
    }

    /// The output of `git cat-file --batch` for `ids`, in their order.
    async fn cat_blobs(&self, ids: &[&str]) -> Result<Vec<u8>, GateError> {
        let mut child = Command::new("git")
            .args(["cat-file", "--batch"])
            .current_dir(self.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(io(Path::new("git cat-file --batch")))?;
        let mut input = ids.join("\n");
        input.push('\n');
        let stdin = child.stdin.take();
        let write = async move {
            if let Some(mut stdin) = stdin {
                // A write that fails is git quitting early; its exit status says why.
                let _ = stdin.write_all(input.as_bytes()).await;
            }
        };
        let ((), output) = tokio::join!(write, child.wait_with_output());
        let output = output.map_err(io(Path::new("git cat-file --batch")))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(bad_output(format!(
                "exit {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }
}

/// The blobs of `ls-tree -r -z` output: `<mode> SP <type> SP <id> TAB <path>` per entry. Other
/// types (a submodule's `commit`) are left out.
fn parse_listing(raw: &[u8]) -> Result<Vec<Entry>, GateError> {
    let text = String::from_utf8_lossy(raw);
    let mut entries = Vec::new();
    for entry in text.split('\0').filter(|e| !e.is_empty()) {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| bad_listing(format!("entry `{entry}`")))?;
        let mut meta = meta.split(' ');
        match (meta.next(), meta.next(), meta.next()) {
            (Some(_mode), Some("blob"), Some(id)) => entries.push(Entry {
                id: id.to_owned(),
                path: path.to_owned(),
            }),
            (Some(_mode), Some(_other), Some(_id)) => {}
            _ => return Err(bad_listing(format!("entry `{entry}`"))),
        }
    }
    Ok(entries)
}

/// The content of the next object of `cat-file --batch` output, which must be the blob `id`,
/// and the output after it: `<id> SP blob SP <size> LF <content> LF`.
fn next_blob<'a>(batch: &'a [u8], id: &str) -> Result<(&'a [u8], &'a [u8]), GateError> {
    let end = batch
        .iter()
        .position(|b| *b == b'\n')
        .ok_or_else(|| bad_output(format!("no header for `{id}`")))?;
    let header = String::from_utf8_lossy(&batch[..end]);
    let mut fields = header.split(' ');
    let size = match (fields.next(), fields.next(), fields.next()) {
        (Some(got), Some("blob"), Some(size)) if got == id => size
            .parse::<usize>()
            .map_err(|_| bad_output(format!("header `{header}`")))?,
        _ => return Err(bad_output(format!("header `{header}` for `{id}`"))),
    };
    let start = end + 1;
    let content = batch
        .get(start..start + size)
        .ok_or_else(|| bad_output(format!("`{id}` is cut short")))?;
    let rest = batch
        .get(start + size + 1..)
        .ok_or_else(|| bad_output(format!("`{id}` is cut short")))?;
    Ok((content, rest))
}

/// `path` under `into`, when every part of it is one plain folder or file name.
fn target_path(into: &Path, path: &str) -> Result<PathBuf, GateError> {
    let mut target = into.to_path_buf();
    for part in path.split('/') {
        let mut parts = Path::new(part).components();
        let plain = matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(name)), None) if name == part
        );
        // `\` separates and `:` names a drive or a stream on Windows.
        let windows_unsafe = cfg!(windows) && part.contains([':', '\\']);
        if !plain || windows_unsafe {
            return Err(bad_listing(format!(
                "the path `{path}` can't be written as a file"
            )));
        }
        target.push(part);
    }
    Ok(target)
}

/// Writes `content` to `target`, a file that must not exist yet: on a file system that folds
/// case, `Config.env` after `config.env` would overwrite it and leave one unscanned.
fn write_new(target: &Path, path: &str, content: &[u8]) -> Result<(), GateError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists => GateError::PathClash {
                path: path.to_owned(),
            },
            _ => io(target)(source),
        })?;
    file.write_all(content).map_err(io(target))
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> GateError + '_ {
    move |source| GateError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn bad_listing(detail: String) -> GateError {
    GateError::Output {
        command: "git ls-tree".to_owned(),
        detail,
    }
}

fn bad_output(detail: String) -> GateError {
    GateError::Output {
        command: "git cat-file --batch".to_owned(),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-06.2
    #[test]
    fn a_listing_keeps_blobs_and_leaves_submodules_out() {
        let raw =
            b"100644 blob aaa\ta b.txt\x00160000 commit bbb\tsub\x00120000 blob ccc\tlink\x00";
        let entries = parse_listing(raw).expect("parses");
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["a b.txt", "link"]);
        assert!(parse_listing(b"garbage\0").is_err());
    }

    // AC: TU-06.2
    #[test]
    fn a_batch_is_read_object_by_object() {
        let batch = b"aaa blob 3\nx\ny\nbbb blob 0\n\n";
        let (first, rest) = next_blob(batch, "aaa").expect("first");
        assert_eq!(first, b"x\ny");
        let (second, rest) = next_blob(rest, "bbb").expect("second");
        assert_eq!(second, b"");
        assert_eq!(rest, b"");
        assert!(next_blob(b"aaa missing\n", "aaa").is_err());
        assert!(next_blob(b"aaa blob 9\nshort\n", "aaa").is_err());
        assert!(
            next_blob(b"bbb blob 1\nx\n", "aaa").is_err(),
            "another object"
        );
    }

    // AC: TU-06.2
    #[test]
    fn a_file_already_written_is_a_clash_not_overwritten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("config.env");
        write_new(&first, "config.env", b"one").expect("first");
        let error = write_new(&first, "config.env", b"two").expect_err("clash");
        assert!(
            matches!(&error, GateError::PathClash { path } if path == "config.env"),
            "{error}"
        );
        assert_eq!(std::fs::read(&first).expect("read"), b"one");

        // Where case does not count, `Config.env` is the same file; where it does, both stay.
        let second = dir.path().join("Config.env");
        let folds_case = second.exists();
        match write_new(&second, "Config.env", b"two") {
            Err(GateError::PathClash { .. }) => assert!(folds_case),
            Ok(()) => {
                assert!(!folds_case);
                assert_eq!(std::fs::read(&first).expect("read"), b"one");
                assert_eq!(std::fs::read(&second).expect("read"), b"two");
            }
            Err(other) => panic!("{other}"),
        }
    }

    // AC: TU-06.2
    #[test]
    fn a_path_that_leaves_the_folder_is_refused() {
        let into = Path::new("out");
        assert_eq!(
            target_path(into, "a/b.txt").expect("plain"),
            Path::new("out").join("a").join("b.txt")
        );
        for bad in ["../x", "a/../../x", "/etc/passwd", "a//b", ".", "a/./b"] {
            assert!(target_path(into, bad).is_err(), "{bad}");
        }
    }
}
