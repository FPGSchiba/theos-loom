//! A rule as a ratchet, and its count over a PR's changed files (rulings R-j, R-w).

use std::fmt;
use std::path::Path;

use ast_grep_config::RuleCollection;
use ast_grep_core::Language;
use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::SupportLang;

use crate::GateError;
use crate::repo::{Change, ChangeKind, Checkout};
use crate::text::as_text;

/// Which way a rule's count may not move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RatchetDirection {
    /// `no-more`: a weakening pattern, such as a skipped test, may not match more often.
    NoMore,
    /// `no-fewer`: a pattern such as a test may not match less often.
    NoFewer,
}

/// An enabled weakening rule: one compiled ast-grep rule per grammar it is written for, under one
/// id.
pub struct Ratchet {
    /// The rule's id.
    pub rule_id: String,
    /// Which way its count may not move.
    pub direction: RatchetDirection,
    /// Its `message`.
    pub message: String,
    /// Where it comes from: a built-in pack or the repo's rule file.
    pub source: String,
    rules: RuleCollection<SupportLang>,
}

impl fmt::Debug for Ratchet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ratchet")
            .field("rule_id", &self.rule_id)
            .field("direction", &self.direction)
            .field("message", &self.message)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Ratchet {
    pub(super) fn new(
        rule_id: String,
        direction: RatchetDirection,
        message: String,
        source: String,
        rules: RuleCollection<SupportLang>,
    ) -> Self {
        Self {
            rule_id,
            direction,
            message,
            source,
            rules,
        }
    }

    /// Whether the rule reads the file `path`: its grammar by extension, its `files` and
    /// `ignores`.
    #[must_use]
    pub fn selects(&self, path: &str) -> bool {
        !self.rules.for_path(Path::new(path)).is_empty()
    }

    /// The lines (from 1, sorted) where the rule matches `text`, the content of the file `path`;
    /// none when the rule doesn't select the path.
    #[must_use]
    pub fn matches(&self, path: &str, text: &str) -> Vec<u32> {
        let path = Path::new(path);
        let rules = self.rules.for_path(path);
        let Some(language) = SupportLang::from_path(path) else {
            return Vec::new();
        };
        if rules.is_empty() {
            return Vec::new();
        }
        let root = language.ast_grep(text);
        let mut lines: Vec<u32> = rules
            .iter()
            .flat_map(|rule| {
                root.root()
                    .find_all(&rule.matcher)
                    .map(|found| u32::try_from(found.start_pos().line() + 1).unwrap_or(u32::MAX))
                    .collect::<Vec<_>>()
            })
            .collect();
        lines.sort_unstable();
        lines
    }
}

/// A rule's count over the changed files of a PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatchetOutcome {
    /// The rule's id.
    pub rule_id: String,
    /// Which way its count may not move.
    pub direction: RatchetDirection,
    /// The rule's `message`, for a reason to quote.
    pub message: String,
    /// The total at the merge base.
    pub base: usize,
    /// The total at the head.
    pub head: usize,
    /// The matches in the files whose count moved the way the rule forbids: for `no-more` the
    /// head's matches of files that gained some, for `no-fewer` the merge base's matches of files
    /// that lost some. Path and line (from 1), by path.
    pub lines: Vec<(String, u32)>,
}

impl RatchetOutcome {
    /// Whether the total moved the way the rule forbids.
    #[must_use]
    pub fn weakened(&self) -> bool {
        match self.direction {
            RatchetDirection::NoMore => self.head > self.base,
            RatchetDirection::NoFewer => self.head < self.base,
        }
    }
}

/// Counts every rule over the `changes` between `merge_base` and `head` as totals over the
/// changed files (R-j: a moved test nets zero), each file read from git. A binary or non-UTF-8
/// file counts nothing. One outcome per rule, in the order of `rules`.
///
/// # Errors
/// [`GateError`] when git fails.
pub async fn count(
    checkout: &Checkout,
    rules: &[Ratchet],
    changes: &[Change],
    merge_base: &str,
    head: &str,
) -> Result<Vec<RatchetOutcome>, GateError> {
    let mut outcomes: Vec<RatchetOutcome> = rules
        .iter()
        .map(|rule| RatchetOutcome {
            rule_id: rule.rule_id.clone(),
            direction: rule.direction,
            message: rule.message.clone(),
            base: 0,
            head: 0,
            lines: Vec::new(),
        })
        .collect();
    for change in changes {
        let path = change.path.as_str();
        if !rules.iter().any(|rule| rule.selects(path)) {
            continue;
        }
        let before = match change.kind {
            ChangeKind::Added => None,
            ChangeKind::Modified | ChangeKind::Deleted => checkout.read(merge_base, path).await?,
        };
        let after = match change.kind {
            ChangeKind::Deleted => None,
            ChangeKind::Added | ChangeKind::Modified => checkout.read(head, path).await?,
        };
        let before = before.as_deref().and_then(as_text);
        let after = after.as_deref().and_then(as_text);
        for (rule, outcome) in rules.iter().zip(&mut outcomes) {
            let at_base = before.map(|t| rule.matches(path, t)).unwrap_or_default();
            let at_head = after.map(|t| rule.matches(path, t)).unwrap_or_default();
            outcome.base += at_base.len();
            outcome.head += at_head.len();
            let named = match rule.direction {
                RatchetDirection::NoMore if at_head.len() > at_base.len() => at_head,
                RatchetDirection::NoFewer if at_head.len() < at_base.len() => at_base,
                _ => Vec::new(),
            };
            outcome
                .lines
                .extend(named.into_iter().map(|line| (path.to_owned(), line)));
        }
    }
    Ok(outcomes)
}
