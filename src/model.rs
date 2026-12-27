//! Shared data types. Everything here is plain data with serde derives so the
//! same shapes travel over `--json`, the HTTP API, and SSH to remote hosts.

use serde::{Deserialize, Serialize};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Codex,
    Antigravity,
    Grok,
    Opencode,
    Hermes,
}

impl Agent {
    pub const ALL: [Agent; 6] = [
        Agent::Claude,
        Agent::Codex,
        Agent::Antigravity,
        Agent::Grok,
        Agent::Opencode,
        Agent::Hermes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
            Agent::Antigravity => "Antigravity",
            Agent::Grok => "Grok",
            Agent::Opencode => "opencode",
            Agent::Hermes => "Hermes",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Antigravity => "antigravity",
            Agent::Grok => "grok",
            Agent::Opencode => "opencode",
            Agent::Hermes => "hermes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Rule,
    Memory,
    User,
    Soul,
    Index,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    MarkdownSections,
    ClaudeAutoMemory,
    HermesMemory,
    AntigravityRules,
    PlainMarkdown,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Error => "error",
        }
    }
}

/// One editable unit inside a memory file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub host: String,
    pub agent: Agent,
    pub kind: Kind,
    /// "global" or "project:<name>".
    pub scope: String,
    /// Absolute path on that host.
    pub path: String,
    /// Path relative to the home directory of that host.
    pub rel_path: String,
    /// "## Git", "§ 7", "user-role.md", "(preamble)".
    pub anchor: String,
    pub title: String,
    /// Exact bytes of the entry as they appear in the file.
    pub body: String,
    pub chars: usize,
}

/// One memory file, parsed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileDoc {
    pub host: String,
    pub agent: Agent,
    pub kind: Kind,
    pub scope: String,
    pub adapter: AdapterKind,
    pub path: String,
    pub rel_path: String,
    /// Hex sha256 of the whole file at load time (conflict detection).
    pub sha256: String,
    /// Unix seconds.
    pub mtime: Option<u64>,
    pub mode: u32,
    pub budget: Option<usize>,
    /// Character count the way the owning agent counts it.
    pub chars: usize,
    pub size: usize,
    /// Bytes before the first entry, kept verbatim.
    pub preamble: String,
    pub entries: Vec<Entry>,
    /// Problems the adapter found while parsing (format rule).
    #[serde(default)]
    pub format_issues: Vec<FormatIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormatIssue {
    pub severity: Severity,
    pub anchor: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub host: String,
    pub path: String,
    pub rel_path: String,
    pub agent: Agent,
    pub entry: Option<String>,
    pub anchor: Option<String>,
    pub message: String,
    /// True when this finding stops a write that introduces it.
    pub blocks: bool,
    /// Stable identity used to tell whether a change introduces the finding.
    pub key: String,
}

/// A file memhub expected but did not find.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Missing {
    pub agent: Agent,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanError {
    pub path: String,
    pub error: String,
}

/// Everything one host reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanResult {
    pub version: String,
    pub host: String,
    pub home: String,
    pub docs: Vec<FileDoc>,
    pub missing: Vec<Missing>,
    pub errors: Vec<ScanError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
    Replace {
        id: String,
        body: String,
    },
    /// `after: None` appends at the end; `after: Some("^")` inserts first.
    Insert {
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
    /// Replace the whole file (create, revert).
    WriteFile {
        body: String,
    },
    DeleteFile,
}

/// Edits to one file, made against a known version of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    #[serde(default)]
    pub host: Option<String>,
    /// Absolute path, `~/…`, or home-relative path.
    pub path: String,
    /// `None` means the file must not exist yet.
    pub base_sha256: Option<String>,
    #[serde(default)]
    pub edits: Vec<Edit>,
}

/// Changes that are applied together (e.g. a memory file and its index).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub changes: Vec<ChangeSet>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileReport {
    pub host: String,
    pub path: String,
    pub rel_path: String,
    pub agent: Option<Agent>,
    pub created: bool,
    pub deleted: bool,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub diff: String,
    /// Blocking findings this change would introduce.
    pub blocking: Vec<Finding>,
    /// All findings on the file after the change.
    pub findings: Vec<Finding>,
    pub chars_before: usize,
    pub chars_after: usize,
    pub budget: Option<usize>,
    #[serde(default)]
    pub after_text: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanReport {
    pub host: String,
    pub message: String,
    pub applied: bool,
    pub blocked: bool,
    pub files: Vec<FileReport>,
    #[serde(default)]
    pub history: Vec<String>,
}
