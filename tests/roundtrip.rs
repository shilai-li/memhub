//! render(parse(x)) == x for every file, byte for byte. This is the gate for
//! every write feature.

mod common;

use memhub::config::Config;
use memhub::core;

fn check_home(home: &std::path::Path) -> usize {
    let cfg = Config::default();
    let scan = core::scan_local(&cfg, home, "rt");
    assert!(scan.errors.is_empty(), "scan errors: {:?}", scan.errors);
    for d in &scan.docs {
        let text = std::fs::read_to_string(&d.path).unwrap();
        assert_eq!(
            d.preamble_and_body(),
            text,
            "round-trip failed for {}",
            d.rel_path
        );
        assert_eq!(d.sha256, core::sha256_hex(text.as_bytes()));
    }
    scan.docs.len()
}

#[test]
fn fixtures_round_trip() {
    let n = check_home(&common::fixture());
    assert_eq!(n, 11);
}

#[test]
fn fixture_entry_counts() {
    let cfg = Config::default();
    let scan = core::scan_local(&cfg, &common::fixture(), "rt");
    let count = |rel: &str| {
        scan.docs
            .iter()
            .find(|d| d.rel_path == rel)
            .map(|d| d.entries.len())
            .unwrap()
    };
    assert_eq!(count(".claude/CLAUDE.md"), 3); // # Global, ## Git, ## Shell (fence ignored)
    assert_eq!(count(".codex/AGENTS.md"), 2);
    assert_eq!(count(".hermes/memories/MEMORY.md"), 2);
    assert_eq!(count(".gemini/rules/ota.md"), 1);
    let missing: Vec<&str> = scan.missing.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(missing, ["~/.grok/AGENTS.md"]);
}

#[test]
fn hermes_count_matches_hermes() {
    let cfg = Config::default();
    let scan = core::scan_local(&cfg, &common::fixture(), "rt");
    let d = scan
        .docs
        .iter()
        .find(|d| d.rel_path == ".hermes/memories/MEMORY.md")
        .unwrap();
    let joined: String = d
        .entries
        .iter()
        .map(|e| e.body.as_str())
        .collect::<Vec<_>>()
        .join("\n§\n");
    assert_eq!(d.chars, joined.chars().count());
    assert_eq!(d.budget, Some(2200));
}

/// Local only: `cargo test --test roundtrip -- --ignored` checks the real home.
#[test]
#[ignore]
fn real_home_round_trip() {
    let n = check_home(&memhub::paths::home());
    eprintln!("{n} real files round-trip");
}
