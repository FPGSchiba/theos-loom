//! The JSON-lines logs a run's clone holds under its git directory (the dispatch log and the
//! ask-decider log): one writer, inside the container, and readers inside the container or in a
//! capture. On the host, a file under a registered runs root is never read (`clone_guard`).
//!
//! The clone is the worker's, so a log Loom reads is untrusted: it may be a symlink to a file
//! elsewhere on the host, a FIFO that would block the read for ever, a device, or very large.
//! [`read`] opens only a regular file, never through a symlink (`O_NOFOLLOW`, with `O_NONBLOCK` so
//! that a FIFO swapped in after the check cannot block the open; `rustix`), checks the opened
//! file's type, and reads at most [`MAX_BYTES`].

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The most a log may hold; a longer one is refused.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Appends one JSON line to the log at `path`, creating it and its directory on the first call.
///
/// # Errors
///
/// When the line cannot be serialised or the log cannot be written.
pub fn append(path: &Path, line: &impl Serialize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(line).map_err(io::Error::other)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Every non-empty line of the log at `path`, in order; a missing log is empty.
///
/// # Errors
///
/// When the log is not a regular file (a symlink, a FIFO, a device, a directory), is longer than
/// [`MAX_BYTES`], cannot be read, or holds a line that is not a `T`.
pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let Some(file) = open_regular(path)? else {
        return Ok(Vec::new());
    };
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is longer than {MAX_BYTES} bytes", path.display()),
        ));
    }
    parse(text.as_bytes())
}

/// Every non-empty line of `bytes`, each a `T`, in order: a log already read, such as the copy
/// in a capture.
///
/// # Errors
///
/// When `bytes` are not UTF-8 or a line is not a `T`.
pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<Vec<T>> {
    let text =
        std::str::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(io::Error::other))
        .collect()
}

/// A log copied up to a cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capped {
    /// The whole log.
    Whole(Vec<u8>),
    /// The first bytes of a log longer than the cap, cut after the last full line.
    Cut(Vec<u8>),
}

/// The bytes of the log at `path`, at most `cap` of them: a longer log is cut after its last full
/// line. `None` when the log does not exist. For copying a log without parsing it.
///
/// # Errors
///
/// When the log is not a regular file (a symlink, a FIFO, a device, a directory; the error is
/// `InvalidData`) or cannot be read.
pub fn read_capped(path: &Path, cap: u64) -> io::Result<Option<Capped>> {
    let Some(file) = open_regular(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= cap {
        return Ok(Some(Capped::Whole(bytes)));
    }
    bytes.truncate(usize::try_from(cap).unwrap_or(usize::MAX));
    let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    bytes.truncate(end);
    Ok(Some(Capped::Cut(bytes)))
}

/// Opens `path` for reading when it is a regular file; `None` when it does not exist. A file under
/// a registered runs root (a worker's clone on the host) is refused with `PermissionDenied`
/// (spec §10.7 point 2): Loom reads a run's logs from its capture, never from its clone.
fn open_regular(path: &Path) -> io::Result<Option<File>> {
    if let Some(root) = crate::clone_guard::refused(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is in a worker's clone (under {}), which Loom does not read",
                path.display(),
                root.display()
            ),
        ));
    }
    let not_regular = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", path.display()),
        )
    };
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Err(not_regular()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let file = open_no_follow(path).map_err(|e| {
        // A symlink swapped in after the check: `O_NOFOLLOW` refuses it.
        if e.raw_os_error() == Some(eloop()) {
            not_regular()
        } else {
            e
        }
    })?;
    // The file opened may differ from the one checked: check what was opened.
    if !file.metadata()?.file_type().is_file() {
        return Err(not_regular());
    }
    Ok(Some(file))
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(File::from(fd))
}

#[cfg(unix)]
fn eloop() -> i32 {
    rustix::io::Errno::LOOP.raw_os_error()
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> io::Result<File> {
    // No FIFOs here; the symlink check above and the opened file's type below hold.
    File::open(path)
}

#[cfg(not(unix))]
fn eloop() -> i32 {
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip_and_a_missing_log_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loom/log.jsonl");
        assert_eq!(read::<u32>(&path).unwrap(), Vec::<u32>::new());
        append(&path, &1u32).unwrap();
        append(&path, &2u32).unwrap();
        assert_eq!(read::<u32>(&path).unwrap(), vec![1, 2]);
    }

    #[test]
    fn a_log_longer_than_the_cap_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.jsonl");
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let err = read::<u32>(&path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
        assert!(err.to_string().contains("longer than"), "{err}");
    }

    #[test]
    fn a_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let err = read::<u32>(dir.path()).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }

    #[test]
    fn read_capped_cuts_at_the_last_full_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.jsonl");
        assert_eq!(read_capped(&path, 8).unwrap(), None);
        fs::write(
            &path, "1
2
3
",
        )
        .unwrap();
        assert_eq!(
            read_capped(&path, 6).unwrap(),
            Some(Capped::Whole(
                b"1
2
3
"
                .to_vec()
            ))
        );
        assert_eq!(
            read_capped(&path, 5).unwrap(),
            Some(Capped::Cut(
                b"1
2
"
                .to_vec()
            ))
        );
        assert_eq!(
            read_capped(&path, 1).unwrap(),
            Some(Capped::Cut(Vec::new()))
        );
        let err = read_capped(dir.path(), 5).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_refused_even_to_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret");
        fs::write(&target, "1\n").unwrap();
        let link = dir.path().join("log.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = read::<u32>(&link).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_blocking() {
        use rustix::fs::{CWD, FileType, Mode, mknodat};
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("log.jsonl");
        mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o600), 0).unwrap();
        let err = read::<u32>(&fifo).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn the_open_itself_refuses_a_symlink_and_a_fifo() {
        // What the open does when the path is swapped after the check.
        use rustix::fs::{CWD, FileType, Mode, mknodat};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret");
        fs::write(&target, "1\n").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = open_no_follow(&link).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(eloop()));
        let fifo = dir.path().join("fifo");
        mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o600), 0).unwrap();
        // Opened without blocking; its type is then checked.
        let file = open_no_follow(&fifo).unwrap();
        assert!(!file.metadata().unwrap().file_type().is_file());
    }
}
