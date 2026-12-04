//! Loom's built-in rules: the YAML packs, compiled in.

/// The ids of the built-in rules, in the order they load.
pub const BUILTIN_IDS: &[&str] = &[
    "rust-ignore-without-reason",
    "rust-allow",
    "rust-expect-without-reason",
    "rust-test",
    "ts-eslint-disable",
    "ts-skip",
    "ts-only",
    "ts-test",
];

/// The packs: a name for reasons, and the YAML. A new language is one more entry.
pub(super) const PACKS: &[(&str, &str)] = &[
    ("built-in rust.yml", include_str!("packs/rust.yml")),
    (
        "built-in typescript.yml",
        include_str!("packs/typescript.yml"),
    ),
];
