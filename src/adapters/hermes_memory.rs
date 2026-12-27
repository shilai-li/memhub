//! Hermes `MEMORY.md` / `USER.md`: entries joined with "\n§\n", exactly as
//! Hermes's own memory store writes them.

use super::{Parsed, RawEntry, truncate_title};
use crate::model::{FormatIssue, Severity};

pub const DELIM: &str = "\n§\n";

pub fn parse(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    if text.is_empty() {
        return parsed;
    }
    for (i, body) in text.split(DELIM).enumerate() {
        let anchor = format!("§ {}", i + 1);
        if body.trim().is_empty() {
            parsed.issues.push(FormatIssue {
                severity: Severity::Warn,
                anchor: Some(anchor.clone()),
                message: "empty entry".into(),
            });
        }
        let first = body
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("(empty)");
        parsed.entries.push(RawEntry {
            anchor,
            title: truncate_title(first),
            body: body.to_string(),
        });
    }
    parsed
}

pub fn render(bodies: &[&str]) -> String {
    bodies.join(DELIM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_count() {
        for t in ["a\n§\nb", "", "only", "a\n§\n\n§\nc\n", "x\n§\n"] {
            let p = parse(t);
            let bodies: Vec<&str> = p.entries.iter().map(|e| e.body.as_str()).collect();
            assert_eq!(render(&bodies), t);
        }
        let p = parse("ä\n§\nb");
        assert_eq!(p.entries.len(), 2);
        assert_eq!(super::super::count_chars("ä\n§\nb"), 5);
    }
}
