//! The result of the rules: one [`RuleResult`] per rule, gathered in a [`Report`].

use std::fmt;

use serde::{Deserialize, Serialize};

/// A rule of the repo contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleId {
    /// README and agent instructions.
    R1,
    /// Declared checks.
    R2,
    /// Required checks.
    R3,
    /// Tests prove ACs.
    R4,
    /// Protected paths.
    R5,
    /// No weakening.
    R6,
    /// Forbidden paths.
    R7,
    /// Conventional Commits.
    R8,
    /// Reproducible.
    R9,
    /// Secrets.
    R10,
    /// Main stays green.
    R11,
    /// Hardware-bound tests.
    R12,
}

impl RuleId {
    /// Every rule, in order.
    pub const ALL: [RuleId; 12] = [
        Self::R1,
        Self::R2,
        Self::R3,
        Self::R4,
        Self::R5,
        Self::R6,
        Self::R7,
        Self::R8,
        Self::R9,
        Self::R10,
        Self::R11,
        Self::R12,
    ];

    /// The rule's heading in `docs/repo-contract.md`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::R1 => "README and agent instructions",
            Self::R2 => "Declared checks",
            Self::R3 => "Required checks",
            Self::R4 => "Tests prove ACs",
            Self::R5 => "Protected paths",
            Self::R6 => "No weakening",
            Self::R7 => "Forbidden paths",
            Self::R8 => "Conventional Commits",
            Self::R9 => "Reproducible",
            Self::R10 => "Secrets",
            Self::R11 => "Main stays green",
            Self::R12 => "Hardware-bound tests",
        }
    }
}

impl fmt::Display for RuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let number = Self::ALL
            .iter()
            .position(|r| r == self)
            .map_or(0, |i| i + 1);
        write!(f, "R{number}")
    }
}

/// How a rule came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The rule is met.
    Pass,
    /// The rule is broken; the reasons say how.
    Fail,
    /// The rule does not apply; the reason says why.
    NotApplicable,
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Pass => "pass",
            Self::Fail => "FAIL",
            Self::NotApplicable => "n/a",
        })
    }
}

/// One rule's verdict with its reasons.
///
/// The judged reasons ([`reasons`](Self::reasons)) and the messages of the errors that kept the
/// rule from judging ([`errors`](Self::errors)) are kept apart: only the judged reasons say
/// something about the repository. Every result is built by [`Reasons::into_result`], which alone
/// decides the verdict and whether the result is unjudged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleResult {
    /// The rule.
    pub rule: RuleId,
    /// Its verdict.
    pub verdict: Verdict,
    /// For a fail: what is wrong, naming file, key, line, setting or commit and what was
    /// expected. For not applicable: why. For a pass: notes, usually none. Never the message of
    /// an error that kept the rule from judging: those are in [`errors`](Self::errors).
    pub reasons: Vec<String>,
    /// The messages of the tool, git or read errors that kept the rule from judging all of it
    /// (JSON field `errors`, empty when the rule judged everything). They are no violations: no
    /// pull request can fix them. A result with errors is a fail.
    #[serde(default)]
    errors: Vec<String>,
    /// Whether the errors kept the rule from judging anything it found wrong: a fail with errors
    /// and no judged reason. It says nothing about the repository.
    #[serde(default)]
    unjudged: bool,
}

impl RuleResult {
    /// A pass without notes.
    #[must_use]
    pub fn pass(rule: RuleId) -> Self {
        Reasons::new().into_result(rule)
    }

    /// A pass with a note, such as "no known ecosystem".
    #[must_use]
    pub fn pass_with(rule: RuleId, note: impl Into<String>) -> Self {
        Self::with_verdict(rule, Verdict::Pass, note)
    }

    /// A fail; with no reasons it is a pass.
    #[must_use]
    pub fn fail(rule: RuleId, reasons: Vec<String>) -> Self {
        let mut gathered = Reasons::new();
        gathered.extend(reasons);
        gathered.into_result(rule)
    }

    /// A fail because `error` kept the rule from judging: it can't tell whether the rule is met.
    #[must_use]
    pub fn unjudged(rule: RuleId, error: CouldNotJudge) -> Self {
        let mut reasons = Reasons::new();
        reasons.could_not_judge(error);
        reasons.into_result(rule)
    }

    /// Not applicable, with the reason.
    #[must_use]
    pub fn not_applicable(rule: RuleId, reason: impl Into<String>) -> Self {
        Self::with_verdict(rule, Verdict::NotApplicable, reason)
    }

    /// A judged result of `verdict` with one reason and no errors.
    fn with_verdict(rule: RuleId, verdict: Verdict, reason: impl Into<String>) -> Self {
        Self {
            rule,
            verdict,
            reasons: vec![reason.into()],
            errors: Vec::new(),
            unjudged: false,
        }
    }

    /// The messages of the errors that kept the rule from judging all of it.
    #[must_use]
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Whether errors kept the rule from judging anything it found wrong: a fail that says nothing
    /// about the repository. A rule that found a violation and also met an error is judged.
    #[must_use]
    pub fn is_unjudged(&self) -> bool {
        self.unjudged
    }

    /// Every reason as `loom audit` shows it: the judged reasons, then the errors, each marked
    /// `could not judge: ` so that no error reads like a violation.
    pub fn shown_reasons(&self) -> impl Iterator<Item = String> {
        self.reasons.iter().cloned().chain(
            self.errors
                .iter()
                .map(|error| format!("could not judge: {error}")),
        )
    }

    /// The result without its errors: only what the rule judged. An unjudged result has nothing
    /// judged left, so it is `None`.
    #[must_use]
    fn judged(&self) -> Option<Self> {
        if self.unjudged {
            return None;
        }
        Some(Self {
            errors: Vec::new(),
            ..self.clone()
        })
    }
}

/// A tool, git or read error that kept a rule from judging; not a violation of the rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CouldNotJudge(pub String);

/// The reasons a rule gathers: the violations it judged and, apart from them, the errors that
/// kept it from judging part of the rule.
#[derive(Debug, Default)]
pub struct Reasons {
    violations: Vec<String>,
    errors: Vec<String>,
}

impl Reasons {
    /// No reasons yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A violation of the rule.
    pub fn push(&mut self, reason: impl Into<String>) {
        self.violations.push(reason.into());
    }

    /// Violations of the rule.
    pub fn extend(&mut self, reasons: impl IntoIterator<Item = String>) {
        self.violations.extend(reasons);
    }

    /// An error that kept the rule from judging part of it: no violation, but the rule can't say
    /// it passes.
    pub fn could_not_judge(&mut self, error: CouldNotJudge) {
        self.errors.push(error.0);
    }

    /// The rule's result, the one place a verdict is decided: a pass without violations or
    /// errors; else a fail, which is unjudged only when it has errors and no violation. A fail
    /// with violations is judged and carries its errors too.
    #[must_use]
    pub fn into_result(self, rule: RuleId) -> RuleResult {
        let verdict = if self.violations.is_empty() && self.errors.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        RuleResult {
            rule,
            verdict,
            unjudged: self.violations.is_empty() && !self.errors.is_empty(),
            reasons: self.violations,
            errors: self.errors,
        }
    }
}

/// The results of the rules that ran, in rule order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// One result per rule.
    pub results: Vec<RuleResult>,
}

impl Report {
    /// A report of `results`, put in rule order.
    #[must_use]
    pub fn new(mut results: Vec<RuleResult>) -> Self {
        results.sort_by_key(|r| r.rule);
        Self { results }
    }

    /// Whether no rule failed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.results.iter().all(|r| r.verdict != Verdict::Fail)
    }

    /// The rules that failed.
    #[must_use]
    pub fn failed(&self) -> Vec<RuleId> {
        self.results
            .iter()
            .filter(|r| r.verdict == Verdict::Fail)
            .map(|r| r.rule)
            .collect()
    }

    /// The rules that failed because an error kept them from judging anything they found wrong.
    #[must_use]
    pub fn unjudged(&self) -> Vec<RuleId> {
        self.results
            .iter()
            .filter(|r| r.is_unjudged())
            .map(|r| r.rule)
            .collect()
    }

    /// The results an error kept from judging all of their rule: the unjudged ones, and the
    /// judged fails that met an error too.
    #[must_use]
    pub fn with_errors(&self) -> Vec<&RuleResult> {
        self.results
            .iter()
            .filter(|r| !r.errors().is_empty())
            .collect()
    }

    /// What the audit could tell about the repository: the report without its unjudged results,
    /// and without the errors of the others, so that only judged reasons are left.
    #[must_use]
    pub fn judged(&self) -> Self {
        Self {
            results: self.results.iter().filter_map(RuleResult::judged).collect(),
        }
    }

    /// A plain table, one line per rule and its reasons below it.
    #[must_use]
    pub fn table(&self) -> String {
        let mut lines = Vec::new();
        for result in &self.results {
            lines.push(format!(
                "{:<4}{:<6}{}",
                result.rule.to_string(),
                result.verdict.to_string(),
                result.rule.name()
            ));
            lines.extend(
                result
                    .shown_reasons()
                    .map(|reason| format!("      - {reason}")),
            );
        }
        let mut out = lines.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// A Markdown list, one item per rule with its reasons nested: a check run's summary.
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut lines = Vec::new();
        for result in &self.results {
            lines.push(format!(
                "- **{} {}**: {}\n",
                result.rule,
                result.rule.name(),
                result.verdict
            ));
            lines.extend(
                result
                    .shown_reasons()
                    .map(|reason| format!("  - {reason}\n")),
            );
        }
        lines.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_ids_display_as_r_and_a_number() {
        assert_eq!(RuleId::R1.to_string(), "R1");
        assert_eq!(RuleId::R12.to_string(), "R12");
        assert_eq!(RuleId::ALL.len(), 12);
    }

    #[test]
    fn rule_names_are_the_headings_of_the_contract() {
        let document = include_str!("../../../docs/repo-contract.md");
        for rule in RuleId::ALL {
            let heading = format!("### {rule} {}\n", rule.name());
            assert!(
                document.contains(&heading),
                "no heading `{}`",
                heading.trim()
            );
        }
    }

    #[test]
    fn a_report_passes_unless_a_rule_fails() {
        let report = Report::new(vec![
            RuleResult::not_applicable(RuleId::R12, "no wgpu"),
            RuleResult::pass(RuleId::R1),
        ]);
        assert!(report.passed());
        assert_eq!(report.results[0].rule, RuleId::R1, "rule order");
        let report = Report::new(vec![
            RuleResult::pass(RuleId::R1),
            RuleResult::fail(RuleId::R2, vec!["no .loom/checks.toml".to_owned()]),
        ]);
        assert!(!report.passed());
        assert_eq!(report.failed(), [RuleId::R2]);
        assert_eq!(
            RuleResult::fail(RuleId::R3, Vec::new()).verdict,
            Verdict::Pass
        );
    }

    // AC: TU-06.2
    #[test]
    fn a_violation_alone_is_a_judged_fail() {
        let mut reasons = Reasons::new();
        reasons.push("no README");
        let judged = reasons.into_result(RuleId::R1);
        assert_eq!(judged.verdict, Verdict::Fail);
        assert!(!judged.is_unjudged());
        assert_eq!(judged.reasons, ["no README"]);
        assert!(judged.errors().is_empty(), "{judged:?}");
        assert_eq!(
            Reasons::new().into_result(RuleId::R2).verdict,
            Verdict::Pass
        );
    }

    // AC: TU-06.2
    #[test]
    fn an_error_alone_makes_a_result_unjudged() {
        let mut reasons = Reasons::new();
        reasons.could_not_judge(CouldNotJudge("git failed".to_owned()));
        let unjudged = reasons.into_result(RuleId::R1);
        assert_eq!(unjudged.verdict, Verdict::Fail);
        assert!(unjudged.is_unjudged());
        assert!(unjudged.reasons.is_empty(), "{unjudged:?}");
        assert_eq!(unjudged.errors(), ["git failed"]);
        let report = Report::new(vec![
            RuleResult::fail(RuleId::R1, vec!["no README".to_owned()]),
            RuleResult::unjudged(RuleId::R8, CouldNotJudge("git log failed".to_owned())),
        ]);
        assert!(!report.passed());
        assert_eq!(report.unjudged(), [RuleId::R8]);
        assert_eq!(report.results[1].errors(), ["git log failed"]);
    }

    // AC: TU-06.2
    #[test]
    fn a_violation_and_an_error_make_a_judged_fail_that_carries_both() {
        let mut reasons = Reasons::new();
        reasons.could_not_judge(CouldNotJudge("gitleaks is missing".to_owned()));
        reasons.push("no secrets role");
        let result = reasons.into_result(RuleId::R10);
        assert_eq!(result.verdict, Verdict::Fail);
        assert!(!result.is_unjudged(), "a judged violation is drift");
        assert_eq!(result.reasons, ["no secrets role"]);
        assert_eq!(result.errors(), ["gitleaks is missing"]);
        let report = Report::new(vec![result]);
        assert!(report.unjudged().is_empty(), "{report:?}");
        let with_errors: Vec<RuleId> = report.with_errors().iter().map(|r| r.rule).collect();
        assert_eq!(with_errors, [RuleId::R10]);
        // `loom audit` shows both, the judged reason first, the error marked as one.
        let table = report.table();
        assert!(
            table.contains(
                "      - no secrets role\n      - could not judge: gitleaks is missing\n"
            ),
            "{table}"
        );
        assert!(
            report
                .markdown()
                .contains("  - could not judge: gitleaks is missing\n"),
            "{}",
            report.markdown()
        );
        // The judged report keeps only the judged reason.
        let judged = report.judged();
        assert_eq!(judged.failed(), [RuleId::R10]);
        assert_eq!(judged.results[0].reasons, ["no secrets role"]);
        assert!(judged.results[0].errors().is_empty(), "{judged:?}");
        assert!(judged.with_errors().is_empty(), "{judged:?}");
    }

    // AC: TU-06.4
    #[test]
    fn the_judged_report_leaves_out_unjudged_results() {
        let report = Report::new(vec![
            RuleResult::fail(RuleId::R3, vec!["not strict".into()]),
            RuleResult::unjudged(RuleId::R10, CouldNotJudge("no gitleaks".into())),
            RuleResult::pass(RuleId::R1),
        ]);
        let judged = report.judged();
        assert_eq!(judged.failed(), [RuleId::R3]);
        assert_eq!(judged.unjudged(), Vec::<RuleId>::new());
        assert_eq!(judged.results.len(), 2);
        assert!(
            Report::new(vec![RuleResult::unjudged(
                RuleId::R10,
                CouldNotJudge("x".into())
            )])
            .judged()
            .passed()
        );
    }

    #[test]
    fn the_table_lists_rules_and_reasons() {
        let report = Report::new(vec![
            RuleResult::pass_with(RuleId::R9, "no known ecosystem"),
            RuleResult::fail(RuleId::R2, vec!["the file is missing".to_owned()]),
        ]);
        let table = report.table();
        assert!(
            table.contains("R2  FAIL  Declared checks\n      - the file is missing\n"),
            "{table}"
        );
        assert!(
            table.contains("R9  pass  Reproducible\n      - no known ecosystem\n"),
            "{table}"
        );
    }

    #[test]
    fn the_markdown_lists_rules_with_their_reasons_nested() {
        let report = Report::new(vec![
            RuleResult::pass(RuleId::R4),
            RuleResult::fail(RuleId::R5, vec!["`CLAUDE.md` changed".to_owned()]),
        ]);
        assert_eq!(
            report.markdown(),
            "- **R4 Tests prove ACs**: pass\n- **R5 Protected paths**: FAIL\n  - `CLAUDE.md` changed\n"
        );
    }

    #[test]
    fn the_json_form_names_verdicts_in_snake_case() {
        let report = Report::new(vec![RuleResult::not_applicable(RuleId::R4, "no story")]);
        let json = serde_json::to_string(&report).expect("serializes");
        assert!(
            json.contains("\"R4\"") && json.contains("not_applicable"),
            "{json}"
        );
        assert!(json.contains("\"unjudged\":false"), "{json}");
        assert!(json.contains("\"errors\":[]"), "{json}");
        let back: Report = serde_json::from_str(&json).expect("parses");
        assert_eq!(back, report);
        let mut reasons = Reasons::new();
        reasons.push("no secrets role");
        reasons.could_not_judge(CouldNotJudge("no gitleaks".to_owned()));
        let report = Report::new(vec![reasons.into_result(RuleId::R10)]);
        let json = serde_json::to_string(&report).expect("serializes");
        assert!(
            json.contains("\"reasons\":[\"no secrets role\"],\"errors\":[\"no gitleaks\"]"),
            "{json}"
        );
        let back: Report = serde_json::from_str(&json).expect("parses");
        assert_eq!(back, report);
    }
}
