//! JSON API handlers. Blocking work (disk, git, ssh) runs on the blocking pool.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::App;
use crate::cli::execute;
use crate::core::{self, VERSION};
use crate::error::{Code, CodedError};
use crate::hindsight;
use crate::history::History;
use crate::lint;
use crate::model::*;
use crate::ops;
use crate::paths;

pub struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(e.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = self
            .0
            .chain()
            .find_map(|c| c.downcast_ref::<CodedError>())
            .map(|c| c.code);
        let status = match code {
            Some(Code::Usage) => StatusCode::BAD_REQUEST,
            Some(Code::Conflict) => StatusCode::CONFLICT,
            Some(Code::Findings) => StatusCode::UNPROCESSABLE_ENTITY,
            Some(Code::Remote) => StatusCode::BAD_GATEWAY,
            None => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let kind = match code {
            Some(Code::Usage) => "usage",
            Some(Code::Conflict) => "conflict",
            Some(Code::Findings) => "blocked",
            Some(Code::Remote) => "remote",
            None => "error",
        };
        (
            status,
            Json(json!({ "error": format!("{:#}", self.0), "kind": kind })),
        )
            .into_response()
    }
}

type R<T> = Result<Json<T>, ApiError>;

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    Ok(tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow::anyhow!("task failed: {e}"))??)
}

fn bad(msg: &str) -> ApiError {
    ApiError(crate::error::usage(msg))
}

pub async fn state(State(app): State<Arc<App>>) -> R<Value> {
    let d = app.data.read().unwrap();
    let h = app.cfg.hindsight.as_ref();
    Ok(Json(json!({
        "version": VERSION,
        "host": app.host,
        "home": app.home.to_string_lossy(),
        "hosts": d.hosts,
        "scanned_at": d.scanned_at,
        "missing": d.scans.iter().flat_map(|s| s.missing.iter().map(move |m| json!({ "host": s.host, "agent": m.agent, "path": m.path }))).collect::<Vec<_>>(),
        "errors": d.scans.iter().flat_map(|s| s.errors.iter().map(move |e| json!({ "host": s.host, "path": e.path, "error": e.error }))).collect::<Vec<_>>(),
        "hindsight": h.map(|h| json!({ "bank": h.bank, "control_plane_url": h.control_plane_url })),
        "history": app.cfg.history,
        "rules": lint::RULES.iter().map(|(r, s, b, d)| json!({ "rule": r, "severity": s, "blocks": b, "description": d })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize, Default)]
pub struct EntryFilter {
    host: Option<String>,
    agent: Option<Agent>,
    rule: Option<String>,
    q: Option<String>,
}

fn finding_lite(f: &Finding) -> Value {
    json!({ "rule": f.rule, "severity": f.severity, "message": f.message, "blocks": f.blocks })
}

/// Files with their entries; each entry carries its findings.
pub async fn entries(State(app): State<Arc<App>>, Query(f): Query<EntryFilter>) -> R<Value> {
    let d = app.data.read().unwrap();
    let terms: Vec<String> =
        f.q.as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
    let mut files = Vec::new();
    for s in d
        .scans
        .iter()
        .filter(|s| f.host.as_ref().is_none_or(|h| &s.host == h))
    {
        for doc in s
            .docs
            .iter()
            .filter(|doc| f.agent.is_none_or(|a| doc.agent == a))
        {
            let file_findings: Vec<Value> = d
                .findings
                .iter()
                .filter(|x| x.host == doc.host && x.rel_path == doc.rel_path && x.entry.is_none())
                .map(finding_lite)
                .collect();
            let entries: Vec<Value> = doc
                .entries
                .iter()
                .filter(|e| {
                    let hay = format!("{}\n{}\n{}\n{}", e.title, e.anchor, e.rel_path, e.body).to_lowercase();
                    terms.iter().all(|t| hay.contains(t))
                })
                .map(|e| {
                    let fs: Vec<&Finding> = d.findings.iter().filter(|x| x.entry.as_deref() == Some(e.id.as_str())).collect();
                    (e, fs)
                })
                .filter(|(_, fs)| f.rule.as_ref().is_none_or(|r| r == "any" && !fs.is_empty() || fs.iter().any(|x| &x.rule == r)))
                .map(|(e, fs)| json!({ "entry": e, "findings": fs.iter().map(|x| finding_lite(x)).collect::<Vec<_>>() }))
                .collect();
            if entries.is_empty() && (!terms.is_empty() || f.rule.is_some()) {
                continue;
            }
            files.push(json!({
                "host": doc.host, "agent": doc.agent, "kind": doc.kind, "scope": doc.scope, "adapter": doc.adapter,
                "path": doc.path, "rel_path": doc.rel_path, "sha256": doc.sha256, "chars": doc.chars, "size": doc.size,
                "budget": doc.budget, "mtime": doc.mtime, "modified": doc.mtime.map(paths::date_utc),
                "findings": file_findings, "entries": entries,
            }));
        }
    }
    Ok(Json(json!({ "files": files, "scanned_at": d.scanned_at })))
}

pub async fn entry(State(app): State<Arc<App>>, Path(id): Path<String>) -> R<Value> {
    let d = app.data.read().unwrap();
    let (doc, e) = core::find_entry(&d.scans, &id).ok_or_else(|| bad("no such entry"))?;
    let findings: Vec<&Finding> = d
        .findings
        .iter()
        .filter(|f| {
            f.entry.as_deref() == Some(e.id.as_str())
                || (f.entry.is_none() && f.rel_path == doc.rel_path && f.host == doc.host)
        })
        .collect();
    Ok(Json(
        json!({ "entry": e, "file": { "sha256": doc.sha256, "chars": doc.chars, "budget": doc.budget, "adapter": doc.adapter, "modified": doc.mtime.map(paths::date_utc) }, "findings": findings }),
    ))
}

#[derive(Deserialize)]
pub struct HostQ {
    host: Option<String>,
}

pub async fn lint(State(app): State<Arc<App>>, Query(q): Query<HostQ>) -> R<Vec<Finding>> {
    let d = app.data.read().unwrap();
    Ok(Json(
        d.findings
            .iter()
            .filter(|f| q.host.as_ref().is_none_or(|h| &f.host == h))
            .cloned()
            .collect(),
    ))
}

pub async fn rescan(State(app): State<Arc<App>>, Query(q): Query<HostQ>) -> R<Value> {
    let a = app.clone();
    blocking(move || {
        a.refresh(q.host.as_deref());
        Ok(())
    })
    .await?;
    state(State(app)).await
}

fn plan_host(app: &App, plan: &Plan) -> String {
    plan.changes
        .first()
        .and_then(|c| c.host.clone())
        .unwrap_or_else(|| app.host.clone())
}

async fn run_plan(app: Arc<App>, plan: Plan, apply: bool) -> R<PlanReport> {
    let a = app.clone();
    let report = blocking(move || {
        execute(&a.cfg, &a.home, &a.host, &plan, apply).map(|r| (r, plan_host(&a, &plan)))
    })
    .await?;
    let (report, host) = report;
    if report.applied {
        let a = app.clone();
        blocking(move || {
            a.refresh(Some(&host));
            Ok(())
        })
        .await?;
    }
    Ok(Json(report))
}

pub async fn plan(State(app): State<Arc<App>>, Json(plan): Json<Plan>) -> R<PlanReport> {
    run_plan(app, plan, false).await
}

pub async fn apply(State(app): State<Arc<App>>, Json(plan): Json<Plan>) -> R<PlanReport> {
    run_plan(app, plan, true).await
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Replace {
        id: String,
        body: String,
    },
    Insert {
        file_host: String,
        rel_path: String,
        after: Option<String>,
        body: String,
    },
    Delete {
        id: String,
    },
    Move {
        id: String,
        after: Option<String>,
    },
    Copy {
        id: String,
        to_agent: Agent,
        to_host: Option<String>,
    },
    MemoryNew {
        project: String,
        name: String,
        description: String,
        mem_type: String,
        title: String,
        body: String,
    },
    MemoryRename {
        id: String,
        new_name: String,
    },
    PromoteAgentsMd {
        id: String,
        project_dir: String,
        remove_original: bool,
    },
}

#[derive(Deserialize)]
pub struct OpReq {
    #[serde(flatten)]
    op: Op,
    #[serde(default)]
    apply: bool,
}

fn build(app: &App, op: Op) -> anyhow::Result<Plan> {
    let d = app.data.read().unwrap();
    let scans = &d.scans;
    let find = |id: &str| {
        core::find_entry(scans, id)
            .map(|(a, b)| (a.clone(), b.clone()))
            .ok_or_else(|| crate::error::conflict("entry not found; rescan"))
    };
    Ok(match op {
        Op::Replace { id, body } => {
            let (doc, e) = find(&id)?;
            ops::replace(&doc, &e, body)
        }
        Op::Insert {
            file_host,
            rel_path,
            after,
            body,
        } => {
            let doc = core::find_doc(scans, &file_host, &rel_path)
                .ok_or_else(|| crate::error::usage("file not found"))?;
            ops::insert(doc, after, body)
        }
        Op::Delete { id } => {
            let (doc, e) = find(&id)?;
            ops::delete(scans, &doc, &e)?
        }
        Op::Move { id, after } => {
            let (doc, e) = find(&id)?;
            ops::move_entry(&doc, &e, after)
        }
        Op::Copy {
            id,
            to_agent,
            to_host,
        } => {
            let (doc, e) = find(&id)?;
            let host = to_host.unwrap_or_else(|| doc.host.clone());
            let rel = ops::default_target(to_agent);
            let t = core::classify(&app.cfg, &app.home, &app.home.join(rel))?;
            ops::copy_to(scans, &doc, &e, &host, rel, &t)?
        }
        Op::MemoryNew {
            project,
            name,
            description,
            mem_type,
            title,
            body,
        } => ops::memory_new(
            scans,
            &ops::NewMemory {
                host: &app.host,
                project: &project,
                name: &name,
                description: &description,
                mem_type: &mem_type,
                title: &title,
                body: &body,
            },
        )?,
        Op::MemoryRename { id, new_name } => {
            let (doc, _) = find(&id)?;
            ops::memory_rename(scans, &doc, &new_name)?
        }
        Op::PromoteAgentsMd {
            id,
            project_dir,
            remove_original,
        } => {
            let (doc, e) = find(&id)?;
            if doc.host != app.host {
                anyhow::bail!(crate::error::usage(
                    "promote to AGENTS.md works for entries on this host"
                ));
            }
            let abs = paths::resolve(&app.home, &project_dir).join("AGENTS.md");
            let rel = paths::rel_to_home(&app.home, &abs)?;
            let t = core::classify(&app.cfg, &app.home, &abs)?;
            let mut scans2 = scans.clone();
            if abs.is_file() && core::find_doc(&scans2, &doc.host, &rel).is_none() {
                let pd = core::load_doc(&app.cfg, &doc.host, &t)?;
                if let Some(s) = scans2.iter_mut().find(|s| s.host == doc.host) {
                    s.docs.push(pd);
                }
            }
            let mut p = ops::copy_to(&scans2, &doc, &e, &doc.host, &rel, &t)?;
            if remove_original {
                p.changes.extend(ops::delete(scans, &doc, &e)?.changes);
            }
            p
        }
    })
}

pub async fn op(State(app): State<Arc<App>>, Json(req): Json<OpReq>) -> R<PlanReport> {
    let a = app.clone();
    let plan = blocking(move || build(&a, req.op)).await?;
    run_plan(app, plan, req.apply).await
}

#[derive(Deserialize)]
pub struct HistQ {
    host: Option<String>,
    path: Option<String>,
    rev: Option<String>,
    limit: Option<usize>,
}

pub async fn history(State(app): State<Arc<App>>, Query(q): Query<HistQ>) -> R<Value> {
    let host = q.host.unwrap_or_else(|| app.host.clone());
    let commits = blocking(move || {
        History::default_location().log(Some(&host), q.path.as_deref(), q.limit.unwrap_or(100))
    })
    .await?;
    Ok(Json(json!({ "commits": commits })))
}

pub async fn history_show(State(app): State<Arc<App>>, Query(q): Query<HistQ>) -> R<Value> {
    let host = q.host.unwrap_or_else(|| app.host.clone());
    let rev = q.rev.ok_or_else(|| bad("rev is required"))?;
    let path = q.path.ok_or_else(|| bad("path is required"))?;
    let v = blocking(move || {
        let h = History::default_location();
        Ok(json!({ "text": h.show(&rev, &host, &path)?, "patch": h.patch(&rev, &host, &path)? }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct RevertReq {
    rev: String,
    path: String,
    host: Option<String>,
    #[serde(default)]
    apply: bool,
}

pub async fn revert(State(app): State<Arc<App>>, Json(r): Json<RevertReq>) -> R<PlanReport> {
    let a = app.clone();
    let plan = blocking(move || {
        let host = r.host.unwrap_or_else(|| a.host.clone());
        let content = History::default_location().show(&r.rev, &host, &r.path)?;
        let d = a.data.read().unwrap();
        ops::revert(
            &host,
            &r.path,
            core::find_doc(&d.scans, &host, &r.path),
            content,
            &r.rev,
        )
    })
    .await?;
    run_plan(app, plan, r.apply).await
}

pub async fn drift(State(app): State<Arc<App>>) -> R<Value> {
    let d = app.data.read().unwrap();
    let mut out = Vec::new();
    for f in d.findings.iter().filter(|f| f.rule == "drift") {
        let mine = core::find_entry(&d.scans, f.entry.as_deref().unwrap_or(""))
            .map(|(_, e)| e.body.clone())
            .unwrap_or_default();
        let other = d
            .scans
            .iter()
            .filter(|s| s.host != f.host)
            .filter_map(|s| core::find_doc(&d.scans, &s.host, &f.rel_path))
            .flat_map(|doc| doc.entries.iter())
            .find(|e| {
                Some(&e.anchor) == f.anchor.as_ref()
                    && !d
                        .findings
                        .iter()
                        .any(|x| x.rule == "drift" && x.entry.as_ref() == Some(&e.id))
            });
        let diff = other
            .map(|e| {
                similar::TextDiff::from_lines(e.body.as_str(), mine.as_str())
                    .unified_diff()
                    .header(&format!("{} (majority)", e.host), &f.host)
                    .to_string()
            })
            .unwrap_or_default();
        out.push(json!({ "finding": f, "diff": diff }));
    }
    Ok(Json(json!({ "drift": out })))
}

#[derive(Deserialize)]
pub struct HsQ {
    q: Option<String>,
}

pub async fn hindsight_list(State(app): State<Arc<App>>, Query(q): Query<HsQ>) -> R<Value> {
    let a = app.clone();
    let m = blocking(move || hindsight::list(&a.cfg, q.q.as_deref(), 100)).await?;
    Ok(Json(json!({ "memories": m })))
}

#[derive(Deserialize)]
pub struct DraftReq {
    id: String,
}

pub async fn hindsight_draft(
    State(app): State<Arc<App>>,
    Json(r): Json<DraftReq>,
) -> R<hindsight::Draft> {
    let d = app.data.read().unwrap();
    let (doc, e) = core::find_entry(&d.scans, &r.id).ok_or_else(|| bad("no such entry"))?;
    Ok(Json(hindsight::draft_from(doc, e)))
}

#[derive(Deserialize)]
pub struct RetainReq {
    draft: hindsight::Draft,
    /// Confirmation flag; nothing is sent without it.
    confirm: bool,
    remove_original: Option<String>,
}

pub async fn hindsight_retain(State(app): State<Arc<App>>, Json(r): Json<RetainReq>) -> R<Value> {
    if !r.confirm {
        return Err(bad("retain needs confirm: true"));
    }
    let a = app.clone();
    let draft = r.draft.clone();
    let res = blocking(move || hindsight::retain(&a.cfg, &draft)).await?;
    let mut report = Value::Null;
    if let Some(id) = r.remove_original {
        let Json(rep) = op(
            State(app),
            Json(OpReq {
                op: Op::Delete { id },
                apply: true,
            }),
        )
        .await?;
        report = serde_json::to_value(rep)?;
    }
    Ok(Json(json!({ "result": res, "removed": report })))
}
