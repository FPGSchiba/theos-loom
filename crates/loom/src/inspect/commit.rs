//! Loom's own commit of one folder of an export, made in the inspection repository (spec P05
//! §10.4, §10.10 H11): how the slicer's finish commits the keys it gave.
//!
//! The export is a folder of Loom's where a run's snapshot was written (`export_tree`) and then
//! changed by Loom (`keys::assign`). Only the files of one folder are taken from it, and only as
//! bytes: each is written as a blob with `hash-object -w --no-filters` (no `.gitattributes` of
//! the export can change it: no `eol`, `ident` or `working-tree-encoding`), and put into an index
//! that is read from head (`read-tree`) in a temporary `GIT_INDEX_FILE`, with
//! `update-index --index-info`. A file of the folder that the export no longer has is removed from
//! that index. Every other entry stays head's, byte for byte and mode for mode. The tree is
//! written with `write-tree` and committed with `commit-tree -p <head>`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use loom_core::run::RunId;
use loom_run::git::Input;

use super::{InspectError, InspectRepo};

/// The object name git's index takes for "remove this path".
const NO_OBJECT: &str = "0000000000000000000000000000000000000000";

/// The ref that holds a run's commit made by Loom, until the run's refs are dropped.
#[must_use]
pub fn made_ref(run: RunId) -> String {
    format!("refs/runs/{run}/made")
}

/// A commit Loom makes on top of a run's head from one folder of an export.
#[derive(Debug, Clone)]
pub struct FolderCommit<'a> {
    /// The run, whose [`made_ref`] holds the commit.
    pub run: RunId,
    /// The commit the new one goes on: the run's head.
    pub head: &'a str,
    /// The export: a folder with the snapshot's files, as Loom changed them.
    pub export: &'a Path,
    /// The repo-relative folder whose files are taken from the export.
    pub folder: &'a str,
    /// The message's paragraphs (title, trailer).
    pub message: &'a [&'a str],
    /// The author and committer, `(name, email)`; git's own when `None`.
    pub identity: Option<(&'a str, &'a str)>,
}

impl InspectRepo {
    /// Commits the export's files of `commit.folder` on top of `commit.head` and returns the new
    /// commit, which [`made_ref`] holds; `commit.head` itself when the folder is as head has it.
    /// Asked again for a run, it returns the commit it made when that has the same content on the
    /// same head: a finish that is repeated pushes the commit it may have pushed already, never a
    /// sibling of it that the branch would refuse.
    ///
    /// # Errors
    /// [`InspectError::Refused`] for a file name git's line-based input can't carry, or a folder at
    /// head that lists more files than [`super::MAX_LISTED`];
    /// [`InspectError::Io`] when the export can't be read; [`InspectError::Git`] when git fails.
    pub async fn commit_folder(&self, commit: &FolderCommit<'_>) -> Result<String, InspectError> {
        let folder = commit.folder.trim_end_matches('/');
        let files = files_under(commit.export, folder)?;
        let _guard = self.lock().await;
        let prefix = format!("{folder}/");
        let listing = self
            .listing(
                &["ls-tree", "-r", "-z", commit.head, "--", &prefix],
                0,
                "head's folder",
            )
            .await?;
        let at_head = parse_tree(&listing);
        let ids = self.write_blobs(commit.export, &files).await?;
        let mut lines = String::new();
        for (path, id) in files.iter().zip(&ids) {
            match at_head.iter().find(|e| &e.path == path) {
                Some(entry) if &entry.id == id => {}
                Some(entry) if entry.mode == "100755" => {
                    let _ = write!(lines, "100755 {id}\t{path}\0");
                }
                _ => {
                    let _ = write!(lines, "100644 {id}\t{path}\0");
                }
            }
        }
        for entry in at_head.iter().filter(|e| !files.contains(&e.path)) {
            let _ = write!(lines, "0 {NO_OBJECT}\t{}\0", entry.path);
        }
        if lines.is_empty() {
            return Ok(commit.head.to_owned());
        }
        let scratch = tempfile::tempdir().map_err(InspectError::io(
            "make a folder for an index",
            Path::new("."),
        ))?;
        let index = scratch.path().join("index");
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        let with_index = |stdin| Input { env: &env, stdin };
        self.git_with(&["read-tree", commit.head], with_index(None))
            .await?;
        self.git_with(
            &["update-index", "-z", "--index-info"],
            with_index(Some(lines.as_bytes())),
        )
        .await?;
        let tree = self.git_with(&["write-tree"], with_index(None)).await?;
        let tree = String::from_utf8_lossy(&tree).trim().to_owned();
        if let Some(made) = self.made_before(commit, &tree).await {
            return Ok(made);
        }
        let made = self.commit_tree(commit, &tree).await?;
        self.git(&["update-ref", &made_ref(commit.run), &made])
            .await?;
        Ok(made)
    }

    /// The commit [`made_ref`] holds for the run, when it is `tree` on `commit.head`.
    async fn made_before(&self, commit: &FolderCommit<'_>, tree: &str) -> Option<String> {
        let reference = format!("{}^{{commit}}", made_ref(commit.run));
        let made = self
            .git(&["rev-parse", "--verify", "--quiet", &reference])
            .await
            .ok()?;
        let has = self
            .git(&["show", "--no-patch", "--format=%T %P", &made])
            .await
            .ok()?;
        (has == format!("{tree} {}", commit.head)).then_some(made)
    }

    /// Writes each of `files` (repo-relative, under `export`) as a blob, with no filter.
    async fn write_blobs(
        &self,
        export: &Path,
        files: &[String],
    ) -> Result<Vec<String>, InspectError> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let mut paths = String::new();
        for file in files {
            let full = export.join(file);
            paths.push_str(&full.to_string_lossy());
            paths.push('\n');
        }
        let out = self
            .git_with(
                &["hash-object", "-w", "--no-filters", "--stdin-paths"],
                Input {
                    env: &[],
                    stdin: Some(paths.as_bytes()),
                },
            )
            .await?;
        let text = String::from_utf8_lossy(&out);
        let ids: Vec<String> = text.lines().map(str::to_owned).collect();
        if ids.len() == files.len() {
            Ok(ids)
        } else {
            Err(InspectError::Refused(format!(
                "git wrote {} blobs for {} files",
                ids.len(),
                files.len()
            )))
        }
    }

    /// `commit-tree <tree> -p <head>` with the commit's message and identity.
    async fn commit_tree(
        &self,
        commit: &FolderCommit<'_>,
        tree: &str,
    ) -> Result<String, InspectError> {
        let name;
        let email;
        let mut args: Vec<&str> = vec!["-c", "commit.gpgSign=false"];
        if let Some((who, mail)) = commit.identity {
            name = format!("user.name={who}");
            email = format!("user.email={mail}");
            args.extend(["-c", &name, "-c", &email]);
        }
        args.extend(["commit-tree", tree, "-p", commit.head]);
        for paragraph in commit.message {
            args.extend(["-m", paragraph]);
        }
        Ok(self.git(&args).await?)
    }
}

/// One entry of `ls-tree -r -z`.
#[derive(Debug, PartialEq, Eq)]
struct TreeEntry {
    mode: String,
    id: String,
    path: String,
}

/// The blobs of `ls-tree -r -z` output.
fn parse_tree(raw: &[u8]) -> Vec<TreeEntry> {
    String::from_utf8_lossy(raw)
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            let mut meta = meta.split(' ');
            match (meta.next(), meta.next(), meta.next()) {
                (Some(mode), Some("blob"), Some(id)) => Some(TreeEntry {
                    mode: mode.to_owned(),
                    id: id.to_owned(),
                    path: path.to_owned(),
                }),
                _ => None,
            }
        })
        .collect()
}

/// The regular files under `export/folder`, as repo-relative paths with `/`, sorted. A folder the
/// export does not have holds none.
fn files_under(export: &Path, folder: &str) -> Result<Vec<String>, InspectError> {
    let mut found = Vec::new();
    let mut todo: Vec<(PathBuf, String)> = vec![(export.join(folder), folder.to_owned())];
    while let Some((dir, rel)) = todo.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(InspectError::io("read", &dir)(e)),
        };
        for entry in entries {
            let entry = entry.map_err(InspectError::io("read", &dir))?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| {
                InspectError::Refused(format!("a file name in {rel} is not UTF-8"))
            })?;
            let path = format!("{rel}/{name}");
            if path.contains(['\n', '\0']) {
                return Err(InspectError::Refused(format!("the file name {path:?}")));
            }
            let kind = entry
                .file_type()
                .map_err(InspectError::io("read", &entry.path()))?;
            if kind.is_dir() {
                todo.push((entry.path(), path));
            } else if kind.is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_listing_keeps_blobs_with_their_modes() {
        let raw = b"100755 blob aaa\tt/run.sh\x00160000 commit bbb\tt/sub\x00100644 blob ccc\tt/a b.md\x00";
        let entries = parse_tree(raw);
        assert_eq!(
            entries,
            [
                TreeEntry {
                    mode: "100755".into(),
                    id: "aaa".into(),
                    path: "t/run.sh".into()
                },
                TreeEntry {
                    mode: "100644".into(),
                    id: "ccc".into(),
                    path: "t/a b.md".into()
                },
            ]
        );
    }

    // Names git's line-based input can't carry are refused, never mangled (Unix: such names
    // can't be made on Windows).
    #[cfg(unix)]
    #[test]
    fn a_file_name_with_a_newline_or_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("t")).expect("folder");
        std::fs::write(dir.path().join("t/a\nb.md"), "x").expect("newline");
        let newline = files_under(dir.path(), "t");
        assert!(
            matches!(&newline, Err(InspectError::Refused(why)) if why.contains("file name")),
            "{newline:?}"
        );
        let other = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(other.path().join("t")).expect("folder");
        let bad = std::ffi::OsStr::from_bytes(b"\xff.md");
        std::fs::write(other.path().join("t").join(bad), "x").expect("not utf-8");
        let not_utf8 = files_under(other.path(), "t");
        assert!(
            matches!(&not_utf8, Err(InspectError::Refused(why)) if why.contains("UTF-8")),
            "{not_utf8:?}"
        );
    }

    #[test]
    fn the_files_of_a_folder_are_listed_and_a_missing_folder_has_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("e/t/deep")).expect("dirs");
        std::fs::write(dir.path().join("e/t/a.md"), "a").expect("a");
        std::fs::write(dir.path().join("e/t/deep/b.md"), "b").expect("b");
        std::fs::write(dir.path().join("e/other.md"), "o").expect("o");
        assert_eq!(
            files_under(dir.path(), "e/t").expect("listed"),
            ["e/t/a.md", "e/t/deep/b.md"]
        );
        assert_eq!(
            files_under(dir.path(), "nowhere").expect("none"),
            Vec::<String>::new()
        );
    }
}
