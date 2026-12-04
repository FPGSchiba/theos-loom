//! R9: the toolchain is pinned and the lockfile is committed, per ecosystem the repo has.

use std::sync::LazyLock;

use regex::Regex;

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, Reasons, RuleId, RuleResult};

/// Lockfiles of Node package managers.
const NODE_LOCKFILES: [&str; 3] = ["pnpm-lock.yaml", "package-lock.json", "yarn.lock"];
/// Files that pin Node by their content.
const NODE_PIN_FILES: [&str; 2] = [".nvmrc", ".node-version"];

/// `1.99.1`.
static VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| exact(r"\d+\.\d+\.\d+"));
/// `v22.14.0` or `22.14.0`.
static NODE_VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| exact(r"v?\d+\.\d+\.\d+"));
/// `pnpm@10.4.1`, optionally with a hash suffix.
static PACKAGE_MANAGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| exact(r"[A-Za-z][A-Za-z0-9._-]*@\d+\.\d+\.\d+(?:[-+][A-Za-z0-9._+-]*)?"));

/// The whole-string regex of `pattern`; `None` when it does not compile, which no value matches
/// (the tests would fail).
fn exact(pattern: &str) -> Option<Regex> {
    Regex::new(&format!("^(?:{pattern})$")).ok()
}

/// Whether `value` matches `pattern`.
fn is(pattern: &LazyLock<Option<Regex>>, value: &str) -> bool {
    pattern.as_ref().is_some_and(|re| re.is_match(value))
}

/// R9 Reproducible.
pub struct Reproducible;

impl AuditRule for Reproducible {
    fn id(&self) -> RuleId {
        RuleId::R9
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let mut reasons = Reasons::new();
            let mut ecosystems = 0;
            if input.has_file("Cargo.toml") {
                ecosystems += 1;
                rust(input, &mut reasons).await;
            }
            for package in node_packages(&input.files) {
                ecosystems += 1;
                node(input, &package, &mut reasons).await;
            }
            if ecosystems == 0 {
                return RuleResult::pass_with(self.id(), "no known ecosystem");
            }
            reasons.into_result(self.id())
        })
    }
}

/// A root `Cargo.toml`: a toolchain file pinned to a version, and a tracked `Cargo.lock`.
async fn rust(input: &AuditInput<'_>, reasons: &mut Reasons) {
    if !input.has_file("Cargo.lock") {
        reasons.push("Cargo.lock is not tracked by git".to_owned());
    }
    let Some(file) = ["rust-toolchain.toml", "rust-toolchain"]
        .into_iter()
        .find(|f| input.has_file(f))
    else {
        reasons.push(
            "there is no rust-toolchain.toml or rust-toolchain to pin the Rust toolchain"
                .to_owned(),
        );
        return;
    };
    let text = match input.read_text(file).await {
        Ok(Some(text)) => text,
        Ok(None) => return,
        Err(error) => {
            reasons.could_not_judge(error);
            return;
        }
    };
    match channel(file, &text) {
        Some(channel) if is(&VERSION, &channel) => {}
        Some(channel) => reasons.push(format!(
            "{file}: the channel `{channel}` is not a version such as `1.99.1`"
        )),
        None => reasons.push(format!("{file}: has no `toolchain.channel`")),
    }
}

/// The channel of a toolchain file: `[toolchain] channel` in TOML, or the whole of a legacy
/// `rust-toolchain` file that is one word.
fn channel(file: &str, text: &str) -> Option<String> {
    match text.parse::<toml::Table>() {
        Ok(table) => table
            .get("toolchain")?
            .get("channel")?
            .as_str()
            .map(str::to_owned),
        Err(_) if file == "rust-toolchain" => Some(text.trim().to_owned()),
        Err(_) => None,
    }
}

/// The folders of the `package.json` files outside `node_modules`: `""` for the root.
fn node_packages(files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| f.rsplit('/').next() == Some("package.json"))
        .filter(|f| !f.split('/').any(|part| part == "node_modules"))
        .map(|f| f.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned())
        .collect()
}

/// `dir` and its parents, nearest first, ending at the root `""`.
fn with_parents(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = dir;
    loop {
        out.push(current.to_owned());
        if current.is_empty() {
            return out;
        }
        current = current.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// A Node package: a tracked lockfile next to it or above, `packageManager` exact, Node pinned.
async fn node(input: &AuditInput<'_>, dir: &str, reasons: &mut Reasons) {
    let manifest = join(dir, "package.json");
    let parents = with_parents(dir);
    let has_lockfile = parents
        .iter()
        .any(|d| NODE_LOCKFILES.iter().any(|l| input.has_file(&join(d, l))));
    if !has_lockfile {
        reasons.push(format!(
            "{manifest}: no tracked lockfile (pnpm-lock.yaml, package-lock.json or yarn.lock) next to it or above"
        ));
    }
    let json = match input.read_text(&manifest).await {
        Ok(Some(text)) => serde_json::from_str::<serde_json::Value>(&text),
        Ok(None) => return,
        Err(error) => {
            reasons.could_not_judge(error);
            return;
        }
    };
    let json = match json {
        Ok(json) => json,
        Err(error) => {
            reasons.push(format!("{manifest}: does not parse: {error}"));
            return;
        }
    };
    match json.get("packageManager").and_then(|v| v.as_str()) {
        None => reasons.push(format!("{manifest}: `packageManager` is not set")),
        Some(value) if !is(&PACKAGE_MANAGER, value) => reasons.push(format!(
            "{manifest}: `packageManager` is `{value}`, not an exact version such as `pnpm@10.4.1`"
        )),
        Some(_) => {}
    }
    match node_pinned(input, &parents, &json).await {
        Ok(true) => {}
        Ok(false) => reasons.push(format!(
            "{manifest}: Node is not pinned exactly by .nvmrc, .node-version or `engines.node`"
        )),
        Err(error) => reasons.could_not_judge(error),
    }
}

/// Whether `engines.node`, or a `.nvmrc` / `.node-version` next to the package or above, is an
/// exact version.
///
/// # Errors
/// A pin file could not be read.
async fn node_pinned(
    input: &AuditInput<'_>,
    parents: &[String],
    json: &serde_json::Value,
) -> Result<bool, CouldNotJudge> {
    let engines = json
        .pointer("/engines/node")
        .and_then(|v| v.as_str())
        .is_some_and(|v| is(&NODE_VERSION, v.trim()));
    if engines {
        return Ok(true);
    }
    for dir in parents {
        for name in NODE_PIN_FILES {
            let path = join(dir, name);
            if !input.has_file(&path) {
                continue;
            }
            if let Some(text) = input.read_text(&path).await?
                && is(&NODE_VERSION, text.trim())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
