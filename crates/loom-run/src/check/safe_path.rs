//! Brief paths, kept inside the work tree.

use std::path::{Component, Path, PathBuf};

use super::CheckError;

/// `work` joined with the brief's repo-relative `rel`.
///
/// Refused before the file system is touched when `rel` is absolute, has a root or drive, or has a
/// `..` component; refused after when the path exists and resolves (through links) outside `work`.
pub(super) fn inside(work: &Path, rel: &str) -> Result<PathBuf, CheckError> {
    let outside = || CheckError::OutsideWork {
        path: rel.to_owned(),
    };
    let path = Path::new(rel);
    let climbs = path.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    // `C:/x` is a plain relative path on Linux; it is still a drive path in a brief.
    let drive = rel.as_bytes().get(1) == Some(&b':');
    if path.is_absolute() || climbs || drive {
        return Err(outside());
    }
    let joined = work.join(path);
    if let (Ok(real), Ok(root)) = (joined.canonicalize(), work.canonicalize())
        && !real.starts_with(root)
    {
        return Err(outside());
    }
    Ok(joined)
}
