//! The only code that writes agent files.
//!
//! plan:  1 load · 2 apply · 3 render · 4 validate · 5 lint · 6 preview
//! apply: 7 lock · 8 conflict check · 9 snapshot · 10 atomic write ·
//!        11 verify · 12 record
//!
//! Without an explicit apply nothing past step 6 runs. Any failure before the
//! write leaves disk untouched; a failed verify restores the snapshot.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use fs2::FileExt;

use crate::adapters;
use crate::config::Config;
use crate::core::{self, Target, sha256_hex};
use crate::error;
use crate::history::History;
use crate::lint;
use crate::model::*;
use crate::paths;

pub struct PreparedFile {
    pub target: Target,
    pub before: Option<String>,
    pub after: Option<String>,
    pub mode: u32,
    pub report: FileReport,
}

pub struct Prepared {
    pub host: String,
    pub message: String,
    pub files: Vec<PreparedFile>,
}

impl Prepared {
    pub fn blocked(&self) -> bool {
        self.files.iter().any(|f| !f.report.blocking.is_empty())
    }

    pub fn report(&self, applied: bool, history: Vec<String>) -> PlanReport {
        PlanReport {
            host: self.host.clone(),
            message: self.message.clone(),
            applied,
            blocked: self.blocked(),
            files: self.files.iter().map(|f| f.report.clone()).collect(),
            history,
        }
    }
}

fn unified_diff(rel: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{rel}"), &format!("b/{rel}"))
        .to_string()
}

struct Slot {
    id: Option<String>,
    body: String,
    edited: bool,
}

fn position(slots: &[Slot], id: &str) -> Result<usize> {
    slots
        .iter()
        .position(|s| s.id.as_deref() == Some(id))
        .ok_or_else(|| {
            error::conflict(format!(
                "entry {id} is not in this file (it may have changed)"
            ))
        })
}

fn insert_at(slots: &[Slot], after: &Option<String>) -> Result<usize> {
    match after.as_deref() {
        None => Ok(slots.len()),
        Some("^") => Ok(0),
        Some(id) => Ok(position(slots, id)? + 1),
    }
}

/// Steps 2–3 for entry edits on an existing (or empty) file.
fn apply_edits(t: &Target, doc: &FileDoc, edits: &[Edit]) -> Result<Option<String>> {
    let mut preamble = doc.preamble.clone();
    let mut slots: Vec<Slot> = doc
        .entries
        .iter()
        .map(|e| Slot {
            id: Some(e.id.clone()),
            body: e.body.clone(),
            edited: false,
        })
        .collect();
    let single = !matches!(
        t.adapter,
        AdapterKind::MarkdownSections | AdapterKind::HermesMemory
    );
    let mut whole: Option<Option<String>> = None;
    for e in edits {
        match e {
            Edit::Replace { id, body } => {
                adapters::check_body(t.adapter, body).map_err(error::usage)?;
                let i = position(&slots, id)?;
                slots[i].body = body.clone();
                slots[i].edited = true;
            }
            Edit::Insert { after, body } => {
                if single {
                    bail!(error::usage("this file holds a single entry; use replace"));
                }
                adapters::check_body(t.adapter, body).map_err(error::usage)?;
                let i = insert_at(&slots, after)?;
                slots.insert(
                    i,
                    Slot {
                        id: None,
                        body: body.clone(),
                        edited: true,
                    },
                );
            }
            Edit::Delete { id } => {
                let i = position(&slots, id)?;
                slots.remove(i);
            }
            Edit::Move { id, after } => {
                if after.as_deref() == Some(id.as_str()) {
                    continue;
                }
                let i = position(&slots, id)?;
                let s = slots.remove(i);
                let j = insert_at(&slots, after)?;
                slots.insert(j, s);
            }
            Edit::WriteFile { body } => whole = Some(Some(body.clone())),
            Edit::DeleteFile => whole = Some(None),
        }
    }
    if let Some(w) = whole {
        return Ok(w);
    }
    let n = slots.len();
    for (i, s) in slots.iter_mut().enumerate() {
        if s.edited {
            s.body = adapters::normalize_body(t.adapter, &s.body, i + 1 == n);
        }
        if t.adapter == AdapterKind::MarkdownSections && i + 1 < n && !s.body.ends_with('\n') {
            s.body.push('\n');
        }
    }
    if t.adapter == AdapterKind::MarkdownSections
        && !preamble.is_empty()
        && !preamble.ends_with('\n')
        && n > 0
    {
        preamble.push('\n');
    }
    let bodies: Vec<&str> = slots.iter().map(|s| s.body.as_str()).collect();
    Ok(Some(adapters::render(t.adapter, &preamble, &bodies)))
}

fn read_existing(p: &Path) -> Result<Option<(String, u32)>> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => {
            bail!(
                "{} is a symlink; memhub does not write through symlinks",
                p.display()
            )
        }
        Ok(m) => Ok(Some((core::read_text(p)?, m.permissions().mode() & 0o7777))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn describe(plan: &Plan, home: &Path) -> String {
    if let Some(m) = &plan.message {
        return m.clone();
    }
    let parts: Vec<String> = plan
        .changes
        .iter()
        .map(|c| {
            let ops: Vec<&str> = c
                .edits
                .iter()
                .map(|e| match e {
                    Edit::Replace { .. } => "replace",
                    Edit::Insert { .. } => "insert",
                    Edit::Delete { .. } => "delete",
                    Edit::Move { .. } => "move",
                    Edit::WriteFile { .. } => "write",
                    Edit::DeleteFile => "remove",
                })
                .collect();
            format!(
                "{} ({})",
                paths::tilde(home, &paths::resolve(home, &c.path)),
                ops.join(", ")
            )
        })
        .collect();
    format!("apply: {}", parts.join("; "))
}

/// Steps 1–6. Never writes.
pub fn prepare(cfg: &Config, home: &Path, host: &str, plan: &Plan) -> Result<Prepared> {
    if plan.changes.is_empty() {
        bail!(error::usage("plan has no changes"));
    }
    let now = paths::now_unix();
    let projects = core::known_projects(cfg, home);
    let mut files = Vec::new();
    for cs in &plan.changes {
        if let Some(h) = &cs.host
            && h != host
        {
            bail!(error::usage(format!(
                "change is for host {h}, this is {host}"
            )));
        }
        let abs = paths::resolve(home, &cs.path);
        if files.iter().any(|f: &PreparedFile| f.target.abs == abs) {
            bail!(error::usage(format!(
                "{} appears twice in one plan",
                cs.path
            )));
        }
        let t = core::classify(cfg, home, &abs)?;
        // 1 load
        let existing = read_existing(&abs)?;
        let before_sha = existing.as_ref().map(|(t, _)| sha256_hex(t.as_bytes()));
        match (&cs.base_sha256, &before_sha) {
            (Some(want), Some(have)) if want != have => {
                bail!(error::conflict(format!(
                    "{} changed since it was loaded",
                    paths::tilde(home, &abs)
                )))
            }
            (Some(_), None) => bail!(error::conflict(format!(
                "{} no longer exists",
                paths::tilde(home, &abs)
            ))),
            (None, Some(_)) => bail!(error::conflict(format!(
                "{} already exists",
                paths::tilde(home, &abs)
            ))),
            _ => {}
        }
        let mode = existing.as_ref().map(|(_, m)| *m).unwrap_or(0o644);
        let before_text = existing.map(|(t, _)| t);
        let before_doc = before_text
            .as_ref()
            .map(|txt| core::doc_from_text(cfg, host, &t, txt, None, mode));
        let empty_doc = core::doc_from_text(cfg, host, &t, "", None, mode);
        // 2–3 apply + render
        let after_text = apply_edits(&t, before_doc.as_ref().unwrap_or(&empty_doc), &cs.edits)?;
        // 4 validate: the rendered text must round-trip through the adapter.
        let after_doc = after_text
            .as_ref()
            .map(|txt| core::doc_from_text(cfg, host, &t, txt, Some(now), mode));
        if let (Some(txt), Some(d)) = (&after_text, &after_doc)
            && &d.preamble_and_body() != txt
        {
            bail!(
                "internal error: {} does not round-trip after the edit",
                t.rel
            );
        }
        // 5 lint
        let blocking = lint::blocking_introduced(cfg, before_doc.as_ref(), after_doc.as_ref());
        let findings = after_doc
            .as_ref()
            .map(|d| lint::lint_doc(cfg, d, now, &projects))
            .unwrap_or_default();
        // 6 preview
        let diff = unified_diff(
            &t.rel,
            before_text.as_deref().unwrap_or(""),
            after_text.as_deref().unwrap_or(""),
        );
        let note =
            (t.agent == Agent::Hermes && t.adapter == AdapterKind::HermesMemory).then(|| {
                "Hermes loads memory at session start; this applies to its next session."
                    .to_string()
            });
        let report = FileReport {
            host: host.to_string(),
            path: abs.to_string_lossy().to_string(),
            rel_path: t.rel.clone(),
            agent: Some(t.agent),
            created: before_text.is_none() && after_text.is_some(),
            deleted: before_text.is_some() && after_text.is_none(),
            before_sha256: before_sha,
            after_sha256: after_text.as_ref().map(|x| sha256_hex(x.as_bytes())),
            diff,
            blocking,
            findings,
            chars_before: before_text
                .as_deref()
                .map(adapters::count_chars)
                .unwrap_or(0),
            chars_after: after_text
                .as_deref()
                .map(adapters::count_chars)
                .unwrap_or(0),
            budget: after_doc
                .as_ref()
                .or(before_doc.as_ref())
                .and_then(|d| d.budget),
            after_text: after_text.clone(),
            note,
        };
        files.push(PreparedFile {
            target: t,
            before: before_text,
            after: after_text,
            mode,
            report,
        });
    }
    Ok(Prepared {
        host: host.to_string(),
        message: describe(plan, home),
        files,
    })
}

fn lock_path(t: &Target) -> PathBuf {
    if t.agent == Agent::Hermes && t.adapter == AdapterKind::HermesMemory {
        // Hermes's own writers take flock on a sibling "<file>.lock".
        let mut p = t.abs.clone().into_os_string();
        p.push(".lock");
        PathBuf::from(p)
    } else {
        paths::state_dir().join("locks").join(format!(
            "{}.lock",
            &sha256_hex(t.abs.to_string_lossy().as_bytes())[..24]
        ))
    }
}

fn take_lock(p: &Path, wait: Duration) -> Result<File> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(p)
        .with_context(|| format!("opening lock {}", p.display()))?;
    let start = Instant::now();
    loop {
        match f.try_lock_exclusive() {
            Ok(()) => return Ok(f),
            Err(_) if start.elapsed() < wait => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => bail!(error::conflict(format!(
                "{} is locked by another writer",
                p.display()
            ))),
        }
    }
}

fn current_sha(p: &Path) -> Result<Option<String>> {
    Ok(read_existing(p)?.map(|(t, _)| sha256_hex(t.as_bytes())))
}

fn atomic_write(p: &Path, text: &str, mode: u32, expect_sha: &Option<String>) -> Result<()> {
    let dir = p.parent().ok_or_else(|| anyhow!("no parent directory"))?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".memhub-")
        .tempfile_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(mode))?;
    // Last look before the rename narrows the window for a concurrent writer.
    if &current_sha(p)? != expect_sha {
        bail!(error::conflict(format!(
            "{} changed while writing",
            p.display()
        )));
    }
    tmp.persist(p)
        .map_err(|e| anyhow!("rename failed: {}", e.error))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn restore(f: &PreparedFile) -> Result<()> {
    match &f.before {
        Some(text) => {
            let now = current_sha(&f.target.abs)?;
            atomic_write(&f.target.abs, text, f.mode, &now)
        }
        None => {
            if f.target.abs.exists() {
                std::fs::remove_file(&f.target.abs)?;
            }
            Ok(())
        }
    }
}

/// Steps 7–12. Call only after the user confirmed the preview.
pub fn apply(cfg: &Config, prepared: &Prepared) -> Result<PlanReport> {
    if prepared.blocked() {
        let rules: Vec<String> = prepared
            .files
            .iter()
            .flat_map(|f| {
                f.report
                    .blocking
                    .iter()
                    .map(|b| format!("{} ({})", b.rule, b.message))
            })
            .collect();
        bail!(error::coded(
            error::Code::Findings,
            format!("blocked by lint: {}", rules.join(", "))
        ));
    }
    // 7 lock (sorted to avoid lock-order deadlocks)
    let mut order: Vec<&PreparedFile> = prepared.files.iter().collect();
    order.sort_by(|a, b| a.target.abs.cmp(&b.target.abs));
    let wait = std::env::var("MEMHUB_LOCK_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(10));
    let _locks: Vec<File> = order
        .iter()
        .map(|f| take_lock(&lock_path(&f.target), wait))
        .collect::<Result<_>>()?;
    // 8 conflict check
    for f in &prepared.files {
        if current_sha(&f.target.abs)? != f.report.before_sha256 {
            bail!(error::conflict(format!(
                "{} changed since it was loaded",
                f.target.rel
            )));
        }
    }
    // 9 snapshot
    let history = cfg.history.then(History::default_location);
    let mut revs = Vec::new();
    if let Some(h) = &history {
        let items: Vec<(String, Option<String>)> = prepared
            .files
            .iter()
            .map(|f| (f.target.rel.clone(), f.before.clone()))
            .collect();
        if let Some(r) = h.record(
            &prepared.host,
            &items,
            &format!("before: {}", prepared.message),
        )? {
            revs.push(r);
        }
    }
    // 10 write
    let mut written: Vec<&PreparedFile> = Vec::new();
    let mut failure: Option<anyhow::Error> = None;
    for f in &prepared.files {
        let r = match &f.after {
            Some(text) => atomic_write(&f.target.abs, text, f.mode, &f.report.before_sha256),
            None => std::fs::remove_file(&f.target.abs).map_err(Into::into),
        };
        match r {
            Ok(()) => written.push(f),
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    // Test hook (debug builds only): corrupt the first write so verify fails.
    #[cfg(debug_assertions)]
    if failure.is_none()
        && std::env::var("MEMHUB_FAULT").as_deref() == Ok("verify")
        && let Some(f) = written.first()
    {
        std::fs::write(&f.target.abs, "corrupted by MEMHUB_FAULT\n")?;
    }
    // 11 verify
    if failure.is_none() {
        for f in &prepared.files {
            let got = read_existing(&f.target.abs)?.map(|(t, _)| t);
            if got != f.after {
                failure = Some(anyhow!(
                    "verify failed for {}: contents differ after write",
                    f.target.rel
                ));
                break;
            }
        }
    }
    if let Some(e) = failure {
        for f in written {
            restore(f).with_context(|| format!("restoring {} from the snapshot", f.target.rel))?;
        }
        return Err(e.context("nothing was changed: the snapshot was restored"));
    }
    // 12 record
    if let Some(h) = &history {
        let items: Vec<(String, Option<String>)> = prepared
            .files
            .iter()
            .map(|f| (f.target.rel.clone(), f.after.clone()))
            .collect();
        if let Some(r) = h.record(&prepared.host, &items, &prepared.message)? {
            revs.push(r);
        }
    }
    log_line(&format!(
        "{} {} {}",
        paths::now_unix(),
        prepared.host,
        prepared.message
    ));
    Ok(prepared.report(true, revs))
}

/// Append to the memhub log. Never logs file contents.
pub fn log_line(line: &str) {
    let p = paths::state_dir().join("memhub.log");
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Dry run or apply in one call.
pub fn run(
    cfg: &Config,
    home: &Path,
    host: &str,
    plan: &Plan,
    do_apply: bool,
) -> Result<PlanReport> {
    let prepared = prepare(cfg, home, host, plan)?;
    if do_apply && !prepared.blocked() {
        apply(cfg, &prepared)
    } else {
        Ok(prepared.report(false, Vec::new()))
    }
}
