//! Loom's own copy of a capture's `run.bundle` (spec H1): git only ever reads the copy.
//!
//! A `run.bundle` that is a directory or a link would make `git fetch` use the local transport
//! and serve whatever repository the worker put there, with alternates into other repositories
//! (CVE-2022-39253 class). So the capture's file is opened through the capture folder's reader
//! (no link followed, a regular file), copied within its cap into a temporary file of Loom's, and
//! the copy must start with a v2 or v3 bundle header.

use std::io::{self, Read, Write};
use std::path::Path;

use loom_run::capture::{BUNDLE, Capture, CaptureError};
use tempfile::NamedTempFile;

use super::InspectError;

/// The first lines a bundle may start with: git's bundle formats 2 and 3.
const HEADERS: [&[u8]; 2] = [b"# v2 git bundle\n", b"# v3 git bundle\n"];

/// Copies the bundle of `capture`, at most `max_bytes` of it, into a new temporary file in
/// `scratch`, and checks its header. The file is removed when the returned value is dropped.
///
/// # Errors
/// [`InspectError::Bundle`] when the bundle is missing, a link, not a regular file, longer than
/// `max_bytes` or not a bundle; [`InspectError::Io`] when Loom's own copy fails.
pub(super) fn copy(
    capture: &Capture,
    scratch: &Path,
    max_bytes: u64,
) -> Result<NamedTempFile, InspectError> {
    let file = capture
        .open(BUNDLE)
        .map_err(|e| match e {
            // The disk's, not the capture's.
            CaptureError::Io { what, path, source } => InspectError::Io { what, path, source },
            other => InspectError::Bundle(other.to_string()),
        })?
        .ok_or_else(|| InspectError::Bundle(format!("{BUNDLE} is missing")))?;
    std::fs::create_dir_all(scratch).map_err(InspectError::io("create", scratch))?;
    let mut copy = NamedTempFile::new_in(scratch).map_err(InspectError::io("create", scratch))?;
    let copied = io::copy(&mut file.take(max_bytes.saturating_add(1)), &mut copy)
        .map_err(InspectError::io("copy into", copy.path()))?;
    if copied > max_bytes {
        return Err(InspectError::Bundle(format!(
            "{BUNDLE} holds more than {max_bytes} bytes"
        )));
    }
    copy.flush()
        .map_err(InspectError::io("write", copy.path()))?;
    check_header(copy.path())?;
    Ok(copy)
}

/// Checks that the file at `path` starts with one of [`HEADERS`].
fn check_header(path: &Path) -> Result<(), InspectError> {
    let longest = HEADERS.iter().map(|h| h.len()).max().unwrap_or(0);
    let mut start = Vec::with_capacity(longest);
    std::fs::File::open(path)
        .and_then(|f| {
            f.take(u64::try_from(longest).unwrap_or(u64::MAX))
                .read_to_end(&mut start)
        })
        .map_err(InspectError::io("read", path))?;
    if HEADERS.iter().any(|h| start.starts_with(h)) {
        Ok(())
    } else {
        Err(InspectError::Bundle(format!(
            "{BUNDLE} does not start with a v2 or v3 bundle header"
        )))
    }
}
