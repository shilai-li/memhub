//! Local web UI: axum on 127.0.0.1 only, token-protected. Every mutating
//! endpoint builds a Plan and goes through the same writer as the CLI.

mod api;
mod auth;
mod theme;

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};

use crate::config::Config;
use crate::core;
use crate::hosts::{self, HostStatus};
use crate::lint;
use crate::model::{Finding, ScanResult};
use crate::paths;

pub struct Data {
    pub scans: Vec<ScanResult>,
    pub hosts: Vec<HostStatus>,
    pub findings: Vec<Finding>,
    pub scanned_at: u64,
}

pub struct App {
    pub cfg: Config,
    pub home: PathBuf,
    pub host: String,
    pub token: String,
    pub port: u16,
    pub data: RwLock<Data>,
}

impl App {
    pub fn new(cfg: Config, home: PathBuf, host: String, token: String, port: u16) -> App {
        App {
            cfg,
            home,
            host,
            token,
            port,
            data: RwLock::new(Data {
                scans: Vec::new(),
                hosts: Vec::new(),
                findings: Vec::new(),
                scanned_at: 0,
            }),
        }
    }

    /// Rescan all hosts (or one) and recompute findings.
    pub fn refresh(&self, only: Option<&str>) {
        let mut cfg = self.cfg.clone();
        // The server's own host is always the local one, under its served name.
        for h in &mut cfg.hosts {
            if h.local {
                h.name = self.host.clone();
            }
        }
        if !cfg.hosts.iter().any(|h| h.local) {
            cfg.hosts.insert(
                0,
                crate::config::HostConfig {
                    name: self.host.clone(),
                    local: true,
                    ssh: None,
                    memhub: String::new(),
                },
            );
        }
        let res = hosts::scan_all(&cfg, &self.home, only);
        let mut d = self.data.write().unwrap();
        for (st, scan) in res {
            d.hosts.retain(|h| h.name != st.name);
            d.scans.retain(|s| s.host != st.name);
            if let Some(s) = scan {
                d.scans.push(s);
            }
            d.hosts.push(st);
        }
        let order: Vec<String> = cfg.host_list().into_iter().map(|h| h.name).collect();
        let pos = |n: &str| order.iter().position(|x| x == n).unwrap_or(usize::MAX);
        d.hosts.sort_by_key(|h| pos(&h.name));
        d.scans.sort_by_key(|s| pos(&s.host));
        d.findings = lint::lint_all(
            &self.cfg,
            &d.scans,
            paths::now_unix(),
            &core::known_projects(&self.cfg, &self.home),
        );
        d.scanned_at = paths::now_unix();
    }
}

const INDEX: &str = include_str!("../../static/index.html");
const APP_JS: &str = include_str!("../../static/app.js");
const APP_CSS: &str = include_str!("../../static/app.css");

async fn index() -> Html<&'static str> {
    Html(INDEX)
}

fn asset(ct: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, ct),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/api/state", get(api::state))
        .route("/api/entries", get(api::entries))
        .route("/api/entries/{id}", get(api::entry))
        .route("/api/lint", get(api::lint))
        .route("/api/rescan", post(api::rescan))
        .route("/api/plan", post(api::plan))
        .route("/api/apply", post(api::apply))
        .route("/api/op", post(api::op))
        .route("/api/history", get(api::history))
        .route("/api/history/show", get(api::history_show))
        .route("/api/revert", post(api::revert))
        .route("/api/drift", get(api::drift))
        .route("/api/theme", get(theme::theme))
        .route("/api/hindsight", get(api::hindsight_list))
        .route("/api/hindsight/draft", post(api::hindsight_draft))
        .route("/api/hindsight/retain", post(api::hindsight_retain));
    Router::new()
        .route("/", get(index))
        .route(
            "/app.js",
            get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }),
        )
        .route(
            "/app.css",
            get(|| async { asset("text/css; charset=utf-8", APP_CSS) }),
        )
        .merge(api)
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            auth::guard,
        ))
        .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
        .with_state(app)
}

/// Random token in ~/.local/share/memhub/web-token (0600), reused across runs.
pub fn load_or_create_token() -> Result<String> {
    let p = paths::data_dir().join("web-token");
    if let Ok(t) = std::fs::read_to_string(&p) {
        let t = t.trim().to_string();
        if t.len() >= 32 {
            return Ok(t);
        }
    }
    let mut buf = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut buf))
        .context("reading /dev/urandom")?;
    let t = hex::encode(buf);
    std::fs::create_dir_all(p.parent().unwrap())?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&p)?;
    f.write_all(t.as_bytes())?;
    Ok(t)
}

pub fn serve(cfg: Config, home: PathBuf, host: String, port: u16) -> Result<()> {
    let token = load_or_create_token()?;
    let app = Arc::new(App::new(cfg, home, host, token.clone(), port));
    eprintln!("memhub: scanning hosts…");
    app.refresh(None);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("binding 127.0.0.1:{port}"))?;
        eprintln!("memhub: serving on http://127.0.0.1:{port}/?token={token}");
        eprintln!("memhub: listening on loopback only; use an SSH tunnel for remote access");
        axum::serve(listener, router(app))
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        Ok(())
    })
}
