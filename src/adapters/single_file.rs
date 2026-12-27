//! Adapters where the whole file is one entry: Claude auto-memory files,
//! Antigravity rule files, and plain Markdown (Hermes SOUL.md).

use super::frontmatter;
use super::{ParseOpts, Parsed, RawEntry, truncate_title};
use crate::model::{FormatIssue, Severity};

fn one(text: &str, opts: &ParseOpts, title: String) -> Parsed {
    Parsed {
        preamble: String::new(),
        entries: vec![RawEntry {
            anchor: opts.file_name.clone(),
            title,
            body: text.to_string(),
        }],
        issues: Vec::new(),
    }
}

fn stem(name: &str) -> String {
    name.strip_suffix(".md")
        .unwrap_or(name)
        .replace(['_', '-'], " ")
}

fn first_heading(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| {
            l.strip_prefix('#')
                .map(|r| r.trim_start_matches('#').trim().to_string())
        })
        .filter(|s| !s.is_empty())
}

pub fn parse_auto_memory(text: &str, opts: &ParseOpts) -> Parsed {
    if opts.is_index {
        return one(text, opts, "Memory index".into());
    }
    let mut issues = Vec::new();
    let mut title = stem(&opts.file_name);
    match frontmatter::parse(text) {
        None => issues.push(FormatIssue {
            severity: Severity::Error,
            anchor: Some(opts.file_name.clone()),
            message: "memory file has no YAML frontmatter".into(),
        }),
        Some(Err(e)) => issues.push(FormatIssue {
            severity: Severity::Error,
            anchor: Some(opts.file_name.clone()),
            message: e,
        }),
        Some(Ok(fm)) => {
            for key in ["name", "description"] {
                if fm.get(key).is_none_or(str::is_empty) {
                    issues.push(FormatIssue {
                        severity: Severity::Error,
                        anchor: Some(opts.file_name.clone()),
                        message: format!("frontmatter is missing \"{key}\""),
                    });
                }
            }
            if fm.get("metadata.type").or(fm.get("type")).is_none() {
                issues.push(FormatIssue {
                    severity: Severity::Warn,
                    anchor: Some(opts.file_name.clone()),
                    message: "frontmatter has no metadata.type".into(),
                });
            }
            if let Some(n) = fm.get("name").filter(|s| !s.is_empty()) {
                title = n.to_string();
            }
        }
    }
    let mut p = one(text, opts, truncate_title(&title));
    p.issues = issues;
    p
}

pub fn parse_rule(text: &str, opts: &ParseOpts) -> Parsed {
    let mut issues = Vec::new();
    let mut title = None;
    match frontmatter::parse(text) {
        Some(Err(e)) => issues.push(FormatIssue {
            severity: Severity::Error,
            anchor: Some(opts.file_name.clone()),
            message: e,
        }),
        Some(Ok(fm)) => {
            title = fm.get("name").or(fm.get("description")).map(str::to_string);
            if title.is_none() {
                title = first_heading(&text[fm.body_start..]);
            }
        }
        None => title = first_heading(text),
    }
    let mut p = one(
        text,
        opts,
        truncate_title(&title.unwrap_or_else(|| stem(&opts.file_name))),
    );
    p.issues = issues;
    p
}

pub fn parse_plain(text: &str, opts: &ParseOpts) -> Parsed {
    one(
        text,
        opts,
        truncate_title(&first_heading(text).unwrap_or_else(|| stem(&opts.file_name))),
    )
}

/// Links in a Claude `MEMORY.md` index: (title, target file).
pub fn index_links(text: &str) -> Vec<(String, String)> {
    let re = regex::Regex::new(r"\[([^\]]*)\]\(([^)\s]+)\)").expect("static regex");
    re.captures_iter(text)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(name: &str, is_index: bool) -> ParseOpts {
        ParseOpts {
            heading_level: None,
            file_name: name.into(),
            is_index,
        }
    }

    #[test]
    fn auto_memory_frontmatter() {
        let p = parse_auto_memory(
            "---\nname: x\ndescription: y\nmetadata:\n  type: user\n---\nbody\n",
            &opts("x.md", false),
        );
        assert!(p.issues.is_empty());
        assert_eq!(p.entries[0].title, "x");
        let p = parse_auto_memory("no frontmatter", &opts("x.md", false));
        assert_eq!(p.issues[0].severity, Severity::Error);
    }

    #[test]
    fn links() {
        let l = index_links("- [A](a.md) — x\n- [B c](b_c.md) — y\n");
        assert_eq!(
            l,
            vec![("A".into(), "a.md".into()), ("B c".into(), "b_c.md".into())]
        );
    }

    #[test]
    fn rule_titles() {
        assert_eq!(
            parse_rule("# Hello\nx", &opts("r.md", false)).entries[0].title,
            "Hello"
        );
        assert_eq!(
            parse_rule("plain", &opts("my_rule.md", false)).entries[0].title,
            "my rule"
        );
    }
}
