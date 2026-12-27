//! Discovery, scanning, the entry index and search.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::adapters::{self, ParseOpts, single_file};
use crate::config::Config;
use crate::model::*;
use crate::paths;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What memhub knows about a file from its location alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub agent: Agent,
    pub kind: Kind,
    pub scope: String,
    pub adapter: AdapterKind,
    pub abs: PathBuf,
    pub rel: String,
    pub is_index: bool,
}

const FIXED: &[&str] = &[
    ".claude/CLAUDE.md",
    ".codex/AGENTS.md",
    ".gemini/GEMINI.md",
    ".gemini/AGENTS.md",
    ".gemini/config/AGENTS.md",
    ".gemini/config/GEMINI.md",
    ".grok/AGENTS.md",
    ".config/opencode/AGENTS.md",
    ".hermes/memories/MEMORY.md",
    ".hermes/memories/USER.md",
    ".hermes/SOUL.md",
];

/// Files whose absence is worth reporting.
const EXPECTED: &[&str] = &[
    ".claude/CLAUDE.md",
    ".codex/AGENTS.md",
    ".gemini/GEMINI.md",
    ".grok/AGENTS.md",
    ".config/opencode/AGENTS.md",
    ".hermes/memories/MEMORY.md",
    ".hermes/memories/USER.md",
    ".hermes/SOUL.md",
];

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn entry_id(host: &str, rel: &str, anchor: &str) -> String {
    let mut h = Sha256::new();
    h.update(host.as_bytes());
    h.update([0]);
    h.update(rel.as_bytes());
    h.update([0]);
    h.update(anchor.as_bytes());
    hex::encode(h.finalize())[..16].to_string()
}

/// Display name of a Claude project slug ("-home-u-Projects-memhub" → "Projects-memhub").
pub fn project_name(home: &Path, slug: &str) -> String {
    let home_slug: String = home
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    match slug.strip_prefix(&home_slug) {
        Some("") => "~".into(),
        Some(rest) => rest.trim_start_matches('-').to_string(),
        None => slug.trim_start_matches('-').to_string(),
    }
}

/// Classify a path under home. Paths memhub does not manage are refused, which
/// keeps reads and writes inside the known memory-file map.
pub fn classify(cfg: &Config, home: &Path, abs: &Path) -> Result<Target> {
    let rel = paths::rel_to_home(home, abs)?;
    let parts: Vec<&str> = rel.split('/').collect();
    let file_name = parts.last().copied().unwrap_or_default().to_string();
    let t = |agent, kind, scope: &str, adapter| Target {
        agent,
        kind,
        scope: scope.to_string(),
        adapter,
        abs: abs.to_path_buf(),
        rel: rel.clone(),
        is_index: false,
    };
    use AdapterKind::*;
    let md = file_name.ends_with(".md");
    let target = match parts.as_slice() {
        [".claude", "CLAUDE.md"] => t(Agent::Claude, Kind::Rule, "global", MarkdownSections),
        [".claude", "rules", f] if md && !f.starts_with('.') => {
            t(Agent::Claude, Kind::Rule, "global", MarkdownSections)
        }
        [".claude", "projects", slug, "memory", f] if md && !f.starts_with('.') => {
            let scope = format!("project:{}", project_name(home, slug));
            let mut x = t(Agent::Claude, Kind::Memory, &scope, ClaudeAutoMemory);
            if *f == "MEMORY.md" {
                x.kind = Kind::Index;
                x.is_index = true;
            }
            x
        }
        [".codex", "AGENTS.md"] | [".codex", "AGENTS.override.md"] => {
            t(Agent::Codex, Kind::Rule, "global", MarkdownSections)
        }
        [".gemini", "GEMINI.md"]
        | [".gemini", "AGENTS.md"]
        | [".gemini", "config", "AGENTS.md"]
        | [".gemini", "config", "GEMINI.md"] => {
            t(Agent::Antigravity, Kind::Rule, "global", MarkdownSections)
        }
        [".gemini", "rules", f] | [".gemini", "config", "rules", f]
            if md && !f.starts_with('.') =>
        {
            t(Agent::Antigravity, Kind::Rule, "global", AntigravityRules)
        }
        [".grok", "AGENTS.md"] => t(Agent::Grok, Kind::Rule, "global", MarkdownSections),
        [".config", "opencode", "AGENTS.md"] => {
            t(Agent::Opencode, Kind::Rule, "global", MarkdownSections)
        }
        [".hermes", "memories", "MEMORY.md"] => {
            t(Agent::Hermes, Kind::Memory, "global", HermesMemory)
        }
        [".hermes", "memories", "USER.md"] => t(Agent::Hermes, Kind::User, "global", HermesMemory),
        [".hermes", "SOUL.md"] => t(Agent::Hermes, Kind::Soul, "global", PlainMarkdown),
        _ => {
            if let Some(c) = cfg
                .custom
                .iter()
                .find(|c| paths::resolve(home, &c.path) == abs)
            {
                t(c.agent, Kind::Rule, "global", c.adapter)
            } else if file_name == "AGENTS.md" && parts.len() >= 2 && !parts[0].starts_with('.') {
                // A project's AGENTS.md (promotion target).
                let dir = parts[parts.len() - 2];
                t(
                    Agent::Codex,
                    Kind::Rule,
                    &format!("project:{dir}"),
                    MarkdownSections,
                )
            } else {
                bail!("memhub does not manage {}", paths::tilde(home, abs));
            }
        }
    };
    Ok(target)
}

fn md_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "md")
                && p.file_name()
                    .is_some_and(|n| !n.to_string_lossy().starts_with('.'))
                && p.is_file()
        })
        .collect();
    out.sort();
    out
}

/// Every existing memory file, plus the expected ones that are missing.
pub fn discover(cfg: &Config, home: &Path) -> (Vec<Target>, Vec<Missing>) {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    let override_md = home.join(".codex/AGENTS.override.md");
    let push = |abs: PathBuf, found: &mut Vec<Target>| {
        if let Ok(t) = classify(cfg, home, &abs)
            && !found.iter().any(|f: &Target| f.abs == t.abs)
        {
            found.push(t);
        }
    };
    for rel in FIXED {
        let mut abs = home.join(rel);
        if *rel == ".codex/AGENTS.md" && override_md.is_file() {
            abs = override_md.clone();
        }
        if abs.is_file() {
            push(abs, &mut found);
        } else if EXPECTED.contains(rel)
            && let Ok(t) = classify(cfg, home, &abs)
        {
            missing.push(Missing {
                agent: t.agent,
                path: paths::tilde(home, &abs),
            });
        }
    }
    for dir in [".claude/rules", ".gemini/rules", ".gemini/config/rules"] {
        for f in md_files(&home.join(dir)) {
            push(f, &mut found);
        }
    }
    let projects = home.join(".claude/projects");
    let mut slugs: Vec<PathBuf> = std::fs::read_dir(&projects)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("memory"))
        .filter(|p| p.is_dir())
        .collect();
    slugs.sort();
    for mem in slugs {
        for f in md_files(&mem) {
            push(f, &mut found);
        }
    }
    for c in &cfg.custom {
        let abs = paths::resolve(home, &c.path);
        if abs.is_file() {
            push(abs, &mut found);
        }
    }
    (found, missing)
}

fn budget_for(cfg: &Config, t: &Target) -> Option<usize> {
    let name = t
        .abs
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    cfg.budgets
        .get(&format!("{}:{}", t.agent.slug(), name))
        .or_else(|| cfg.budgets.get(&t.rel))
        .or_else(|| cfg.budgets.get(&format!("~/{}", t.rel)))
        .copied()
}

fn heading_level_for(cfg: &Config, t: &Target) -> Option<u8> {
    cfg.heading_levels
        .get(&t.rel)
        .or_else(|| cfg.heading_levels.get(&format!("~/{}", t.rel)))
        .copied()
}

pub fn parse_opts(cfg: &Config, t: &Target) -> ParseOpts {
    ParseOpts {
        heading_level: heading_level_for(cfg, t),
        file_name: t
            .abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        is_index: t.is_index,
    }
}

/// Build a FileDoc from text. Pure apart from config lookups.
pub fn doc_from_text(
    cfg: &Config,
    host: &str,
    t: &Target,
    text: &str,
    mtime: Option<u64>,
    mode: u32,
) -> FileDoc {
    let parsed = adapters::parse(t.adapter, text, &parse_opts(cfg, t));
    let entries = parsed
        .entries
        .into_iter()
        .map(|e| Entry {
            id: entry_id(host, &t.rel, &e.anchor),
            host: host.to_string(),
            agent: t.agent,
            kind: t.kind,
            scope: t.scope.clone(),
            path: t.abs.to_string_lossy().to_string(),
            rel_path: t.rel.clone(),
            chars: adapters::count_chars(&e.body),
            anchor: e.anchor,
            title: e.title,
            body: e.body,
        })
        .collect();
    FileDoc {
        host: host.to_string(),
        agent: t.agent,
        kind: t.kind,
        scope: t.scope.clone(),
        adapter: t.adapter,
        path: t.abs.to_string_lossy().to_string(),
        rel_path: t.rel.clone(),
        sha256: sha256_hex(text.as_bytes()),
        mtime,
        mode,
        budget: budget_for(cfg, t),
        chars: adapters::count_chars(text),
        size: text.len(),
        preamble: parsed.preamble,
        entries,
        format_issues: parsed.issues,
    }
}

pub fn read_text(p: &Path) -> Result<String> {
    let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{} is not valid UTF-8", p.display()))
}

pub fn load_doc(cfg: &Config, host: &str, t: &Target) -> Result<FileDoc> {
    let text = read_text(&t.abs)?;
    let meta = std::fs::metadata(&t.abs)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Ok(doc_from_text(
        cfg,
        host,
        t,
        &text,
        mtime,
        meta.permissions().mode() & 0o7777,
    ))
}

/// Use index link titles for auto-memory entries (e.g. "User role").
fn apply_index_titles(docs: &mut [FileDoc]) {
    let mut titles: HashMap<String, String> = HashMap::new();
    for d in docs.iter().filter(|d| d.kind == Kind::Index) {
        let dir = d.rel_path.rsplit_once('/').map(|x| x.0).unwrap_or("");
        for (title, target) in single_file::index_links(&d.preamble_and_body()) {
            if !title.trim().is_empty() {
                titles.insert(format!("{dir}/{target}"), title);
            }
        }
    }
    for d in docs
        .iter_mut()
        .filter(|d| d.adapter == AdapterKind::ClaudeAutoMemory && d.kind != Kind::Index)
    {
        if let Some(t) = titles.get(&d.rel_path) {
            for e in &mut d.entries {
                e.title = adapters::truncate_title(t);
            }
        }
    }
}

impl FileDoc {
    pub fn preamble_and_body(&self) -> String {
        let bodies: Vec<&str> = self.entries.iter().map(|e| e.body.as_str()).collect();
        adapters::render(self.adapter, &self.preamble, &bodies)
    }

    pub fn file_name(&self) -> &str {
        self.rel_path.rsplit('/').next().unwrap_or(&self.rel_path)
    }
}

pub fn scan_local(cfg: &Config, home: &Path, host: &str) -> ScanResult {
    let (targets, missing) = discover(cfg, home);
    let mut docs = Vec::new();
    let mut errors = Vec::new();
    for t in &targets {
        match load_doc(cfg, host, t) {
            Ok(d) => docs.push(d),
            Err(e) => errors.push(ScanError {
                path: paths::tilde(home, &t.abs),
                error: format!("{e:#}"),
            }),
        }
    }
    apply_index_titles(&mut docs);
    ScanResult {
        version: VERSION.to_string(),
        host: host.to_string(),
        home: home.to_string_lossy().to_string(),
        docs,
        missing,
        errors,
    }
}

pub fn all_entries(scans: &[ScanResult]) -> impl Iterator<Item = &Entry> {
    scans
        .iter()
        .flat_map(|s| s.docs.iter())
        .flat_map(|d| d.entries.iter())
}

pub fn find_entry<'a>(scans: &'a [ScanResult], id: &str) -> Option<(&'a FileDoc, &'a Entry)> {
    for s in scans {
        for d in &s.docs {
            for e in &d.entries {
                if e.id == id || (id.len() >= 6 && e.id.starts_with(id)) {
                    return Some((d, e));
                }
            }
        }
    }
    None
}

pub fn find_doc<'a>(scans: &'a [ScanResult], host: &str, rel: &str) -> Option<&'a FileDoc> {
    scans
        .iter()
        .filter(|s| s.host == host)
        .flat_map(|s| s.docs.iter())
        .find(|d| d.rel_path == rel)
}

/// All terms must appear (case-insensitive) in title, body, path or anchor.
pub fn search<'a>(scans: &'a [ScanResult], query: &str) -> Vec<&'a Entry> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    all_entries(scans)
        .filter(|e| {
            let hay =
                format!("{}\n{}\n{}\n{}", e.title, e.anchor, e.rel_path, e.body).to_lowercase();
            terms.iter().all(|t| hay.contains(t))
        })
        .collect()
}

/// Project names for the `misplaced` rule: config plus folders in ~/Projects.
pub fn known_projects(cfg: &Config, home: &Path) -> Vec<String> {
    let mut out = cfg.lint.projects.clone();
    for e in std::fs::read_dir(home.join("Projects"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if e.path().is_dir() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.len() >= 5 && !n.starts_with('.') {
                out.push(n);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
