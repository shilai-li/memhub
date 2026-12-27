//! Markdown files split at heading lines outside code fences.

use std::collections::HashMap;

use super::{Parsed, RawEntry};
use crate::model::{FormatIssue, Severity};

struct Heading {
    offset: usize,
    level: u8,
    title: String,
}

fn heading_of(line: &str) -> Option<(u8, String)> {
    let t = line.trim_end_matches(['\n', '\r']);
    let n = t.bytes().take_while(|&b| b == b'#').count();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &t[n..];
    if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim().to_string();
    Some((n as u8, title))
}

/// `(char, run length)` when the line opens or closes a fence.
fn fence_of(line: &str) -> Option<(u8, usize, bool)> {
    let t = line.trim_end_matches(['\n', '\r']);
    let indent = t.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return None;
    }
    let s = &t[indent..];
    let c = *s.as_bytes().first()?;
    if c != b'`' && c != b'~' {
        return None;
    }
    let n = s.bytes().take_while(|&b| b == c).count();
    if n < 3 {
        return None;
    }
    let only_run = s[n..].trim().is_empty();
    Some((c, n, only_run))
}

fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if let Some((c, n, only_run)) = fence_of(line) {
            match fence {
                None => fence = Some((c, n)),
                Some((oc, on)) if oc == c && n >= on && only_run => fence = None,
                _ => {}
            }
        } else if fence.is_none()
            && let Some((level, title)) = heading_of(line)
        {
            out.push(Heading {
                offset,
                level,
                title,
            });
        }
        offset += line.len();
    }
    out
}

/// Shallowest level that yields at least two sections; a file with a single
/// heading splits at that heading.
pub fn detect_level(text: &str) -> Option<u8> {
    let hs = headings(text);
    if hs.is_empty() {
        return None;
    }
    for l in 1..=6u8 {
        if hs.iter().filter(|h| h.level <= l).count() >= 2 {
            return Some(l);
        }
    }
    hs.iter().map(|h| h.level).min()
}

pub fn parse(text: &str, level: Option<u8>) -> Parsed {
    let hs = headings(text);
    let level = level.or_else(|| detect_level(text));
    let splits: Vec<&Heading> = match level {
        Some(l) => hs.iter().filter(|h| h.level <= l).collect(),
        None => Vec::new(),
    };

    let mut parsed = Parsed::default();
    if splits.is_empty() {
        if !text.is_empty() {
            parsed.entries.push(RawEntry {
                anchor: "(whole file)".into(),
                title: "(no headings)".into(),
                body: text.to_string(),
            });
        }
        return parsed;
    }

    parsed.preamble = text[..splits[0].offset].to_string();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (i, h) in splits.iter().enumerate() {
        let end = splits.get(i + 1).map(|n| n.offset).unwrap_or(text.len());
        let base = format!("{} {}", "#".repeat(h.level as usize), h.title);
        let count = seen.entry(base.clone()).or_insert(0);
        *count += 1;
        let anchor = if *count == 1 {
            base.clone()
        } else {
            parsed.issues.push(FormatIssue {
                severity: Severity::Warn,
                anchor: Some(base.clone()),
                message: format!("duplicate heading \"{base}\""),
            });
            format!("{base} ({count})")
        };
        parsed.entries.push(RawEntry {
            anchor,
            title: if h.title.is_empty() {
                "(untitled)".into()
            } else {
                h.title.clone()
            },
            body: text[h.offset..end].to_string(),
        });
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(t: &str) -> Parsed {
        let p = parse(t, None);
        let mut s = p.preamble.clone();
        for e in &p.entries {
            s.push_str(&e.body);
        }
        assert_eq!(s, t);
        p
    }

    #[test]
    fn detects_level_two_under_single_title() {
        let p = roundtrip("# Global\n\nintro\n\n## Git\n\n- a\n\n## Shell\n- b\n");
        let a: Vec<_> = p.entries.iter().map(|e| e.anchor.as_str()).collect();
        assert_eq!(a, ["# Global", "## Git", "## Shell"]);
    }

    #[test]
    fn level_one_files() {
        let p = roundtrip("# A\nx\n### sub\n# B\ny");
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.entries[0].body, "# A\nx\n### sub\n");
    }

    #[test]
    fn ignores_headings_in_fences() {
        let p = roundtrip("## A\n```sh\n## not a heading\n```\n## B\n");
        assert_eq!(p.entries.len(), 2);
    }

    #[test]
    fn preamble_and_no_headings() {
        let p = roundtrip("preface\n## A\n");
        assert_eq!(p.preamble, "preface\n");
        let p = roundtrip("just text\n");
        assert_eq!(p.entries[0].anchor, "(whole file)");
        let p = roundtrip("");
        assert!(p.entries.is_empty());
    }

    #[test]
    fn duplicate_headings_get_suffix() {
        let p = roundtrip("## A\n## A\n");
        assert_eq!(p.entries[1].anchor, "## A (2)");
        assert_eq!(p.issues.len(), 1);
    }

    #[test]
    fn crlf_and_hash_without_space() {
        let p = roundtrip("## A\r\n#tag\r\n## B\r\n");
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.entries[0].title, "A");
    }
}
