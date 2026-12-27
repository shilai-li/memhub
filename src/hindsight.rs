//! Optional Hindsight integration: read memories, draft promotions, and flag
//! entries that already exist there. Nothing is retained without an explicit
//! confirmation.

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{Config, HindsightConfig};
use crate::lint::jaccard;
use crate::model::{Entry, FileDoc, Finding, Severity};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HMemory {
    pub id: Option<String>,
    pub text: String,
    pub tags: Vec<String>,
    pub created: Option<String>,
}

/// A retain request the user reviews before it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub symptom: String,
    pub cause: String,
    pub fix: String,
    pub verified: String,
    pub status: String,
    pub tags: Vec<String>,
    pub source: String,
}

impl Draft {
    pub fn content(&self) -> String {
        format!(
            "symptom: {}\ncause: {}\nfix: {}\nverified: {}\nstatus: {}",
            self.symptom, self.cause, self.fix, self.verified, self.status
        )
    }
}

fn cfg_of(cfg: &Config) -> Result<&HindsightConfig> {
    cfg.hindsight.as_ref().ok_or_else(|| {
        anyhow!("Hindsight is not configured; add a [hindsight] section with url and bank")
    })
}

fn url(h: &HindsightConfig, path: &str) -> String {
    format!(
        "{}{}",
        h.url.trim_end_matches('/'),
        path.replace("{bank}", &h.bank)
    )
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(true)
        .build()
        .into()
}

fn auth(h: &HindsightConfig) -> Option<String> {
    h.api_key_env
        .as_ref()
        .and_then(|v| std::env::var(v).ok())
        .map(|k| format!("Bearer {k}"))
}

fn text_of(v: &Value) -> Option<String> {
    for k in ["text", "content", "memory", "fact"] {
        if let Some(s) = v.get(k).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

/// Accepts the common response shapes: a list, or an object holding one under
/// `items`, `results`, `memories` or `data`.
pub fn parse_memories(v: &Value) -> Vec<HMemory> {
    let list = if let Some(a) = v.as_array() {
        a.clone()
    } else {
        ["items", "results", "memories", "data"]
            .iter()
            .find_map(|k| v.get(*k).and_then(Value::as_array).cloned())
            .unwrap_or_default()
    };
    list.iter()
        .filter_map(|m| {
            Some(HMemory {
                id: m
                    .get("id")
                    .and_then(|x| {
                        x.as_str()
                            .map(str::to_string)
                            .or_else(|| Some(x.to_string()))
                    })
                    .filter(|s| s != "null"),
                text: text_of(m)?,
                tags: m
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| t.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                created: m
                    .get("created_at")
                    .or(m.get("mentioned_at"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

pub fn list(cfg: &Config, query: Option<&str>, limit: usize) -> Result<Vec<HMemory>> {
    let h = cfg_of(cfg)?;
    let a = agent();
    let v: Value = match query {
        Some(q) if !q.trim().is_empty() => {
            let mut r = a.post(&url(h, &h.recall_path));
            if let Some(t) = auth(h) {
                r = r.header("Authorization", &t);
            }
            r.send_json(json!({ "query": q, "max_tokens": 4096 }))
                .context("Hindsight recall")?
                .body_mut()
                .read_json()?
        }
        _ => {
            let mut r = a
                .get(&url(h, &h.list_path))
                .query("limit", limit.to_string());
            if let Some(t) = auth(h) {
                r = r.header("Authorization", &t);
            }
            r.call().context("Hindsight list")?.body_mut().read_json()?
        }
    };
    let mut m = parse_memories(&v);
    m.truncate(limit);
    Ok(m)
}

pub fn draft_from(doc: &FileDoc, e: &Entry) -> Draft {
    let content = e.body.trim();
    Draft {
        symptom: e.title.clone(),
        cause: String::new(),
        fix: content.to_string(),
        verified: String::new(),
        status: "draft".into(),
        tags: vec![
            doc.agent.slug().to_string(),
            "memhub".into(),
            doc.scope.replace("project:", "project-"),
        ],
        source: format!("{}:~/{} › {}", doc.host, doc.rel_path, e.anchor),
    }
}

pub fn retain(cfg: &Config, d: &Draft) -> Result<Value> {
    let h = cfg_of(cfg)?;
    let mut r = agent().post(&url(h, &h.retain_path));
    if let Some(t) = auth(h) {
        r = r.header("Authorization", &t);
    }
    let body = json!({ "items": [{ "content": d.content(), "context": d.source, "metadata": { "tags": d.tags.join(","), "source": "memhub" } }] });
    Ok(r.send_json(body)
        .context("Hindsight retain")?
        .body_mut()
        .read_json()
        .unwrap_or(Value::Null))
}

/// `hindsight_duplicate` findings for entries that also live in Hindsight.
pub fn cross_duplicates(docs: &[&FileDoc], memories: &[HMemory], threshold: f64) -> Vec<Finding> {
    let sh = |s: &str| -> std::collections::HashSet<String> {
        let w: Vec<String> = s
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|x| !x.is_empty())
            .map(str::to_string)
            .collect();
        w.windows(3).map(|x| x.join(" ")).collect()
    };
    let mem: Vec<_> = memories
        .iter()
        .map(|m| (m, sh(&m.text)))
        .filter(|(_, s)| s.len() >= 5)
        .collect();
    let mut out = Vec::new();
    for d in docs {
        for e in &d.entries {
            let s = sh(&e.body);
            if s.len() < 5 {
                continue;
            }
            if let Some((m, sim)) = mem
                .iter()
                .map(|(m, ms)| (m, jaccard(&s, ms)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                && sim >= threshold
            {
                out.push(Finding {
                    rule: "hindsight_duplicate".into(),
                    severity: Severity::Info,
                    host: d.host.clone(),
                    path: d.path.clone(),
                    rel_path: d.rel_path.clone(),
                    agent: d.agent,
                    entry: Some(e.id.clone()),
                    anchor: Some(e.anchor.clone()),
                    message: format!(
                        "also in Hindsight{} ({sim:.2})",
                        m.id.as_ref()
                            .map(|i| format!(" as {i}"))
                            .unwrap_or_default()
                    ),
                    blocks: false,
                    key: format!("hindsight_duplicate|{}|{}", d.rel_path, e.anchor),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        assert_eq!(parse_memories(&json!([{"id": "1", "text": "a"}])).len(), 1);
        assert_eq!(
            parse_memories(&json!({"results": [{"id": 2, "content": "b", "tags": ["x"]}]}))[0].tags,
            vec!["x"]
        );
        assert!(parse_memories(&json!({"nothing": 1})).is_empty());
    }
}
