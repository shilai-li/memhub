//! Multi-host behaviour with a fake `ssh`/`scp`: each alias maps to its own
//! throwaway HOME, plus an offline host, a slow host and an old-version host.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use common::{Env, copy_dir, fixture, stderr, stdout};

const SSH_SHIM: &str = r#"#!/bin/bash
# Fake ssh: skip options up to "--", then <alias> <command words...>.
while [ "$1" != "--" ]; do shift; done; shift
alias="$1"; shift
case "$alias" in
  vm-down) echo "ssh: connect to host $alias port 22: No route to host" >&2; exit 255 ;;
  vm-slow) sleep 30; exit 0 ;;
esac
export HOME="$SHIM_BASE/$alias" XDG_CONFIG_HOME="$SHIM_BASE/$alias-xdg/config" XDG_DATA_HOME="$SHIM_BASE/$alias-xdg/data" XDG_STATE_HOME="$SHIM_BASE/$alias-xdg/state" MEMHUB_HOSTNAME="$alias"
bin="$1"
case "$bin" in
  *memhub)
    shift
    if [ "$alias" = "vm-old" ] && [ "$1" = "version" ]; then echo '{"version":"0.0.1"}'; exit 0; fi
    exec "$MEMHUB_BIN" "$@" ;;
  *) cd "$HOME" && exec sh -c "$*" ;;
esac
"#;

const SCP_SHIM: &str = r#"#!/bin/bash
while [ "$1" != "--" ]; do shift; done; shift
src="$1"; dst="$2"; alias="${dst%%:*}"; rel="${dst#*:}"
mkdir -p "$(dirname "$SHIM_BASE/$alias/$rel")" && cp "$src" "$SHIM_BASE/$alias/$rel"
"#;

struct Multi {
    env: Env,
    base: std::path::PathBuf,
}

impl Multi {
    fn new() -> Multi {
        let env = Env::new();
        let base = env.dir.path().join("remotes");
        for a in ["vm-a", "vm-b", "vm-old"] {
            copy_dir(&fixture(), &base.join(a));
        }
        // vm-b has drifted.
        let p = base.join("vm-b/.codex/AGENTS.md");
        let t = std::fs::read_to_string(&p)
            .unwrap()
            .replace("comment density, idiom", "comment density only");
        std::fs::write(p, t).unwrap();
        let shim = |name: &str, body: &str| {
            let p = env.dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ssh = shim("fake-ssh", SSH_SHIM);
        let scp = shim("fake-scp", SCP_SHIM);
        let hosts: String = ["vm-a", "vm-b", "vm-down", "vm-slow", "vm-old"]
            .iter()
            .map(|h| format!("[[host]]\nname = \"{h}\"\nssh = \"{h}\"\n\n"))
            .collect();
        env.config(&format!(
            "[[host]]\nname = \"test-host\"\nlocal = true\n\n{hosts}[ssh]\nprogram = \"{}\"\nscp_program = \"{}\"\ntimeout_secs = 3\n",
            ssh.display(),
            scp.display()
        ));
        Multi { env, base }
    }

    fn cmd(&self, args: &[&str]) -> std::process::Command {
        let mut c = self.env.cmd(args);
        c.env("SHIM_BASE", &self.base)
            .env("MEMHUB_BIN", env!("CARGO_BIN_EXE_memhub"));
        c
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut a = args.to_vec();
        a.push("--json");
        let out = self.cmd(&a).output().unwrap();
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}{}", stdout(&out), stderr(&out)))
    }

    fn remote_id(&self, host: &str, rel: &str, anchor: &str) -> String {
        let v = self.json(&["entries", "--all-hosts"]);
        v.as_array()
            .unwrap()
            .iter()
            .find(|e| e["host"] == host && e["rel_path"] == rel && e["anchor"] == anchor)
            .expect("entry")["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

#[test]
fn host_health_and_parallel_timeouts() {
    let m = Multi::new();
    let start = Instant::now();
    let v = m.json(&["hosts"]);
    let elapsed = start.elapsed();
    let status = |n: &str| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == n)
            .unwrap()["status"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(status("test-host"), "local");
    assert_eq!(status("vm-a"), "online");
    assert_eq!(status("vm-down"), "offline");
    assert_eq!(status("vm-slow"), "timeout");
    assert_eq!(status("vm-old"), "online"); // scan works; writes are checked separately
    assert!(
        elapsed.as_secs() < 8,
        "slow host must not serialise the others ({elapsed:?})"
    );
}

#[test]
fn all_hosts_scan_and_drift() {
    let m = Multi::new();
    let entries = m.json(&["entries", "--all-hosts"]);
    let hosts: std::collections::BTreeSet<&str> = entries
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["host"].as_str().unwrap())
        .collect();
    assert_eq!(
        hosts.into_iter().collect::<Vec<_>>(),
        ["test-host", "vm-a", "vm-b", "vm-old"]
    );
    let drift = m.json(&["drift", "--anchor", "# Code style"]);
    let d = drift.as_array().unwrap();
    assert_eq!(d.len(), 1, "{drift}");
    assert_eq!(d[0]["host"], "vm-b");
    assert!(
        d[0]["diff"]
            .as_str()
            .unwrap()
            .contains("+- Match the surrounding code: naming, comment density only.")
    );
}

#[test]
fn remote_apply_runs_pipeline_on_the_host() {
    let m = Multi::new();
    let id = m.remote_id("vm-a", ".gemini/GEMINI.md", "# Shell");
    let mut c = m.cmd(&["set", &id, "--body-file", "-", "--apply"]);
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut ch = c.spawn().unwrap();
    std::io::Write::write_all(&mut ch.stdin.take().unwrap(), b"# Shell\n\n- zsh on vm-a\n")
        .unwrap();
    let out = ch.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        std::fs::read_to_string(m.base.join("vm-a/.gemini/GEMINI.md")).unwrap(),
        "# Shell\n\n- zsh on vm-a\n"
    );
    assert!(
        m.env.read(".gemini/GEMINI.md").contains("bash"),
        "local file untouched"
    );
    // The remote kept its own history; the main host recorded the result too.
    assert!(m.base.join("vm-a-xdg/data/memhub/history/.git").is_dir());
    let local = m.json(&["history", "--host", "vm-a"]);
    assert!(
        local[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("remote apply"),
        "{local}"
    );
}

#[test]
fn remote_blocked_change_reports_and_writes_nothing() {
    let m = Multi::new();
    let id = m.remote_id("vm-a", ".hermes/memories/USER.md", "§ 1");
    let mut c = m.cmd(&["set", &id, "--body-file", "-", "--apply"]);
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut ch = c.spawn().unwrap();
    std::io::Write::write_all(
        &mut ch.stdin.take().unwrap(),
        b"mail someone.real@example.org",
    )
    .unwrap();
    let out = ch.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stdout(&out).contains("BLOCKED privacy"));
    assert_eq!(
        std::fs::read_to_string(m.base.join("vm-a/.hermes/memories/USER.md")).unwrap(),
        "Prefers short answers with the command first."
    );
}

#[test]
fn version_mismatch_refuses_remote_write() {
    let m = Multi::new();
    let id = m.remote_id("vm-old", ".gemini/GEMINI.md", "# Shell");
    let out = m
        .cmd(&["set", &id, "--body-file", "/dev/null", "--apply"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(stderr(&out).contains("refusing to write"));
    // A dry run is still allowed.
    let out = m
        .cmd(&["set", &id, "--body-file", "/dev/null"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn deploy_copies_binary_and_checks_version() {
    let m = Multi::new();
    let out = m.cmd(&["deploy", "vm-b"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    let installed = m.base.join("vm-b/.local/bin/memhub");
    assert!(installed.is_file());
    assert_eq!(
        std::fs::metadata(&installed).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(stdout(&out).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn deploy_rejects_parent_traversal_in_remote_path() {
    let m = Multi::new();
    m.env.config(
        "[[host]]\nname = \"test-host\"\nlocal = true\n\n[[host]]\nname = \"vm-bad\"\nssh = \"vm-b\"\nmemhub = \"~/../escape/memhub\"\n",
    );
    let out = m.cmd(&["deploy", "vm-bad"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("invalid remote memhub path"),
        "{}",
        stderr(&out)
    );
}
