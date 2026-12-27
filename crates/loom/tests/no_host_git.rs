//! The source check of decision 0058 (spec P05 §10.7 point 3, H7): Loom starts processes only in
//! the modules listed in [`ALLOWED`], each with why. Every other `Command::new` in the workspace's
//! production code (std's or tokio's) fails this test, so a new host `git` on a worker's clone, or
//! any other program, cannot slip in beside the guarded entry `loom_run::git`.
//!
//! How it reads the code: every `.rs` file is parsed with `syn` (directive 2), and test code is
//! dropped by what the compiler would drop, not by where it sits in the file:
//! - any item (module, function, impl, impl or trait item, `let`) whose `#[cfg(…)]` holds only under
//!   `test` (`test`, `all(test, …)`, `any(test, test)`), and every `#[test]`/`#[tokio::test]`
//!   function;
//! - a file whose inner `#![cfg(test)]` makes it test code, and the file (or folder) of an
//!   out-of-line `#[cfg(test)] mod name;` (`#[path]` honoured), wherever the declaration stands;
//! - the crates' `tests/`, `examples/` and `benches/` folders; `target/`, hidden folders and
//!   `node_modules/` are never read.
//!
//! In what remains, a spawn is a path ending in `Command::new` (a call or a function value), also
//! inside a macro's tokens. A spawn through a renamed import (`use … Command as C`) is not matched:
//! deliberate evasion is left to the reviews (directive 4).
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

use std::path::{Path, PathBuf};

use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Attribute, ExprPath, ImplItem, Item, Local, Macro, Meta, Token, TraitItem};

/// The files (or, ending in `/`, folders) that may start a process, each with why.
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
        "crates/loom-run/src/remove.rs",
        "coreutils `rm -rf` and `chmod -R` on a run's leftovers: bounded at any depth, no link is \
         followed",
    ),
    (
        "crates/loom-gate/src/secrets.rs",
        "gitleaks on a tree Loom exported into its own folder (P06)",
    ),
    (
        "xtask/",
        "the developer's gate tool (git, gh, cargo, docker): never part of the server, and a \
         protected path that Jann reviews",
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

/// `path` relative to `root`, with `/`.
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("under the root")
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every `.rs` file under `dir` that the check reads, as paths relative to `root` with `/`.
fn sources(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let entries = std::fs::read_dir(dir).expect("a readable folder");
    for entry in entries {
        let entry = entry.expect("an entry");
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().expect("a file type");
        let rel = relative(root, &path);
        if kind.is_dir() {
            let skipped = name.starts_with('.')
                || ["target", "node_modules"].contains(&name.as_str())
                || is_test_folder(&rel);
            if !skipped {
                sources(root, &path, out);
            }
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
        {
            out.push(rel);
        }
    }
}

/// `crates/<crate>/{tests,examples,benches}` or `xtask/{tests,…}`: test code.
fn is_test_folder(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    matches!(
        parts.as_slice(),
        ["crates", _, "tests" | "examples" | "benches"]
            | ["xtask", "tests" | "examples" | "benches"]
    )
}

/// Whether a `cfg` predicate holds only when compiling tests.
fn test_only(meta: &Meta) -> bool {
    let nested = |list: &syn::MetaList| {
        list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .map(|metas| metas.into_iter().collect::<Vec<_>>())
            .unwrap_or_default()
    };
    match meta {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) if list.path.is_ident("all") => nested(list).iter().any(test_only),
        Meta::List(list) if list.path.is_ident("any") => {
            let metas = nested(list);
            !metas.is_empty() && metas.iter().all(test_only)
        }
        _ => false,
    }
}

/// Whether `attrs` make their item test code: a test-only `cfg`, or a `#[test]`-like attribute.
fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let path = attr.path();
        (path.is_ident("cfg") && attr.parse_args::<Meta>().is_ok_and(|m| test_only(&m)))
            || path.segments.last().is_some_and(|s| s.ident == "test")
    })
}

/// The attributes of an item (none for an item `syn` does not know).
fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

/// What one file holds: its spawns in production code, and the module paths (relative to the
/// file's module folder) of its out-of-line test modules.
#[derive(Debug, Default)]
struct Scan {
    spawns: usize,
    test_modules: Vec<PathBuf>,
    inline: Vec<String>,
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item(&mut self, item: &'ast Item) {
        let test = is_test(item_attrs(item));
        if let Item::Mod(module) = item {
            let name = module.ident.to_string();
            if module.content.is_none() {
                if test {
                    let file = module.attrs.iter().find_map(|attr| match &attr.meta {
                        Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
                            syn::Expr::Lit(syn::ExprLit {
                                lit: syn::Lit::Str(s),
                                ..
                            }) => Some(s.value()),
                            _ => None,
                        },
                        _ => None,
                    });
                    let mut at: PathBuf = self.inline.iter().collect();
                    at.push(file.unwrap_or(name));
                    self.test_modules.push(at);
                }
                return;
            }
            if test {
                return;
            }
            self.inline.push(name);
            syn::visit::visit_item(self, item);
            self.inline.pop();
            return;
        }
        if !test {
            syn::visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        let attrs: &[Attribute] = match item {
            ImplItem::Const(i) => &i.attrs,
            ImplItem::Fn(i) => &i.attrs,
            ImplItem::Type(i) => &i.attrs,
            ImplItem::Macro(i) => &i.attrs,
            _ => &[],
        };
        if !is_test(attrs) {
            syn::visit::visit_impl_item(self, item);
        }
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        let attrs: &[Attribute] = match item {
            TraitItem::Const(i) => &i.attrs,
            TraitItem::Fn(i) => &i.attrs,
            TraitItem::Type(i) => &i.attrs,
            TraitItem::Macro(i) => &i.attrs,
            _ => &[],
        };
        if !is_test(attrs) {
            syn::visit::visit_trait_item(self, item);
        }
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if !is_test(&local.attrs) {
            syn::visit::visit_local(self, local);
        }
    }

    fn visit_expr_path(&mut self, expr: &'ast ExprPath) {
        let names: Vec<String> = expr
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        if names.ends_with(&["Command".to_owned(), "new".to_owned()]) {
            self.spawns += 1;
        }
        syn::visit::visit_expr_path(self, expr);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        let text = mac.tokens.to_string().replace(' ', "");
        self.spawns += text.matches("Command::new").count();
    }
}

/// Scans one file's text.
fn scan(text: &str) -> Scan {
    let file = syn::parse_file(text).expect("production code parses");
    let mut found = Scan::default();
    if !is_test(&file.attrs) {
        found.visit_file(&file);
    }
    found
}

/// The folder an out-of-line module declared in `rel` lives in (`a/b.rs` → `a/b`, `a/mod.rs` → `a`).
fn module_folder(rel: &str) -> String {
    let path = Path::new(rel);
    let parent = path
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if ["mod", "lib", "main"].contains(&stem.as_str()) {
        parent
    } else {
        format!("{parent}/{stem}")
    }
}

/// The production files that start a process.
fn spawning(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    sources(root, root, &mut files);
    files.sort();
    let scans: Vec<(String, Scan)> = files
        .into_iter()
        .map(|rel| {
            let text = std::fs::read_to_string(root.join(&rel)).expect("a readable source");
            let found = scan(&text);
            (rel, found)
        })
        .collect();
    // The files and folders of out-of-line test modules, wherever they are declared.
    let mut test_code: Vec<String> = Vec::new();
    for (rel, found) in &scans {
        for module in &found.test_modules {
            let module = module.to_string_lossy().replace('\\', "/");
            let at = if Path::new(&module)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
            {
                let dir = Path::new(rel)
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\\', "/"));
                format!("{}/{module}", dir.unwrap_or_default())
            } else {
                format!("{}/{module}", module_folder(rel))
            };
            test_code.push(at);
        }
    }
    let in_test_code = |rel: &str| {
        test_code.iter().any(|t| {
            rel == t
                || rel == format!("{t}.rs")
                || rel.starts_with(&format!("{}/", t.trim_end_matches(".rs")))
        })
    };
    scans
        .into_iter()
        .filter(|(rel, found)| found.spawns > 0 && !in_test_code(rel))
        .map(|(rel, _)| rel)
        .collect()
}

/// Whether `file` is covered by the allowlist entry `allowed`.
fn covers(allowed: &str, file: &str) -> bool {
    if allowed.ends_with('/') {
        file.starts_with(allowed)
    } else {
        file == allowed
    }
}

// AC: TU-05.1
#[test]
fn only_the_allowed_modules_start_processes() {
    let root = workspace();
    let found = spawning(&root);
    let stray: Vec<&String> = found
        .iter()
        .filter(|file| !ALLOWED.iter().any(|(allowed, _)| covers(allowed, file)))
        .collect();
    assert!(
        stray.is_empty(),
        "these files start processes outside the allowlist (spec §10.7 point 3); git goes \
         through `loom_run::git`: {stray:?}"
    );
    let stale: Vec<&str> = ALLOWED
        .iter()
        .map(|(allowed, _)| *allowed)
        .filter(|allowed| !found.iter().any(|file| covers(allowed, file)))
        .collect();
    assert!(
        stale.is_empty(),
        "allowed entries that start nothing (remove them from the list): {stale:?}"
    );
}

#[test]
fn test_code_is_dropped_by_its_cfg_and_production_code_is_seen() {
    let spawns = |text: &str| scan(text).spawns;
    // An out-of-line test module at the top hides nothing below it.
    assert_eq!(
        spawns("#[cfg(test)]\nmod tests;\nfn a() { std::process::Command::new(\"git\"); }\n"),
        1
    );
    assert_eq!(
        spawns("#[cfg(test)]\nmod tests { fn b() { Command::new(\"x\"); } }\n"),
        0
    );
    assert_eq!(
        spawns("#[cfg(all(test, unix))]\nfn c() { Command::new(\"x\"); }\n"),
        0
    );
    assert_eq!(
        spawns("#[cfg(not(test))]\nfn d() { tokio::process::Command::new(\"x\"); }\n"),
        1
    );
    assert_eq!(
        spawns("#[cfg(any(test, unix))]\nfn d() { Command::new(\"x\"); }\n"),
        1
    );
    assert_eq!(spawns("#[test]\nfn f() { Command::new(\"x\"); }\n"), 0);
    assert_eq!(
        spawns("#[tokio::test]\nasync fn f() { Command::new(\"x\"); }\n"),
        0
    );
    assert_eq!(
        spawns(
            "impl A {\n#[cfg(test)]\nfn g() { Command::new(\"x\"); }\nfn h() { Command::new(\"x\"); }\n}\n"
        ),
        1
    );
    assert_eq!(
        spawns("fn e() { tokio::select! { _ = Command::new(\"x\").status() => {} } }\n"),
        1
    );
    assert_eq!(spawns("fn f() { let _ = [\"a\"].map(Command::new); }\n"), 1);
    assert_eq!(
        spawns("#![cfg(test)]\nfn i() { Command::new(\"x\"); }\n"),
        0
    );
    let modules =
        scan("mod a {\n#[cfg(test)]\nmod t;\n}\n#[cfg(test)]\n#[path = \"x/y.rs\"]\nmod u;\n");
    assert_eq!(
        modules.test_modules,
        [PathBuf::from("a").join("t"), PathBuf::from("x/y.rs")]
    );
}

#[test]
fn the_scan_reads_production_folders_and_skips_test_folders() {
    let root = workspace();
    let mut files = Vec::new();
    sources(&root, &root, &mut files);
    assert!(files.iter().any(|f| f == "crates/loom-run/src/git.rs"));
    assert!(files.iter().any(|f| f.starts_with("xtask/src/")));
    assert!(!files.iter().any(|f| f.starts_with("crates/loom/tests/")));
    assert!(!files.iter().any(|f| f.starts_with("xtask/tests/")));
    assert_eq!(module_folder("crates/x/src/lib.rs"), "crates/x/src");
    assert_eq!(module_folder("crates/x/src/a/mod.rs"), "crates/x/src/a");
    assert_eq!(module_folder("crates/x/src/b.rs"), "crates/x/src/b");
    // `dispatch/tests.rs` is declared `#[cfg(test)] mod tests;` and spawns: it isn't listed.
    let found = spawning(&root);
    assert!(
        !found
            .iter()
            .any(|f| f == "crates/loom-run/src/dispatch/tests.rs")
    );
}
