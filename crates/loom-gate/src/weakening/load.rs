//! Loads the rules: the built-in packs minus `disable`, plus the repo's rule files.

use std::error::Error;

use ast_grep_config::{GlobalRules, RuleCollection, RuleConfig, SerializableRuleConfig, Severity};
use ast_grep_language::SupportLang;

use super::builtin::PACKS;
use super::ratchet::{Ratchet, RatchetDirection};
use crate::config::WeakeningConfig;

/// The `metadata` key that makes an ast-grep rule a ratchet.
const RATCHET_KEY: &str = "loom-ratchet";

/// A compiled rule document, before it joins the rule of its id.
struct Compiled {
    id: String,
    direction: RatchetDirection,
    message: String,
    rule: RuleConfig<SupportLang>,
}

/// The documents of one id, as they are collected.
struct Group {
    id: String,
    source: String,
    direction: RatchetDirection,
    message: String,
    configs: Vec<RuleConfig<SupportLang>>,
}

/// The enabled rules: Loom's built-ins minus `config.loom.disable`, then the repo's files in
/// path order. The documents of one file that share an id form one rule (one per grammar).
///
/// # Errors
/// Every problem as a reason that names the file: YAML that doesn't parse, a language Loom isn't
/// built with, a missing or wrong `metadata.loom-ratchet`, a rule ast-grep refuses, a bad glob,
/// an id used twice.
pub fn load_rules(config: &WeakeningConfig) -> Result<Vec<Ratchet>, Vec<String>> {
    let mut groups: Vec<Group> = Vec::new();
    let mut reasons = Vec::new();
    let builtins = PACKS.iter().map(|(name, text)| (*name, *text, true));
    let repo = config
        .rules
        .iter()
        .map(|file| (file.path.as_str(), file.text.as_str(), false));
    for (source, text, builtin) in builtins.chain(repo) {
        let documents =
            match ast_grep_config::from_multiple::<SerializableRuleConfig<SupportLang>>(text) {
                Ok(documents) => documents,
                Err(error) => {
                    reasons.push(format!("{source}: {}", chain(&error)));
                    continue;
                }
            };
        for document in documents {
            if builtin && config.loom.disable.contains(&document.id) {
                continue;
            }
            match compile(document) {
                Ok(compiled) => add(&mut groups, &mut reasons, source, compiled),
                Err(reason) => reasons.push(format!("{source}: {reason}")),
            }
        }
    }
    let mut ratchets = Vec::new();
    for group in groups {
        match RuleCollection::try_new(group.configs) {
            Ok(rules) => ratchets.push(Ratchet::new(
                group.id,
                group.direction,
                group.message,
                group.source,
                rules,
            )),
            Err(error) => reasons.push(format!(
                "{}: rule `{}`: a `files` or `ignores` glob: {}",
                group.source,
                group.id,
                chain(&error)
            )),
        }
    }
    if reasons.is_empty() {
        Ok(ratchets)
    } else {
        Err(reasons)
    }
}

/// Adds a compiled document to the rule of its id, or starts one. An id that another file uses,
/// or that the same file uses with another direction, is a reason.
fn add(groups: &mut Vec<Group>, reasons: &mut Vec<String>, source: &str, compiled: Compiled) {
    let Compiled {
        id,
        direction,
        message,
        rule,
    } = compiled;
    match groups.iter_mut().find(|g| g.id == id) {
        Some(group) if group.source == source && group.direction == direction => {
            group.configs.push(rule);
        }
        Some(group) => reasons.push(format!(
            "{source}: rule `{id}`: the id is already a rule of {} (ids are unique; documents of \
             one file share one only with the same `{RATCHET_KEY}`)",
            group.source
        )),
        None => groups.push(Group {
            id,
            source: source.to_owned(),
            direction,
            message,
            configs: vec![rule],
        }),
    }
}

/// Compiles one rule document; `fix`, `rewriters` and `severity` are ignored (every rule counts).
fn compile(mut document: SerializableRuleConfig<SupportLang>) -> Result<Compiled, String> {
    let id = document.id.clone();
    if id.is_empty() {
        return Err("a rule without an `id`".to_owned());
    }
    let direction = direction(&document).map_err(|why| format!("rule `{id}`: {why}"))?;
    let message = document.message.clone();
    document.fix = None;
    document.rewriters = None;
    document.severity = Severity::Hint;
    let rule = RuleConfig::try_from(document, &GlobalRules::default())
        .map_err(|error| format!("rule `{id}`: {}", chain(&error)))?;
    Ok(Compiled {
        id,
        direction,
        message,
        rule,
    })
}

/// The document's `metadata.loom-ratchet`.
fn direction(document: &SerializableRuleConfig<SupportLang>) -> Result<RatchetDirection, String> {
    let metadata = document
        .metadata
        .as_ref()
        .and_then(|m| serde_json::to_value(m).ok());
    let value = metadata.as_ref().and_then(|m| m.get(RATCHET_KEY));
    match value.and_then(serde_json::Value::as_str) {
        Some("no-more") => Ok(RatchetDirection::NoMore),
        Some("no-fewer") => Ok(RatchetDirection::NoFewer),
        Some(other) => Err(format!(
            "`metadata.{RATCHET_KEY}` is `{other}`, expected `no-more` or `no-fewer`"
        )),
        None => Err(format!(
            "`metadata.{RATCHET_KEY}` is missing (`no-more` or `no-fewer`)"
        )),
    }
}

/// `error` and its sources, joined.
fn chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}
