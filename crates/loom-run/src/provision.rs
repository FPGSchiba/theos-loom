//! Provisioning `BMad`'s runtime scripts from the pinned kit into a planning copy (spec R-t).
//!
//! `BMad`'s skills run scripts from the project's `_bmad/` folder, which `bmad setup`
//! (`skills/core-tools/bmad/scripts/setup.py` in the kit) fills. [`provision`] copies the same
//! files, so the slicer runs the pinned kit's scripts and not whatever Jann last set up.
//!
//! What `setup.py` copies (source relative to the kit root, destination relative to the copy):
//!
//! 1. The shared runtime scripts, a fixed set named `SHARED_SCRIPTS` in `setup.py`:
//!    `skills/core-tools/bmad/scripts/<name>` to `_bmad/scripts/<name>` for `bmod_utils.py`,
//!    `config_utils.py`, `frontmatter.py`, `knowledge.py`, `list_templates.py`, `render_skill.py`,
//!    `resolve_config.py`, `resolve_customization.py`, `roster.py` and `setup_check.py`. The other
//!    files in that folder (the installer, authoring tools) stay in the skill.
//! 2. Each module's declared scripts, read from the kit's `bmod.toml` files. A module record
//!    (`[bmod]`, with `code`) lists `scripts = ["scripts/<path>"]` relative to its own folder; a
//!    member skill (`[skill]`, with `bmod = "bmod-<code>"`) lists the same relative to the skill.
//!    `<folder>/scripts/<path>` goes to `_bmad/<code>/scripts/<path>`. In the pinned kit that is
//!    `skills/method/bmod-method/scripts/tickets.py` to `_bmad/method/scripts/tickets.py`.
//!
//! Part 2 is read from the kit at run time (with the `toml` crate), so it follows the pinned kit;
//! part 1 is a constant here because `setup.py` keeps it as a Python constant. Config under
//! `_bmad/` (`config.toml`, `custom/`) is never read or written: only the files above are.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// The shared runtime scripts, as `setup.py` lists them (`SHARED_SCRIPTS`).
pub const SHARED_SCRIPTS: [&str; 10] = [
    "bmod_utils.py",
    "config_utils.py",
    "frontmatter.py",
    "knowledge.py",
    "list_templates.py",
    "render_skill.py",
    "resolve_config.py",
    "resolve_customization.py",
    "roster.py",
    "setup_check.py",
];
/// Where the shared scripts live in the kit.
const SHARED_SOURCE: &str = "skills/core-tools/bmad/scripts";
/// The manifest name of a module record and of a member skill.
const MANIFEST: &str = "bmod.toml";
/// The prefix of a member skill's `bmod` value, in front of the module code.
const MODULE_PREFIX: &str = "bmod-";

/// The kit's runtime could not be copied.
#[derive(Debug, Error)]
pub enum ProvisionError {
    /// A file the kit should hold is not there.
    #[error("the kit has no {}", .0.display())]
    Missing(PathBuf),
    /// A file operation failed.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file or folder the operation was on.
        path: PathBuf,
        /// What the operating system said.
        source: io::Error,
    },
    /// A `bmod.toml` is not valid or declares something unsafe.
    #[error("{}: {message}", path.display())]
    Manifest {
        /// The manifest.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
}

/// Copy the kit's `BMad` runtime scripts into `copy/_bmad/`, creating folders as needed.
///
/// Returns the files written, in a stable order. Files are byte-equal copies and are replaced when
/// they exist, so running it again changes nothing. Config under `_bmad/` is not touched.
///
/// # Errors
///
/// [`ProvisionError::Missing`] when a file the kit should hold is absent, [`ProvisionError::Io`]
/// when reading or writing fails, [`ProvisionError::Manifest`] when a `bmod.toml` is invalid.
pub fn provision(copy: &Path, kit: &Path) -> Result<Vec<PathBuf>, ProvisionError> {
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    let bmad = copy.join("_bmad");
    for name in SHARED_SCRIPTS {
        plan.push((
            kit.join(SHARED_SOURCE).join(name),
            bmad.join("scripts").join(name),
        ));
    }
    for (source, destination) in module_scripts(kit)? {
        plan.push((source, bmad.join(destination)));
    }
    let mut written = Vec::with_capacity(plan.len());
    for (source, destination) in plan {
        let bytes = fs::read(&source).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ProvisionError::Missing(source.clone()),
            _ => io_error(&source, e),
        })?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
        }
        fs::write(&destination, bytes).map_err(|e| io_error(&destination, e))?;
        written.push(destination);
    }
    Ok(written)
}

/// The scripts the kit's manifests declare: source file to destination under `_bmad/`.
fn module_scripts(kit: &Path) -> Result<BTreeMap<PathBuf, PathBuf>, ProvisionError> {
    let mut found = BTreeMap::new();
    for group in sorted_dirs(&kit.join("skills"))? {
        for folder in sorted_dirs(&group)? {
            let manifest = folder.join(MANIFEST);
            let text = match fs::read_to_string(&manifest) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_error(&manifest, e)),
            };
            let table: toml::Table = toml::from_str(&text).map_err(|e| bad(&manifest, &e))?;
            let Some((code, scripts)) = declared(&table, &manifest)? else {
                continue;
            };
            for script in scripts {
                let relative = safe_script(&script, &manifest)?;
                let destination = Path::new(&code).join(&relative);
                found.insert(folder.join(&relative), destination);
            }
        }
    }
    Ok(found)
}

/// The module code and `scripts` of a manifest, if it declares any scripts for a module.
fn declared(
    table: &toml::Table,
    manifest: &Path,
) -> Result<Option<(String, Vec<String>)>, ProvisionError> {
    let (code, section) = if let Some(bmod) = table.get("bmod").and_then(|v| v.as_table()) {
        let code = bmod.get("code").and_then(|v| v.as_str());
        (code.map(str::to_owned), bmod)
    } else if let Some(skill) = table.get("skill").and_then(|v| v.as_table()) {
        let module = skill.get("bmod").and_then(|v| v.as_str());
        let code = module.map(|m| m.strip_prefix(MODULE_PREFIX).unwrap_or(m).to_owned());
        (code, skill)
    } else {
        return Ok(None);
    };
    let Some(value) = section.get("scripts") else {
        return Ok(None);
    };
    let list = value
        .as_array()
        .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect())
        .ok_or_else(|| bad(manifest, &"`scripts` must be a list of strings"))?;
    let code = code
        .filter(|c| safe_name(c))
        .ok_or_else(|| bad(manifest, &"no safe module code for the declared scripts"))?;
    Ok(Some((code, list)))
}

/// A declared script path: `scripts/<path>`, relative, with no `..`, `.` or backslash.
fn safe_script(entry: &str, manifest: &Path) -> Result<PathBuf, ProvisionError> {
    let parts: Vec<&str> = entry.split('/').collect();
    let ok = parts.len() >= 2
        && parts[0] == "scripts"
        && !entry.contains('\\')
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != "..");
    if !ok {
        return Err(bad(manifest, &format!("unsafe script path `{entry}`")));
    }
    Ok(parts.iter().collect())
}

/// A module code usable as a folder name under `_bmad/`, never one of the folders setup reserves.
fn safe_name(code: &str) -> bool {
    let reserved = ["_config", "custom", "modules", "scripts"];
    !code.is_empty()
        && !reserved.contains(&code.to_lowercase().as_str())
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The sub-folders of `dir`, sorted; none when `dir` does not exist.
fn sorted_dirs(dir: &Path) -> Result<Vec<PathBuf>, ProvisionError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(dir, e)),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| io_error(dir, e))?.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn io_error(path: &Path, source: io::Error) -> ProvisionError {
    ProvisionError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn bad(path: &Path, message: &dyn std::fmt::Display) -> ProvisionError {
    ProvisionError::Manifest {
        path: path.to_path_buf(),
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kit_with(manifest_path: &str, manifest: &str, scripts: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in SHARED_SCRIPTS {
            let p = dir.path().join(SHARED_SOURCE).join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, name).unwrap();
        }
        let m = dir.path().join(manifest_path);
        fs::create_dir_all(m.parent().unwrap()).unwrap();
        fs::write(&m, manifest).unwrap();
        for s in scripts {
            let p = m.parent().unwrap().join(s);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        }
        dir
    }

    #[test]
    fn member_skill_scripts_go_to_their_module() {
        let kit = kit_with(
            "skills/g/some-skill/bmod.toml",
            "[skill]\nbmod = \"bmod-mymod\"\nscripts = [\"scripts/a/b.py\"]\n",
            &["scripts/a/b.py"],
        );
        let copy = tempfile::tempdir().unwrap();
        let written = provision(copy.path(), kit.path()).unwrap();
        assert!(copy.path().join("_bmad/mymod/scripts/a/b.py").is_file());
        assert_eq!(written.len(), SHARED_SCRIPTS.len() + 1);
    }

    #[test]
    fn unsafe_script_paths_are_refused() {
        let kit = kit_with(
            "skills/g/bmod-x/bmod.toml",
            "[bmod]\ncode = \"x\"\nscripts = [\"scripts/../../evil.py\"]\n",
            &[],
        );
        let copy = tempfile::tempdir().unwrap();
        let err = provision(copy.path(), kit.path()).unwrap_err();
        assert!(matches!(err, ProvisionError::Manifest { .. }), "{err}");
    }
}
