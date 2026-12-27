//! `~/.config/memhub/config.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{AdapterKind, Agent};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub history: bool,
    pub stale_days: u64,
    /// "hermes:MEMORY.md" = 2200, or any home-relative path.
    pub budgets: BTreeMap<String, usize>,
    /// Heading level per file for markdown sections ("~/.codex/AGENTS.md" = 1).
    /// Without an entry the shallowest heading level in the file is used.
    pub heading_levels: BTreeMap<String, u8>,
    pub lint: LintConfig,
    pub server: ServerConfig,
    #[serde(rename = "host")]
    pub hosts: Vec<HostConfig>,
    #[serde(rename = "custom")]
    pub custom: Vec<CustomFile>,
    pub ssh: SshConfig,
    pub hindsight: Option<HindsightConfig>,
}

impl Default for Config {
    fn default() -> Self {
        let mut budgets = BTreeMap::new();
        budgets.insert("hermes:MEMORY.md".into(), 2200);
        budgets.insert("hermes:USER.md".into(), 1375);
        Config {
            history: true,
            stale_days: 60,
            budgets,
            heading_levels: BTreeMap::new(),
            lint: LintConfig::default(),
            server: ServerConfig::default(),
            hosts: Vec::new(),
            custom: Vec::new(),
            ssh: SshConfig::default(),
            hindsight: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LintConfig {
    /// Rule ids to turn off.
    pub disable: Vec<String>,
    pub duplicate_threshold: f64,
    pub size_bytes: usize,
    pub privacy: PrivacyConfig,
    /// Extra project names for the `misplaced` rule.
    pub projects: Vec<String>,
    /// Text that never triggers privacy/secrets (exact matches).
    pub allow: Vec<String>,
}

impl Default for LintConfig {
    fn default() -> Self {
        LintConfig {
            disable: Vec::new(),
            duplicate_threshold: 0.85,
            size_bytes: 8 * 1024,
            privacy: PrivacyConfig::default(),
            projects: Vec::new(),
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    /// User-supplied regexes (account handles, IDs). Stored only here.
    pub extra_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig { port: 7171 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub name: String,
    #[serde(default)]
    pub local: bool,
    /// `~/.ssh/config` alias.
    #[serde(default)]
    pub ssh: Option<String>,
    /// memhub binary on the remote host.
    #[serde(default = "default_remote_bin")]
    pub memhub: String,
}

fn default_remote_bin() -> String {
    "~/.local/bin/memhub".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomFile {
    pub path: String,
    pub agent: Agent,
    #[serde(default = "default_custom_adapter")]
    pub adapter: AdapterKind,
}

fn default_custom_adapter() -> AdapterKind {
    AdapterKind::MarkdownSections
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SshConfig {
    /// ssh program (tests point this at a shim).
    pub program: String,
    pub scp_program: String,
    pub connect_timeout_secs: u64,
    pub timeout_secs: u64,
}

impl Default for SshConfig {
    fn default() -> Self {
        SshConfig {
            program: "ssh".into(),
            scp_program: "scp".into(),
            connect_timeout_secs: 5,
            timeout_secs: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HindsightConfig {
    /// e.g. "http://localhost:8888"
    pub url: String,
    pub bank: String,
    /// Link shown in the UI for curation.
    #[serde(default)]
    pub control_plane_url: Option<String>,
    /// API paths; `{bank}` is replaced. Defaults follow the Hindsight HTTP API.
    #[serde(default = "default_list_path")]
    pub list_path: String,
    #[serde(default = "default_recall_path")]
    pub recall_path: String,
    #[serde(default = "default_retain_path")]
    pub retain_path: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
}

fn default_list_path() -> String {
    "/v1/default/banks/{bank}/memories/list".into()
}
fn default_recall_path() -> String {
    "/v1/default/banks/{bank}/memories/recall".into()
}
fn default_retain_path() -> String {
    "/v1/default/banks/{bank}/memories".into()
}

impl Config {
    pub fn default_path() -> PathBuf {
        crate::paths::config_dir().join("config.toml")
    }

    pub fn load(path: Option<&Path>) -> Result<Config> {
        let p = path
            .map(Path::to_path_buf)
            .unwrap_or_else(Config::default_path);
        match std::fs::read_to_string(&p) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("reading {}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.is_none() => {
                Ok(Config::default())
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    pub fn rule_enabled(&self, rule: &str) -> bool {
        !self.lint.disable.iter().any(|r| r == rule)
    }

    /// Host list with a local entry guaranteed.
    pub fn host_list(&self) -> Vec<HostConfig> {
        let mut hosts = self.hosts.clone();
        if !hosts.iter().any(|h| h.local) {
            hosts.insert(
                0,
                HostConfig {
                    name: crate::paths::local_hostname(),
                    local: true,
                    ssh: None,
                    memhub: default_remote_bin(),
                },
            );
        }
        hosts
    }

    pub fn local_host_name(&self) -> String {
        self.host_list()
            .into_iter()
            .find(|h| h.local)
            .map(|h| h.name)
            .unwrap_or_else(crate::paths::local_hostname)
    }
}
