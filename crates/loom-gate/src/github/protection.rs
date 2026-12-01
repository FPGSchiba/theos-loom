//! GitHub's two kinds of branch protection, and their merge into one [`Protection`] (risk 3).
//!
//! The rules in force on a branch (`GET /repos/{o}/{r}/rules/branches/{branch}`, which covers
//! every ruleset that targets it) and the classic branch protection
//! (`GET /repos/{o}/{r}/branches/{branch}/protection`) are read into the types here; [`merge`]
//! makes the one view audit R3 judges. Either source can set a requirement.

use serde::Deserialize;

use crate::ports::{Protection, RequiredCheck};

/// One rule in force on a branch.
#[derive(Debug, Deserialize)]
pub(crate) struct Rule {
    /// The ruleset the rule comes from.
    #[serde(default)]
    pub(crate) ruleset_id: Option<u64>,
    /// What the rule requires.
    #[serde(flatten)]
    kind: RuleKind,
}

/// The kinds of rule R3 judges; every other kind is [`RuleKind::Other`].
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RuleKind {
    RequiredStatusChecks {
        parameters: StatusChecks,
    },
    PullRequest {
        #[serde(default)]
        parameters: PullRequestRule,
    },
    NonFastForward {},
    Deletion {},
    RequiredLinearHistory {},
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct StatusChecks {
    #[serde(default)]
    strict_required_status_checks_policy: bool,
    #[serde(default)]
    required_status_checks: Vec<RulesetCheck>,
}

#[derive(Debug, Deserialize)]
struct RulesetCheck {
    context: String,
    #[serde(default)]
    integration_id: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct PullRequestRule {
    #[serde(default)]
    allowed_merge_methods: Option<Vec<String>>,
}

/// A ruleset, for its bypass actors (`GET /repos/{o}/{r}/rulesets/{id}`).
#[derive(Debug, Deserialize)]
pub(crate) struct Ruleset {
    /// The ruleset's name.
    #[serde(default)]
    pub(crate) name: Option<String>,
    /// The actors that can bypass it. GitHub leaves the field out (or sends `null`) when the
    /// caller may not see them.
    #[serde(default)]
    pub(crate) bypass_actors: Option<Vec<serde_json::Value>>,
}

/// Classic branch protection.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Classic {
    #[serde(default)]
    required_status_checks: Option<ClassicChecks>,
    #[serde(default)]
    required_pull_request_reviews: Option<serde_json::Value>,
    #[serde(default)]
    enforce_admins: Option<Enabled>,
    #[serde(default)]
    required_linear_history: Option<Enabled>,
    #[serde(default)]
    allow_force_pushes: Option<Enabled>,
    #[serde(default)]
    allow_deletions: Option<Enabled>,
}

#[derive(Debug, Deserialize)]
struct ClassicChecks {
    #[serde(default)]
    strict: bool,
    #[serde(default)]
    contexts: Vec<String>,
    /// The checks with their source; newer than `contexts`, which names the same checks.
    #[serde(default)]
    checks: Option<Vec<ClassicCheck>>,
}

#[derive(Debug, Deserialize)]
struct ClassicCheck {
    context: String,
    /// The App whose run counts; `null` or `-1` for any source.
    #[serde(default)]
    app_id: Option<i64>,
}

/// What the rulesets in force say about bypassing them.
#[derive(Debug, Default)]
pub(crate) struct RulesetBypass {
    /// A ruleset lists bypass actors.
    pub(crate) visible: bool,
    /// The rulesets whose bypass actors the App can't see, by name (or id).
    pub(crate) hidden: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Enabled {
    #[serde(default)]
    enabled: bool,
}

fn enabled(flag: Option<&Enabled>) -> bool {
    flag.is_some_and(|f| f.enabled)
}

/// The one view of `rules` (with `bypass`: what their rulesets say about bypassing them) and
/// `classic` (none: the branch has no classic protection).
///
/// A requirement holds when either source sets it; the required checks are both sources' (each
/// pair of name and source once, rulesets first); the merge methods are those every restricting
/// ruleset allows. Bypass is possible when a ruleset has bypass actors or hides them (failing
/// closed), or when classic protection does not apply to administrators (`enforce_admins` off),
/// whatever the rulesets say.
pub(crate) fn merge(
    rules: &[Rule],
    bypass: RulesetBypass,
    classic: Option<&Classic>,
) -> Protection {
    let mut protection = Protection {
        exists: !rules.is_empty() || classic.is_some(),
        required_checks: Vec::new(),
        strict: false,
        pull_request_required: false,
        force_push_blocked: false,
        deletion_blocked: false,
        linear_history: false,
        allowed_merge_methods: None,
        bypass_possible: bypass.visible || !bypass.hidden.is_empty(),
        bypass_unknown: bypass.hidden,
    };
    for rule in rules {
        apply_rule(&mut protection, &rule.kind);
    }
    if let Some(classic) = classic {
        apply_classic(&mut protection, classic);
        if !enabled(classic.enforce_admins.as_ref()) {
            protection.bypass_possible = true;
        }
    }
    protection
}

fn apply_rule(protection: &mut Protection, kind: &RuleKind) {
    match kind {
        RuleKind::RequiredStatusChecks { parameters } => {
            protection.strict |= parameters.strict_required_status_checks_policy;
            for check in &parameters.required_status_checks {
                require(protection, &check.context, check.integration_id);
            }
        }
        RuleKind::PullRequest { parameters } => {
            protection.pull_request_required = true;
            if let Some(methods) = &parameters.allowed_merge_methods {
                protection.allowed_merge_methods = Some(match &protection.allowed_merge_methods {
                    None => methods.clone(),
                    Some(before) => before
                        .iter()
                        .filter(|m| methods.contains(m))
                        .cloned()
                        .collect(),
                });
            }
        }
        RuleKind::NonFastForward {} => protection.force_push_blocked = true,
        RuleKind::Deletion {} => protection.deletion_blocked = true,
        RuleKind::RequiredLinearHistory {} => protection.linear_history = true,
        RuleKind::Other => {}
    }
}

fn apply_classic(protection: &mut Protection, classic: &Classic) {
    if let Some(checks) = &classic.required_status_checks {
        protection.strict |= checks.strict;
        match &checks.checks {
            Some(list) => {
                for check in list {
                    let app_id = check.app_id.and_then(|id| u64::try_from(id).ok());
                    require(protection, &check.context, app_id);
                }
            }
            None => {
                for context in &checks.contexts {
                    require(protection, context, None);
                }
            }
        }
    }
    protection.pull_request_required |= classic.required_pull_request_reviews.is_some();
    protection.force_push_blocked |= !enabled(classic.allow_force_pushes.as_ref());
    protection.deletion_blocked |= !enabled(classic.allow_deletions.as_ref());
    protection.linear_history |= enabled(classic.required_linear_history.as_ref());
}

/// Adds the required check `context` from `app_id`, unless it is there already.
fn require(protection: &mut Protection, context: &str, app_id: Option<u64>) {
    let known = protection
        .required_checks
        .iter()
        .any(|c| c.context == context && c.app_id == app_id);
    if !known {
        protection.required_checks.push(RequiredCheck {
            context: context.to_owned(),
            app_id,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).expect("rules parse")
    }

    // AC: TU-06.3
    #[test]
    fn two_rulesets_allow_only_the_merge_methods_both_allow() {
        let rules = rules(
            r#"[
                {"type": "pull_request", "ruleset_id": 1, "parameters": {"allowed_merge_methods": ["squash", "rebase"]}},
                {"type": "pull_request", "ruleset_id": 2, "parameters": {"allowed_merge_methods": ["squash", "merge"]}},
                {"type": "required_linear_history", "ruleset_id": 2},
                {"type": "merge_queue", "ruleset_id": 2, "parameters": {"merge_method": "SQUASH"}}
            ]"#,
        );
        let protection = merge(&rules, RulesetBypass::default(), None);
        assert_eq!(
            protection.allowed_merge_methods,
            Some(vec!["squash".to_owned()])
        );
        assert!(protection.pull_request_required);
        assert!(protection.linear_history);
        assert!(!protection.bypass_possible);
    }

    // AC: TU-06.3
    #[test]
    fn classic_contexts_without_sources_require_any_source() {
        let classic: Classic = serde_json::from_str(
            r#"{"required_status_checks": {"strict": false, "contexts": ["gate"]},
                "enforce_admins": {"enabled": true},
                "allow_force_pushes": {"enabled": true}}"#,
        )
        .expect("classic parses");
        let protection = merge(&[], RulesetBypass::default(), Some(&classic));
        assert_eq!(
            protection.required_checks,
            vec![RequiredCheck {
                context: "gate".to_owned(),
                app_id: None
            }]
        );
        assert!(!protection.force_push_blocked);
        assert!(protection.deletion_blocked);
        assert!(!protection.pull_request_required);
        assert!(!protection.bypass_possible);
    }

    // AC: TU-06.3
    #[test]
    fn a_classic_check_of_any_source_has_no_app() {
        let classic: Classic = serde_json::from_str(
            r#"{"required_status_checks": {"strict": true, "contexts": ["gate"],
                "checks": [{"context": "gate", "app_id": -1}]}}"#,
        )
        .expect("classic parses");
        let protection = merge(&[], RulesetBypass::default(), Some(&classic));
        assert_eq!(protection.required_checks.len(), 1);
        assert_eq!(protection.required_checks[0].app_id, None);
        assert!(protection.strict);
    }

    // AC: TU-06.3
    #[test]
    fn classic_without_enforce_admins_can_be_bypassed_even_beside_a_ruleset() {
        let rules = rules(r#"[{"type": "deletion", "ruleset_id": 1}]"#);
        let lax: Classic = serde_json::from_str(r#"{"enforce_admins": {"enabled": false}}"#)
            .expect("classic parses");
        assert!(merge(&rules, RulesetBypass::default(), Some(&lax)).bypass_possible);
        let strict: Classic = serde_json::from_str(r#"{"enforce_admins": {"enabled": true}}"#)
            .expect("classic parses");
        assert!(!merge(&rules, RulesetBypass::default(), Some(&strict)).bypass_possible);
    }

    // AC: TU-06.3
    #[test]
    fn a_hidden_ruleset_makes_bypass_possible_and_is_named() {
        let rules = rules(r#"[{"type": "deletion", "ruleset_id": 1}]"#);
        let bypass = RulesetBypass {
            visible: false,
            hidden: vec!["main rules".to_owned()],
        };
        let protection = merge(&rules, bypass, None);
        assert!(protection.bypass_possible);
        assert_eq!(protection.bypass_unknown, vec!["main rules".to_owned()]);
    }
}
