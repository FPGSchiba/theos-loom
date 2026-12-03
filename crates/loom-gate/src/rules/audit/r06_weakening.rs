//! R6 (audit side): the weakening rules and thresholds of `.loom/weakening/` are usable.

use crate::audit::{AuditInput, AuditRule};
use crate::config::LOOM_TOML_FILE;
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, Reasons, RuleId, RuleResult};
use crate::weakening::{BUILTIN_IDS, load_rules, threshold_number};

/// R6 No weakening.
pub struct Weakening;

impl AuditRule for Weakening {
    fn id(&self) -> RuleId {
        RuleId::R6
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let config = match &input.loom.weakening {
                Ok(config) => config,
                Err(error) => return RuleResult::fail(self.id(), vec![error.to_string()]),
            };
            let mut reasons = Reasons::new();
            if let Err(found) = load_rules(config) {
                reasons.extend(found);
            }
            for id in &config.loom.disable {
                if !BUILTIN_IDS.contains(&id.as_str()) {
                    reasons.push(format!(
                        "{LOOM_TOML_FILE}: `disable` names `{id}`, which is no built-in rule (built-in ids: {})",
                        BUILTIN_IDS.join(", ")
                    ));
                }
            }
            for threshold in &config.loom.threshold {
                match input.checkout.read(&input.commit, &threshold.file).await {
                    Err(error) => reasons.could_not_judge(CouldNotJudge(format!(
                        "could not read `{}`: {error}",
                        threshold.file
                    ))),
                    Ok(None) => reasons.push(format!(
                        "{LOOM_TOML_FILE}: the threshold file `{}` is missing",
                        threshold.file
                    )),
                    Ok(Some(bytes)) => {
                        if let Err(reason) =
                            threshold_number(&threshold.file, &bytes, &threshold.pointer)
                        {
                            reasons.push(format!("{LOOM_TOML_FILE}: {reason}"));
                        }
                    }
                }
            }
            reasons.into_result(self.id())
        })
    }
}
