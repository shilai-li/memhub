//! Build Plans for the user-level operations (edit, add, delete, move, copy,
//! memory files, revert, promote). Plans are data: the CLI, the web UI and
//! remote hosts all feed them through the same writer.

use anyhow::{Result, bail};

use crate::adapters::{frontmatter, markdown_sections};
use crate::core;
use crate::error;
use crate::model::*;

fn home_path(rel: &str) -> String {
    format!("~/{rel}")
}

fn cs(doc: &FileDoc, edits: Vec<Edit>) -> ChangeSet {
    ChangeSet {
        host: Some(doc.host.clone()),
        path: home_path(&doc.rel_path),
        base_sha256: Some(doc.sha256.clone()),
        edits,
    }
}

fn plan(changes: Vec<ChangeSet>, message: String) -> Plan {
    Plan {
        changes,
        message: Some(message),
    }
}

fn label(doc: &FileDoc) -> String {
    format!("{} {}", doc.agent.slug(), doc.file_name())
}

pub fn replace(doc: &FileDoc, entry: &Entry, body: String) -> Plan {
    plan(
        vec![cs(
            doc,
            vec![Edit::Replace {
                id: entry.id.clone(),
                body,
            }],
        )],
        format!("apply: {} {} (replace)", label(doc), entry.anchor),
    )
}

pub fn insert(doc: &FileDoc, after: Option<String>, body: String) -> Plan {
    plan(
        vec![cs(doc, vec![Edit::Insert { after, body }])],
        format!("apply: {} (insert)", label(doc)),
    )
}

pub fn move_entry(doc: &FileDoc, entry: &Entry, after: Option<String>) -> Plan {
    plan(
        vec![cs(
            doc,
            vec![Edit::Move {
                id: entry.id.clone(),
                after,
            }],
        )],
        format!("apply: {} {} (move)", label(doc), entry.anchor),
    )
}

fn index_of<'a>(scans: &'a [ScanResult], doc: &FileDoc) -> Option<&'a FileDoc> {
    let dir = doc.rel_path.rsplit_once('/')?.0;
    core::find_doc(scans, &doc.host, &format!("{dir}/MEMORY.md"))
}

fn without_link(text: &str, file: &str) -> String {
    let needle = format!("]({file})");
    text.split_inclusive('\n')
        .filter(|l| !l.contains(&needle))
        .collect()
}

pub fn delete(scans: &[ScanResult], doc: &FileDoc, entry: &Entry) -> Result<Plan> {
    if doc.adapter == AdapterKind::ClaudeAutoMemory {
        if doc.kind == Kind::Index {
            // Only when nothing depends on it: empty, or no memory files left.
            let dir = doc.rel_path.rsplit_once('/').map(|x| x.0).unwrap_or("");
            let siblings = scans
                .iter()
                .filter(|s| s.host == doc.host)
                .flat_map(|s| s.docs.iter())
                .any(|d| {
                    d.kind != Kind::Index && d.rel_path.rsplit_once('/').map(|x| x.0) == Some(dir)
                });
            if siblings && !doc.preamble_and_body().trim().is_empty() {
                bail!(error::usage(
                    "refusing to delete MEMORY.md while memory files still use it; delete those first"
                ));
            }
            return Ok(plan(
                vec![cs(doc, vec![Edit::DeleteFile])],
                format!("apply: claude memory index {} (delete)", doc.rel_path),
            ));
        }
        let mut changes = vec![cs(doc, vec![Edit::DeleteFile])];
        if let Some(idx) = index_of(scans, doc) {
            let new = without_link(&idx.preamble_and_body(), doc.file_name());
            if new != idx.preamble_and_body() {
                changes.push(cs(
                    idx,
                    vec![Edit::Replace {
                        id: idx.entries[0].id.clone(),
                        body: new,
                    }],
                ));
            }
        }
        return Ok(plan(
            changes,
            format!("apply: claude memory {} (delete + index)", doc.file_name()),
        ));
    }
    if matches!(
        doc.adapter,
        AdapterKind::AntigravityRules | AdapterKind::PlainMarkdown
    ) {
        return Ok(plan(
            vec![cs(doc, vec![Edit::DeleteFile])],
            format!("apply: {} (delete file)", label(doc)),
        ));
    }
    Ok(plan(
        vec![cs(
            doc,
            vec![Edit::Delete {
                id: entry.id.clone(),
            }],
        )],
        format!("apply: {} {} (delete)", label(doc), entry.anchor),
    ))
}

pub fn valid_memory_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.starts_with('-')
        && name != "MEMORY"
}

pub struct NewMemory<'a> {
    pub host: &'a str,
    /// Project slug under ~/.claude/projects.
    pub project: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub mem_type: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

pub fn valid_project_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('.')
        && !slug.contains("..")
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn memory_new(scans: &[ScanResult], m: &NewMemory) -> Result<Plan> {
    if !valid_memory_name(m.name) {
        bail!(error::usage("memory name must be letters, digits, - or _"));
    }
    if !valid_project_slug(m.project) {
        bail!(error::usage("invalid project slug"));
    }
    if m.description.contains(['\n', '\r'])
        || m.title.contains(['\n', '\r'])
        || m.mem_type.trim().is_empty()
        || m.mem_type.contains(['\n', '\r'])
    {
        bail!(error::usage(
            "title, description and type must be single-line (and type non-empty)"
        ));
    }
    let dir = format!(".claude/projects/{}/memory", m.project);
    let file = format!("{}.md", m.name);
    if core::find_doc(scans, m.host, &format!("{dir}/{file}")).is_some() {
        bail!(error::usage(format!("{file} already exists")));
    }
    let body = m.body.trim_end();
    let content = format!(
        "---\nname: {}\ndescription: {}\nmetadata:\n  type: {}\n---\n\n{}\n",
        m.name, m.description, m.mem_type, body
    );
    let line = format!("- [{}]({}) — {}\n", m.title, file, m.description);
    let mut changes = vec![ChangeSet {
        host: Some(m.host.to_string()),
        path: home_path(&format!("{dir}/{file}")),
        base_sha256: None,
        edits: vec![Edit::WriteFile { body: content }],
    }];
    match core::find_doc(scans, m.host, &format!("{dir}/MEMORY.md")) {
        Some(idx) => {
            let mut text = idx.preamble_and_body();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&line);
            changes.push(cs(
                idx,
                vec![Edit::Replace {
                    id: idx.entries[0].id.clone(),
                    body: text,
                }],
            ));
        }
        None => changes.push(ChangeSet {
            host: Some(m.host.to_string()),
            path: home_path(&format!("{dir}/MEMORY.md")),
            base_sha256: None,
            edits: vec![Edit::WriteFile { body: line }],
        }),
    }
    Ok(plan(
        changes,
        format!("apply: claude memory {file} (create + index)"),
    ))
}

pub fn memory_rename(scans: &[ScanResult], doc: &FileDoc, new_name: &str) -> Result<Plan> {
    if doc.adapter != AdapterKind::ClaudeAutoMemory || doc.kind == Kind::Index {
        bail!(error::usage("only Claude memory files can be renamed"));
    }
    if !valid_memory_name(new_name) {
        bail!(error::usage("memory name must be letters, digits, - or _"));
    }
    let dir = doc.rel_path.rsplit_once('/').map(|x| x.0).unwrap_or("");
    let new_file = format!("{new_name}.md");
    let new_rel = format!("{dir}/{new_file}");
    if core::find_doc(scans, &doc.host, &new_rel).is_some() {
        bail!(error::usage(format!("{new_file} already exists")));
    }
    let old_text = doc.preamble_and_body();
    let new_text: String = match frontmatter::parse(&old_text) {
        Some(Ok(fm)) => {
            let (head, rest) = old_text.split_at(fm.body_start);
            let head: String = head
                .split_inclusive('\n')
                .map(|l| {
                    if l.starts_with("name:") {
                        format!("name: {new_name}\n")
                    } else {
                        l.to_string()
                    }
                })
                .collect();
            head + rest
        }
        _ => old_text.clone(),
    };
    let mut changes = vec![
        ChangeSet {
            host: Some(doc.host.clone()),
            path: home_path(&new_rel),
            base_sha256: None,
            edits: vec![Edit::WriteFile { body: new_text }],
        },
        cs(doc, vec![Edit::DeleteFile]),
    ];
    if let Some(idx) = index_of(scans, doc) {
        let t = idx.preamble_and_body();
        let n = t.replace(
            &format!("]({})", doc.file_name()),
            &format!("]({new_file})"),
        );
        if n != t {
            changes.push(cs(
                idx,
                vec![Edit::Replace {
                    id: idx.entries[0].id.clone(),
                    body: n,
                }],
            ));
        }
    }
    Ok(plan(
        changes,
        format!(
            "apply: claude memory {} → {new_file} (rename + index)",
            doc.file_name()
        ),
    ))
}

/// Default file an agent reads its global rules from.
pub fn default_target(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => ".claude/CLAUDE.md",
        Agent::Codex => ".codex/AGENTS.md",
        Agent::Antigravity => ".gemini/GEMINI.md",
        Agent::Grok => ".grok/AGENTS.md",
        Agent::Opencode => ".config/opencode/AGENTS.md",
        Agent::Hermes => ".hermes/memories/MEMORY.md",
    }
}

fn shift_headings(body: &str, delta: i32) -> String {
    if delta == 0 {
        return body.to_string();
    }
    let mut fence = false;
    body.split_inclusive('\n')
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = !fence;
                return l.to_string();
            }
            if fence || !l.starts_with('#') {
                return l.to_string();
            }
            let n = l.bytes().take_while(|&b| b == b'#').count() as i32;
            let rest = &l[n as usize..];
            if !(rest.starts_with(' ') || rest.starts_with('\n') || rest.is_empty()) || n > 6 {
                return l.to_string();
            }
            format!("{}{}", "#".repeat((n + delta).clamp(1, 6) as usize), rest)
        })
        .collect()
}

/// Content of an entry without frontmatter or its heading line.
fn plain_content(src_doc: &FileDoc, e: &Entry) -> (Option<u8>, String) {
    let mut text = e.body.as_str();
    if (src_doc.adapter == AdapterKind::ClaudeAutoMemory
        || src_doc.adapter == AdapterKind::AntigravityRules)
        && let Some(Ok(fm)) = frontmatter::parse(text)
    {
        text = &text[fm.body_start..];
    }
    let first = text.lines().next().unwrap_or("");
    let n = first.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&n) && first[n..].starts_with(' ') {
        (Some(n as u8), text.to_string())
    } else {
        (None, text.trim_start_matches('\n').to_string())
    }
}

/// Convert an entry for a different file format.
pub fn convert_for(
    src_doc: &FileDoc,
    e: &Entry,
    target_adapter: AdapterKind,
    target_text: &str,
) -> String {
    let (level, content) = plain_content(src_doc, e);
    match target_adapter {
        AdapterKind::HermesMemory => {
            let mut lines = content.lines();
            let mut out = String::new();
            if level.is_some() {
                out.push_str(lines.next().unwrap_or("").trim_start_matches('#').trim());
                out.push('\n');
            }
            out.push_str(lines.collect::<Vec<_>>().join("\n").trim());
            out.trim().to_string()
        }
        AdapterKind::MarkdownSections => {
            // A target without headings keeps the source's level.
            let want = markdown_sections::detect_level(target_text).map(i32::from);
            match level {
                Some(l) => shift_headings(&content, want.map_or(0, |w| w - l as i32)),
                None => format!(
                    "{} {}\n\n{}\n",
                    "#".repeat(want.unwrap_or(2) as usize),
                    e.title,
                    content.trim_end()
                ),
            }
        }
        _ => content,
    }
}

/// Copy an entry to another agent's file (a normal planned change).
pub fn copy_to(
    scans: &[ScanResult],
    src_doc: &FileDoc,
    e: &Entry,
    host: &str,
    target_rel: &str,
    target: &core::Target,
) -> Result<Plan> {
    if target.rel == src_doc.rel_path && host == src_doc.host {
        bail!(error::usage("source and target are the same file"));
    }
    let existing = core::find_doc(scans, host, target_rel);
    let target_text = existing.map(|d| d.preamble_and_body()).unwrap_or_default();
    let body = convert_for(src_doc, e, target.adapter, &target_text);
    let msg = format!(
        "apply: copy {} {} → {} {}",
        src_doc.agent.slug(),
        e.anchor,
        target.agent.slug(),
        target_rel
    );
    let change = match (existing, target.adapter) {
        (Some(d), AdapterKind::MarkdownSections | AdapterKind::HermesMemory) => {
            cs(d, vec![Edit::Insert { after: None, body }])
        }
        (Some(_), _) => bail!(error::usage(format!(
            "~/{target_rel} already exists and holds a single entry"
        ))),
        (None, _) => ChangeSet {
            host: Some(host.to_string()),
            path: home_path(target_rel),
            base_sha256: None,
            edits: vec![Edit::WriteFile { body }],
        },
    };
    Ok(plan(vec![change], msg))
}

/// Restore a file to `content` (None = it did not exist at that revision).
pub fn revert(
    host: &str,
    rel: &str,
    current: Option<&FileDoc>,
    content: Option<String>,
    rev: &str,
) -> Result<Plan> {
    let change = match (current, content) {
        (Some(d), Some(c)) => cs(d, vec![Edit::WriteFile { body: c }]),
        (None, Some(c)) => ChangeSet {
            host: Some(host.to_string()),
            path: home_path(rel),
            base_sha256: None,
            edits: vec![Edit::WriteFile { body: c }],
        },
        (Some(d), None) => cs(d, vec![Edit::DeleteFile]),
        (None, None) => bail!(error::usage(
            "the file does not exist now and did not exist at that revision"
        )),
    };
    Ok(plan(vec![change], format!("revert: ~/{rel} to {rev}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_shift() {
        assert_eq!(
            shift_headings("# A\n```\n# x\n```\n## B\n", 1),
            "## A\n```\n# x\n```\n### B\n"
        );
    }

    #[test]
    fn link_removal() {
        assert_eq!(
            without_link("- [A](a.md) — x\n- [B](b.md) — y\n", "a.md"),
            "- [B](b.md) — y\n"
        );
    }

    #[test]
    fn memory_new_validation() {
        let make = |project: &'static str,
                    mem_type: &'static str,
                    title: &'static str,
                    description: &'static str| NewMemory {
            host: "h1",
            project,
            name: "my-note",
            description,
            mem_type,
            title,
            body: "hello",
        };
        assert!(
            memory_new(
                &[],
                &make("-home-u-Projects-demo", "project", "My note", "short")
            )
            .is_ok()
        );

        for bad_project in [
            "", ".", "..", ".hidden", "a/b", "a\\b", "a..b", "a b", "a\nb",
        ] {
            assert!(
                memory_new(&[], &make(bad_project, "project", "My note", "short")).is_err(),
                "project {bad_project:?} should fail"
            );
        }
        for bad_type in ["", "   ", "project\nname: evil", "project\rname: evil"] {
            assert!(
                memory_new(
                    &[],
                    &make("-home-u-Projects-demo", bad_type, "My note", "short")
                )
                .is_err(),
                "mem_type {bad_type:?} should fail"
            );
        }
        assert!(
            memory_new(
                &[],
                &make(
                    "-home-u-Projects-demo",
                    "project",
                    "My note",
                    "line1\rline2"
                )
            )
            .is_err()
        );
        assert!(
            memory_new(
                &[],
                &make("-home-u-Projects-demo", "project", "line1\rline2", "short")
            )
            .is_err()
        );
    }
}
