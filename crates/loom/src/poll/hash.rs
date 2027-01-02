//! The content hash of an item (spec P05 R-q): SHA-256 over the files that make up its content.

use std::fmt::Write as _;
use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

/// The hash of `files` (repo-relative paths) read under `root`: each file's path and bytes, in
/// path order, so that the set of files counts as much as what is in them.
///
/// # Errors
/// The first file that cannot be read.
pub(crate) fn content_hash(root: &Path, files: &[String]) -> io::Result<String> {
    content_and_names_hash(root, files, &[])
}

/// The hash of `files` as [`content_hash`] takes them, and of the set of `names` (repo-relative
/// paths) without their bytes: an epic's content is its own files and which stories it has, not
/// what the stories say (R-q).
///
/// # Errors
/// The first file that cannot be read.
pub(crate) fn content_and_names_hash(
    root: &Path,
    files: &[String],
    names: &[String],
) -> io::Result<String> {
    let mut sorted: Vec<&String> = files.iter().collect();
    sorted.sort();
    sorted.dedup();
    let mut hasher = Sha256::new();
    for path in sorted {
        let bytes = std::fs::read(root.join(path))
            .map_err(|e| io::Error::new(e.kind(), format!("cannot read {path}: {e}")))?;
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    let mut names: Vec<&String> = names.iter().collect();
    names.sort();
    names.dedup();
    for name in names {
        // A name is marked apart from a file, so the two never hash alike.
        hasher.update([1]);
        hasher.update(name.as_bytes());
        hasher.update([0]);
    }
    let mut out = String::with_capacity(64);
    for byte in &hasher.finalize() {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_of_files_and_their_bytes_both_count() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("a"), "one").expect("write");
        std::fs::write(tmp.path().join("b"), "two").expect("write");
        let one = |files: &[&str]| {
            let files: Vec<String> = files.iter().map(|s| (*s).to_owned()).collect();
            content_hash(tmp.path(), &files).expect("hash")
        };
        assert_eq!(
            one(&["a", "b"]),
            one(&["b", "a"]),
            "the order is not content"
        );
        assert_ne!(one(&["a"]), one(&["a", "b"]));
        assert_ne!(one(&["a"]), one(&["b"]));
        std::fs::write(tmp.path().join("a"), "other").expect("write");
        assert_ne!(one(&["a"]), {
            std::fs::write(tmp.path().join("a"), "one").expect("write");
            one(&["a"])
        });
        assert!(content_hash(tmp.path(), &["missing".to_owned()]).is_err());
    }

    #[test]
    fn names_count_by_the_set_and_not_by_their_bytes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("a"), "one").expect("write");
        std::fs::write(tmp.path().join("s1"), "story").expect("write");
        let hash = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
            content_and_names_hash(tmp.path(), &["a".to_owned()], &names).expect("hash")
        };
        let before = hash(&["s1", "s2"]);
        // A name's file may change, or not even exist: only the set counts.
        std::fs::write(tmp.path().join("s1"), "reworded").expect("write");
        assert_eq!(hash(&["s2", "s1"]), before);
        assert_ne!(hash(&["s1"]), before);
        assert_ne!(hash(&[]), before);
        assert_eq!(
            hash(&[]),
            content_hash(tmp.path(), &["a".to_owned()]).expect("hash")
        );
        // A file named as a name is not the same as the file itself.
        let as_file = content_hash(tmp.path(), &["a".to_owned(), "s1".to_owned()]).expect("hash");
        assert_ne!(hash(&["s1"]), as_file);
    }
}
