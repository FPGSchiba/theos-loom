//! Writes every file a commit tracks into a folder, byte for byte (R10 scans the folder; Loom's
//! slicer finish and verdict read a captured snapshot there).
//!
//! The files are read as git objects (`git ls-tree`, then `git cat-file`), never through
//! `git archive` or a checkout: `.gitattributes` (`export-ignore`, `export-subst`, `eol`,
//! `working-tree-encoding`, filters) can neither leave a file out nor change its bytes. A
//! symbolic link is written as a file holding its target; a submodule has no files here.
//!
//! The tree may be a worker's (spec P05 §10.10 H5), so the export is capped: the entry count and
//! the blobs' sizes (`cat-file --batch-check`) are checked against [`ExportCaps`] before anything
//! is written, the blobs are streamed from one `cat-file --batch` into their files instead of being
//! held in memory, and git runs under a data-memory cap (`loom_run::git::capped_command`) and the
//! caps' time. Every git goes through `loom_run::git`.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use loom_run::git::{self, Bound, Bounded, Caps, Input};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::checkout::{Checkout, check_rev};
use crate::GateError;

/// The most data memory the git of an export may hold.
const EXPORT_DATA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The most bytes one entry of a listing takes: its mode, type, id and a path git allows.
const MAX_ENTRY_BYTES: u64 = 4096 + 128;
/// The longest header line of `cat-file --batch` that is read: `<id> blob <size>`.
const MAX_HEADER: u64 = 256;

/// The caps of one export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportCaps {
    /// The most bytes all exported files may hold together.
    pub max_bytes: u64,
    /// The most files the tree may hold.
    pub max_entries: usize,
    /// How long the whole export may take.
    pub time: Duration,
}

impl Default for ExportCaps {
    /// 1 GiB in at most 100 000 files, within 300 s.
    fn default() -> Self {
        Self {
            max_bytes: 1024 * 1024 * 1024,
            max_entries: 100_000,
            time: Duration::from_secs(300),
        }
    }
}

impl ExportCaps {
    /// The caps git itself runs under.
    fn git(&self) -> Caps {
        Caps {
            time: self.time,
            data_bytes: EXPORT_DATA_BYTES,
        }
    }
}

/// One file of the tree: its blob and its repo-relative path.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    id: String,
    path: String,
}

impl Checkout {
    /// Writes every file `commit` tracks into `into`, with the bytes git stores, whatever the
    /// repository's `.gitattributes` say, within `caps`.
    ///
    /// # Errors
    /// What the tree itself causes: [`GateError::TooLarge`] when it holds more files or bytes than
    /// `caps` allow (nothing is written then),
    /// [`GateError::BadPath`] for a tracked path that is not a relative path inside `into` or is too
    /// long for this file system, [`GateError::PathClash`] when two tracked paths are one file on
    /// it. [`GateError::OutOfTime`] when it takes longer than `caps.time`, which a slow host causes
    /// too. Any other [`GateError`] when git fails or a file can't be written.
    pub async fn export_tree(
        &self,
        commit: &str,
        into: &Path,
        caps: ExportCaps,
    ) -> Result<(), GateError> {
        check_rev(commit)?;
        let listing = self.listing(commit, caps).await?;
        let entries = parse_listing(&listing)?;
        if entries.is_empty() {
            return Ok(());
        }
        let sizes = self.sizes(&entries, caps).await?;
        let total = sizes
            .iter()
            .fold(0u64, |sum, size| sum.saturating_add(*size));
        if total > caps.max_bytes {
            return Err(GateError::TooLarge(format!(
                "{total} bytes, the cap is {}",
                caps.max_bytes
            )));
        }
        let targets = entries
            .iter()
            .map(|e| target_path(into, &e.path))
            .collect::<Result<Vec<_>, _>>()?;
        tokio::time::timeout(caps.time, self.stream(&entries, &sizes, &targets, caps))
            .await
            .map_err(|_| {
                GateError::OutOfTime(format!("the export did not end within {:?}", caps.time))
            })?
    }

    /// The recursive listing of `commit`'s tree (`ls-tree -r -z`), read as it comes and cut off past
    /// `caps.max_entries` entries: a tree that reuses one subtree many times lists as billions of
    /// paths from a few KiB, and is [`GateError::TooLarge`] after the first entries past the cap.
    async fn listing(&self, commit: &str, caps: ExportCaps) -> Result<Vec<u8>, GateError> {
        let args = ["ls-tree", "-r", "-z", "--full-tree", commit, "--"].map(OsStr::new);
        let bound = Bound {
            records: caps.max_entries,
            bytes: (caps.max_entries as u64 + 1).saturating_mul(MAX_ENTRY_BYTES),
            separator: 0,
        };
        let too_many =
            || GateError::TooLarge(format!("more than {} files, the cap", caps.max_entries));
        match git::run_capped_bounded(Some(self.path()), &args, caps.git(), bound).await {
            Ok(Bounded::Complete(listing)) => Ok(listing),
            Ok(Bounded::Over) => Err(too_many()),
            Err(git::GitError::TimedOut { limit, .. }) => Err(GateError::OutOfTime(format!(
                "its listing did not end within {limit:?}"
            ))),
            Err(other) => Err(other.into()),
        }
    }

    /// The size of each entry's blob, from `cat-file --batch-check`, in the entries' order.
    async fn sizes(&self, entries: &[Entry], caps: ExportCaps) -> Result<Vec<u64>, GateError> {
        let input = id_lines(entries);
        let out = git::run_capped_with(
            Some(self.path()),
            &[
                OsStr::new("cat-file"),
                OsStr::new("--batch-check=%(objectname) %(objecttype) %(objectsize)"),
            ],
            Input {
                env: &[],
                stdin: Some(input.as_bytes()),
            },
            caps.git(),
        )
        .await
        .map_err(|error| match error {
            git::GitError::TimedOut { limit, .. } => {
                GateError::OutOfTime(format!("counting its files did not end within {limit:?}"))
            }
            other => other.into(),
        })?;
        let text = String::from_utf8_lossy(&out);
        let mut lines = text.lines();
        entries
            .iter()
            .map(|entry| {
                let line = lines
                    .next()
                    .ok_or_else(|| bad_check(format!("no line for `{}`", entry.id)))?;
                parse_check(line, &entry.id)
            })
            .collect()
    }

    /// Streams every blob from one `cat-file --batch` into its file.
    async fn stream(
        &self,
        entries: &[Entry],
        sizes: &[u64],
        targets: &[PathBuf],
        caps: ExportCaps,
    ) -> Result<(), GateError> {
        let args = [OsStr::new("cat-file"), OsStr::new("--batch")];
        let mut child = git::capped_command(Some(self.path()), &args, caps.git())?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(io(Path::new("git cat-file --batch")))?;
        let input = id_lines(entries);
        let stdin = child.stdin.take();
        let write = async move {
            if let Some(mut stdin) = stdin {
                // A write that fails is git quitting early; its exit status says why.
                let _ = stdin.write_all(input.as_bytes()).await;
            }
        };
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| bad_output("git gave no stdout".to_owned()))?;
        let stderr = child.stderr.take();
        let read = async move {
            let mut reader = BufReader::new(stdout);
            for ((entry, size), target) in entries.iter().zip(sizes).zip(targets) {
                make_parent(target, &entry.path).await?;
                let mut file = create_new(target, &entry.path).await?;
                copy_blob(&mut reader, &entry.id, *size, &mut file, target).await?;
            }
            Ok::<(), GateError>(())
        };
        let mut errors = Vec::new();
        let drain = async {
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_end(&mut errors).await;
            }
        };
        let ((), copied, ()) = tokio::join!(write, read, drain);
        if copied.is_err() {
            // Nothing more is read: git is not left blocked on a full pipe.
            let _ = child.start_kill();
        }
        let status = child
            .wait()
            .await
            .map_err(io(Path::new("git cat-file --batch")))?;
        copied?;
        if status.success() {
            Ok(())
        } else {
            Err(bad_output(format!(
                "exit {status}: {}",
                String::from_utf8_lossy(&errors).trim()
            )))
        }
    }
}

/// The ids of `entries`, one per line, for `cat-file`'s stdin.
fn id_lines(entries: &[Entry]) -> String {
    let mut input = String::new();
    for entry in entries {
        input.push_str(&entry.id);
        input.push('\n');
    }
    input
}

/// The size in one `cat-file --batch-check` line, which must be the blob `id`.
fn parse_check(line: &str, id: &str) -> Result<u64, GateError> {
    let mut fields = line.split(' ');
    match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some(got), Some("blob"), Some(size), None) if got == id => size
            .parse()
            .map_err(|_| bad_check(format!("line `{line}`"))),
        _ => Err(bad_check(format!("line `{line}` for `{id}`"))),
    }
}

/// Copies the next object of `cat-file --batch` output from `reader` into `file`, streamed: it
/// must be the blob `id` of `size` bytes, `<id> SP blob SP <size> LF <content> LF`.
async fn copy_blob<R, W>(
    reader: &mut R,
    id: &str,
    size: u64,
    file: &mut W,
    target: &Path,
) -> Result<(), GateError>
where
    R: AsyncBufReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut header = Vec::new();
    (&mut *reader)
        .take(MAX_HEADER)
        .read_until(b'\n', &mut header)
        .await
        .map_err(io(Path::new("git cat-file --batch")))?;
    let line = String::from_utf8_lossy(&header);
    if line != format!("{id} blob {size}\n") {
        return Err(bad_output(format!(
            "header `{}` for `{id}`",
            line.trim_end()
        )));
    }
    let copied = tokio::io::copy(&mut (&mut *reader).take(size), file)
        .await
        .map_err(io(target))?;
    if copied != size {
        return Err(bad_output(format!("`{id}` is cut short")));
    }
    file.flush().await.map_err(io(target))?;
    let mut end = [0u8; 1];
    let read = reader
        .read(&mut end)
        .await
        .map_err(io(Path::new("git cat-file --batch")))?;
    if read != 1 || end[0] != b'\n' {
        return Err(bad_output(format!("`{id}` is cut short")));
    }
    Ok(())
}

/// Makes the folders `target` goes in. Where case does not count, a file `A` and a folder `a/`
/// are one name: that is a [`GateError::PathClash`] of `path`, like two files.
async fn make_parent(target: &Path, path: &str) -> Result<(), GateError> {
    let Some(parent) = target.parent() else {
        return Ok(());
    };
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotADirectory => {
                GateError::PathClash {
                    path: path.to_owned(),
                }
            }
            std::io::ErrorKind::InvalidFilename => bad_path(path),
            _ => io(parent)(source),
        })
}

/// Makes `target`, a file that must not exist yet: on a file system that folds case,
/// `Config.env` after `config.env` would overwrite it and leave one unscanned.
async fn create_new(target: &Path, path: &str) -> Result<tokio::fs::File, GateError> {
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .await
        .map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists => GateError::PathClash {
                path: path.to_owned(),
            },
            std::io::ErrorKind::InvalidFilename => bad_path(path),
            _ => io(target)(source),
        })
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
            return Err(bad_path(path));
        }
        target.push(part);
    }
    Ok(target)
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> GateError + '_ {
    move |source| GateError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn bad_path(path: &str) -> GateError {
    GateError::BadPath {
        path: path.to_owned(),
    }
}

fn bad_listing(detail: String) -> GateError {
    GateError::Output {
        command: "git ls-tree".to_owned(),
        detail,
    }
}

fn bad_check(detail: String) -> GateError {
    GateError::Output {
        command: "git cat-file --batch-check".to_owned(),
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

    #[test]
    fn a_check_line_gives_the_blob_s_size() {
        assert_eq!(parse_check("aaa blob 12", "aaa").expect("size"), 12);
        assert!(parse_check("aaa tree 12", "aaa").is_err());
        assert!(parse_check("bbb blob 12", "aaa").is_err());
        assert!(parse_check("aaa missing", "aaa").is_err());
        assert!(parse_check("aaa blob x", "aaa").is_err());
    }

    // AC: TU-06.2
    #[tokio::test]
    async fn a_batch_is_streamed_object_by_object() {
        let batch: &[u8] = b"aaa blob 3\nx\ny\nbbb blob 0\n\n";
        // A reader that hands out one byte at a time: the copy streams, it never needs it all.
        let mut reader = BufReader::with_capacity(1, batch);
        let mut first = Vec::new();
        copy_blob(&mut reader, "aaa", 3, &mut first, Path::new("a"))
            .await
            .expect("first");
        assert_eq!(first, b"x\ny");
        let mut second = Vec::new();
        copy_blob(&mut reader, "bbb", 0, &mut second, Path::new("b"))
            .await
            .expect("second");
        assert_eq!(second, b"");

        for (bad, id, size) in [
            (&b"aaa missing\n"[..], "aaa", 3),
            (b"aaa blob 9\nshort\n", "aaa", 9),
            (b"bbb blob 1\nx\n", "aaa", 1),
            (b"aaa blob 1\nxy", "aaa", 1),
            (b"aaa blob 2\nx", "aaa", 2),
        ] {
            let mut reader = BufReader::new(bad);
            let mut out = Vec::new();
            assert!(
                copy_blob(&mut reader, id, size, &mut out, Path::new("x"))
                    .await
                    .is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    // AC: TU-06.2
    #[tokio::test]
    async fn a_file_already_written_is_a_clash_not_overwritten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("config.env");
        let mut file = create_new(&first, "config.env").await.expect("first");
        file.write_all(b"one").await.expect("write");
        file.flush().await.expect("flush");
        drop(file);
        let error = create_new(&first, "config.env").await.expect_err("clash");
        assert!(
            matches!(&error, GateError::PathClash { path } if path == "config.env"),
            "{error}"
        );
        assert_eq!(std::fs::read(&first).expect("read"), b"one");

        // Where case does not count, `Config.env` is the same file; where it does, both stay.
        let second = dir.path().join("Config.env");
        let folds_case = second.exists();
        match create_new(&second, "Config.env").await {
            Err(GateError::PathClash { .. }) => assert!(folds_case),
            Ok(mut file) => {
                assert!(!folds_case);
                file.write_all(b"two").await.expect("write");
                file.flush().await.expect("flush");
                drop(file);
                assert_eq!(std::fs::read(&first).expect("read"), b"one");
                assert_eq!(std::fs::read(&second).expect("read"), b"two");
            }
            Err(other) => panic!("{other}"),
        }
    }

    #[tokio::test]
    async fn a_file_where_a_folder_goes_is_a_clash() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a"), "file").expect("file");
        let clash = make_parent(&dir.path().join("a").join("x"), "a/x").await;
        assert!(
            matches!(&clash, Err(GateError::PathClash { path }) if path == "a/x"),
            "{clash:?}"
        );
        make_parent(&dir.path().join("b").join("x"), "b/x")
            .await
            .expect("a new folder");
        assert!(dir.path().join("b").is_dir());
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
