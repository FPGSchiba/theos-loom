//! How an inspection repository is made and how each open checks that it is still made so
//! (spec §10.3): worker data in it stays inert.

use std::ffi::OsStr;
use std::path::Path;

use loom_run::git;

use super::InspectError;

/// The config Loom sets in every inspection repository, checked on each open:
/// - fsck on every object that comes in (`transfer`, `fetch`, `receive`);
/// - no hooks (`core.hooksPath` names a path that can't hold any) and no fsmonitor;
/// - no attributes: none from a global file, and none from a tree (a bare repository reads them
///   from `HEAD`'s tree by default; `attr.tree` names the empty tree instead);
/// - automatic maintenance, should any git start it, runs attached and so under the
///   repository's lock ([`super::InspectRepo::lock`]); Loom's fetches start none.
pub(super) const CONFIG: [(&str, &str); 9] = [
    ("transfer.fsckObjects", "true"),
    ("fetch.fsckObjects", "true"),
    ("receive.fsckObjects", "true"),
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("core.attributesFile", "/dev/null"),
    ("attr.tree", EMPTY_TREE),
    ("gc.autoDetach", "false"),
    ("maintenance.autoDetach", "false"),
];

/// Git's empty tree, which every git knows without storing it.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Config sections an inspection repository never has: they would run a program (`filter`) or
/// pull in config from elsewhere (`include`, `includeIf`).
const FORBIDDEN_SECTIONS: [&str; 3] = ["filter.", "include.", "includeif."];

/// Files an inspection repository never has: alternates would read objects of another
/// repository, `info/attributes` would set attributes.
const FORBIDDEN_FILES: [&str; 3] = [
    "objects/info/alternates",
    "objects/info/http-alternates",
    "info/attributes",
];

/// Makes the bare repository `path`: no template (no sample hooks, no `info/`), then [`CONFIG`].
pub(super) async fn create(path: &Path) -> Result<(), InspectError> {
    let args = [
        "-c".as_ref(),
        "init.defaultBranch=main".as_ref(),
        "init".as_ref(),
        "--bare".as_ref(),
        "--quiet".as_ref(),
        "--template=".as_ref(),
        "--".as_ref(),
        path.as_os_str(),
    ];
    git::run(None, &args).await?;
    for (key, value) in CONFIG {
        let args = [
            "--git-dir".as_ref(),
            path.as_os_str(),
            "config".as_ref(),
            "--local".as_ref(),
            OsStr::new(key),
            OsStr::new(value),
        ];
        git::run(None, &args).await?;
    }
    Ok(())
}

/// Checks that `path` is still as [`create`] made it: every key of [`CONFIG`] has its value, no
/// key of [`FORBIDDEN_SECTIONS`] is set, and no file of [`FORBIDDEN_FILES`] exists.
///
/// # Errors
/// [`InspectError::Config`] naming what differs.
pub(super) async fn verify(path: &Path) -> Result<(), InspectError> {
    let listed = git::run(
        None,
        &[
            "--git-dir".as_ref(),
            path.as_os_str(),
            "config".as_ref(),
            "--local".as_ref(),
            "--list".as_ref(),
        ],
    )
    .await?;
    let entries: Vec<(String, &str)> = listed
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            (key.to_ascii_lowercase(), value)
        })
        .collect();
    for (key, value) in CONFIG {
        let wanted = key.to_ascii_lowercase();
        let values: Vec<&str> = entries
            .iter()
            .filter(|(k, _)| *k == wanted)
            .map(|(_, v)| *v)
            .collect();
        if values != [value] {
            return Err(InspectError::Config(format!(
                "{key} is {values:?}, not {value:?}"
            )));
        }
    }
    if let Some((key, _)) = entries
        .iter()
        .find(|(k, _)| FORBIDDEN_SECTIONS.iter().any(|s| k.starts_with(s)))
    {
        return Err(InspectError::Config(format!("{key} is set")));
    }
    for file in FORBIDDEN_FILES {
        if std::fs::symlink_metadata(path.join(file)).is_ok() {
            return Err(InspectError::Config(format!("{file} exists")));
        }
    }
    Ok(())
}
