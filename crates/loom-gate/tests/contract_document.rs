//! TU-06.1: the contract document defines every rule the audit and the contract check run.

use std::path::Path;

use loom_gate::audit::AUDIT_RULES;
use loom_gate::contract::CONTRACT_RULES;
use loom_gate::report::RuleId;
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

/// One `### R<n> <name>` section of the document.
struct RuleSection {
    heading: String,
    /// The text of every paragraph that starts with bold text, in order.
    paragraphs: Vec<String>,
    /// Whether an ordered list followed a paragraph that starts with `Fails when`.
    fails_when_list: bool,
}

fn sections(document: &str) -> Vec<RuleSection> {
    let mut out: Vec<RuleSection> = Vec::new();
    let mut in_heading: Option<HeadingLevel> = None;
    let mut heading = String::new();
    let mut paragraph: Option<String> = None;
    let mut after_fails_when = false;
    for event in Parser::new(document) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = Some(level);
                heading.clear();
            }
            Event::End(TagEnd::Heading(level)) => {
                in_heading = None;
                after_fails_when = false;
                if level == HeadingLevel::H3 {
                    out.push(RuleSection {
                        heading: heading.clone(),
                        paragraphs: Vec::new(),
                        fails_when_list: false,
                    });
                }
            }
            Event::Start(Tag::Paragraph) => paragraph = Some(String::new()),
            Event::End(TagEnd::Paragraph) => {
                if let (Some(text), Some(section)) = (paragraph.take(), out.last_mut()) {
                    after_fails_when = text.starts_with("Fails when");
                    section.paragraphs.push(text);
                }
            }
            Event::Start(Tag::List(Some(_))) if after_fails_when => {
                if let Some(section) = out.last_mut() {
                    section.fails_when_list = true;
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if in_heading.is_some() {
                    heading.push_str(&text);
                } else if let Some(p) = paragraph.as_mut() {
                    p.push_str(&text);
                }
            }
            _ => {}
        }
    }
    out
}

// AC: TU-06.1
#[test]
fn contract_document_defines_every_rule() -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/repo-contract.md");
    let document = std::fs::read_to_string(&path)?;
    let sections = sections(&document);
    for rule in RuleId::ALL {
        let want = format!("{rule} {}", rule.name());
        let section = sections
            .iter()
            .find(|s| s.heading == want)
            .ok_or_else(|| format!("no heading `{want}` in docs/repo-contract.md"))?;
        assert!(
            section.paragraphs.iter().any(|p| p.starts_with("Check")),
            "{want}: no `**Check` paragraph"
        );
        assert!(
            section.fails_when_list,
            "{want}: no `Fails when` list after its paragraph"
        );
    }
    let registered: Vec<RuleId> = AUDIT_RULES.iter().map(|r| r.id()).collect();
    assert_eq!(registered, RuleId::ALL, "AUDIT_RULES is exactly R1..R12");
    let contract: Vec<RuleId> = CONTRACT_RULES.iter().map(|r| r.id()).collect();
    assert_eq!(
        contract,
        [RuleId::R4, RuleId::R5, RuleId::R6, RuleId::R7, RuleId::R8],
        "CONTRACT_RULES is exactly R4..R8"
    );
    Ok(())
}
