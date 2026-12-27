//! Git-backed history of every file memhub touches:
//! `~/.local/share/memhub/history/<host>/<home-relative path>`.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Commit {
    pub rev: String,
    pub date: String,
    pub message: String,
    pub files: Vec<String>,
}

pub struct History {
    pub root: PathBuf,
}

fn safe_host(host: &str) -> String {
    let sanitized: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        return "_".into();
    }
    // Never start with `.` or `-` so the directory name cannot be `.`, `..`,
    // `.git`, or look like a CLI flag.
    let mut lead = true;
    sanitized
        .chars()
        .map(|c| {
            if lead && (c == '.' || c == '-') {
                '_'
            } else {
                lead = false;
                c
            }
        })
        .collect()
}

pub fn valid_rev(rev: &str) -> bool {
    let hexish = (4..=64).contains(&rev.len()) && rev.chars().all(|c| c.is_ascii_hexdigit());
    let head = rev == "HEAD"
        || rev
            .strip_prefix("HEAD~")
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    hexish || head
}

fn check_rel(rel: &str) -> Result<()> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.starts_with('-')
        || rel
            .split('/')
            .any(|c| c == "." || c == ".." || c.is_empty())
    {
        bail!("invalid history path {rel:?}");
    }
    Ok(())
}

impl History {
    pub fn new(root: PathBuf) -> History {
        History { root }
    }

    pub fn default_location() -> History {
        History::new(crate::paths::data_dir().join("history"))
    }

    fn git(&self, host_label: &str) -> Command {
        let mut c = Command::new("git");
        c.arg("-C")
            .arg(&self.root)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.quotepath=false",
            ])
            .args([
                "-c",
                &format!("user.name=memhub {host_label}"),
                "-c",
                "user.email=memhub@localhost",
            ])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        c
    }

    fn run(&self, mut c: Command) -> Result<String> {
        let out = c.output().context("running git")?;
        if !out.status.success() {
            bail!(
                "git failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn exists(&self) -> bool {
        self.root.join(".git").is_dir()
    }

    pub fn ensure(&self) -> Result<()> {
        if self.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.root)?;
        std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))?;
        let mut c = self.git("init");
        c.args(["init", "-q", "-b", "main"]);
        self.run(c)?;
        Ok(())
    }

    pub fn path_in_repo(host: &str, rel: &str) -> String {
        format!("{}/{}", safe_host(host), rel)
    }

    /// Store current contents (`None` = file deleted) and commit if anything
    /// changed. Returns the short revision.
    pub fn record(
        &self,
        host: &str,
        items: &[(String, Option<String>)],
        message: &str,
    ) -> Result<Option<String>> {
        self.ensure()?;
        let mut paths = Vec::new();
        for (rel, content) in items {
            check_rel(rel)?;
            let p = Self::path_in_repo(host, rel);
            let abs = self.root.join(&p);
            match content {
                Some(text) => {
                    std::fs::create_dir_all(abs.parent().unwrap())?;
                    std::fs::write(&abs, text)?;
                }
                None => {
                    if abs.exists() {
                        std::fs::remove_file(&abs)?;
                    }
                }
            }
            paths.push(p);
        }
        // The repo is written only by memhub, so staging everything is exact
        // and also covers paths that were never tracked.
        let _ = &paths;
        let mut add = self.git(host);
        add.args(["add", "-A"]);
        self.run(add)?;
        let mut diff = self.git(host);
        diff.args(["diff", "--cached", "--quiet"]);
        if diff.status()?.success() {
            return Ok(None);
        }
        let mut commit = self.git(host);
        commit.args(["commit", "-q", "-m", message]);
        self.run(commit)?;
        let mut rev = self.git(host);
        rev.args(["rev-parse", "--short", "HEAD"]);
        Ok(Some(self.run(rev)?.trim().to_string()))
    }

    pub fn log(&self, host: Option<&str>, rel: Option<&str>, limit: usize) -> Result<Vec<Commit>> {
        if !self.exists() {
            return Ok(Vec::new());
        }
        let mut c = self.git("log");
        c.args([
            "log",
            &format!("-n{limit}"),
            "--name-only",
            "--format=%x1e%h%x1f%cI%x1f%s",
        ]);
        match (host, rel) {
            (Some(h), Some(r)) => {
                check_rel(r)?;
                c.args(["--", &Self::path_in_repo(h, r)]);
            }
            (Some(h), None) => {
                c.args(["--", &safe_host(h)]);
            }
            _ => {}
        }
        let out = match self.run(c) {
            Ok(o) => o,
            Err(_) => return Ok(Vec::new()), // empty repo
        };
        Ok(out
            .split('\x1e')
            .filter(|b| !b.trim().is_empty())
            .filter_map(|block| {
                let mut lines = block.lines();
                let head = lines.next()?;
                let mut f = head.split('\x1f');
                Some(Commit {
                    rev: f.next()?.to_string(),
                    date: f.next()?.to_string(),
                    message: f.next().unwrap_or("").to_string(),
                    files: lines
                        .filter(|l| !l.trim().is_empty())
                        .map(str::to_string)
                        .collect(),
                })
            })
            .collect())
    }

    /// File contents at a revision, `None` if the file did not exist then.
    pub fn show(&self, rev: &str, host: &str, rel: &str) -> Result<Option<String>> {
        if !valid_rev(rev) {
            bail!("invalid revision {rev:?}");
        }
        check_rel(rel)?;
        let mut c = self.git("show");
        c.args(["show", &format!("{rev}:{}", Self::path_in_repo(host, rel))]);
        let out = c.output()?;
        if out.status.success() {
            Ok(Some(String::from_utf8_lossy(&out.stdout).to_string()))
        } else {
            Ok(None)
        }
    }

    /// The patch a commit made to one file.
    pub fn patch(&self, rev: &str, host: &str, rel: &str) -> Result<String> {
        if !valid_rev(rev) {
            bail!("invalid revision {rev:?}");
        }
        check_rel(rel)?;
        let mut c = self.git("show");
        c.args([
            "show",
            "--format=",
            rev,
            "--",
            &Self::path_in_repo(host, rel),
        ]);
        self.run(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_host_blocks_traversal_and_special_names() {
        assert_eq!(safe_host("test-host"), "test-host");
        assert_eq!(safe_host("box.local"), "box.local");
        assert_eq!(safe_host(""), "_");
        assert_eq!(safe_host("."), "_");
        assert_eq!(safe_host(".."), "__");
        assert_eq!(safe_host("../etc"), "___etc");
        assert_eq!(safe_host(".git"), "_git");
        assert_eq!(safe_host("-rf"), "_rf");
        assert_eq!(safe_host("a/b"), "a_b");
        for bad in ["", ".", "..", "../etc", ".git", "-rf", "/etc"] {
            let p = History::path_in_repo(bad, ".codex/AGENTS.md");
            assert!(!p.starts_with('/'), "path_in_repo({bad:?}) = {p:?}");
            assert!(!p.starts_with('.'), "path_in_repo({bad:?}) = {p:?}");
            assert!(!p.starts_with('-'), "path_in_repo({bad:?}) = {p:?}");
            assert!(!p.split('/').any(|c| c == "." || c == ".." || c == ".git"));
        }
    }

    #[test]
    fn record_stays_inside_history_root_for_unusual_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        let h = History::new(root.clone());
        for host in ["", ".", "..", ".git", "../escape"] {
            h.record(
                host,
                &[(".codex/AGENTS.md".into(), Some("hi\n".into()))],
                "t",
            )
            .unwrap();
        }
        assert!(!dir.path().join(".codex").exists());
        assert!(root.join(".git/HEAD").is_file());
        assert!(!root.join(".git/.codex").exists());
    }
}
