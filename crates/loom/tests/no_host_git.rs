//! The source check of decision 0058 (spec P05 §10.7 point 3, H7): Loom starts processes only in
//! the modules listed in [`ALLOWED`], each with why. Every other `Command::new` in the workspace's
//! production code (std's or tokio's: the text is the same) fails this test, so a new host `git`
//! on a worker's clone, or any other program, cannot slip in beside the guarded entry
//! `loom_run::git`.
//!
//! What is scanned, and what is not:
//! - every `.rs` file of the workspace, except `target/`, hidden folders (`.git`, `.worktrees`),
//!   `node_modules/` and `xtask/` (the developer's tool, never part of the server, and a protected
//!   path that Jann reviews);
//! - production code only: test code may start what it likes. Skipped are the crates' `tests/`,
//!   `examples/` and `benches/` folders, a `tests.rs` file that its parent declares as
//!   `#[cfg(test)] mod tests;`, and a file's `#[cfg(test)] mod …` block, which clippy's
//!   `items_after_test_module` keeps at the end of the file;
//! - the text `Command::new(`. A spawn through a renamed import (`use … Command as C`) is not
//!   matched: deliberate evasion is left to the reviews (directive 4).
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

use std::path::{Path, PathBuf};

/// The files that may start a process, each with why.
const ALLOWED: &[(&str, &str)] = &[
    (
        "crates/loom-run/src/git.rs",
        "the one entry for git: guarded against the runs root, with a cleared environment",
    ),
    (
        "crates/loom/src/github.rs",
        "`gh`, always with `--repo`, in Loom's own folder, with a cleared environment (§10.1)",
    ),
    (
        "crates/loom/src/capture_cmd.rs",
        "`loom kit capture`: git inside the capture sandbox, on the worker's own clone (§10.2)",
    ),
    (
        "crates/loom-run/src/capture/local.rs",
        "the local capturer runs `loom kit capture` as a process: the stand-in for the sandbox (§10.8)",
    ),
    (
        "crates/loom-run/src/podman.rs",
        "the Podman wrapper: every container (worker, proxy, capture) starts here",
    ),
    (
        "crates/loom-run/src/launcher/local.rs",
        "the local launcher starts the worker's CLI as a process (P03 R-p)",
    ),
    (
        "crates/loom-run/src/check/gh.rs",
        "`gh pr view` for the role checks inside the worker's container (§10.6)",
    ),
    (
        "crates/loom-gate/src/secrets.rs",
        "gitleaks on a tree Loom exported into its own folder (P06)",
    ),
];

/// The workspace's root: two levels above this crate.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("the workspace root")
}

/// Every `.rs` file under `dir` that the check scans, as paths relative to `root` with `/`.
fn sources(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let entries = std::fs::read_dir(dir).expect("a readable folder");
    for entry in entries {
        let entry = entry.expect("an entry");
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().expect("a file type");
        let relative = path
            .strip_prefix(root)
            .expect("under the root")
            .to_string_lossy()
            .replace('\\', "/");
        if kind.is_dir() {
            let skipped = name.starts_with('.')
                || ["target", "node_modules"].contains(&name.as_str())
                || relative == "xtask"
                || is_test_folder(&relative);
            if !skipped {
                sources(root, &path, out);
            }
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
        {
            out.push(relative);
        }
    }
}

/// `crates/<crate>/{tests,examples,benches}`: test code.
fn is_test_folder(relative: &str) -> bool {
    let parts: Vec<&str> = relative.split('/').collect();
    matches!(
        parts.as_slice(),
        ["crates", _, "tests" | "examples" | "benches"]
    )
}

/// `text` without its `#[cfg(test)] mod …` block (from that line to the end of the file).
fn production(text: &str) -> &str {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let test_module = lines
            .peek()
            .is_some_and(|next| next.trim_start().starts_with("mod "));
        if line.trim() == "#[cfg(test)]" && test_module {
            return &text[..offset];
        }
        offset += line.len();
    }
    text
}

/// Whether `relative` is a `tests.rs` that its parent module declares as `#[cfg(test)] mod tests;`.
fn is_test_module(root: &Path, relative: &str) -> bool {
    let Some(folder) = relative.strip_suffix("/tests.rs") else {
        return false;
    };
    let parents = [
        format!("{folder}/mod.rs"),
        format!("{folder}.rs"),
        format!("{folder}/lib.rs"),
        format!("{folder}/main.rs"),
    ];
    parents.iter().any(|parent| {
        std::fs::read_to_string(root.join(parent)).is_ok_and(|text| {
            text.replace("\r\n", "\n")
                .contains("#[cfg(test)]\nmod tests;")
        })
    })
}

/// The production files that start a process.
fn spawning(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    sources(root, root, &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|relative| !is_test_module(root, relative))
        .filter(|relative| {
            let text = std::fs::read_to_string(root.join(relative)).expect("a readable source");
            let text = text.replace("\r\n", "\n");
            production(&text).contains("Command::new(")
        })
        .collect()
}

// AC: TU-05.1
#[test]
fn only_the_allowed_modules_start_processes() {
    let root = workspace();
    let found = spawning(&root);
    let stray: Vec<&String> = found
        .iter()
        .filter(|file| !ALLOWED.iter().any(|(allowed, _)| allowed == file))
        .collect();
    assert!(
        stray.is_empty(),
        "these files start processes outside the allowlist (spec §10.7 point 3); git goes \
         through `loom_run::git`: {stray:?}"
    );
    let stale: Vec<&str> = ALLOWED
        .iter()
        .map(|(allowed, _)| *allowed)
        .filter(|allowed| !found.iter().any(|file| file == allowed))
        .collect();
    assert!(
        stale.is_empty(),
        "allowed files that start nothing (remove them from the list): {stale:?}"
    );
}

#[test]
fn the_scan_sees_production_code_and_skips_test_code() {
    let root = workspace();
    let mut files = Vec::new();
    sources(&root, &root, &mut files);
    assert!(files.iter().any(|f| f == "crates/loom-run/src/git.rs"));
    assert!(!files.iter().any(|f| f.starts_with("crates/loom/tests/")));
    assert!(!files.iter().any(|f| f.starts_with("xtask/")));
    assert!(is_test_module(
        &root,
        "crates/loom-run/src/dispatch/tests.rs"
    ));
    let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    Command::new(\"git\");\n}\n";
    assert_eq!(production(text), "fn a() {}\n");
    let impl_only = "#[cfg(test)]\nimpl A {}\nfn b() { Command::new(\"x\"); }\n";
    assert_eq!(production(impl_only), impl_only);
}
