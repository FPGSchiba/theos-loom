//! The guard at the one entry for git and untrusted files (spec P05 §10.7 point 2, H7, decision
//! 0058): once a worker's container has started, Loom never runs `git` on that clone on the host
//! and never reads a file from it.
//!
//! Every worker's clone lives under `<data_dir>/runs/`. [`register`] names that **runs root**; the
//! [`crate::runner::Runner`] calls it once, when it is made. From then on:
//!
//! - every git command [`crate::git`] builds is checked by [`check_git`] before it can be started,
//!   and refused with [`crate::git::GitError::WorkerClone`] when anything in it resolves under a
//!   runs root;
//! - [`crate::jsonl`]'s readers refuse a file under a runs root ([`refused`]).
//!
//! The one way past it is [`crate::UnstartedClone::git`] (and the clone that makes it), which exist
//! only until the worker starts. Inside a container no runs root is registered, so the worker's own
//! git on `/work` is never refused.
//!
//! **What counts as "resolves under the runs root".** Every path is made absolute (against git's
//! working directory, or the process's when git gets none) and canonicalised, so a symlinked
//! folder, `..` and, on Windows, `\\?\` prefixes, 8.3 short names and letter case don't matter. A
//! path that does not exist yet is resolved through its longest existing ancestor, the rest added
//! lexically. Checked are:
//! - git's working directory (or the process's);
//! - **every argument**, whole: this covers `-C <dir>`, `--git-dir <dir>`, `--work-tree <dir>` and
//!   any positional path (a clone's source or target, a fetched repository, a bundle). No argument is
//!   skipped as "not a path": the guard does not know git's grammar, so it resolves each word, which
//!   costs a stat or two per argument and can only refuse words that land under the runs root;
//! - the part of an argument after its first `=`: `--git-dir=<dir>`, `--work-tree=<dir>`,
//!   `include.path=<file>` (also as the value after `-c`), `--reference=<dir>`;
//! - a `file://` URL, as the path it names (`url`'s own parser);
//! - the values of the `GIT_*` variables a caller hands git explicitly (`GIT_INDEX_FILE`, ...).
//!
//! Not covered (left to the reviews, directive 4): paths git reads from stdin or from a file, and
//! paths git finds by itself in configuration the host owns.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The runs roots registered in this process. A process normally has one; tests may make several
/// runners with data dirs of their own, so this is a list, and registering twice is harmless.
static ROOTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Names `runs_root` (`<data_dir>/runs`) as a folder of worker's clones: from now on no git of
/// [`crate::git`] and no read of [`crate::jsonl`] may touch anything under it. It need not exist
/// yet.
pub(crate) fn register(runs_root: &Path) {
    let root = std::path::absolute(runs_root).unwrap_or_else(|_| runs_root.to_owned());
    let mut roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner);
    if !roots.contains(&root) {
        roots.push(root);
    }
}

/// The registered runs roots, resolved now (a root made after its registration resolves too).
fn roots() -> Vec<PathBuf> {
    let roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    roots.iter().map(|root| resolve(root)).collect()
}

/// The path, of those named by a git command, that resolves under a runs root; `None` when the
/// command may run. `cwd` is git's working directory (the process's when `None`); `env` the
/// variables the caller hands git besides the inherited allowlist.
pub(crate) fn check_git(
    cwd: Option<&Path>,
    args: &[&OsStr],
    env: &[(&OsStr, &OsStr)],
) -> Option<PathBuf> {
    let roots = roots();
    if roots.is_empty() {
        return None;
    }
    let process_dir = std::env::current_dir().unwrap_or_default();
    let base = match cwd {
        Some(cwd) => process_dir.join(cwd),
        None => process_dir,
    };
    let under = |candidate: &Path| {
        let path = resolve(&base.join(candidate));
        roots.iter().any(|root| inside(&path, root))
    };
    if under(Path::new("")) {
        return Some(base);
    }
    let named = args.iter().copied().chain(
        env.iter()
            .filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
            .map(|(_, value)| *value),
    );
    for word in named {
        for candidate in candidates(word) {
            if under(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// The runs root `path` lies under, when it does: a file [`crate::jsonl`] must not read.
pub(crate) fn refused(path: &Path) -> Option<PathBuf> {
    let roots = roots();
    if roots.is_empty() {
        return None;
    }
    let base = std::env::current_dir().unwrap_or_default();
    let path = resolve(&base.join(path));
    roots.into_iter().find(|root| inside(&path, root))
}

/// The paths one argument may name: itself, the part after its first `=`, and each of those as a
/// `file://` URL's path.
fn candidates(word: &OsStr) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if word.is_empty() {
        return out;
    }
    out.push(PathBuf::from(word));
    let text = word.to_string_lossy();
    let mut texts = vec![text.as_ref()];
    if let Some((_, value)) = text.split_once('=')
        && !value.is_empty()
    {
        out.push(PathBuf::from(value));
        texts.push(value);
    }
    for text in texts {
        if text.len() > 7
            && text[..7].eq_ignore_ascii_case("file://")
            && let Ok(url) = url::Url::parse(text)
            && let Ok(path) = url.to_file_path()
        {
            out.push(path);
        }
    }
    out
}

/// `path` (absolute) with every symlink, `.` and `..` resolved as the system does: canonicalised
/// when it exists, else its longest existing ancestor canonicalised and the rest added lexically.
fn resolve(path: &Path) -> PathBuf {
    let parts: Vec<Component<'_>> = path.components().collect();
    for end in (1..=parts.len()).rev() {
        let prefix: PathBuf = parts[..end].iter().collect();
        if let Ok(mut out) = std::fs::canonicalize(&prefix) {
            for part in &parts[end..] {
                match part {
                    Component::ParentDir => {
                        out.pop();
                    }
                    Component::Normal(name) => out.push(name),
                    Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                }
            }
            return out;
        }
    }
    path.to_owned()
}

/// Whether `path` is `root` or lies under it, both resolved. Letter case is ignored on Windows,
/// whose file systems ignore it.
fn inside(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let fold = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        fold(path).starts_with(fold(root))
    } else {
        path.starts_with(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os<'a>(words: &'a [&'a str]) -> Vec<&'a OsStr> {
        words.iter().map(OsStr::new).collect()
    }

    /// A data dir with a registered runs root and a clone in it.
    fn layout() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let data = tempfile::tempdir().expect("tempdir");
        let root = data.path().join("runs");
        let work = root.join("r1").join("work");
        std::fs::create_dir_all(&work).expect("mkdir");
        register(&root);
        (data, root, work)
    }

    #[test]
    fn a_working_directory_under_the_root_is_refused_and_one_outside_is_not() {
        let (data, root, work) = layout();
        assert!(check_git(Some(&work), &os(&["status"]), &[]).is_some());
        assert!(check_git(Some(&root), &os(&["status"]), &[]).is_some());
        let mirror = data.path().join("mirrors");
        std::fs::create_dir_all(&mirror).expect("mkdir");
        assert_eq!(check_git(Some(&mirror), &os(&["status"]), &[]), None);
    }

    #[test]
    fn every_form_of_a_path_argument_is_refused() {
        let (data, _root, work) = layout();
        let w = work.to_string_lossy().into_owned();
        let url = url::Url::from_file_path(&work).expect("url").to_string();
        let forms: Vec<Vec<String>> = vec![
            vec!["-C".into(), w.clone(), "status".into()],
            vec![format!("--git-dir={w}/.git"), "log".into()],
            vec!["--git-dir".into(), format!("{w}/.git"), "log".into()],
            vec![format!("--work-tree={w}"), "status".into()],
            vec![
                "-c".into(),
                format!("include.path={w}/.git/config"),
                "log".into(),
            ],
            vec![
                "clone".into(),
                "--".into(),
                "src".into(),
                format!("{w}/new"),
            ],
            vec!["fetch".into(), url.clone()],
            vec![format!("--reference={url}")],
            // `..` that climbs back in.
            vec!["fetch".into(), format!("{w}/../work")],
        ];
        let outside = data.path().join("inspect");
        std::fs::create_dir_all(&outside).expect("mkdir");
        for form in forms {
            let args: Vec<&OsStr> = form.iter().map(OsStr::new).collect();
            assert!(
                check_git(Some(&outside), &args, &[]).is_some(),
                "not refused: {form:?}"
            );
        }
        let relative = os(&["fetch", "../runs/r1/work"]);
        assert!(check_git(Some(&outside), &relative, &[]).is_some());
        assert_eq!(
            check_git(
                Some(&outside),
                &os(&["log", "--oneline", "HEAD", "-n", "1"]),
                &[]
            ),
            None
        );
    }

    #[test]
    fn a_git_variable_naming_the_root_is_refused() {
        let (data, _root, work) = layout();
        let index = work.join(".git").join("index");
        let env = [(OsStr::new("GIT_INDEX_FILE"), index.as_os_str())];
        assert!(check_git(Some(data.path()), &os(&["write-tree"]), &env).is_some());
        let other = [(OsStr::new("LOOM_X"), index.as_os_str())];
        assert_eq!(
            check_git(Some(data.path()), &os(&["write-tree"]), &other),
            None
        );
    }

    #[test]
    fn a_path_that_does_not_exist_yet_is_resolved_through_its_ancestors() {
        let data = tempfile::tempdir().expect("tempdir");
        let root = data.path().join("later").join("runs");
        register(&root);
        let target = root.join("r9").join("work");
        assert!(check_git(None, &[target.as_os_str()], &[]).is_some());
        std::fs::create_dir_all(&target).expect("mkdir");
        assert!(check_git(Some(&target), &[], &[]).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_into_the_root_is_refused() {
        let (data, _root, work) = layout();
        let link = data.path().join("innocent");
        std::os::unix::fs::symlink(&work, &link).expect("symlink");
        assert!(check_git(Some(&link), &os(&["status"]), &[]).is_some());
        let arg = link.join(".git");
        assert!(check_git(None, &[OsStr::new("--git-dir"), arg.as_os_str()], &[]).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn letter_case_and_verbatim_prefixes_do_not_hide_the_root() {
        let (_data, _root, work) = layout();
        let upper = PathBuf::from(work.to_string_lossy().to_uppercase());
        assert!(check_git(Some(&upper), &[], &[]).is_some());
        let verbatim = std::fs::canonicalize(&work).expect("canonical");
        assert!(verbatim.to_string_lossy().starts_with(r"\\?\"));
        assert!(check_git(Some(&verbatim), &[], &[]).is_some());
    }

    #[test]
    fn a_file_under_the_root_is_refused_for_reading() {
        let (data, root, work) = layout();
        let log = work.join(".git").join("loom").join("dispatches.jsonl");
        assert!(refused(&log).is_some_and(|r| inside(&r, &resolve(&root))));
        assert_eq!(refused(&data.path().join("captures").join("x.jsonl")), None);
    }
}
