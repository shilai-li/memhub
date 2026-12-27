//! Omarchy theme colours from `~/.local/state/omarchy/current/theme/colors.toml`.
//! The page polls this and swaps CSS variables when the theme changes.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use super::App;
use crate::core::sha256_hex;

const KEYS: &[(&str, &str)] = &[
    ("background", "--bg"),
    ("darker_background", "--bg-deep"),
    ("dark_background", "--bg-dark"),
    ("lighter_background", "--bg-light"),
    ("foreground", "--fg"),
    ("dark_foreground", "--fg-dim"),
    ("accent", "--accent"),
    ("red", "--red"),
    ("yellow", "--yellow"),
    ("green", "--green"),
    ("cyan", "--teal"),
    ("blue", "--blue"),
    ("magenta", "--pink"),
    ("orange", "--orange"),
];

fn valid_color(s: &str) -> bool {
    let h = s.strip_prefix('#').unwrap_or("");
    matches!(h.len(), 3 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn read_theme(home: &std::path::Path) -> Value {
    let p = home.join(".local/state/omarchy/current/theme/colors.toml");
    let Ok(text) = std::fs::read_to_string(&p) else {
        return json!({ "hash": "", "mode": "dark", "vars": {} });
    };
    let table: toml::Table = toml::from_str(&text).unwrap_or_default();
    let mut vars = BTreeMap::new();
    for (k, var) in KEYS {
        if let Some(c) = table
            .get(*k)
            .and_then(|v| v.as_str())
            .filter(|c| valid_color(c))
        {
            vars.insert(var.to_string(), c.to_string());
        }
    }
    let mode = table.get("mode").and_then(|v| v.as_str()).unwrap_or("dark");
    json!({ "hash": &sha256_hex(text.as_bytes())[..16], "mode": mode, "vars": vars })
}

pub async fn theme(State(app): State<Arc<App>>) -> Json<Value> {
    Json(read_theme(&app.home))
}
