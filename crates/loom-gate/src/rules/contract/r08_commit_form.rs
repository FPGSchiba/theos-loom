//! R8 (contract side): the title and every commit are Conventional Commits, and a Loom PR's
//! commits and body carry the trailers of its story and of one of its runs (ruling R-k,
//! decision 0042).
//! Merge commits are not judged: the input's commit list leaves them out (decision 0041).

use git_conventional::Commit;
use loom_core::run::RunId;

use crate::contract::{ContractInput, ContractRule};
use crate::ports::RunRecord;
use crate::report::{RuleId, RuleResult};
use crate::rules::common::{not_conventional, short};

/// The trailer that names the story of a Loom PR.
const STORY_TRAILER: &str = "Loom-Story";
/// The trailer that names the run of a Loom PR.
const RUN_TRAILER: &str = "Loom-Run";

/// R8 Conventional Commits.
pub struct CommitForm;

impl ContractRule for CommitForm {
    fn id(&self) -> RuleId {
        RuleId::R8
    }

    fn check(&self, input: &ContractInput) -> RuleResult {
        let mut reasons = Vec::new();
        if let Err(error) = Commit::parse(&input.pr.title) {
            reasons.push(format!(
                "the pull request title \"{}\" is not a Conventional Commit: {error}",
                input.pr.title
            ));
        }
        reasons.extend(input.commits.iter().filter_map(not_conventional));
        if let Some(run) = &input.run {
            for commit in &input.commits {
                // A commit that doesn't parse has no trailers to read; it failed above.
                let Ok(parsed) = Commit::parse(&commit.message) else {
                    continue;
                };
                let values = |token: &str| -> Vec<String> {
                    parsed
                        .footers()
                        .iter()
                        .filter(|f| f.token().as_str().eq_ignore_ascii_case(token))
                        .map(|f| f.value().trim().to_owned())
                        .collect()
                };
                let whose = format!("commit {}", short(&commit.sha));
                reasons.extend(trailer_reasons(&whose, values, run));
            }
            let body = |token: &str| body_trailers(&input.pr.body, token);
            reasons.extend(trailer_reasons("the pull request body", body, run));
        }
        RuleResult::fail(self.id(), reasons)
    }
}

/// The reasons `whose` trailers, as `values` gives them by token, don't fit `run`: a missing
/// trailer, a `Loom-Story` other than the record's story, a `Loom-Run` that isn't a run id or
/// isn't one of the record's runs (decision 0042).
fn trailer_reasons(
    whose: &str,
    values: impl Fn(&str) -> Vec<String>,
    run: &RunRecord,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let story = &run.story;
    let stories = values(STORY_TRAILER);
    if stories.is_empty() {
        reasons.push(format!(
            "{whose} lacks the trailer `{STORY_TRAILER}: {story}`"
        ));
    }
    reasons.extend(stories.iter().filter(|value| *value != story).map(|value| {
        format!("{whose} has `{STORY_TRAILER}: {value}`; the run record says `{story}`")
    }));
    let runs = values(RUN_TRAILER);
    if runs.is_empty() {
        reasons.push(format!(
            "{whose} lacks the trailer `{RUN_TRAILER}: <run id>` (a run of {story}: {})",
            run.runs_text()
        ));
    }
    for value in &runs {
        match value.parse::<RunId>() {
            Err(_) => reasons.push(format!(
                "{whose} has `{RUN_TRAILER}: {value}`, which isn't a run id"
            )),
            Ok(id) if !run.runs.contains(&id) => reasons.push(format!(
                "{whose} has `{RUN_TRAILER}: {value}`, which is not one of the runs of {story} in the run record ({})",
                run.runs_text()
            )),
            Ok(_) => {}
        }
    }
    reasons
}

/// The values of the `token` trailer lines (`<token>: <value>`) of a pull request body. A body
/// is no commit message, so its trailers are read line by line wherever they stand.
fn body_trailers(body: &str, token: &str) -> Vec<String> {
    body.lines()
        .filter_map(|line| line.trim().split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case(token))
        .map(|(_, value)| value.trim().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::body_trailers;

    #[test]
    fn body_trailers_are_read_by_token_whatever_the_case() {
        let body = "Did a thing.\n\nLoom-Story: ED-1\nloom-run:  run-1 \nLoom-Story: ED-2";
        assert_eq!(body_trailers(body, "Loom-Story"), ["ED-1", "ED-2"]);
        assert_eq!(body_trailers(body, "Loom-Run"), ["run-1"]);
        assert_eq!(
            body_trailers("no trailers", "Loom-Run"),
            Vec::<String>::new()
        );
    }
}
