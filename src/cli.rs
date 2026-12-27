//! Command-line interface. Every command has a `--json` form for scripts and
//! other agents; writes are dry runs unless `--apply` is given.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};

use crate::config::Config;
use crate::core::{self, VERSION};
use crate::error;
use crate::hindsight;
use crate::history::History;
use crate::hosts;
use crate::lint;
use crate::model::*;
use crate::ops;
use crate::paths;
use crate::writer;

#[derive(Parser, Debug)]
#[command(
    name = "memhub",
    version,
    about = "View, lint, edit and version coding agents' memory files"
)]
pub struct Cli {
    /// Config file (default ~/.config/memhub/config.toml).
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    /// Machine-readable output.
    #[arg(long, global = true)]
    pub json: bool,
    /// Name to report for this host (used by remote fan-out).
    #[arg(long, global = true)]
    pub host_name: Option<String>,
    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Find every memory and rules file.
    Scan {
        #[arg(long)]
        agent: Option<Agent>,
        /// Scan every configured host over SSH.
        #[arg(long)]
        all_hosts: bool,
    },
    /// List entries.
    Entries {
        #[arg(long)]
        agent: Option<Agent>,
        /// Only entries of files whose path contains this text.
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        all_hosts: bool,
    },
    /// Print one entry.
    Get { id: String },
    /// Character usage against budgets.
    Budgets {
        #[arg(long)]
        all_hosts: bool,
    },
    /// Run lint rules. Exit 1 when any error is found.
    Lint {
        #[arg(long)]
        rule: Option<String>,
        /// Minimum severity to show.
        #[arg(long)]
        severity: Option<Severity>,
        #[arg(long)]
        all_hosts: bool,
        /// Also flag entries that already exist in Hindsight.
        #[arg(long)]
        hindsight: bool,
    },
    /// List lint rules.
    Rules,
    /// Full-text search over titles, bodies and paths.
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        #[arg(long)]
        all_hosts: bool,
    },
    /// Start the web UI on 127.0.0.1.
    Serve {
        #[arg(long)]
        port: Option<u16>,
    },
    /// Edit an entry in $EDITOR.
    Edit {
        id: String,
        #[arg(long)]
        apply: bool,
    },
    /// Replace an entry's body with a file's contents (`-` = stdin).
    Set {
        id: String,
        #[arg(long)]
        body_file: String,
        #[arg(long)]
        apply: bool,
    },
    /// Insert a new entry.
    Add {
        /// Insert after this entry.
        #[arg(long, conflicts_with_all = ["path"])]
        after: Option<String>,
        /// Append to this file (path or ~/path).
        #[arg(long)]
        path: Option<String>,
        /// Insert as the first entry of the file.
        #[arg(long)]
        first: bool,
        #[arg(long)]
        body_file: String,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Delete an entry (Claude memory files: the file and its index line).
    Rm {
        id: String,
        #[arg(long)]
        apply: bool,
    },
    /// Move an entry within its file.
    Mv {
        id: String,
        #[arg(long, conflicts_with = "first")]
        after: Option<String>,
        #[arg(long)]
        first: bool,
        #[arg(long)]
        apply: bool,
    },
    /// Claude auto-memory files.
    Memory {
        #[command(subcommand)]
        cmd: MemoryCmd,
    },
    /// Copy an entry to another agent's file.
    Copy {
        id: String,
        #[arg(long)]
        to_agent: Agent,
        /// Target file instead of the agent's default.
        #[arg(long)]
        to_path: Option<String>,
        #[arg(long)]
        to_host: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Review a plan (ChangeSet JSON; `-` = stdin). Never writes.
    Plan { file: String },
    /// Apply a plan (ChangeSet JSON; `-` = stdin).
    Apply { file: String },
    /// History of a file, or of everything.
    History {
        path: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// A file at a revision.
    Show {
        rev: String,
        path: String,
        #[arg(long)]
        host: Option<String>,
        /// Show the commit's patch instead of the file.
        #[arg(long)]
        patch: bool,
    },
    /// Restore a file to a revision (through the normal pipeline).
    Revert {
        rev: String,
        path: String,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Configured hosts and their health.
    Hosts,
    /// Entries that differ between hosts.
    Drift {
        /// Only anchors containing this text, e.g. "## Worker".
        #[arg(long)]
        anchor: Option<String>,
    },
    /// Copy this binary to a host's ~/.local/bin and check its version.
    Deploy { host: String },
    /// Read memories from Hindsight.
    Hindsight {
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Turn an entry into a Hindsight draft or a project AGENTS.md rule.
    Promote {
        id: String,
        #[arg(long, value_enum)]
        to: PromoteTo,
        /// Project folder whose AGENTS.md receives the rule.
        #[arg(long)]
        project_dir: Option<String>,
        /// Reviewed Hindsight draft (JSON) to send.
        #[arg(long)]
        draft: Option<String>,
        /// Delete the original entry afterwards.
        #[arg(long)]
        remove_original: bool,
        #[arg(long)]
        apply: bool,
    },
    /// Print the version.
    Version,
}

#[derive(Subcommand, Debug)]
pub enum MemoryCmd {
    /// Create a memory file and add it to MEMORY.md.
    New {
        /// Project slug under ~/.claude/projects (e.g. -home-me-Projects-x).
        #[arg(long, allow_hyphen_values = true)]
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: String,
        #[arg(long, default_value = "project")]
        r#type: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body_file: String,
        #[arg(long)]
        apply: bool,
    },
    /// Rename a memory file and update MEMORY.md.
    Rename {
        id: String,
        new_name: String,
        #[arg(long)]
        apply: bool,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)]
pub enum PromoteTo {
    Hindsight,
    AgentsMd,
}

pub struct Ctx {
    pub cfg: Config,
    pub home: PathBuf,
    pub host: String,
    pub json: bool,
}

impl Ctx {
    fn scans(&self, all_hosts: bool) -> Vec<ScanResult> {
        if all_hosts {
            hosts::scan_all(&self.cfg, &self.home, None)
                .into_iter()
                .filter_map(|(st, s)| {
                    if s.is_none() && !self.json {
                        eprintln!(
                            "{}: {}{}",
                            st.name,
                            st.status,
                            st.message.map(|m| format!(" ({m})")).unwrap_or_default()
                        );
                    }
                    s
                })
                .collect()
        } else {
            vec![core::scan_local(&self.cfg, &self.home, &self.host)]
        }
    }

    /// Local first; if the entry is not here, look on every host.
    fn find(&self, id: &str) -> Result<(Vec<ScanResult>, FileDoc, Entry)> {
        let local = self.scans(false);
        if let Some((d, e)) = core::find_entry(&local, id) {
            let (d, e) = (d.clone(), e.clone());
            return Ok((local, d, e));
        }
        if self.cfg.hosts.iter().any(|h| !h.local) {
            let all = self.scans(true);
            if let Some((d, e)) = core::find_entry(&all, id) {
                let (d, e) = (d.clone(), e.clone());
                return Ok((all, d, e));
            }
        }
        bail!(error::usage(format!("no entry {id}; see `memhub entries`")))
    }

    fn print<T: serde::Serialize>(&self, v: &T) -> Result<()> {
        println!("{}", serde_json::to_string_pretty(v)?);
        Ok(())
    }
}

fn read_input(file: &str) -> Result<String> {
    if file == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        std::fs::read_to_string(file).with_context(|| format!("reading {file}"))
    }
}

/// Run a plan on whichever host it targets.
pub fn execute(
    cfg: &Config,
    home: &Path,
    local: &str,
    plan: &Plan,
    apply: bool,
) -> Result<PlanReport> {
    let mut target_hosts: Vec<String> = plan
        .changes
        .iter()
        .map(|c| c.host.clone().unwrap_or_else(|| local.to_string()))
        .collect();
    target_hosts.dedup();
    if target_hosts.len() > 1 {
        bail!(error::usage("a plan can only change files on one host"));
    }
    let host = target_hosts.pop().unwrap_or_else(|| local.to_string());
    if host == local {
        return writer::run(cfg, home, local, plan, apply);
    }
    let h = hosts::find_host(cfg, &host)?;
    let report = hosts::remote_plan(cfg, &h, plan, apply)?;
    if report.applied && cfg.history {
        // Keep a copy of what the remote host now has.
        let items: Vec<(String, Option<String>)> = report
            .files
            .iter()
            .map(|f| (f.rel_path.clone(), f.after_text.clone()))
            .collect();
        History::default_location().record(&host, &items, &format!("remote {}", report.message))?;
    }
    Ok(report)
}

fn print_report(ctx: &Ctx, r: &PlanReport) -> Result<()> {
    if ctx.json {
        return ctx.print(r);
    }
    for f in &r.files {
        let tag = if f.created {
            " (new file)"
        } else if f.deleted {
            " (delete file)"
        } else {
            ""
        };
        println!("── {}:~/{}{}", f.host, f.rel_path, tag);
        if f.diff.is_empty() {
            println!("   no change");
        } else {
            print!("{}", f.diff);
            if !f.diff.ends_with('\n') {
                println!();
            }
        }
        match f.budget {
            Some(b) => println!("   chars {} → {} / {}", f.chars_before, f.chars_after, b),
            None => println!("   chars {} → {}", f.chars_before, f.chars_after),
        }
        for b in &f.blocking {
            println!(
                "   BLOCKED {}: {}{}",
                b.rule,
                b.anchor
                    .as_ref()
                    .map(|a| format!("{a}: "))
                    .unwrap_or_default(),
                b.message
            );
        }
        if let Some(n) = &f.note {
            println!("   note: {n}");
        }
    }
    if r.blocked {
        println!("\nBlocked by lint; nothing written.");
    } else if r.applied {
        println!(
            "\nApplied.{}",
            if r.history.is_empty() {
                String::new()
            } else {
                format!(" history: {}", r.history.join(", "))
            }
        );
    } else {
        println!("\nDry run: nothing written. Add --apply to write.");
    }
    Ok(())
}

fn finish(ctx: &Ctx, r: PlanReport) -> Result<i32> {
    print_report(ctx, &r)?;
    Ok(if r.blocked { 1 } else { 0 })
}

fn entries_table(entries: &[&Entry]) {
    println!(
        "{:<16}  {:<11}  {:<8}  {:>6}  FILE › ANCHOR",
        "ID", "AGENT", "HOST", "CHARS"
    );
    for e in entries {
        println!(
            "{:<16}  {:<11}  {:<8}  {:>6}  ~/{} › {}",
            e.id,
            e.agent.label(),
            e.host,
            e.chars,
            e.rel_path,
            e.anchor
        );
    }
}

pub fn run(cli: Cli) -> Result<i32> {
    let cfg = Config::load(cli.config.as_deref())?;
    let home = paths::home();
    let host = cli
        .host_name
        .clone()
        .unwrap_or_else(|| cfg.local_host_name());
    let ctx = Ctx {
        cfg,
        home,
        host,
        json: cli.json,
    };
    match cli.command {
        Cmd::Version => {
            if ctx.json {
                ctx.print(&serde_json::json!({ "version": VERSION }))?;
            } else {
                println!("memhub {VERSION}");
            }
        }
        Cmd::Scan { agent, all_hosts } => {
            let mut scans = ctx.scans(all_hosts);
            if let Some(a) = agent {
                for s in &mut scans {
                    s.docs.retain(|d| d.agent == a);
                    s.missing.retain(|m| m.agent == a);
                }
            }
            if ctx.cfg.history && !all_hosts {
                let h = History::default_location();
                if !h.exists() {
                    for s in &scans {
                        let items: Vec<(String, Option<String>)> = s
                            .docs
                            .iter()
                            .map(|d| (d.rel_path.clone(), Some(d.preamble_and_body())))
                            .collect();
                        h.record(&s.host, &items, "baseline scan")?;
                    }
                }
            }
            if ctx.json {
                if scans.len() == 1 {
                    ctx.print(&scans[0])?
                } else {
                    ctx.print(&scans)?
                }
            } else {
                for s in &scans {
                    println!("{} ({} files)", s.host, s.docs.len());
                    for d in &s.docs {
                        let budget = d
                            .budget
                            .map(|b| format!(" · {}/{} chars", d.chars, b))
                            .unwrap_or_default();
                        println!(
                            "  {:<11} ~/{}  ({} entries{budget})",
                            d.agent.label(),
                            d.rel_path,
                            d.entries.len()
                        );
                    }
                    for m in &s.missing {
                        println!("  {:<11} {}  not present", m.agent.label(), m.path);
                    }
                    for e in &s.errors {
                        println!("  error       {}  {}", e.path, e.error);
                    }
                }
            }
        }
        Cmd::Entries {
            agent,
            path,
            all_hosts,
        } => {
            let scans = ctx.scans(all_hosts);
            let list: Vec<&Entry> = core::all_entries(&scans)
                .filter(|e| agent.is_none_or(|a| e.agent == a))
                .filter(|e| {
                    path.as_ref()
                        .is_none_or(|p| e.path.contains(p.trim_start_matches("~/")))
                })
                .collect();
            if ctx.json {
                ctx.print(&list)?
            } else {
                entries_table(&list)
            }
        }
        Cmd::Get { id } => {
            let (_, d, e) = ctx.find(&id)?;
            if ctx.json {
                ctx.print(&serde_json::json!({ "entry": e, "file_sha256": d.sha256 }))?;
            } else {
                print!("{}", e.body);
            }
        }
        Cmd::Budgets { all_hosts } => {
            let scans = ctx.scans(all_hosts);
            let rows: Vec<serde_json::Value> = scans
                .iter()
                .flat_map(|s| s.docs.iter())
                .map(|d| serde_json::json!({ "host": d.host, "agent": d.agent, "path": format!("~/{}", d.rel_path), "chars": d.chars, "budget": d.budget, "over": d.budget.map(|b| d.chars > b) }))
                .collect();
            if ctx.json {
                ctx.print(&rows)?;
            } else {
                for s in &scans {
                    for d in &s.docs {
                        match d.budget {
                            Some(b) => println!(
                                "{:<8} {:<11} ~/{:<45} {:>6} / {:<6} {:>3}%",
                                d.host,
                                d.agent.label(),
                                d.rel_path,
                                d.chars,
                                b,
                                d.chars * 100 / b.max(1)
                            ),
                            None => println!(
                                "{:<8} {:<11} ~/{:<45} {:>6}",
                                d.host,
                                d.agent.label(),
                                d.rel_path,
                                d.chars
                            ),
                        }
                    }
                }
            }
        }
        Cmd::Rules => {
            if ctx.json {
                let v: Vec<_> = lint::RULES.iter().map(|(r, s, b, d)| serde_json::json!({ "rule": r, "severity": s, "blocks_write": b, "description": d, "enabled": ctx.cfg.rule_enabled(r) })).collect();
                ctx.print(&v)?;
            } else {
                for (r, s, b, d) in lint::RULES {
                    println!(
                        "{:<13} {:<5} {:<14} {}{}",
                        r,
                        s.label(),
                        if *b { "blocks write" } else { "" },
                        d,
                        if ctx.cfg.rule_enabled(r) {
                            ""
                        } else {
                            " (disabled)"
                        }
                    );
                }
            }
        }
        Cmd::Lint {
            rule,
            severity,
            all_hosts,
            hindsight,
        } => {
            let scans = ctx.scans(all_hosts);
            let mut findings = lint::lint_all(
                &ctx.cfg,
                &scans,
                paths::now_unix(),
                &core::known_projects(&ctx.cfg, &ctx.home),
            );
            if hindsight {
                let mem = hindsight::list(&ctx.cfg, None, 500)?;
                let docs: Vec<&FileDoc> = scans.iter().flat_map(|s| s.docs.iter()).collect();
                findings.extend(hindsight::cross_duplicates(
                    &docs,
                    &mem,
                    ctx.cfg.lint.duplicate_threshold.min(0.6),
                ));
            }
            findings.retain(|f| {
                rule.as_ref().is_none_or(|r| &f.rule == r)
                    && severity.is_none_or(|s| f.severity >= s)
            });
            let errors = findings.iter().any(|f| f.severity == Severity::Error);
            if ctx.json {
                ctx.print(&findings)?;
            } else {
                for f in &findings {
                    println!(
                        "{:<5} {:<13} {}:~/{}{}  {}",
                        f.severity.label().to_uppercase(),
                        f.rule,
                        f.host,
                        f.rel_path,
                        f.anchor
                            .as_ref()
                            .map(|a| format!(" › {a}"))
                            .unwrap_or_default(),
                        f.message
                    );
                }
                println!("{} findings", findings.len());
            }
            return Ok(if errors { 1 } else { 0 });
        }
        Cmd::Search { query, all_hosts } => {
            let scans = ctx.scans(all_hosts);
            let hits = core::search(&scans, &query.join(" "));
            if ctx.json {
                let v: Vec<_> = hits.iter().map(|e| serde_json::json!({ "id": e.id, "host": e.host, "agent": e.agent, "file": format!("~/{}", e.rel_path), "anchor": e.anchor, "title": e.title })).collect();
                ctx.print(&v)?;
            } else {
                entries_table(&hits);
            }
        }
        Cmd::Serve { port } => {
            crate::server::serve(
                ctx.cfg.clone(),
                ctx.home.clone(),
                ctx.host.clone(),
                port.unwrap_or(ctx.cfg.server.port),
            )?;
        }
        Cmd::Edit { id, apply } => {
            let (_, d, e) = ctx.find(&id)?;
            let mut tmp = tempfile::Builder::new()
                .prefix("memhub-")
                .suffix(".md")
                .tempfile()?;
            std::io::Write::write_all(&mut tmp, e.body.as_bytes())?;
            let editor = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "vi".into());
            let mut parts = editor.split_whitespace();
            let prog = parts.next().unwrap_or("vi");
            let status = std::process::Command::new(prog)
                .args(parts)
                .arg(tmp.path())
                .status()
                .context("starting $EDITOR")?;
            if !status.success() {
                bail!("editor exited with {status}; nothing changed");
            }
            let body = std::fs::read_to_string(tmp.path())?;
            if body == e.body {
                println!("No change.");
                return Ok(0);
            }
            return finish(
                &ctx,
                execute(
                    &ctx.cfg,
                    &ctx.home,
                    &ctx.host,
                    &ops::replace(&d, &e, body),
                    apply,
                )?,
            );
        }
        Cmd::Set {
            id,
            body_file,
            apply,
        } => {
            let (_, d, e) = ctx.find(&id)?;
            let body = read_input(&body_file)?;
            return finish(
                &ctx,
                execute(
                    &ctx.cfg,
                    &ctx.home,
                    &ctx.host,
                    &ops::replace(&d, &e, body),
                    apply,
                )?,
            );
        }
        Cmd::Add {
            after,
            path,
            first,
            body_file,
            host,
            apply,
        } => {
            let body = read_input(&body_file)?;
            let plan = match (after, path) {
                (Some(a), _) => {
                    let (_, d, e) = ctx.find(&a)?;
                    ops::insert(&d, Some(e.id), body)
                }
                (None, Some(p)) => {
                    let target_host = host.unwrap_or_else(|| ctx.host.clone());
                    let scans = ctx.scans(target_host != ctx.host);
                    let rel = paths::rel_to_home(&ctx.home, &paths::resolve(&ctx.home, &p))?;
                    match core::find_doc(&scans, &target_host, &rel) {
                        Some(d) => ops::insert(d, first.then(|| "^".to_string()), body),
                        None => {
                            core::classify(&ctx.cfg, &ctx.home, &paths::resolve(&ctx.home, &p))?;
                            Plan {
                                changes: vec![ChangeSet {
                                    host: Some(target_host),
                                    path: format!("~/{rel}"),
                                    base_sha256: None,
                                    edits: vec![Edit::WriteFile { body }],
                                }],
                                message: Some(format!("apply: create ~/{rel}")),
                            }
                        }
                    }
                }
                (None, None) => bail!(error::usage("give --after <entry-id> or --path <file>")),
            };
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
        }
        Cmd::Rm { id, apply } => {
            let (scans, d, e) = ctx.find(&id)?;
            let plan = ops::delete(&scans, &d, &e)?;
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
        }
        Cmd::Mv {
            id,
            after,
            first,
            apply,
        } => {
            let (_, d, e) = ctx.find(&id)?;
            let after = if first {
                Some("^".to_string())
            } else {
                match after {
                    Some(a) => Some(
                        d.entries
                            .iter()
                            .find(|x| x.id == a || (a.len() >= 6 && x.id.starts_with(&a)))
                            .map(|x| x.id.clone())
                            .ok_or_else(|| {
                                error::usage("--after must be an entry in the same file")
                            })?,
                    ),
                    None => None,
                }
            };
            return finish(
                &ctx,
                execute(
                    &ctx.cfg,
                    &ctx.home,
                    &ctx.host,
                    &ops::move_entry(&d, &e, after),
                    apply,
                )?,
            );
        }
        Cmd::Memory { cmd } => match cmd {
            MemoryCmd::New {
                project,
                name,
                description,
                r#type,
                title,
                body_file,
                apply,
            } => {
                let scans = ctx.scans(false);
                let body = read_input(&body_file)?;
                let title = title.unwrap_or_else(|| name.replace(['-', '_'], " "));
                let plan = ops::memory_new(
                    &scans,
                    &ops::NewMemory {
                        host: &ctx.host,
                        project: &project,
                        name: &name,
                        description: &description,
                        mem_type: &r#type,
                        title: &title,
                        body: &body,
                    },
                )?;
                return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
            }
            MemoryCmd::Rename {
                id,
                new_name,
                apply,
            } => {
                let (scans, d, _) = ctx.find(&id)?;
                let plan = ops::memory_rename(&scans, &d, &new_name)?;
                return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
            }
        },
        Cmd::Copy {
            id,
            to_agent,
            to_path,
            to_host,
            apply,
        } => {
            let (mut scans, d, e) = ctx.find(&id)?;
            let target_host = to_host.unwrap_or_else(|| ctx.host.clone());
            if !scans.iter().any(|s| s.host == target_host) {
                scans = ctx.scans(true);
            }
            let rel = match to_path {
                Some(p) => paths::rel_to_home(&ctx.home, &paths::resolve(&ctx.home, &p))?,
                None => ops::default_target(to_agent).to_string(),
            };
            let t = core::classify(&ctx.cfg, &ctx.home, &ctx.home.join(&rel))?;
            if t.agent != to_agent {
                bail!(error::usage(format!(
                    "~/{rel} belongs to {}, not {}",
                    t.agent.label(),
                    to_agent.label()
                )));
            }
            let plan = ops::copy_to(&scans, &d, &e, &target_host, &rel, &t)?;
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
        }
        Cmd::Plan { file } => {
            let plan: Plan = serde_json::from_str(&read_input(&file)?)
                .map_err(|e| error::usage(format!("bad plan: {e}")))?;
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, false)?);
        }
        Cmd::Apply { file } => {
            let plan: Plan = serde_json::from_str(&read_input(&file)?)
                .map_err(|e| error::usage(format!("bad plan: {e}")))?;
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, true)?);
        }
        Cmd::History { path, host, limit } => {
            let h = History::default_location();
            let host = host.unwrap_or_else(|| ctx.host.clone());
            let rel = path
                .map(|p| paths::rel_to_home(&ctx.home, &paths::resolve(&ctx.home, &p)))
                .transpose()?;
            let commits = h.log(Some(&host), rel.as_deref(), limit)?;
            if ctx.json {
                ctx.print(&commits)?;
            } else {
                for c in &commits {
                    println!("{}  {}  {}", c.rev, c.date, c.message);
                }
            }
        }
        Cmd::Show {
            rev,
            path,
            host,
            patch,
        } => {
            let h = History::default_location();
            let host = host.unwrap_or_else(|| ctx.host.clone());
            let rel = paths::rel_to_home(&ctx.home, &paths::resolve(&ctx.home, &path))?;
            if patch {
                print!("{}", h.patch(&rev, &host, &rel)?);
            } else {
                match h.show(&rev, &host, &rel)? {
                    Some(t) => print!("{t}"),
                    None => bail!(error::usage(format!("~/{rel} did not exist at {rev}"))),
                }
            }
        }
        Cmd::Revert {
            rev,
            path,
            host,
            apply,
        } => {
            let h = History::default_location();
            let host = host.unwrap_or_else(|| ctx.host.clone());
            let rel = paths::rel_to_home(&ctx.home, &paths::resolve(&ctx.home, &path))?;
            let content = h.show(&rev, &host, &rel)?;
            let scans = ctx.scans(host != ctx.host);
            let plan = ops::revert(
                &host,
                &rel,
                core::find_doc(&scans, &host, &rel),
                content,
                &rev,
            )?;
            return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
        }
        Cmd::Hosts => {
            let res = hosts::scan_all(&ctx.cfg, &ctx.home, None);
            let st: Vec<&hosts::HostStatus> = res.iter().map(|(s, _)| s).collect();
            if ctx.json {
                ctx.print(&st)?;
            } else {
                for s in st {
                    println!(
                        "{:<12} {:<16} {:>5} entries  {}",
                        s.name,
                        s.status,
                        s.entries,
                        s.message.clone().unwrap_or_default()
                    );
                }
            }
        }
        Cmd::Drift { anchor } => {
            let scans = ctx.scans(true);
            let mut findings = lint::lint_all(&ctx.cfg, &scans, paths::now_unix(), &[]);
            findings.retain(|f| {
                f.rule == "drift"
                    && anchor
                        .as_ref()
                        .is_none_or(|a| f.anchor.as_deref().unwrap_or("").contains(a.as_str()))
            });
            let mut out = Vec::new();
            for f in &findings {
                // Diff against the majority version on another host.
                let mine = core::find_entry(&scans, f.entry.as_deref().unwrap_or(""))
                    .map(|(_, e)| e.body.clone())
                    .unwrap_or_default();
                let other = scans
                    .iter()
                    .filter(|s| s.host != f.host)
                    .filter_map(|s| core::find_doc(&scans, &s.host, &f.rel_path))
                    .flat_map(|d| d.entries.iter())
                    .find(|e| {
                        Some(&e.anchor) == f.anchor.as_ref()
                            && !findings.iter().any(|x| x.entry.as_ref() == Some(&e.id))
                    })
                    .map(|e| (e.host.clone(), e.body.clone()));
                let diff = other
                    .as_ref()
                    .map(|(h, b)| {
                        similar::TextDiff::from_lines(b.as_str(), mine.as_str())
                            .unified_diff()
                            .header(&format!("{h} (majority)"), &f.host)
                            .to_string()
                    })
                    .unwrap_or_default();
                out.push(serde_json::json!({ "host": f.host, "file": format!("~/{}", f.rel_path), "anchor": f.anchor, "message": f.message, "diff": diff }));
            }
            if ctx.json {
                ctx.print(&out)?;
            } else if out.is_empty() {
                println!("No drift between {} hosts.", scans.len());
            } else {
                for o in &out {
                    println!(
                        "{}:{} › {}  {}",
                        o["host"].as_str().unwrap_or(""),
                        o["file"].as_str().unwrap_or(""),
                        o["anchor"].as_str().unwrap_or(""),
                        o["message"].as_str().unwrap_or("")
                    );
                    print!("{}", o["diff"].as_str().unwrap_or(""));
                }
            }
        }
        Cmd::Deploy { host } => {
            let h = hosts::find_host(&ctx.cfg, &host)?;
            let v = hosts::deploy(&ctx.cfg, &h)?;
            if ctx.json {
                ctx.print(&serde_json::json!({ "host": host, "version": v }))?;
            } else {
                println!("{host}: memhub {v} installed at {}", h.memhub);
                if !hosts::same_minor(&v, VERSION) {
                    println!("warning: version differs from local {VERSION}");
                }
            }
        }
        Cmd::Hindsight { query, limit } => {
            let m = hindsight::list(&ctx.cfg, query.as_deref(), limit)?;
            if ctx.json {
                ctx.print(&m)?;
            } else {
                for x in &m {
                    println!(
                        "{}  {}",
                        x.id.clone().unwrap_or_default(),
                        x.text.lines().next().unwrap_or("")
                    );
                }
                if let Some(u) = ctx
                    .cfg
                    .hindsight
                    .as_ref()
                    .and_then(|h| h.control_plane_url.clone())
                {
                    println!("Curate in the Control Plane: {u}");
                }
            }
        }
        Cmd::Promote {
            id,
            to,
            project_dir,
            draft,
            remove_original,
            apply,
        } => {
            let (scans, d, e) = ctx.find(&id)?;
            match to {
                PromoteTo::Hindsight => {
                    let Some(file) = draft else {
                        // Always a draft first; the user edits and passes it back.
                        let dr = hindsight::draft_from(&d, &e);
                        ctx.print(&dr)?;
                        if !ctx.json {
                            eprintln!(
                                "Review this draft, save it, then: memhub promote {} --to hindsight --draft FILE --apply",
                                e.id
                            );
                        }
                        return Ok(0);
                    };
                    let dr: hindsight::Draft = serde_json::from_str(&read_input(&file)?)
                        .map_err(|x| error::usage(format!("bad draft: {x}")))?;
                    if !apply {
                        println!(
                            "{}\n\nDry run: nothing sent. Add --apply to retain it in Hindsight.",
                            dr.content()
                        );
                        return Ok(0);
                    }
                    let res = hindsight::retain(&ctx.cfg, &dr)?;
                    if ctx.json {
                        ctx.print(&res)?
                    } else {
                        println!("Retained in Hindsight.")
                    }
                    if remove_original {
                        return finish(
                            &ctx,
                            execute(
                                &ctx.cfg,
                                &ctx.home,
                                &ctx.host,
                                &ops::delete(&scans, &d, &e)?,
                                true,
                            )?,
                        );
                    }
                }
                PromoteTo::AgentsMd => {
                    let dir = project_dir
                        .ok_or_else(|| error::usage("--project-dir is required for agents-md"))?;
                    let abs = paths::resolve(&ctx.home, &dir).join("AGENTS.md");
                    let rel = paths::rel_to_home(&ctx.home, &abs)?;
                    let t = core::classify(&ctx.cfg, &ctx.home, &abs)?;
                    // Project files are not part of the scan; load it directly.
                    let mut scans2 = scans.clone();
                    if abs.is_file() && core::find_doc(&scans2, &d.host, &rel).is_none() {
                        let doc = core::load_doc(&ctx.cfg, &d.host, &t)?;
                        if let Some(s) = scans2.iter_mut().find(|s| s.host == d.host) {
                            s.docs.push(doc);
                        }
                    }
                    let mut plan = ops::copy_to(&scans2, &d, &e, &d.host, &rel, &t)?;
                    if remove_original {
                        plan.changes.extend(ops::delete(&scans, &d, &e)?.changes);
                        plan.message = Some(format!(
                            "{} (and remove original)",
                            plan.message.unwrap_or_default()
                        ));
                    }
                    return finish(&ctx, execute(&ctx.cfg, &ctx.home, &ctx.host, &plan, apply)?);
                }
            }
        }
    }
    Ok(0)
}
