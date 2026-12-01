//! `bad-path-pattern`: a `spec_path` or `plan_path` in a `component.toml` that cannot be expanded
//! (unknown placeholder, unclosed brace, absolute or `..` result).

use super::Context;
use crate::finding::{Finding, Rule};
use crate::paths::expand;

/// Every bad `spec_path` and `plan_path`; each is checked by expanding it with a dummy story.
pub(crate) fn check(cx: &Context<'_>) -> Vec<Finding> {
    let mut out = Vec::new();
    for component in &cx.repo.components {
        let Some(settings) = &component.settings else {
            continue;
        };
        let path = format!("{}/component.toml", component.path);
        let patterns = [
            ("spec_path", &settings.component.spec_path),
            ("plan_path", &settings.component.plan_path),
        ];
        for (name, pattern) in patterns {
            let Some(pattern) = pattern else { continue };
            if let Err(err) = expand(pattern, "A-1", "slug") {
                out.push(Finding::error(
                    Rule::BadPathPattern,
                    &path,
                    format!("{name}: `{pattern}` is not a valid path pattern: {err}"),
                ));
            }
        }
    }
    out
}
