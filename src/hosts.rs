//! Host registry and SSH fan-out. Remote hosts run the same binary; every
//! remote command uses a fixed argv and JSON on stdin/stdout.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Config, HostConfig};
use crate::core::{self, VERSION};
use crate::error;
use crate::model::{Plan, PlanReport, ScanResult};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostStatus {
    pub name: String,
    pub local: bool,
    /// local | online | offline | timeout | error | version_mismatch
    pub status: String,
    pub message: Option<String>,
    pub version: Option<String>,
    pub entries: usize,
}

#[derive(Debug)]
pub enum SshError {
    Timeout,
    Failed {
        code: Option<i32>,
        stderr: String,
        stdout: Vec<u8>,
    },
    Spawn(std::io::Error),
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshError::Timeout => write!(f, "timed out"),
            SshError::Failed { code, stderr, .. } => write!(
                f,
                "exit {}: {}",
                code.map(|c| c.to_string()).unwrap_or("?".into()),
                stderr.trim()
            ),
            SshError::Spawn(e) => write!(f, "could not start ssh: {e}"),
        }
    }
}

fn safe_token(s: &str, what: &str) -> Result<()> {
    let ok = !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-~/@".contains(c));
    if !ok {
        bail!("invalid {what} {s:?}");
    }
    Ok(())
}

fn alias_of(h: &HostConfig) -> Result<&str> {
    let a = h.ssh.as_deref().unwrap_or(&h.name);
    safe_token(a, "ssh alias")?;
    safe_token(&h.memhub, "remote memhub path")?;
    Ok(a)
}

/// Run a program with a timeout, feeding `stdin`, collecting stdout/stderr.
pub fn run_with_timeout(
    mut cmd: Command,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> std::result::Result<Vec<u8>, SshError> {
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(SshError::Spawn)?;
    if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SshError::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(SshError::Spawn(e)),
        }
    };
    let out = out_t.join().unwrap_or_default();
    let err = err_t.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        Err(SshError::Failed {
            code: status.code(),
            stderr: String::from_utf8_lossy(&err).to_string(),
            stdout: out,
        })
    }
}

fn ssh_cmd(cfg: &Config, h: &HostConfig, args: &[&str]) -> Result<Command> {
    let alias = alias_of(h)?;
    for a in args {
        if a.is_empty()
            || !a
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-~/@=".contains(c))
        {
            bail!("invalid argument {a:?}");
        }
    }
    let mut c = Command::new(&cfg.ssh.program);
    c.args([
        "-o",
        "BatchMode=yes",
        "-o",
        &format!("ConnectTimeout={}", cfg.ssh.connect_timeout_secs),
        "--",
        alias,
        &h.memhub,
    ]);
    c.args(args);
    Ok(c)
}

pub fn remote(
    cfg: &Config,
    h: &HostConfig,
    args: &[&str],
    stdin: Option<&[u8]>,
) -> std::result::Result<Vec<u8>, SshError> {
    let cmd = ssh_cmd(cfg, h, args).map_err(|e| SshError::Failed {
        code: None,
        stderr: e.to_string(),
        stdout: Vec::new(),
    })?;
    run_with_timeout(cmd, stdin, Duration::from_secs(cfg.ssh.timeout_secs))
}

pub fn same_minor(a: &str, b: &str) -> bool {
    let mm = |v: &str| v.split('.').take(2).collect::<Vec<_>>().join(".");
    mm(a) == mm(b)
}

fn classify_ssh_error(e: &SshError) -> &'static str {
    match e {
        SshError::Timeout => "timeout",
        SshError::Failed {
            code: Some(255), ..
        }
        | SshError::Spawn(_) => "offline",
        SshError::Failed { stderr, .. }
            if stderr.contains("not found") || stderr.contains("No such file") =>
        {
            "error"
        }
        _ => "error",
    }
}

pub fn scan_remote(cfg: &Config, h: &HostConfig) -> (HostStatus, Option<ScanResult>) {
    let mut st = HostStatus {
        name: h.name.clone(),
        local: false,
        status: "online".into(),
        message: None,
        version: None,
        entries: 0,
    };
    match remote(cfg, h, &["scan", "--json", "--host-name", &h.name], None) {
        Ok(out) => match serde_json::from_slice::<ScanResult>(&out) {
            Ok(s) => {
                st.version = Some(s.version.clone());
                st.entries = s.docs.iter().map(|d| d.entries.len()).sum();
                if !same_minor(&s.version, VERSION) {
                    st.status = "version_mismatch".into();
                    st.message = Some(format!(
                        "remote memhub {} vs local {VERSION}; writes refused",
                        s.version
                    ));
                }
                (st, Some(s))
            }
            Err(e) => {
                st.status = "error".into();
                st.message = Some(format!("unreadable scan output: {e}"));
                (st, None)
            }
        },
        Err(e) => {
            st.status = classify_ssh_error(&e).into();
            st.message = Some(e.to_string());
            (st, None)
        }
    }
}

/// Scan every host in parallel. Offline hosts are reported, never shown empty.
pub fn scan_all(
    cfg: &Config,
    home: &Path,
    only: Option<&str>,
) -> Vec<(HostStatus, Option<ScanResult>)> {
    let hosts: Vec<HostConfig> = cfg
        .host_list()
        .into_iter()
        .filter(|h| only.is_none_or(|o| o == h.name))
        .collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = hosts
            .iter()
            .map(|h| {
                s.spawn(move || {
                    if h.local {
                        let r = core::scan_local(cfg, home, &h.name);
                        let st = HostStatus {
                            name: h.name.clone(),
                            local: true,
                            status: "local".into(),
                            message: None,
                            version: Some(VERSION.into()),
                            entries: r.docs.iter().map(|d| d.entries.len()).sum(),
                        };
                        (st, Some(r))
                    } else {
                        scan_remote(cfg, h)
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("scan thread"))
            .collect()
    })
}

pub fn find_host(cfg: &Config, name: &str) -> Result<HostConfig> {
    cfg.host_list()
        .into_iter()
        .find(|h| h.name == name)
        .ok_or_else(|| error::usage(format!("unknown host {name:?}; see `memhub hosts`")))
}

fn version_check(cfg: &Config, h: &HostConfig) -> Result<()> {
    let out = remote(cfg, h, &["version", "--json"], None)
        .map_err(|e| error::remote(format!("{}: {e}", h.name)))?;
    let v: serde_json::Value = serde_json::from_slice(&out).context("reading remote version")?;
    let rv = v["version"].as_str().unwrap_or("");
    if !same_minor(rv, VERSION) {
        bail!(error::remote(format!(
            "{} runs memhub {rv}, this is {VERSION}; refusing to write (run `memhub deploy {}`)",
            h.name, h.name
        )));
    }
    Ok(())
}

/// Send a plan to a remote host; it runs the whole pipeline there.
pub fn remote_plan(cfg: &Config, h: &HostConfig, plan: &Plan, apply: bool) -> Result<PlanReport> {
    if apply {
        version_check(cfg, h)?;
    }
    let body = serde_json::to_vec(plan)?;
    let verb = if apply { "apply" } else { "plan" };
    match remote(
        cfg,
        h,
        &[verb, "-", "--json", "--host-name", &h.name],
        Some(&body),
    ) {
        Ok(out) => serde_json::from_slice(&out).context("reading remote report"),
        // A blocked plan exits 1 but still prints its report.
        Err(SshError::Failed {
            code: Some(1),
            stdout,
            stderr,
        }) => serde_json::from_slice(&stdout)
            .map_err(|_| error::remote(format!("{}: {}", h.name, stderr.trim()))),
        Err(SshError::Failed {
            code: Some(3),
            stderr,
            ..
        }) => Err(error::conflict(format!("{}: {}", h.name, stderr.trim()))),
        Err(SshError::Failed {
            code: Some(2),
            stderr,
            ..
        }) => Err(error::usage(format!("{}: {}", h.name, stderr.trim()))),
        Err(e) => Err(error::remote(format!("{}: {e}", h.name))),
    }
}

/// Copy this binary to a host and check the version.
pub fn deploy(cfg: &Config, h: &HostConfig) -> Result<String> {
    if h.local {
        bail!(error::usage("cannot deploy to the local host"));
    }
    let alias = alias_of(h)?;
    let rel = h
        .memhub
        .strip_prefix("~/")
        .ok_or_else(|| error::usage("deploy needs the remote memhub path to start with ~/"))?;
    if rel.is_empty()
        || rel
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        bail!(error::usage(format!(
            "invalid remote memhub path {:?}",
            h.memhub
        )));
    }
    let dir = rel.rsplit_once('/').map(|x| x.0).unwrap_or(".");
    let exe = std::env::current_exe()?;
    let to = Duration::from_secs(cfg.ssh.timeout_secs.max(60));
    let connect_to = format!("ConnectTimeout={}", cfg.ssh.connect_timeout_secs);
    let mut mk = Command::new(&cfg.ssh.program);
    mk.args([
        "-o",
        "BatchMode=yes",
        "-o",
        &connect_to,
        "--",
        alias,
        "mkdir",
        "-p",
        dir,
    ]);
    run_with_timeout(mk, None, to).map_err(|e| error::remote(format!("mkdir: {e}")))?;
    let mut cp = Command::new(&cfg.ssh.scp_program);
    cp.args(["-q", "-o", "BatchMode=yes", "-o", &connect_to, "--"])
        .arg(&exe)
        .arg(format!("{alias}:{rel}.new"));
    run_with_timeout(cp, None, to).map_err(|e| error::remote(format!("scp: {e}")))?;
    let mut mv = Command::new(&cfg.ssh.program);
    mv.args([
        "-o",
        "BatchMode=yes",
        "-o",
        &connect_to,
        "--",
        alias,
        "chmod",
        "755",
        &format!("{rel}.new"),
        "&&",
        "mv",
        "-f",
        &format!("{rel}.new"),
        rel,
    ]);
    run_with_timeout(mv, None, to).map_err(|e| error::remote(format!("install: {e}")))?;
    let out = remote(cfg, h, &["version", "--json"], None)
        .map_err(|e| error::remote(format!("version check: {e}")))?;
    let v: serde_json::Value = serde_json::from_slice(&out).context("reading remote version")?;
    Ok(v["version"].as_str().unwrap_or("?").to_string())
}
