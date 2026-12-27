//! Token auth: `Authorization: Bearer <token>`, or the HttpOnly cookie set by
//! a one-time `/?token=` visit. Mutating requests must also come from the
//! page's own origin.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

use super::App;

const COOKIE: &str = "memhub_token";

fn eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn cookie_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            kv.trim()
                .strip_prefix(&format!("{COOKIE}="))
                .map(str::to_string)
        })
}

fn bearer(h: &HeaderMap) -> Option<String> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_string())
}

fn query_token(q: Option<&str>) -> Option<String> {
    q?.split('&')
        .find_map(|kv| kv.strip_prefix("token=").map(str::to_string))
}

fn origin_ok(app: &App, h: &HeaderMap) -> bool {
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(o) => {
            o == format!("http://127.0.0.1:{}", app.port)
                || o == format!("http://localhost:{}", app.port)
        }
    }
}

pub async fn guard(State(app): State<Arc<App>>, req: Request<Body>, next: Next) -> Response {
    let h = req.headers();
    if let Some(t) = query_token(req.uri().query())
        && eq(&t, &app.token)
        && req.method() == Method::GET
        && req.uri().path() == "/"
    {
        let cookie = format!("{COOKIE}={}; HttpOnly; SameSite=Strict; Path=/", app.token);
        let mut r = Redirect::to("/").into_response();
        r.headers_mut()
            .insert(header::SET_COOKIE, cookie.parse().unwrap());
        return r;
    }
    let ok = bearer(h)
        .or_else(|| cookie_token(h))
        .is_some_and(|t| eq(&t, &app.token));
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            "memhub: open the URL with ?token=… printed by `memhub serve`\n",
        )
            .into_response();
    }
    if req.method() != Method::GET && !origin_ok(&app, h) {
        return (StatusCode::FORBIDDEN, "cross-origin request refused\n").into_response();
    }
    let mut res = next.run(req).await;
    let hs = res.headers_mut();
    hs.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    hs.insert(header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    hs.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'".parse().unwrap(),
    );
    hs.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    res
}
