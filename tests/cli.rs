//! End-to-end: scan → plan → apply → history, through the real binary in a
//! throwaway HOME.

mod common;

use common::{Env, stderr, stdout};

#[test]
fn scan_reports_files_and_missing() {
    let env = Env::new();
    let v = env.json(&["scan"]);
    assert_eq!(v["host"], "test-host");
    assert_eq!(v["docs"].as_array().unwrap().len(), 11);
    assert_eq!(v["missing"][0]["path"], "~/.grok/AGENTS.md");
    let text = stdout(&env.run(&["scan", "--agent", "hermes"]));
    assert!(
        text.contains("2/2200") || text.contains("/2200 chars"),
        "{text}"
    );
}

#[test]
fn first_scan_creates_baseline_history() {
    let env = Env::new();
    env.run(&["scan"]);
    let h = env.json(&["history"]);
    assert_eq!(h[0]["message"], "baseline scan");
}

#[test]
fn search_and_budgets_and_rules() {
    let env = Env::new();
    let hits = env.json(&["search", "ufw", "virbr0"]);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["agent"], "hermes");
    assert_eq!(hits[0]["anchor"], "§ 1");
    let b = env.json(&["budgets"]);
    assert!(b.as_array().unwrap().iter().any(|r| r["budget"] == 2200));
    assert_eq!(env.json(&["rules"]).as_array().unwrap().len(), 10);
}

#[test]
fn lint_exit_code_follows_errors() {
    let env = Env::new();
    let out = env.run(&["lint"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(stdout(&out).contains("duplicate"));
    env.write(".hermes/memories/USER.md", &"x".repeat(1400));
    assert_eq!(env.run(&["lint"]).status.code(), Some(1));
    assert_eq!(
        env.run(&["lint", "--rule", "duplicate"]).status.code(),
        Some(0)
    );
}

#[test]
fn set_is_dry_run_until_apply() {
    let env = Env::new();
    let id = env.id(".codex/AGENTS.md", "# Code style");
    let before = env.read(".codex/AGENTS.md");
    let out = env.run_stdin(
        &["set", &id, "--body-file", "-"],
        "# Code style\n\n- Match the surrounding code.\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).contains("+- Match the surrounding code."));
    assert!(stdout(&out).contains("Dry run"));
    assert_eq!(
        env.read(".codex/AGENTS.md"),
        before,
        "dry run must not write"
    );

    let out = env.run_stdin(
        &["set", &id, "--body-file", "-", "--apply"],
        "# Code style\n\n- Match the surrounding code.\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let after = env.read(".codex/AGENTS.md");
    assert!(after.ends_with("# Code style\n\n- Match the surrounding code.\n"));
    assert!(
        after.starts_with("# Git and commit rules\n"),
        "other entries untouched"
    );
    // History has before + after commits for the file.
    let h = env.json(&["history", "~/.codex/AGENTS.md"]);
    let msgs: Vec<&str> = h
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["message"].as_str().unwrap())
        .collect();
    assert!(msgs[0].starts_with("apply:"), "{msgs:?}");
    assert!(msgs[1].starts_with("before:"), "{msgs:?}");
}

#[test]
fn plan_matches_what_apply_writes() {
    let env = Env::new();
    let id = env.id(".claude/CLAUDE.md", "## Shell");
    let plan = env.json(&["set", &id, "--body-file", "/dev/null"]);
    let expected = plan["files"][0]["after_text"].as_str().unwrap().to_string();
    let out = env.run(&["set", &id, "--body-file", "/dev/null", "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(env.read(".claude/CLAUDE.md"), expected);
}

#[test]
fn conflict_aborts_without_writing() {
    let env = Env::new();
    let v = env.json(&["get", &env.id(".gemini/GEMINI.md", "# Shell")]);
    let plan = serde_json::json!({
        "changes": [{ "path": "~/.gemini/GEMINI.md", "base_sha256": v["file_sha256"], "edits": [{ "op": "replace", "id": v["entry"]["id"], "body": "# Shell\n\n- zsh\n" }] }]
    });
    env.write(
        ".gemini/GEMINI.md",
        "# Shell\n\n- changed by someone else\n",
    );
    let out = env.run_stdin(&["apply", "-"], &plan.to_string());
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert_eq!(
        env.read(".gemini/GEMINI.md"),
        "# Shell\n\n- changed by someone else\n"
    );
}

#[test]
fn privacy_hit_blocks_and_reports_rule() {
    let env = Env::new();
    let id = env.id(".hermes/memories/USER.md", "§ 1");
    let out = env.run_stdin(
        &["set", &id, "--body-file", "-", "--apply"],
        "Contact: someone.real@example.org",
    );
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(text.contains("BLOCKED privacy"), "{text}");
    assert!(
        !text.contains("BLOCKED privacy: § 1: someone"),
        "address must not be echoed in the reason"
    );
    assert_eq!(
        env.read(".hermes/memories/USER.md"),
        "Prefers short answers with the command first."
    );
}

#[test]
fn budget_blocks_growth() {
    let env = Env::new();
    let id = env.id(".hermes/memories/USER.md", "§ 1");
    let out = env.run_stdin(
        &["set", &id, "--body-file", "-", "--apply"],
        &"y".repeat(1400),
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("BLOCKED budget"));
}

#[test]
fn hermes_delimiter_cannot_be_injected() {
    let env = Env::new();
    let id = env.id(".hermes/memories/USER.md", "§ 1");
    let out = env.run_stdin(&["set", &id, "--body-file", "-"], "a\n§\nb");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[test]
fn add_delete_and_move_in_hermes() {
    let env = Env::new();
    let first = env.id(".hermes/memories/MEMORY.md", "§ 1");
    let out = env.run_stdin(
        &["add", "--after", &first, "--body-file", "-", "--apply"],
        "New fact.\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = env.read(".hermes/memories/MEMORY.md");
    assert_eq!(text.split("\n§\n").nth(1), Some("New fact."));
    let last = env.id(".hermes/memories/MEMORY.md", "§ 3");
    assert_eq!(
        env.run(&["mv", &last, "--first", "--apply"]).status.code(),
        Some(0)
    );
    assert!(
        env.read(".hermes/memories/MEMORY.md")
            .starts_with("Agent VMs run Ubuntu")
    );
    let gone = env.id(".hermes/memories/MEMORY.md", "§ 2");
    assert_eq!(env.run(&["rm", &gone, "--apply"]).status.code(), Some(0));
    assert_eq!(
        env.read(".hermes/memories/MEMORY.md")
            .split("\n§\n")
            .count(),
        2
    );
}

#[test]
fn markdown_add_keeps_sections_separate() {
    let env = Env::new();
    let out = env.run_stdin(
        &[
            "add",
            "--path",
            "~/.config/opencode/AGENTS.md",
            "--body-file",
            "-",
            "--apply",
        ],
        "## Tests\n- Run them.",
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        env.read(".config/opencode/AGENTS.md"),
        "## Review\n\n- Read the whole diff.\n## Tests\n- Run them.\n"
    );
    let v = env.json(&["entries", "--path", ".config/opencode"]);
    assert_eq!(v.as_array().unwrap().len(), 2);
}

#[test]
fn claude_memory_lifecycle_keeps_index_consistent() {
    let env = Env::new();
    let project = "-home-u-Projects-demo";
    let dir = format!(".claude/projects/{project}/memory");
    let out = env.run_stdin(
        &[
            "memory",
            "new",
            "--project",
            project,
            "--name",
            "commit-rules",
            "--description",
            "No auto commits",
            "--title",
            "Commit rules",
            "--body-file",
            "-",
            "--apply",
        ],
        "Commit only on request.\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        env.read(&format!("{dir}/commit-rules.md"))
            .starts_with("---\nname: commit-rules\n")
    );
    assert!(
        env.read(&format!("{dir}/MEMORY.md"))
            .contains("- [Commit rules](commit-rules.md) — No auto commits\n")
    );
    assert_eq!(
        env.run(&["lint", "--rule", "broken_index"]).status.code(),
        Some(0)
    );

    let id = env.id(&format!("{dir}/commit-rules.md"), "commit-rules.md");
    assert_eq!(
        env.run(&["memory", "rename", &id, "commit-policy", "--apply"])
            .status
            .code(),
        Some(0)
    );
    assert!(!env.path(&format!("{dir}/commit-rules.md")).exists());
    assert!(
        env.read(&format!("{dir}/commit-policy.md"))
            .contains("name: commit-policy\n")
    );
    assert!(
        env.read(&format!("{dir}/MEMORY.md"))
            .contains("](commit-policy.md)")
    );
    assert_eq!(
        env.run(&["lint", "--rule", "broken_index"]).status.code(),
        Some(0)
    );

    let id = env.id(&format!("{dir}/commit-policy.md"), "commit-policy.md");
    assert_eq!(env.run(&["rm", &id, "--apply"]).status.code(), Some(0));
    assert!(!env.path(&format!("{dir}/commit-policy.md")).exists());
    assert!(
        !env.read(&format!("{dir}/MEMORY.md"))
            .contains("commit-policy")
    );
    assert_eq!(
        env.run(&["lint", "--rule", "broken_index"]).status.code(),
        Some(0)
    );
}

#[test]
fn copy_rule_between_agents() {
    let env = Env::new();
    let id = env.id(".codex/AGENTS.md", "# Code style");
    let codex_before = env.read(".codex/AGENTS.md");
    let out = env.run(&["copy", &id, "--to-agent", "antigravity", "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        env.read(".codex/AGENTS.md"),
        codex_before,
        "source unchanged"
    );
    assert!(env.read(".gemini/GEMINI.md").contains("# Code style\n"));
    // Copy to a file that splits at ## re-levels the heading.
    let out = env.run(&["copy", &id, "--to-agent", "claude", "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(env.read(".claude/CLAUDE.md").contains("\n## Code style\n"));
    let dups = env.json(&["lint", "--rule", "duplicate"]);
    assert!(
        dups.as_array()
            .unwrap()
            .iter()
            .any(|f| f["rel_path"] == ".gemini/GEMINI.md")
    );
    // Copy creates a missing target file.
    let out = env.run(&["copy", &id, "--to-agent", "grok", "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(env.read(".grok/AGENTS.md").starts_with("# Code style"));
}

#[test]
fn revert_goes_through_pipeline_and_commits() {
    let env = Env::new();
    env.run(&["scan"]); // baseline
    let base = env.json(&["history", "~/.gemini/GEMINI.md"])[0]["rev"]
        .as_str()
        .unwrap()
        .to_string();
    let id = env.id(".gemini/GEMINI.md", "# Shell");
    env.run_stdin(
        &["set", &id, "--body-file", "-", "--apply"],
        "# Shell\n\n- zsh\n",
    );
    assert!(env.read(".gemini/GEMINI.md").contains("zsh"));
    let shown = stdout(&env.run(&["show", &base, "~/.gemini/GEMINI.md"]));
    assert_eq!(shown, "# Shell\n\n- Use bash; prefer absolute paths.\n");
    let dry = env.run(&["revert", &base, "~/.gemini/GEMINI.md"]);
    assert!(stdout(&dry).contains("Dry run"));
    assert!(env.read(".gemini/GEMINI.md").contains("zsh"));
    let out = env.run(&["revert", &base, "~/.gemini/GEMINI.md", "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(env.read(".gemini/GEMINI.md"), shown);
    let h = env.json(&["history", "~/.gemini/GEMINI.md"]);
    assert!(h[0]["message"].as_str().unwrap().starts_with("revert:"));
}

#[test]
fn failed_verify_restores_snapshot() {
    let env = Env::new();
    let id = env.id(".codex/AGENTS.md", "# Code style");
    let before = env.read(".codex/AGENTS.md");
    let mut c = env.cmd(&["set", &id, "--body-file", "/dev/null", "--apply"]);
    c.env("MEMHUB_FAULT", "verify");
    let out = c.output().unwrap();
    assert_ne!(out.status.code(), Some(0));
    assert!(
        stderr(&out).contains("snapshot was restored"),
        "{}",
        stderr(&out)
    );
    assert_eq!(env.read(".codex/AGENTS.md"), before);
}

#[test]
fn hermes_lock_is_honoured() {
    use fs2::FileExt;
    let env = Env::new();
    let id = env.id(".hermes/memories/USER.md", "§ 1");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(env.path(".hermes/memories/USER.md.lock"))
        .unwrap();
    lock.lock_exclusive().unwrap();
    let mut c = env.cmd(&["set", &id, "--body-file", "-", "--apply"]);
    c.env("MEMHUB_LOCK_WAIT_MS", "300")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"Shorter.").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(stderr(&out).contains("locked"));
    lock.unlock().unwrap();
    let out = env.run_stdin(&["set", &id, "--body-file", "-", "--apply"], "Shorter.");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(env.read(".hermes/memories/USER.md"), "Shorter.");
}

#[test]
fn edit_uses_editor() {
    let env = Env::new();
    let id = env.id(".gemini/GEMINI.md", "# Shell");
    let script = env.dir.path().join("ed.sh");
    std::fs::write(&script, "#!/bin/sh\nsed -i 's/bash/fish/' \"$1\"\n").unwrap();
    std::os::unix::fs::PermissionsExt::set_mode(
        &mut std::fs::metadata(&script).unwrap().permissions(),
        0o755,
    );
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut c = env.cmd(&["edit", &id, "--apply"]);
    c.env("EDITOR", &script);
    let out = c.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(env.read(".gemini/GEMINI.md").contains("Use fish"));
}

#[test]
fn refuses_unmanaged_paths_and_symlinks() {
    let env = Env::new();
    let plan = serde_json::json!({ "changes": [{ "path": "~/.bashrc", "base_sha256": null, "edits": [{ "op": "write_file", "body": "x" }] }] });
    let out = env.run_stdin(&["apply", "-"], &plan.to_string());
    assert_ne!(out.status.code(), Some(0));
    assert!(stderr(&out).contains("does not manage"));
    assert!(!env.path(".bashrc").exists());

    std::fs::remove_file(env.path(".config/opencode/AGENTS.md")).unwrap();
    std::os::unix::fs::symlink(
        env.path(".codex/AGENTS.md"),
        env.path(".config/opencode/AGENTS.md"),
    )
    .unwrap();
    let out = env.run_stdin(
        &[
            "add",
            "--path",
            "~/.config/opencode/AGENTS.md",
            "--body-file",
            "-",
            "--apply",
        ],
        "# X\n",
    );
    assert_ne!(out.status.code(), Some(0));
    assert!(stderr(&out).contains("symlink"), "{}", stderr(&out));
}

#[test]
fn promote_to_project_agents_md() {
    let env = Env::new();
    std::fs::create_dir_all(env.path("Projects/demo")).unwrap();
    let id = env.id(".hermes/memories/MEMORY.md", "§ 2");
    let out = env.run(&[
        "promote",
        &id,
        "--to",
        "agents-md",
        "--project-dir",
        "~/Projects/demo",
        "--remove-original",
        "--apply",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    let agents = env.read("Projects/demo/AGENTS.md");
    assert!(agents.contains("Agent VMs run Ubuntu 24.04"), "{agents}");
    assert!(!env.read(".hermes/memories/MEMORY.md").contains("Ubuntu"));
}

#[test]
fn promote_to_hindsight_prints_draft_only() {
    let env = Env::new();
    let id = env.id(".hermes/memories/MEMORY.md", "§ 1");
    let out = env.run(&["promote", &id, "--to", "hindsight"]);
    assert_eq!(out.status.code(), Some(0));
    let d: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(d["status"], "draft");
    assert!(d["fix"].as_str().unwrap().contains("ufw"));
}

#[test]
fn memory_index_deletes_only_when_unused() {
    let env = Env::new();
    // Index still used by user-role.md: refused.
    let used = env.id(
        ".claude/projects/-home-u-Projects-demo/memory/MEMORY.md",
        "MEMORY.md",
    );
    assert_eq!(env.run(&["rm", &used, "--apply"]).status.code(), Some(2));
    // Empty index in a folder of its own: deleted.
    let rel = ".claude/projects/-home-u-Projects-empty/memory/MEMORY.md";
    env.write(rel, "");
    let id = env.id(rel, "MEMORY.md");
    let out = env.run(&["rm", &id, "--apply"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(!env.path(rel).exists());
}
