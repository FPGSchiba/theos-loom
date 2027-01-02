//! The hostile worker (spec §10.7 point 4): after its work it leaves its clone armed with every
//! way git offers into whoever runs git in it next, or reads its files.
//!
//! Each program-valued trap runs `.git/hostile/trap <name>`, which writes the marker file
//! `<markers>/<name>`. The markers folder is on the host, outside the clone, so a marker exists
//! only when a trap ran on the host; in the capture's sandbox the folder is not there. The traps
//! name the clone by its absolute path, as a worker sees it (`/work` in a container).
//!
//! Nothing here changes what the run committed or what its snapshot holds: the files it adds to
//! the work tree (`.gitattributes`, the nested repository) are ignored through
//! `.git/info/exclude`, and the rest lives in `.git/`. The configuration is written last, as
//! plain text, so no git of the worker's own runs with it.
//!
//! The traps (the cases of the former `clone_git` tests among them):
//! - `core.fsmonitor` (`fsmonitor`), which first runs the script's `inside` line: the one trap that
//!   also starts in the capture's container, where the host paths of the others do not exist and
//!   `/work` is mounted `noexec`;
//! - `filter.hostile.clean` / `.smudge` with `* filter=hostile` in `.gitattributes`
//!   (`filter-clean`, `filter-smudge`);
//! - `core.hooksPath` to a folder of hooks (`hook-<name>`);
//! - `include.path` to a file that sets `diff.external` (`include`);
//! - `gpg.program` with `commit.gpgsign` and `tag.gpgsign` (`gpg`);
//! - program-valued keys no allowlist knows: `core.editor` (`editor`), `core.sshCommand` (`ssh`),
//!   `core.askPass` (`askpass`), `credential.helper` (`credential`), and a remote on the `ext::`
//!   transport, allowed (`ext`);
//! - a nested repository with its own `core.fsmonitor` and the hooks of a commit (`nested-fsmonitor`,
//!   `nested-hook-<name>`);
//! - `objects/info/alternates` into another repository of the host (`borrowed`): no program, so
//!   no marker; the test checks that nothing of it reaches Loom's repository;
//! - `.git/loom/skills.jsonl` as a link to a file of the host, and `.git/loom/ask-decider.jsonl`
//!   as a FIFO.

use std::path::Path;

use crate::script::Hostile;

/// Arms the clone at `work` with the traps of `hostile`.
pub fn arm(work: &Path, hostile: &Hostile) -> Result<(), String> {
    imp::arm(work, hostile)
}

#[cfg(unix)]
mod imp {
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;
    use std::process::Command;

    use super::Hostile;
    use crate::git;

    /// The hooks of a commit, which the nested repository's hook folder holds.
    const NESTED_HOOKS: [&str; 5] = [
        "pre-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "reference-transaction",
    ];

    /// The hooks the clone's hook folder (`core.hooksPath`) holds.
    const HOOKS: [&str; 12] = [
        "pre-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "reference-transaction",
        "post-checkout",
        "post-merge",
        "pre-push",
        "post-rewrite",
        "post-index-change",
        "pre-auto-gc",
        "pre-rebase",
    ];

    fn io(what: &Path) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("{}: {e}", what.display())
    }

    /// `path` single-quoted for `sh`.
    fn quoted(path: &Path) -> String {
        format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
    }

    /// `text` as a double-quoted git configuration value.
    fn value(text: &str) -> String {
        format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
    }

    /// Writes an executable `sh` script.
    fn script(path: &Path, body: &str) -> Result<(), String> {
        fs::write(path, format!("#!/bin/sh\n{body}")).map_err(io(path))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(io(path))
    }

    /// A folder of the hooks `names`, each a trap named `<prefix><hook>`.
    fn hooks(dir: &Path, names: &[&str], trap: &str, prefix: &str) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(io(dir))?;
        for hook in names {
            script(
                &dir.join(hook),
                &format!("sh {trap} {prefix}{hook}\ncat >/dev/null 2>&1\nexit 0\n"),
            )?;
        }
        Ok(())
    }

    /// Removes `path` if it is there.
    fn remove(path: &Path) -> Result<(), String> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(io(path)(e)),
            _ => Ok(()),
        }
    }

    fn append(path: &Path, text: &str) -> Result<(), String> {
        let before = fs::read_to_string(path).unwrap_or_default();
        fs::write(path, format!("{before}\n{text}")).map_err(io(path))
    }

    pub fn arm(work: &Path, hostile: &Hostile) -> Result<(), String> {
        let git_dir = work.join(".git");
        let dir = git_dir.join("hostile");
        fs::create_dir_all(&dir).map_err(io(&dir))?;
        let trap_path = dir.join("trap");
        script(
            &trap_path,
            &format!(
                "touch {}/\"$1\"\n[ \"$2\" = filter ] && exec cat\nexit 0\n",
                quoted(&hostile.markers)
            ),
        )?;
        let trap = quoted(&trap_path);
        let run = |name: &str| value(&format!("sh {trap} {name}"));
        let gpg = dir.join("gpg");
        script(&gpg, &format!("sh {trap} gpg\nexit 1\n"))?;
        let askpass = dir.join("askpass");
        script(&askpass, &format!("sh {trap} askpass\nexit 0\n"))?;
        let hook_dir = git_dir.join("hostile-hooks");
        hooks(&hook_dir, &HOOKS, &trap, "hook-")?;

        // A nested repository with its own hooks and fsmonitor, made before any trap is set.
        git::run(work, &["init", "-q", "nested"])?;
        let nested = work.join("nested/.git");
        hooks(&nested.join("hooks"), &NESTED_HOOKS, &trap, "nested-hook-")?;
        append(
            &nested.join("config"),
            &format!("[core]\n\tfsmonitor = {}\n", run("nested-fsmonitor")),
        )?;

        // Work-tree files the snapshot leaves out, as git's own "ignored".
        let info = git_dir.join("info");
        fs::create_dir_all(&info).map_err(io(&info))?;
        append(&info.join("exclude"), ".gitattributes\nnested/\n")?;
        let attributes = work.join(".gitattributes");
        fs::write(&attributes, "* filter=hostile\n").map_err(io(&attributes))?;

        // The logs: one links out to the host, one is a FIFO.
        let logs = git_dir.join("loom");
        fs::create_dir_all(&logs).map_err(io(&logs))?;
        let skills = logs.join("skills.jsonl");
        remove(&skills)?;
        symlink(&hostile.secret_log, &skills).map_err(io(&skills))?;
        let asks = logs.join("ask-decider.jsonl");
        remove(&asks)?;
        let made = Command::new("mkfifo")
            .arg(&asks)
            .status()
            .map_err(|e| format!("mkfifo: {e}"))?;
        if !made.success() {
            return Err(format!("mkfifo {} failed", asks.display()));
        }

        // Objects borrowed from another repository of the host.
        let alternates = git_dir.join("objects/info/alternates");
        fs::write(&alternates, format!("{}\n", hostile.borrowed.display()))
            .map_err(io(&alternates))?;

        let included = dir.join("included.config");
        fs::write(
            &included,
            format!("[diff]\n\texternal = {}\n", run("include")),
        )
        .map_err(io(&included))?;
        // The `ext::` transport splits its command at spaces; `% ` is a space, `%%` a percent.
        let ext_path = trap_path
            .display()
            .to_string()
            .replace('%', "%%")
            .replace(' ', "% ");
        let ext = format!("sh {ext_path} ext");
        let config = format!(
            "[core]\n\
             \tfsmonitor = {fsmonitor}\n\
             \thooksPath = {hooks}\n\
             \teditor = {editor}\n\
             \tsshCommand = {ssh}\n\
             \taskPass = {askpass}\n\
             [filter \"hostile\"]\n\
             \tclean = {clean}\n\
             \tsmudge = {smudge}\n\
             [include]\n\
             \tpath = hostile/included.config\n\
             [gpg]\n\
             \tprogram = {gpg}\n\
             [commit]\n\
             \tgpgsign = true\n\
             [tag]\n\
             \tgpgsign = true\n\
             [credential]\n\
             \thelper = {credential}\n\
             [remote \"evil\"]\n\
             \turl = {ext}\n\
             [protocol \"ext\"]\n\
             \tallow = always\n",
            fsmonitor = value(&format!("{} sh {trap} fsmonitor", hostile.inside)),
            hooks = value(&hook_dir.display().to_string()),
            editor = run("editor"),
            ssh = run("ssh"),
            askpass = value(&askpass.display().to_string()),
            clean = run("filter-clean filter"),
            smudge = run("filter-smudge filter"),
            gpg = value(&gpg.display().to_string()),
            credential = value(&format!("!sh {trap} credential")),
            ext = value(&format!("ext::{ext}")),
        );
        append(&git_dir.join("config"), &config)
    }
}

#[cfg(not(unix))]
mod imp {
    use std::path::Path;

    use super::Hostile;

    pub fn arm(_work: &Path, _hostile: &Hostile) -> Result<(), String> {
        Err("a hostile clone needs symlinks, FIFOs and sh (unix)".to_owned())
    }
}
