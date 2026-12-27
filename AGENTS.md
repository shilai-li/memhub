# AGENTS.md — memhub

Notes for anyone (agent or human) working on this repo. User-facing docs live
in [README.md](README.md); don't duplicate them here.

## What it is

**memhub** is a single-binary Rust CLI + local web UI for inspecting, linting,
safely editing, and versioning coding agents' global memory and rules files
locally and over SSH.

Non-negotiables:

- **Single binary, Unix/Linux, Rust 1.88+.** `edition = "2024"` plus
  `if let ... &&` let-chains set the MSRV to `1.88`. Keep `Cargo.lock` tracked
  and in sync (`--locked` in CI).
- **Zero external frontend dependencies.** `static/{index.html,app.css,app.js}`
  are plain HTML/CSS/JS embedded with `include_str!` — no bundler, no CDNs, no
  remote fonts.
- **Loopback-only, hardened web server.** Bind `127.0.0.1` only. Keep the
  `0600` 256-bit token, `HttpOnly; SameSite=Strict` cookie exchange, strict
  CSP / `nosniff` / `DENY` / `no-referrer` headers, and `Origin` checks on all
  non-GET requests.
- **Strict file scope and symlink refusal.** Never read or write outside
  `$HOME` or outside the managed file map (`core::classify`), and refuse writes
  through symlinks.
- **Dry-run first, one write path.** Only `writer` writes agent files. CLI
  commands, HTTP endpoints, and remote SSH calls all build a `Plan` and run it
  through `writer` — blocking lint (`budget`, `privacy`, `secrets`, `format`),
  `flock`, SHA-256 conflict check, `0700` git snapshot, atomic write + `fsync`,
  and read-back verify with rollback.
- **Never log or leak file contents.** `memhub.log` records only timestamp,
  host, and plan message. Privacy and secret lint findings hash matched text
  internally and must never echo the matched value.

## Code layout

- `src/main.rs`, `src/lib.rs` — entry point (`SIGPIPE` reset, exit-code mapping)
  and crate module roots.
- `src/cli.rs` — `clap` CLI, subcommand dispatch, `execute()` (local vs remote
  SSH routing), and `--json` / human output formatting.
- `src/model.rs` — shared serde types (`Entry`, `FileDoc`, `Finding`, `Plan`,
  `ChangeSet`, `Edit`, `PlanReport`) used across CLI JSON, HTTP API, and SSH.
- `src/paths.rs`, `src/config.rs`, `src/error.rs` — `HOME` / XDG paths,
  hostname detection, `config.toml` schema/defaults, and exit-coded errors
  (`1` findings/blocked, `2` usage, `3` conflict, `4` remote).
- `src/core.rs` — file discovery, `classify()` allowlist, budgets, heading-level
  lookup, scanning, entry lookup, and search.
- `src/adapters/` — pure format adapters dispatched by `AdapterKind` in
  `mod.rs`: `markdown_sections.rs`, `hermes_memory.rs`, `frontmatter.rs`,
  `single_file.rs`.
- `src/lint.rs` — 10 lint rules and `blocking_introduced()` (pre-existing
  issues never block unrelated edits; over-budget files may still shrink).
- `src/ops.rs` — builds `Plan`s for replace, insert, delete, move, copy,
  Claude auto-memory create/rename, revert, and promote.
- `src/writer.rs` — 12-step safe write pipeline (`prepare` + `apply`), locking,
  atomic rename, rollback, and `memhub.log`.
- `src/history.rs` — `0700` git repo under `data_dir()/history/<host>/<rel>`
  (hooks and GPG signing disabled).
- `src/hosts.rs` — parallel SSH fan-out, remote `plan`/`apply` over stdin,
  major/minor version guard, and `deploy`.
- `src/hindsight.rs` — optional Hindsight HTTP read/recall, promotion drafts,
  confirmed retain, and cross-store duplicate checks.
- `src/server/` — `axum` router (`mod.rs`), JSON handlers (`api.rs`),
  token/cookie/Origin/CSP middleware (`auth.rs`), and optional Omarchy theme
  reader (`theme.rs`).
- `static/` — embedded web UI (`index.html`, `app.css`, `app.js`).
- `tests/` — synthetic `tests/fixtures/fake_home`, `common/mod.rs` test
  harness, plus `roundtrip.rs`, `lint.rs`, `cli.rs`, `hosts.rs`, `server.rs`.
- `docs/` — architecture and feature/UI reference docs.

## Key invariants and gotchas

- **Adapter purity and round-trip fidelity:** `src/adapters/` performs no I/O
  and dispatches via `AdapterKind` in `src/adapters/mod.rs` (there is no
  `Adapter` trait; discovery and budgets live in `src/core.rs`). Every adapter
  must preserve untouched preambles, whitespace, and entries so
  `render(parse(x)) == x` byte-for-byte. `writer::prepare` re-parses the
  rendered result and aborts if it does not round-trip.
- **Write pipeline, locking, and rollback (`src/writer.rs`):**
  - `prepare` (steps 1–6) never touches disk; `apply` (steps 7–12) acquires
    locks sorted by absolute path to prevent multi-file deadlocks (timeout via
    `MEMHUB_LOCK_WAIT_MS`, default 10 s).
  - Hermes memory files lock sibling `<file>.lock` (matching Hermes's own
    `flock`); all other files lock under `state_dir()/locks/`.
  - Conflict re-hashing runs under lock before the `"before:"` history commit
    and again right before `rename`. If writing or read-back verification
    fails, `restore()` rewrites the in-memory `before` snapshot (or deletes
    newly created files).
  - `MEMHUB_FAULT=verify` is a debug-only (`#[cfg(debug_assertions)]`) hook
    for testing rollback; keep it strictly gated out of release builds.
- **Path, input, and UI safety:**
  - Keep `paths::rel_to_home` and `core::classify` strict — never widen path
    matching without checking write/symlink implications.
  - `src/history.rs`: `safe_host` rewrites empty strings, `.`, `..`, `.git`,
    and leading `.`/`-` into `_`-prefixed directory segments so host input can
    never escape `History.root` or pass flags to `git`; `check_rel` rejects
    empty, leading `/` or `-`, and `.`/`..` segments.
  - `src/ops.rs`: `valid_project_slug` and `valid_memory_name` guard Claude
    auto-memory paths; `memory_new` rejects `\r`/`\n` in `title`, `description`,
    and `mem_type` (and blank `mem_type`) to prevent YAML frontmatter injection.
  - `src/hosts.rs`: `safe_token` (via `alias_of`) restricts SSH aliases and
    remote `memhub` paths (rejecting leading `-`), while `ssh_cmd` validates
    remote CLI `args` separately (permitting leading `-` and `=` for flags like
    `--json`); `deploy` rejects empty, `.`, or `..` segments in remote `~/...`
    paths and passes `-o ConnectTimeout=...` on every `ssh`/`scp` call.
  - `static/app.js`: validate external URLs with `safeHttpUrl()` (`http:` /
    `https:` only) before placing them in `href`, and escape all dynamic HTML
    with `esc()`.
- **Platform and dependency caveats:**
  - Unix/Linux syscalls (`libc::SIGPIPE`, `PermissionsExt`, `/dev/urandom`,
    `fs2` `flock`) make this Unix-only. On macOS, `paths::local_hostname` reads
    `/proc/sys/kernel/hostname` and `/etc/hostname` and falls back to
    `"localhost"` unless `MEMHUB_HOSTNAME` or a local `[[host]]` is configured.
  - `ureq` is compiled with `default-features = false, features = ["json"]`
    (no TLS), so Hindsight supports `http://` endpoints only unless a TLS
    backend is deliberately added.
  - `src/server/theme.rs` optionally reads
    `~/.local/state/omarchy/current/theme/colors.toml` and degrades silently to
    the Catppuccin Mocha defaults in `static/app.css` when absent.
- **Testing and secret-scanner hygiene:**
  - Tests must never touch real `$HOME`. `tests/common/mod.rs` isolates `HOME`
    and `XDG_*` in temp dirs copied from `tests/fixtures/fake_home`. For safe
    manual testing, use a temp copy of `tests/fixtures/fake_home` (or
    `HOME=tests/fixtures/fake_home` for read-only commands).
  - Keep `real_home_round_trip` in `tests/roundtrip.rs` marked `#[ignore]` so
    default `cargo test` never reads the developer's real home directory.
  - In `tests/lint.rs`, always assemble synthetic secret test strings
    dynamically (e.g. `format!`) rather than committing literal token payloads
    or PEM key headers that trigger GitHub Push Protection or secret scanners.
  - Keep code comments, fixtures, and docs free of personal usernames,
    hostnames, and local paths.

## Verification

Run the exact CI suite before considering a change done:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
node --check static/app.js
```

## Further reading

- [README.md](README.md) — user guide, CLI/config/env reference, security model
- [docs/architecture.md](docs/architecture.md) — module boundaries, data model, write pipeline, HTTP API
- [docs/features.md](docs/features.md) — feature behavior and web UI / keyboard reference
