//! Format adapters. Each one is pure: text in, entries out; entries in, text
//! out. `render(parse(x)) == x` byte for byte for every input.

pub mod frontmatter;
pub mod hermes_memory;
pub mod markdown_sections;
pub mod single_file;

use crate::model::{AdapterKind, FormatIssue};

#[derive(Debug, Clone, PartialEq)]
pub struct RawEntry {
    pub anchor: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    pub preamble: String,
    pub entries: Vec<RawEntry>,
    pub issues: Vec<FormatIssue>,
}

#[derive(Debug, Clone, Default)]
pub struct ParseOpts {
    /// Fixed split level for markdown sections; `None` = detect.
    pub heading_level: Option<u8>,
    /// File name, used for titles and anchors of one-entry files.
    pub file_name: String,
    /// Claude auto-memory index file (MEMORY.md).
    pub is_index: bool,
}

pub fn parse(kind: AdapterKind, text: &str, opts: &ParseOpts) -> Parsed {
    match kind {
        AdapterKind::MarkdownSections => markdown_sections::parse(text, opts.heading_level),
        AdapterKind::HermesMemory => hermes_memory::parse(text),
        AdapterKind::ClaudeAutoMemory => single_file::parse_auto_memory(text, opts),
        AdapterKind::AntigravityRules => single_file::parse_rule(text, opts),
        AdapterKind::PlainMarkdown => single_file::parse_plain(text, opts),
    }
}

pub fn render(kind: AdapterKind, preamble: &str, bodies: &[&str]) -> String {
    match kind {
        AdapterKind::HermesMemory => hermes_memory::render(bodies),
        _ => {
            let mut out = String::with_capacity(
                preamble.len() + bodies.iter().map(|b| b.len()).sum::<usize>(),
            );
            out.push_str(preamble);
            for b in bodies {
                out.push_str(b);
            }
            out
        }
    }
}

/// Character count the way the agent counts it. Hermes counts Python `len()`
/// of the joined entries, i.e. Unicode scalar values.
pub fn count_chars(text: &str) -> usize {
    text.chars().count()
}

/// Make an inserted or replaced body safe to place next to its neighbours.
pub fn normalize_body(kind: AdapterKind, body: &str, is_last: bool) -> String {
    match kind {
        AdapterKind::MarkdownSections => {
            let mut b = body.to_string();
            if !b.ends_with('\n') {
                b.push('\n');
            }
            if !is_last && !b.ends_with("\n\n") {
                b.push('\n');
            }
            b
        }
        AdapterKind::HermesMemory => body.trim_matches('\n').to_string(),
        _ => body.to_string(),
    }
}

/// Edit-time checks on a body before it goes into a file.
pub fn check_body(kind: AdapterKind, body: &str) -> Result<(), String> {
    match kind {
        AdapterKind::HermesMemory => {
            if body.contains("\n§\n") {
                return Err("a Hermes entry cannot contain the \"\\n§\\n\" delimiter".into());
            }
            if body.trim().is_empty() {
                return Err("a Hermes entry cannot be empty".into());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub fn truncate_title(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() > 60 {
        let mut out: String = t.chars().take(57).collect();
        out.push('…');
        out
    } else {
        t.to_string()
    }
}
