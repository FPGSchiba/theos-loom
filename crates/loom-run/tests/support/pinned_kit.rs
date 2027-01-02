//! The pinned workflow kit, fetched from GitHub once per test binary (decision 0014).
//!
//! `crates/loom-run/tests/fixtures/kit.toml` names the repository and the ref. [`pinned_kit`] runs
//! `Kit::prepare` on it into a directory that lives as long as the process (it sits under the
//! target directory, which `cargo clean` removes); [`full_clone`] makes a clone with the whole
//! history, which the upstream-diff test needs.
#![cfg(test)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use loom_run::config::{KitRef, RunConfig};
use loom_run::git_auth::GitAuth;
use loom_run::kit::Kit;

/// The pin, as `fixtures/kit.toml` holds it.
pub fn pin() -> KitRef {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kit.toml");
    let text = std::fs::read_to_string(&path).expect("read kit.toml");
    let table: toml::Table = toml::from_str(&text).expect("kit.toml is TOML");
    let field = |name: &str| {
        table
            .get(name)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("kit.toml has no string `{name}`"))
            .to_owned()
    };
    KitRef {
        repository: field("repository"),
        version: field("version"),
    }
}

/// A scratch directory of this process, under the target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// The pinned kit, prepared through `Kit::prepare` once per test binary.
pub fn pinned_kit() -> &'static Kit {
    static KIT: OnceLock<Kit> = OnceLock::new();
    KIT.get_or_init(|| {
        let data_dir = scratch("pinned-kit");
        let config = RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'img'\nproxy_image = 'proxy'\n",
            data_dir.display()
        ))
        .expect("config parses");
        let pin = pin();
        // `Kit::prepare` is async; a runtime of its own keeps the callers synchronous and works
        // whether or not the calling test has a runtime.
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("runtime")
                        .block_on(Kit::prepare(&config, &pin, &GitAuth::ambient()))
                })
                .join()
                .expect("prepare thread")
        })
        .unwrap_or_else(|e| panic!("preparing the pinned kit {pin:?}: {e}"))
    })
}

/// A full clone (all history and tags) of the pin, checked out at its ref.
pub fn full_clone() -> &'static Path {
    static CLONE: OnceLock<PathBuf> = OnceLock::new();
    CLONE.get_or_init(|| {
        let pin = pin();
        let dir = scratch("full-clone").join("kit");
        let out = Command::new("git")
            .args([
                "clone",
                "--quiet",
                "--branch",
                &pin.version,
                &pin.repository,
            ])
            .arg(&dir)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "cloning {pin:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dir
    })
}

/// Runs `git` in `dir`, returns stdout; `Err` carries the exit status for ancestry checks.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .output()
        .expect("git runs");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// True for `MAJOR.MINOR.PATCH` with plain numbers: no pre-release, no build, no leading zeros.
pub fn is_plain_semver(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (*p == "0" || !p.starts_with('0'))
        })
}
