//! Web API in-process: auth, origin checks, dry run vs apply, conflicts,
//! blocked writes, history and theme.

mod common;

use std::sync::{Arc, OnceLock};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use memhub::config::Config;
use memhub::server::{self, App};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// History and lock directories for this test process.
fn setup() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: set once, before any test in this binary reads these.
        unsafe {
            std::env::set_var("XDG_DATA_HOME", d.path().join("data"));
            std::env::set_var("XDG_STATE_HOME", d.path().join("state"));
        }
        d
    });
}

struct T {
    env: common::Env,
    app: Arc<App>,
}

fn app(host: &str) -> T {
    setup();
    let env = common::Env::new();
    let a = Arc::new(App::new(
        Config::default(),
        env.home(),
        host.into(),
        TOKEN.into(),
        7171,
    ));
    a.refresh(None);
    T { env, app: a }
}

async fn call(
    t: &T,
    method: &str,
    uri: &str,
    body: Option<Value>,
    auth: bool,
    origin: Option<&str>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut b = Request::builder().method(method).uri(uri);
    if auth {
        b = b.header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
    }
    if let Some(o) = origin {
        b = b.header(header::ORIGIN, o);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let res = server::router(t.app.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        headers,
    )
}

fn entry_id(entries: &Value, rel: &str, anchor: &str) -> String {
    for f in entries["files"].as_array().unwrap() {
        if f["rel_path"] == rel {
            for e in f["entries"].as_array().unwrap() {
                if e["entry"]["anchor"] == anchor {
                    return e["entry"]["id"].as_str().unwrap().into();
                }
            }
        }
    }
    panic!("no entry {rel} {anchor}");
}

#[tokio::test]
async fn token_is_required() {
    let t = app("srv-auth");
    let (s, _, _) = call(&t, "GET", "/api/state", None, false, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = call(&t, "GET", "/", None, false, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // One-time ?token= sets an HttpOnly cookie and redirects.
    let (s, _, h) = call(&t, "GET", &format!("/?token={TOKEN}"), None, false, None).await;
    assert!(s.is_redirection());
    let cookie = h
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    let req = Request::builder()
        .uri("/api/state")
        .header(header::COOKIE, cookie.split(';').next().unwrap())
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        server::router(t.app.clone())
            .oneshot(req)
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let (s, _, _) = call(&t, "GET", "/?token=wrong", None, false, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn state_entries_and_lint() {
    let t = app("srv-read");
    let (s, v, h) = call(&t, "GET", "/api/state", None, true, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["host"], "srv-read");
    assert_eq!(v["hosts"][0]["status"], "local");
    assert!(h.get(header::CONTENT_SECURITY_POLICY).is_some());
    let (_, e, _) = call(&t, "GET", "/api/entries", None, true, None).await;
    assert_eq!(e["files"].as_array().unwrap().len(), 11);
    let (_, filtered, _) = call(&t, "GET", "/api/entries?rule=duplicate", None, true, None).await;
    assert!(!filtered["files"].as_array().unwrap().is_empty());
    let (_, lint, _) = call(&t, "GET", "/api/lint", None, true, None).await;
    assert!(
        lint.as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "duplicate")
    );
    let id = entry_id(&e, ".hermes/memories/MEMORY.md", "§ 1");
    let (s, one, _) = call(&t, "GET", &format!("/api/entries/{id}"), None, true, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(one["file"]["budget"], 2200);
}

#[tokio::test]
async fn dry_run_then_apply() {
    let t = app("srv-write");
    let (_, e, _) = call(&t, "GET", "/api/entries", None, true, None).await;
    let id = entry_id(&e, ".codex/AGENTS.md", "# Code style");
    let before = t.env.read(".codex/AGENTS.md");
    let req = json!({ "op": "replace", "id": id, "body": "# Code style\n\n- Keep it small.\n" });
    let (s, r, _) = call(
        &t,
        "POST",
        "/api/op",
        Some(req.clone()),
        true,
        Some("http://127.0.0.1:7171"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["applied"], false);
    assert!(
        r["files"][0]["diff"]
            .as_str()
            .unwrap()
            .contains("+- Keep it small.")
    );
    assert_eq!(t.env.read(".codex/AGENTS.md"), before);

    let mut req = req;
    req["apply"] = json!(true);
    let (s, r, _) = call(
        &t,
        "POST",
        "/api/op",
        Some(req.clone()),
        true,
        Some("http://127.0.0.1:7171"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["applied"], true);
    assert!(
        t.env
            .read(".codex/AGENTS.md")
            .ends_with("- Keep it small.\n")
    );
    // The server rescanned; the old id still resolves (same anchor) with the new body.
    let (_, one, _) = call(&t, "GET", &format!("/api/entries/{id}"), None, true, None).await;
    assert!(
        one["entry"]["body"]
            .as_str()
            .unwrap()
            .contains("Keep it small")
    );
    let (_, h, _) = call(
        &t,
        "GET",
        "/api/history?path=.codex/AGENTS.md",
        None,
        true,
        None,
    )
    .await;
    let commits = h["commits"].as_array().unwrap();
    assert!(commits.len() >= 2);
    let rev = commits.last().unwrap()["rev"].as_str().unwrap().to_string();
    let (_, show, _) = call(
        &t,
        "GET",
        &format!("/api/history/show?rev={rev}&path=.codex/AGENTS.md"),
        None,
        true,
        None,
    )
    .await;
    assert_eq!(show["text"].as_str().unwrap(), before);
    // Restore through the pipeline.
    let (s, r, _) = call(
        &t,
        "POST",
        "/api/revert",
        Some(json!({ "rev": rev, "path": ".codex/AGENTS.md", "apply": true })),
        true,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(t.env.read(".codex/AGENTS.md"), before);
}

#[tokio::test]
async fn cross_origin_writes_are_refused() {
    let t = app("srv-origin");
    let (_, e, _) = call(&t, "GET", "/api/entries", None, true, None).await;
    let id = entry_id(&e, ".codex/AGENTS.md", "# Code style");
    let (s, _, _) = call(
        &t,
        "POST",
        "/api/op",
        Some(json!({ "op": "delete", "id": id, "apply": true })),
        true,
        Some("http://evil.example"),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(t.env.read(".codex/AGENTS.md").contains("Code style"));
}

#[tokio::test]
async fn conflict_and_blocked() {
    let t = app("srv-conflict");
    let (_, e, _) = call(&t, "GET", "/api/entries", None, true, None).await;
    let id = entry_id(&e, ".gemini/GEMINI.md", "# Shell");
    t.env
        .write(".gemini/GEMINI.md", "# Shell\n\n- edited outside\n");
    let (s, r, _) = call(
        &t,
        "POST",
        "/api/op",
        Some(json!({ "op": "replace", "id": id, "body": "# Shell\n- x\n", "apply": true })),
        true,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{r}");
    assert_eq!(r["kind"], "conflict");
    assert_eq!(
        t.env.read(".gemini/GEMINI.md"),
        "# Shell\n\n- edited outside\n"
    );

    let id = entry_id(&e, ".hermes/memories/USER.md", "§ 1");
    let (s, r, _) = call(&t, "POST", "/api/op", Some(json!({ "op": "replace", "id": id, "body": "mail someone.real@example.org", "apply": true })), true, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["blocked"], true);
    assert_eq!(r["applied"], false);
    assert_eq!(r["files"][0]["blocking"][0]["rule"], "privacy");
}

#[tokio::test]
async fn theme_follows_omarchy_colors() {
    let t = app("srv-theme");
    t.env.write(
        ".local/state/omarchy/current/theme/colors.toml",
        "mode = \"dark\"\naccent = \"#7daea3\"\nbackground = \"#282828\"\nred = \"not-a-colour\"\n",
    );
    let (_, v, _) = call(&t, "GET", "/api/theme", None, true, None).await;
    assert_eq!(v["vars"]["--accent"], "#7daea3");
    assert_eq!(v["vars"]["--bg"], "#282828");
    assert!(
        v["vars"].get("--red").is_none(),
        "invalid colours are dropped"
    );
    let (s, _, h) = call(&t, "GET", "/app.js", None, true, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h.get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
}
