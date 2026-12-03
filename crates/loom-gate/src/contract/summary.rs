//! Caps a check run's summary below GitHub's limit (65535 characters; a longer one is refused
//! with 422), so a report of any size gets posted.

/// The most characters a summary keeps, the closing line included: GitHub's 65535 less a margin.
pub const SUMMARY_CAP: usize = 60_000;

/// Room kept for the closing line.
const CLOSING_ROOM: usize = 100;

/// `text` when it has at most [`SUMMARY_CAP`] characters; otherwise its first whole lines that
/// fit, then a line `… N more lines not shown`. A first line too long to fit on its own is cut
/// on a character boundary and counted among the lines not shown.
#[must_use]
pub fn cap_summary(text: &str) -> String {
    if text.chars().count() <= SUMMARY_CAP {
        return text.to_owned();
    }
    let budget = SUMMARY_CAP - CLOSING_ROOM;
    let mut out = String::new();
    let mut used = 0;
    let mut lines = text.split_inclusive('\n');
    let mut hidden = 0;
    for line in lines.by_ref() {
        let size = line.chars().count();
        if used + size > budget {
            hidden = 1;
            if out.is_empty() {
                out.extend(line.chars().take(budget));
                out.push('\n');
            }
            break;
        }
        out.push_str(line);
        used += size;
    }
    hidden += lines.count();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    format!("{out}… {hidden} more lines not shown\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-06.3
    #[test]
    fn a_short_summary_is_kept_as_it_is() {
        assert_eq!(cap_summary("- **R4**: pass\n"), "- **R4**: pass\n");
        assert_eq!(cap_summary(""), "");
    }

    // AC: TU-06.3
    #[test]
    fn a_long_summary_keeps_whole_lines_and_says_how_many_are_left_out() {
        let line = "  - `src/ünïcode.rs` line removed\n";
        let text = line.repeat(10_000);
        let capped = cap_summary(&text);
        assert!(capped.chars().count() <= SUMMARY_CAP, "too long");
        let shown = capped.matches(line).count();
        assert!(shown > 1_000, "{shown}");
        assert!(
            capped.ends_with(&format!("… {} more lines not shown\n", 10_000 - shown)),
            "{}",
            &capped[capped.len() - 80..]
        );
    }

    // AC: TU-06.3
    #[test]
    fn a_single_huge_line_is_cut_on_a_char_boundary() {
        let text = format!("{}\nnext\n", "é".repeat(SUMMARY_CAP * 2));
        let capped = cap_summary(&text);
        assert!(capped.chars().count() <= SUMMARY_CAP);
        assert!(capped.starts_with("éé"));
        assert!(capped.ends_with("… 2 more lines not shown\n"), "{capped:?}");
    }
}
