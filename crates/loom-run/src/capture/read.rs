//! Reading a capture folder (spec §10.2, H3, H5): its size first, then `capture.json`.

use std::path::Path;

use loom_core::run::RunId;

use super::folder::Folder;
use super::limits::{MAX_ENTRIES, MAX_MANIFEST_BYTES};
use super::{BUNDLE, Capture, CaptureError, CaptureLimits, MANIFEST, Manifest, file_error};

/// Reads the capture folder `dir` of `run`, whose bundle was asked to start at `base`.
///
/// In this order: the folder's total size, walked without following links, must be within
/// [`CaptureLimits::max_total_bytes`] (H5) before anything is read; `capture.json` must be a
/// regular file within its cap, reached through no link (H3), and agree with the run
/// ([`Manifest::check`]); `run.bundle` must be a regular file within
/// [`CaptureLimits::max_bundle_bytes`]. The bundle's content is checked when it is fetched
/// (`loom::inspect`).
///
/// # Errors
/// [`CaptureError::Invalid`] for each of these that fails; [`CaptureError::Io`] when Loom's own
/// read fails.
pub fn read(
    dir: &Path,
    run: RunId,
    base: &str,
    limits: &CaptureLimits,
) -> Result<Capture, CaptureError> {
    let folder = Folder::open(dir).map_err(|source| file_error(dir, ".", source))?;
    folder
        .total_size(limits.max_total_bytes(), MAX_ENTRIES)
        .map_err(|source| file_error(dir, ".", source))?;
    let manifest = read_manifest(&folder, dir)?;
    manifest.check(run, base).map_err(CaptureError::Invalid)?;
    let bundle = folder
        .open_file(BUNDLE)
        .map_err(|source| file_error(dir, BUNDLE, source))?
        .ok_or_else(|| CaptureError::Invalid(format!("{BUNDLE} is missing")))?;
    let size = bundle
        .metadata()
        .map_err(|source| file_error(dir, BUNDLE, source))?
        .len();
    if size > limits.max_bundle_bytes {
        return Err(CaptureError::Invalid(format!(
            "{BUNDLE} holds {size} bytes, more than {}",
            limits.max_bundle_bytes
        )));
    }
    Ok(Capture {
        dir: dir.to_owned(),
        manifest,
    })
}

fn read_manifest(folder: &Folder, dir: &Path) -> Result<Manifest, CaptureError> {
    let file = folder
        .open_file(MANIFEST)
        .map_err(|source| file_error(dir, MANIFEST, source))?
        .ok_or_else(|| CaptureError::Invalid(format!("{MANIFEST} is missing")))?;
    let bytes = super::read_capped(file, MAX_MANIFEST_BYTES, MANIFEST)
        .map_err(|source| file_error(dir, MANIFEST, source))?
        .ok_or_else(|| {
            CaptureError::Invalid(format!(
                "{MANIFEST} is longer than {MAX_MANIFEST_BYTES} bytes"
            ))
        })?;
    serde_json::from_slice(&bytes).map_err(|e| CaptureError::Invalid(format!("{MANIFEST}: {e}")))
}
