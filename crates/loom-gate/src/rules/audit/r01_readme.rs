//! R1: a README for people and a `CLAUDE.md` with the repo's check commands.

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{Reasons, RuleId, RuleResult};

/// R1 README and agent instructions.
pub struct Readme;

impl AuditRule for Readme {
    fn id(&self) -> RuleId {
        RuleId::R1
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let mut reasons = Reasons::new();
            readme(input, &mut reasons).await;
            claude_md(input, &mut reasons).await;
            reasons.into_result(self.id())
        })
    }
}

/// `README.md` or `README` at the root, not empty after trimming.
async fn readme(input: &AuditInput<'_>, reasons: &mut Reasons) {
    let present: Vec<&str> = ["README.md", "README"]
        .into_iter()
        .filter(|name| input.has_file(name))
        .collect();
    let Some(first) = present.first() else {
        reasons.push("there is no README.md or README at the root".to_owned());
        return;
    };
    let mut filled = false;
    for name in &present {
        match input.read_text(name).await {
            Ok(Some(text)) if !text.trim().is_empty() => filled = true,
            Ok(_) => {}
            Err(error) => {
                reasons.could_not_judge(error);
                return;
            }
        }
    }
    if !filled {
        reasons.push(format!("{first} is empty"));
    }
}

/// `CLAUDE.md` at the root, not empty, holding the command of every declared check.
async fn claude_md(input: &AuditInput<'_>, reasons: &mut Reasons) {
    if !input.has_file("CLAUDE.md") {
        reasons.push("there is no CLAUDE.md at the root".to_owned());
        return;
    }
    let text = match input.read_text("CLAUDE.md").await {
        Ok(Some(text)) => text,
        Ok(None) => return,
        Err(error) => {
            reasons.could_not_judge(error);
            return;
        }
    };
    if text.trim().is_empty() {
        reasons.push("CLAUDE.md is empty".to_owned());
        return;
    }
    // A checks.toml that cannot be read is R2's failure; there are no commands to look for.
    if let Ok(checks) = &input.loom.checks {
        for check in checks.check.iter().filter(|c| !c.command.is_empty()) {
            if !text.contains(&check.command) {
                reasons.push(format!(
                    "CLAUDE.md does not contain the command `{}` of the declared check `{}`",
                    check.command, check.name
                ));
            }
        }
    }
}
