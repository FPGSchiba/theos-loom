//! The sandbox component: a tiny crate for Loom's story loop to work on.

/// Greets `name`.
#[must_use]
pub fn greet(name: &str) -> String {
    format!("Hello, {name}!")
}
