//! One triggering and one clean fixture per lint rule.

use memhub::config::Config;
use memhub::core::{self, Target};
use memhub::lint;
use memhub::model::*;

const NOW: u64 = 1_800_000_000;

fn target(rel: &str) -> Target {
    let home = std::path::Path::new("/h");
    core::classify(&Config::default(), home, &home.join(rel)).unwrap()
}

fn doc(rel: &str, text: &str) -> FileDoc {
    core::doc_from_text(
        &Config::default(),
        "h1",
        &target(rel),
        text,
        Some(NOW),
        0o644,
    )
}

fn doc_on(host: &str, rel: &str, text: &str) -> FileDoc {
    core::doc_from_text(
        &Config::default(),
        host,
        &target(rel),
        text,
        Some(NOW),
        0o644,
    )
}

fn scan(host: &str, docs: Vec<FileDoc>) -> ScanResult {
    ScanResult {
        version: "0".into(),
        host: host.into(),
        home: "/h".into(),
        docs,
        missing: vec![],
        errors: vec![],
    }
}

fn rules(scans: &[ScanResult]) -> Vec<String> {
    lint::lint_all(
        &Config::default(),
        scans,
        NOW,
        &["demo-project".to_string()],
    )
    .into_iter()
    .map(|f| f.rule)
    .collect()
}

fn has(docs: Vec<FileDoc>, rule: &str) -> bool {
    rules(&[scan("h1", docs)]).iter().any(|r| r == rule)
}

#[test]
fn budget() {
    assert!(has(
        vec![doc(".hermes/memories/USER.md", &"x".repeat(1400))],
        "budget"
    ));
    assert!(!has(
        vec![doc(".hermes/memories/USER.md", &"x".repeat(1375))],
        "budget"
    ));
}

#[test]
fn privacy() {
    assert!(has(
        vec![doc(
            ".codex/AGENTS.md",
            "# A\nmail someone.real@example.org\n"
        )],
        "privacy"
    ));
    assert!(!has(
        vec![doc(
            ".codex/AGENTS.md",
            "# A\nclone git@github.com:me/repo and ssh ubuntu@10.0.0.4\n"
        )],
        "privacy"
    ));
}

#[test]
fn privacy_extra_patterns_and_allow_list() {
    let mut cfg = Config::default();
    cfg.lint.privacy.extra_patterns = vec![r"acct-\d{6}".into()];
    let d = doc(".codex/AGENTS.md", "# A\naccount acct-123456\n");
    assert!(
        lint::lint_doc(&cfg, &d, NOW, &[])
            .iter()
            .any(|f| f.rule == "privacy")
    );
    cfg.lint.allow = vec!["acct-123456".into()];
    assert!(
        !lint::lint_doc(&cfg, &d, NOW, &[])
            .iter()
            .any(|f| f.rule == "privacy")
    );
}

#[test]
fn secrets() {
    let fake_gh_pat = format!(
        "# A\ntoken {}_{}\n",
        "ghp", "0123456789abcdefghijABCDEFGHIJ012345"
    );
    let fake_ssh_key = format!("# A\n-----BEGIN {} PRIVATE KEY-----\n", "OPENSSH");
    assert!(has(vec![doc(".codex/AGENTS.md", &fake_gh_pat)], "secrets"));
    assert!(has(vec![doc(".codex/AGENTS.md", &fake_ssh_key)], "secrets"));
    assert!(!has(
        vec![doc(
            ".codex/AGENTS.md",
            "# A\nKeep API keys in the password manager.\n"
        )],
        "secrets"
    ));
}

#[test]
fn format() {
    assert!(has(
        vec![doc(".claude/projects/p/memory/x.md", "no frontmatter")],
        "format"
    ));
    assert!(!has(
        vec![
            doc(
                ".claude/projects/p/memory/x.md",
                "---\nname: x\ndescription: d\nmetadata:\n  type: user\n---\nbody\n"
            ),
            doc(".claude/projects/p/memory/MEMORY.md", "- [X](x.md) — d\n")
        ],
        "format"
    ));
}

#[test]
fn broken_index() {
    let mem = "---\nname: x\ndescription: d\nmetadata:\n  type: user\n---\nbody\n";
    assert!(has(
        vec![
            doc(".claude/projects/p/memory/x.md", mem),
            doc(
                ".claude/projects/p/memory/MEMORY.md",
                "- [X](x.md)\n- [Y](y.md)\n"
            )
        ],
        "broken_index"
    ));
    assert!(has(
        vec![
            doc(".claude/projects/p/memory/x.md", mem),
            doc(".claude/projects/p/memory/MEMORY.md", "")
        ],
        "broken_index"
    ));
    assert!(!has(
        vec![
            doc(".claude/projects/p/memory/x.md", mem),
            doc(".claude/projects/p/memory/MEMORY.md", "- [X](x.md)\n")
        ],
        "broken_index"
    ));
}

#[test]
fn duplicate() {
    let body = "- Never commit on your own. Commit only when the user asks for it in that message and never amend.\n";
    assert!(has(
        vec![
            doc(".claude/CLAUDE.md", &format!("## Git\n{body}")),
            doc(".codex/AGENTS.md", &format!("# Git rules\n{body}"))
        ],
        "duplicate"
    ));
    assert!(!has(
        vec![
            doc(".claude/CLAUDE.md", &format!("## Git\n{body}")),
            doc(
                ".codex/AGENTS.md",
                "# Style\n- Match the surrounding code: naming, comment density, idiom, and keep diffs focused.\n"
            )
        ],
        "duplicate"
    ));
}

#[test]
fn drift() {
    let a = scan(
        "a",
        vec![doc_on("a", ".codex/AGENTS.md", "# Worker\nrun jobs\n")],
    );
    let b = scan(
        "b",
        vec![doc_on("b", ".codex/AGENTS.md", "# Worker\nrun jobs\n")],
    );
    let c = scan(
        "c",
        vec![doc_on(
            "c",
            ".codex/AGENTS.md",
            "# Worker\nrun other jobs\n",
        )],
    );
    let f = lint::lint_all(&Config::default(), &[a.clone(), b.clone(), c], NOW, &[]);
    let d: Vec<&Finding> = f.iter().filter(|f| f.rule == "drift").collect();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].host, "c");
    assert!(d[0].message.contains("a, b") || d[0].message.contains("b, a"));
    assert!(!rules(&[a, b]).iter().any(|r| r == "drift"));
}

#[test]
fn stale() {
    let mut d = doc(".codex/AGENTS.md", "# A\nx\n");
    d.mtime = Some(NOW - 90 * 86_400);
    assert!(has(vec![d.clone()], "stale"));
    d.mtime = Some(NOW - 10 * 86_400);
    assert!(!has(vec![d], "stale"));
}

#[test]
fn size() {
    assert!(has(
        vec![doc(
            ".codex/AGENTS.md",
            &format!("# A\n{}\n", "x".repeat(9000))
        )],
        "size"
    ));
    assert!(!has(vec![doc(".codex/AGENTS.md", "# A\nshort\n")], "size"));
}

#[test]
fn misplaced() {
    assert!(has(
        vec![doc(
            ".codex/AGENTS.md",
            "# Build\nIn demo-project run make.\n"
        )],
        "misplaced"
    ));
    assert!(!has(
        vec![doc(".codex/AGENTS.md", "# Build\nRun make.\n")],
        "misplaced"
    ));
    // A global rule about the tool itself is fine.
    assert!(!has(
        vec![doc(
            ".codex/AGENTS.md",
            "# demo-project usage\nIn demo-project run make.\n"
        )],
        "misplaced"
    ));
}

#[test]
fn findings_name_file_anchor_and_reason() {
    let f = lint::lint_all(
        &Config::default(),
        &[scan(
            "h1",
            vec![doc(
                ".codex/AGENTS.md",
                "# A\nmail someone.real@example.org\n",
            )],
        )],
        NOW,
        &[],
    );
    let p = f.iter().find(|f| f.rule == "privacy").unwrap();
    assert_eq!(p.rel_path, ".codex/AGENTS.md");
    assert_eq!(p.anchor.as_deref(), Some("# A"));
    assert!(
        !p.message.contains("example.org"),
        "the address itself must not be printed"
    );
}

#[test]
fn blocking_only_counts_new_problems() {
    let cfg = Config::default();
    let before = doc(
        ".codex/AGENTS.md",
        "# A\nmail someone.real@example.org\n# B\nx\n",
    );
    let same = doc(
        ".codex/AGENTS.md",
        "# A\nmail someone.real@example.org\n# B\ny\n",
    );
    assert!(lint::blocking_introduced(&cfg, Some(&before), Some(&same)).is_empty());
    let added = doc(
        ".codex/AGENTS.md",
        "# A\nmail someone.real@example.org\n# B\nother.person@example.org\n",
    );
    assert_eq!(
        lint::blocking_introduced(&cfg, Some(&before), Some(&added)).len(),
        1
    );
    // Over budget but shrinking is allowed; growing is not.
    let big = doc(".hermes/memories/USER.md", &"x".repeat(1500));
    let smaller = doc(".hermes/memories/USER.md", &"x".repeat(1450));
    let bigger = doc(".hermes/memories/USER.md", &"x".repeat(1501));
    assert!(lint::blocking_introduced(&cfg, Some(&big), Some(&smaller)).is_empty());
    assert_eq!(
        lint::blocking_introduced(&cfg, Some(&big), Some(&bigger))[0].rule,
        "budget"
    );
}
