//! Lint rules. Each rule is a small function over FileDocs producing Findings.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use crate::adapters::single_file;
use crate::config::Config;
use crate::core::sha256_hex;
use crate::model::*;

pub const RULES: &[(&str, Severity, bool, &str)] = &[
    (
        "budget",
        Severity::Error,
        true,
        "file over its character budget",
    ),
    (
        "privacy",
        Severity::Error,
        true,
        "email addresses and configured account identifiers",
    ),
    (
        "secrets",
        Severity::Error,
        true,
        "API keys, tokens, private keys",
    ),
    (
        "format",
        Severity::Error,
        true,
        "adapter validation failures",
    ),
    (
        "broken_index",
        Severity::Error,
        false,
        "MEMORY.md links to a missing file, or a file is not in the index",
    ),
    (
        "duplicate",
        Severity::Warn,
        false,
        "same or near-same entry in another file",
    ),
    (
        "drift",
        Severity::Info,
        false,
        "same entry differs between hosts",
    ),
    (
        "stale",
        Severity::Info,
        false,
        "file not modified for a long time",
    ),
    (
        "size",
        Severity::Info,
        false,
        "single entry larger than the size limit",
    ),
    (
        "misplaced",
        Severity::Info,
        false,
        "project-specific wording in a global file",
    ),
];

pub fn rule_blocks(rule: &str) -> bool {
    RULES.iter().any(|(r, _, b, _)| *r == rule && *b)
}

fn finding(
    doc: &FileDoc,
    entry: Option<&Entry>,
    rule: &str,
    severity: Severity,
    message: String,
    detail: &str,
) -> Finding {
    let anchor = entry.map(|e| e.anchor.clone());
    Finding {
        rule: rule.to_string(),
        severity,
        host: doc.host.clone(),
        path: doc.path.clone(),
        rel_path: doc.rel_path.clone(),
        agent: doc.agent,
        entry: entry.map(|e| e.id.clone()),
        anchor: anchor.clone(),
        message,
        blocks: rule_blocks(rule) && severity == Severity::Error,
        key: format!(
            "{rule}|{}|{}|{detail}",
            doc.rel_path,
            anchor.unwrap_or_default()
        ),
    }
}

fn email_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)\b([a-z0-9._%+-]+)@([a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,})\b").unwrap()
    })
}

fn secret_res() -> &'static [(&'static str, Regex)] {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| {
        [
            ("private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
            ("AWS access key", r"\bAKIA[0-9A-Z]{16}\b"),
            ("GitHub token", r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b"),
            ("GitHub token", r"\bgithub_pat_[A-Za-z0-9_]{40,}\b"),
            ("Anthropic key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
            ("OpenAI-style key", r"\bsk-(?:proj-)?[A-Za-z0-9]{32,}\b"),
            ("Slack token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
            ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
            (
                "credential assignment",
                r#"(?i)\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|secret[_-]?key|client[_-]?secret|password)\b\s*[:=]\s*['"]?[A-Za-z0-9_\-/+]{16,}"#,
            ),
        ]
        .into_iter()
        .map(|(n, r)| (n, Regex::new(r).unwrap()))
        .collect()
    })
}

fn short_hash(s: &str) -> String {
    sha256_hex(s.as_bytes())[..12].to_string()
}

/// Privacy and secret matches; the matched text is never put in a message.
fn sensitive(cfg: &Config, doc: &FileDoc, out: &mut Vec<Finding>) {
    let extra: Vec<Regex> = cfg
        .lint
        .privacy
        .extra_patterns
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect();
    let allowed = |m: &str| cfg.lint.allow.iter().any(|a| a == m);
    for e in &doc.entries {
        if cfg.rule_enabled("privacy") {
            for c in email_re().captures_iter(&e.body) {
                let m = c.get(0).unwrap().as_str();
                if c[1].eq_ignore_ascii_case("git") || allowed(m) {
                    continue;
                }
                out.push(finding(
                    doc,
                    Some(e),
                    "privacy",
                    Severity::Error,
                    "contains an email address".into(),
                    &short_hash(m),
                ));
            }
            for r in &extra {
                for m in r.find_iter(&e.body) {
                    if allowed(m.as_str()) {
                        continue;
                    }
                    out.push(finding(
                        doc,
                        Some(e),
                        "privacy",
                        Severity::Error,
                        "matches a configured private identifier pattern".into(),
                        &short_hash(m.as_str()),
                    ));
                }
            }
        }
        if cfg.rule_enabled("secrets") {
            for (name, r) in secret_res() {
                for m in r.find_iter(&e.body) {
                    if allowed(m.as_str()) {
                        continue;
                    }
                    out.push(finding(
                        doc,
                        Some(e),
                        "secrets",
                        Severity::Error,
                        format!("looks like a {name}"),
                        &short_hash(m.as_str()),
                    ));
                }
            }
        }
    }
}

fn budget(cfg: &Config, doc: &FileDoc, out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("budget") {
        return;
    }
    if let Some(b) = doc.budget
        && doc.chars > b
    {
        out.push(finding(
            doc,
            None,
            "budget",
            Severity::Error,
            format!("{} / {} chars, {} over budget", doc.chars, b, doc.chars - b),
            "",
        ));
    }
}

fn format(cfg: &Config, doc: &FileDoc, out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("format") {
        return;
    }
    for i in &doc.format_issues {
        let e = i
            .anchor
            .as_ref()
            .and_then(|a| doc.entries.iter().find(|e| &e.anchor == a));
        let mut f = finding(
            doc,
            e,
            "format",
            i.severity,
            i.message.clone(),
            &short_hash(&i.message),
        );
        if e.is_none() {
            f.anchor = i.anchor.clone();
        }
        out.push(f);
    }
}

fn stale(cfg: &Config, doc: &FileDoc, now: u64, out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("stale") {
        return;
    }
    if let Some(m) = doc.mtime {
        let days = now.saturating_sub(m) / 86_400;
        if days > cfg.stale_days {
            out.push(finding(
                doc,
                None,
                "stale",
                Severity::Info,
                format!(
                    "not modified for {days} days (threshold {})",
                    cfg.stale_days
                ),
                "",
            ));
        }
    }
}

fn size(cfg: &Config, doc: &FileDoc, out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("size") {
        return;
    }
    for e in &doc.entries {
        if e.body.len() > cfg.lint.size_bytes {
            out.push(finding(
                doc,
                Some(e),
                "size",
                Severity::Info,
                format!(
                    "entry is {:.1} KB (limit {:.1} KB)",
                    e.body.len() as f64 / 1024.0,
                    cfg.lint.size_bytes as f64 / 1024.0
                ),
                "",
            ));
        }
    }
}

fn misplaced(cfg: &Config, doc: &FileDoc, projects: &[String], out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("misplaced") || doc.scope != "global" || projects.is_empty() {
        return;
    }
    let res: Vec<(String, Regex)> = projects
        .iter()
        .filter_map(|p| {
            Regex::new(&format!(
                r"(?i)(?:^|[^A-Za-z0-9_-]){}(?:$|[^A-Za-z0-9_-])",
                regex::escape(p)
            ))
            .ok()
            .map(|r| (p.clone(), r))
        })
        .collect();
    let file = doc.file_name().to_lowercase();
    for e in &doc.entries {
        for (p, r) in &res {
            // A global rule *about* a tool names it in its file or heading.
            let lp = p.to_lowercase();
            if file.contains(&lp) || e.anchor.to_lowercase().contains(&lp) {
                continue;
            }
            if r.is_match(&e.body) {
                out.push(finding(
                    doc,
                    Some(e),
                    "misplaced",
                    Severity::Info,
                    format!("mentions project \"{p}\" in a global file"),
                    p,
                ));
            }
        }
    }
}

/// Rules that look at one file at a time.
pub fn lint_doc(cfg: &Config, doc: &FileDoc, now: u64, projects: &[String]) -> Vec<Finding> {
    let mut out = Vec::new();
    budget(cfg, doc, &mut out);
    sensitive(cfg, doc, &mut out);
    format(cfg, doc, &mut out);
    stale(cfg, doc, now, &mut out);
    size(cfg, doc, &mut out);
    misplaced(cfg, doc, projects, &mut out);
    out
}

fn broken_index(cfg: &Config, docs: &[&FileDoc], out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("broken_index") {
        return;
    }
    let mut dirs: BTreeMap<String, Vec<&FileDoc>> = BTreeMap::new();
    for d in docs
        .iter()
        .filter(|d| d.adapter == AdapterKind::ClaudeAutoMemory)
    {
        let dir = d
            .rel_path
            .rsplit_once('/')
            .map(|x| x.0.to_string())
            .unwrap_or_default();
        dirs.entry(dir).or_default().push(d);
    }
    for files in dirs.values() {
        let index = files.iter().find(|d| d.kind == Kind::Index);
        let names: HashSet<&str> = files.iter().map(|d| d.file_name()).collect();
        let linked: HashSet<String> = index
            .map(|i| {
                single_file::index_links(&i.preamble_and_body())
                    .into_iter()
                    .map(|(_, t)| t)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(i) = index {
            for t in &linked {
                if !t.contains("://") && !names.contains(t.as_str()) {
                    out.push(finding(
                        i,
                        i.entries.first(),
                        "broken_index",
                        Severity::Error,
                        format!("links to {t}, which does not exist"),
                        t,
                    ));
                }
            }
        }
        for d in files.iter().filter(|d| d.kind != Kind::Index) {
            if !linked.contains(d.file_name()) {
                let msg = if index.is_some() {
                    "not listed in MEMORY.md".to_string()
                } else {
                    "folder has no MEMORY.md index".to_string()
                };
                out.push(finding(
                    d,
                    d.entries.first(),
                    "broken_index",
                    Severity::Error,
                    msg,
                    "",
                ));
            }
        }
    }
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Long texts compare by 3-word shingles; short ones (under 12 words) only
/// match when their normalised words are identical.
enum Shape {
    Long(HashSet<String>),
    Short(String),
}

fn shape(s: &str) -> Option<Shape> {
    let w = words(s);
    match w.len() {
        0..=3 => None,
        4..=11 => Some(Shape::Short(w.join(" "))),
        _ => Some(Shape::Long(w.windows(3).map(|x| x.join(" ")).collect())),
    }
}

fn similarity(a: &Shape, b: &Shape) -> f64 {
    match (a, b) {
        (Shape::Long(x), Shape::Long(y)) => jaccard(x, y),
        (Shape::Short(x), Shape::Short(y)) if x == y => 1.0,
        _ => 0.0,
    }
}

pub fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// Body without its heading line, so renamed sections still compare.
fn content_of(e: &Entry) -> &str {
    if e.body.starts_with('#') {
        e.body.split_once('\n').map(|x| x.1).unwrap_or("")
    } else {
        &e.body
    }
}

fn duplicate(cfg: &Config, docs: &[&FileDoc], out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("duplicate") {
        return;
    }
    let items: Vec<(&FileDoc, &Entry, Shape)> = docs
        .iter()
        .filter(|d| d.kind != Kind::Index)
        .flat_map(|d| d.entries.iter().map(move |e| (*d, e)))
        .filter_map(|(d, e)| shape(content_of(e)).map(|s| (d, e, s)))
        .collect();
    for i in 0..items.len() {
        for j in (i + 1)..items.len() {
            let (da, ea, sa) = &items[i];
            let (db, eb, sb) = &items[j];
            if da.rel_path == db.rel_path {
                continue;
            }
            let sim = similarity(sa, sb);
            if sim >= cfg.lint.duplicate_threshold {
                out.push(finding(
                    da,
                    Some(ea),
                    "duplicate",
                    Severity::Warn,
                    format!(
                        "near-duplicate of {} ~/{} › {} ({sim:.2})",
                        db.agent.label(),
                        db.rel_path,
                        eb.anchor
                    ),
                    &eb.id,
                ));
                out.push(finding(
                    db,
                    Some(eb),
                    "duplicate",
                    Severity::Warn,
                    format!(
                        "near-duplicate of {} ~/{} › {} ({sim:.2})",
                        da.agent.label(),
                        da.rel_path,
                        ea.anchor
                    ),
                    &ea.id,
                ));
            }
        }
    }
}

fn drift(cfg: &Config, scans: &[ScanResult], out: &mut Vec<Finding>) {
    if !cfg.rule_enabled("drift") || scans.len() < 2 {
        return;
    }
    let mut groups: BTreeMap<(String, String), Vec<(&FileDoc, &Entry)>> = BTreeMap::new();
    for s in scans {
        for d in &s.docs {
            for e in &d.entries {
                groups
                    .entry((d.rel_path.clone(), e.anchor.clone()))
                    .or_default()
                    .push((d, e));
            }
        }
    }
    for items in groups.values() {
        let hosts: HashSet<&str> = items.iter().map(|(d, _)| d.host.as_str()).collect();
        if hosts.len() < 2 {
            continue;
        }
        let mut counts: HashMap<&str, Vec<&str>> = HashMap::new();
        for (d, e) in items {
            counts
                .entry(e.body.as_str())
                .or_default()
                .push(d.host.as_str());
        }
        if counts.len() < 2 {
            continue;
        }
        let first_host = scans[0].host.as_str();
        let (majority, maj_hosts) = counts
            .iter()
            .max_by_key(|(_, h)| (h.len(), h.contains(&first_host)))
            .map(|(b, h)| (*b, h.clone()))
            .unwrap();
        for (d, e) in items {
            if e.body != majority {
                out.push(finding(
                    d,
                    Some(e),
                    "drift",
                    Severity::Info,
                    format!("differs from {} (majority)", maj_hosts.join(", ")),
                    &short_hash(&e.body),
                ));
            }
        }
    }
}

/// All rules over all hosts.
pub fn lint_all(cfg: &Config, scans: &[ScanResult], now: u64, projects: &[String]) -> Vec<Finding> {
    let mut out = Vec::new();
    for s in scans {
        let docs: Vec<&FileDoc> = s.docs.iter().collect();
        for d in &docs {
            out.extend(lint_doc(cfg, d, now, projects));
        }
        broken_index(cfg, &docs, &mut out);
        duplicate(cfg, &docs, &mut out);
    }
    drift(cfg, scans, &mut out);
    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.host.cmp(&b.host))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
            .then_with(|| a.rule.cmp(&b.rule))
    });
    out
}

/// Blocking findings that `after` has and `before` does not. Existing problems
/// never block an edit; a change may not add new ones. An over-budget file may
/// still be edited if the edit makes it smaller.
pub fn blocking_introduced(
    cfg: &Config,
    before: Option<&FileDoc>,
    after: Option<&FileDoc>,
) -> Vec<Finding> {
    let Some(after) = after else {
        return Vec::new();
    };
    let blocking = |d: &FileDoc| -> Vec<Finding> {
        let mut v = Vec::new();
        sensitive(cfg, d, &mut v);
        format(cfg, d, &mut v);
        v.retain(|f| f.blocks);
        v
    };
    let mut before_keys: HashMap<String, usize> = HashMap::new();
    if let Some(b) = before {
        for f in blocking(b) {
            *before_keys.entry(f.key.clone()).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for f in blocking(after) {
        let n = seen.entry(f.key.clone()).or_default();
        *n += 1;
        if *n > before_keys.get(&f.key).copied().unwrap_or(0) {
            out.push(f);
        }
    }
    // Privacy/secret keys include the anchor; an entry that only moved (Hermes
    // § numbers shift) is not new. Compare by matched-text hash per file too.
    let file_level = |fs: &[Finding]| -> HashMap<String, usize> {
        let mut m = HashMap::new();
        for f in fs {
            let k = format!("{}|{}", f.rule, f.key.rsplit('|').next().unwrap_or(""));
            *m.entry(k).or_default() += 1;
        }
        m
    };
    if let Some(b) = before {
        let bf = file_level(&blocking(b));
        let af = file_level(&blocking(after));
        out.retain(|f| {
            if f.rule == "format" {
                return true;
            }
            let k = format!("{}|{}", f.rule, f.key.rsplit('|').next().unwrap_or(""));
            af.get(&k).copied().unwrap_or(0) > bf.get(&k).copied().unwrap_or(0)
        });
    }
    if cfg.rule_enabled("budget")
        && let Some(b) = after.budget
    {
        let grew = before.is_none_or(|bd| after.chars > bd.chars);
        if after.chars > b && grew {
            out.push(finding(
                after,
                None,
                "budget",
                Severity::Error,
                format!(
                    "{} / {} chars, {} over budget",
                    after.chars,
                    b,
                    after.chars - b
                ),
                "",
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_detection_skips_git_remotes() {
        assert!(email_re().is_match("mail me: someone@example.org"));
        let c = email_re().captures("git@github.com:me/repo").unwrap();
        assert!(c[1].eq_ignore_ascii_case("git"));
        assert!(!email_re().is_match("ubuntu@10.0.0.4"));
    }

    #[test]
    fn similar_texts() {
        let a =
            shape("never commit on your own commit only when the user asks for it in that message")
                .unwrap();
        let b =
            shape("never commit on your own commit only when the user asks for it in this message")
                .unwrap();
        assert!(similarity(&a, &b) > 0.7);
        let c = shape("- Match the surrounding code: naming, idiom.").unwrap();
        let d = shape("Match the surrounding code — naming, idiom").unwrap();
        assert_eq!(similarity(&c, &d), 1.0);
    }
}
