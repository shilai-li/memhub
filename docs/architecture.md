# memhub — Architecture

> Binary: `memhub` · Language: Rust (edition 2024, Rust 1.88+)
> Companion doc: [features.md](features.md)

---

## 1. Purpose

memhub lets one person **view, edit, lint, and version every coding agent's global memory and rules entries, across several machines, from one place, safely.**

Each agent keeps its own memory and rules files, in its own path and format:

| Agent | Files memhub manages | Format |
|---|---|---|
| Claude Code | `~/.claude/CLAUDE.md`, `~/.claude/rules/*.md` | Markdown, heading sections |
| Claude Code (auto-memory) | `~/.claude/projects/<slug>/memory/*.md` + `MEMORY.md` index | One file per memory, YAML frontmatter; index of links |
| Codex | `~/.codex/AGENTS.md` (`AGENTS.override.md` wins if present) | Markdown, heading sections |
| Antigravity (`agy`) | `~/.gemini/GEMINI.md`, `~/.gemini/AGENTS.md`, `~/.gemini/config/{AGENTS,GEMINI}.md`, `~/.gemini/rules/*.md`, `~/.gemini/config/rules/*.md` | Markdown; rule files may carry YAML frontmatter |
| Grok Build | `~/.grok/AGENTS.md` | Markdown, heading sections |
| opencode | `~/.config/opencode/AGENTS.md` | Markdown, heading sections |
| Hermes | `~/.hermes/memories/MEMORY.md`, `USER.md`; `~/.hermes/SOUL.md` | `\n§\n`-delimited entries with a char budget; `SOUL.md` is plain Markdown |

Additional files may be registered under `[[custom]]`, and entries can be promoted into any non-hidden project's `<dir>/AGENTS.md` under `$HOME`.

Shared project knowledge can optionally live in **Hindsight**; memhub may read from or promote drafts into Hindsight, without replacing it.

### Goals
1. One inventory of all memory entries across local and SSH-reachable hosts.
2. Safe, reviewed, reversible edits.
3. Lint rules that enforce budgets, privacy, secret hygiene, consistency, and drift checks.
4. Full local git history of every change.
5. Headless-first: core workflows are scriptable from the CLI with `--json`.

### Non-goals (v1)
- Automatic background sync of rules between agents (manual copy-to-agent only).
- Managing agent skills, MCP servers, plugins, or hooks.
- Replacing Hindsight or its Control Plane.
- Multi-user access, cloud hosting, or Windows hosts.

---

## 2. Design constraints & agent format details

- **Hosts:** Linux / Unix-like hosts reachable by SSH config aliases (local workstation plus optional headless servers or VMs).
- **Safety principles shaping the architecture:**
  - Read-only by default; explicit confirmation (`--apply` or UI Review confirmation) before modifying disk.
  - Never allow writes that introduce email addresses, configured private identifiers, or secrets.
  - Never bulk-sync or symlink Hermes `MEMORY.md` / `USER.md`; edit entries cleanly through the file-level pipeline.
  - Treat Claude auto-memory (`~/.claude/projects/<slug>/memory/*.md` + `MEMORY.md`) as a first-class managed store and keep its index consistent.
- **Hermes memory store details (verified against Hermes `tools/memory_tool_store.py`):**
  - Entry delimiter is `"\n§\n"`; character count is the Unicode scalar count of `"\n§\n".join(entries)`.
  - Default limits: `MEMORY.md` 2200 chars, `USER.md` 1375 chars (configurable in memhub's `[budgets]`).
  - Writers take `fcntl.flock(LOCK_EX)` on a sibling `<file>.lock`.
  - Hermes snapshots memory at session start, so edits take effect in the **next** session.
- **Claude auto-memory details:**
  - Memory files carry YAML frontmatter (`name`, `description`, `metadata.type`, …); `MEMORY.md` lists `- [Title](file.md) — summary` links.

---

## 3. System overview

```
                 ┌──────────── browser (127.0.0.1:7171, token) ─────────────┐
                 │ Entries │ Inspector (view/edit/diff) │ Lint │ History     │
                 │ Hosts (drift) │ Hindsight (optional)                      │
                 └──────────────────────────┬────────────────────────────────┘
                                            │ HTTP + JSON (plain JS page)
┌───────────────────────────────────────────┴────────────────────────────────┐
│ memhub (single binary)                                                     │
│                                                                            │
│  cli ──┐                                                                   │
│        ├──► core / ops ──► adapters ──► filesystem (~/.claude ~/.codex …)  │
│  server┘      │                                                            │
│               ├──► lint                                                    │
│               ├──► writer ──► history (git) ──► ~/.local/share/memhub      │
│               ├──► hosts  ──► ssh <alias> memhub <cmd> --json              │
│               └──► hindsight (optional HTTP API)                           │
└────────────────────────────────────────────────────────────────────────────┘
```

**Key idea:** the same binary runs everywhere. On remote hosts it only needs the CLI. On the primary host it also serves the web UI and fans out to remote hosts over SSH.

---

## 4. Components

| Module | Responsibility | Depends on |
|---|---|---|
| `cli` | Argument parsing (`clap`), command dispatch, `--json` / table output, exit codes | `core`, `ops`, `lint`, `writer`, `history`, `hosts`, `hindsight`, `server` |
| `model` | `Entry`, `FileDoc`, `Agent`, `Kind`, `AdapterKind`, `Severity`, `Finding`, `Plan`, `ChangeSet`, `Edit` types (serde) | — |
| `adapters` | Pure parse, render, normalize, and edit-time checks per `AdapterKind` | `model` |
| `core` | File discovery, path classification, budgets, scan, entry index, search | `adapters`, `config`, `paths` |
| `ops` | Build `Plan`s for replace, insert, delete, move, copy, memory create/rename, revert, promote | `core`, `adapters`, `error` |
| `lint` | Rule engine producing `Finding`s and `blocking_introduced` checks | `model`, `config`, `adapters` |
| `writer` | 12-step safe write pipeline (section 7) and audit log | `adapters`, `core`, `lint`, `history`, `paths` |
| `history` | Git-backed snapshots, log, show, patch | `git` CLI, `paths` |
| `hosts` | Host registry, parallel SSH fan-out, remote plan/apply, binary deploy | `ssh`/`scp` CLI, `config`, `core` |
| `server` | `axum` HTTP API + embedded static UI (`include_str!`), token/cookie auth, Omarchy theme polling | `ops`, `writer`, `hosts`, `hindsight`, `history` |
| `hindsight` | Optional Hindsight HTTP read/recall, draft generation, confirmed retain, cross-store duplicates | `config`, `lint`, `ureq` |
| `paths`, `error` | Home/XDG dirs, hostname detection, exit-code errors | — |
| `config` | `~/.config/memhub/config.toml` loading and defaults | `model`, `paths` |

### Module rules
- Adapters are **pure**: text in, parsed entries out; entries in, text out. No filesystem I/O lives in `src/adapters/`.
- Only `writer` writes to agent files. Everything else is read-only.
- `server` never bypasses `writer`; every mutating HTTP endpoint builds a `Plan` and delegates to the same execution pipeline as the CLI.

---

## 5. Data model

Core types in `src/model.rs` are plain serde structs shared across `--json`, the HTTP API, and SSH fan-out:

```rust
pub struct Entry {
    pub id: String,          // first 16 hex chars of SHA-256(host \0 rel_path \0 anchor)
    pub host: String,        // e.g. "workstation", "dev-vm"
    pub agent: Agent,        // Claude | Codex | Antigravity | Grok | Opencode | Hermes
    pub kind: Kind,          // Rule | Memory | User | Soul | Index
    pub scope: String,       // "global" or "project:<name>"
    pub path: String,        // absolute path on that host
    pub rel_path: String,    // path relative to $HOME on that host
    pub anchor: String,      // "## Git", "§ 7", "user-role.md", "(whole file)"
    pub title: String,
    pub body: String,        // exact bytes of the entry
    pub chars: usize,        // Unicode scalar count
}

pub struct FileDoc {
    pub host: String,
    pub agent: Agent,
    pub kind: Kind,
    pub scope: String,
    pub adapter: AdapterKind,
    pub path: String,
    pub rel_path: String,
    pub sha256: String,      // hex SHA-256 of the whole file at load time
    pub mtime: Option<u64>,  // Unix seconds
    pub mode: u32,
    pub budget: Option<usize>,
    pub chars: usize,
    pub size: usize,
    pub preamble: String,    // bytes before the first entry (kept verbatim)
    pub entries: Vec<Entry>,
    pub format_issues: Vec<FormatIssue>,
}

pub struct Finding {
    pub rule: String,
    pub severity: Severity,  // Info | Warn | Error
    pub host: String,
    pub path: String,
    pub rel_path: String,
    pub agent: Agent,
    pub entry: Option<String>,
    pub anchor: Option<String>,
    pub message: String,
    pub blocks: bool,
    pub key: String,
}

pub struct Plan {
    pub changes: Vec<ChangeSet>,
    pub message: Option<String>,
}

pub struct ChangeSet {
    pub host: Option<String>,
    pub path: String,               // absolute, ~/…, or home-relative
    pub base_sha256: Option<String>,// None means the file must not exist yet
    pub edits: Vec<Edit>,
}

pub enum Edit {
    Replace { id: String, body: String },
    Insert { after: Option<String>, body: String }, // Some("^") inserts first; None appends
    Delete { id: String },
    Move { id: String, after: Option<String> },
    WriteFile { body: String },
    DeleteFile,
}
```

---

## 6. Adapters

File discovery (`discover`), path classification (`classify`), budget lookup, and heading-level lookup live in `src/core.rs`. Format handling is dispatched on the `AdapterKind` enum in `src/adapters/mod.rs`:

```rust
pub fn parse(kind: AdapterKind, text: &str, opts: &ParseOpts) -> Parsed;
pub fn render(kind: AdapterKind, preamble: &str, bodies: &[&str]) -> String;
pub fn normalize_body(kind: AdapterKind, body: &str, is_last: bool) -> String;
pub fn check_body(kind: AdapterKind, body: &str) -> Result<(), String>;
```

| `AdapterKind` | Entry unit | Parse rule | Format issues detected |
|---|---|---|---|
| `markdown_sections` | heading section | split at heading lines outside fenced code blocks using the shallowest heading level yielding ≥2 sections (overridable via `[heading_levels]`); keep preamble verbatim | duplicate headings (warn) |
| `claude_auto_memory` | one file | YAML frontmatter + body; `MEMORY.md` treated as index file (links cross-checked by the `broken_index` lint rule) | missing/unclosed frontmatter, missing `name`/`description` (error), missing `metadata.type` (warn) |
| `hermes_memory` | one `§` entry | split on `"\n§\n"` exactly as Hermes does | empty entry (warn); edit-time check rejects embedded `"\n§\n"` or empty bodies |
| `antigravity_rules` | one file | optional YAML frontmatter + body | unclosed frontmatter (error) |
| `plain_markdown` | whole file | single entry (used for `SOUL.md`) | — |

**Round-trip invariant:** for every input, `render(parse(text)) == text` byte-for-byte. The `roundtrip` integration test suite enforces this invariant across synthetic fixtures and optionally against a user's real `$HOME`.

---

## 7. Safe write pipeline

```
plan (from CLI, web UI, or remote SSH stdin)
  1. load      read file (reject symlinks), record sha256 + mode; base_sha256 must match
  2. apply     apply edits to FileDoc in memory
  3. render    adapters::render → new text
  4. validate  re-parse rendered text and verify byte-exact round-trip
  5. lint      blocking_introduced (budget, privacy, secrets, format) → block if new errors appear
  6. preview   unified diff + char counts + lint findings; stop here unless confirmed
  7. lock      Hermes memory files: flock(LOCK_EX) on sibling <file>.lock; others: ~/.local/state/memhub/locks/<hash>.lock
  8. conflict  re-hash file on disk under lock; abort if sha256 != base_sha256
  9. snapshot  copy current file(s) into history repo, commit "before: …"
 10. write     write sibling temp file → fsync → chmod → re-hash once more → atomic rename → fsync dir
 11. verify    re-read from disk and compare byte-for-byte to expected text
 12. record    copy new file(s) into history repo, commit message; append audit log; release locks
```

- **Default is dry run.** Without `--apply` (or UI confirmation), the pipeline stops after step 6.
- Locks are sorted by absolute path before acquisition to avoid deadlocks on multi-file plans.
- The conflict check runs before the snapshot, so an aborted write leaves no stray `"before:"` commit. Agents other than Hermes take no lock, so a final hash check immediately before `rename` narrows the race window.
- Existing problems never block unrelated edits. An over-budget file may still be edited if the edit makes it smaller.
- memhub refuses to write through symlinks and refuses paths outside the known file map (`core::classify`).
- **Rollback:** Any failure before step 10 leaves disk untouched. If step 10 or step 11 fails after writing a file, `writer` restores every modified file from the in-memory `before` snapshot captured at step 1 and verified at step 8 (or removes newly created files); the step-9 git commit also retains the pre-write state.
- Claude auto-memory creates, renames, and deletes update `MEMORY.md` in the **same** `Plan`.

---

## 8. History

- Location: `~/.local/share/memhub/history/` (honors `XDG_DATA_HOME`; private git repo, mode `0700`).
- Layout mirrors hosts and home-relative paths:
  `history/<host>/.claude/CLAUDE.md`, `history/<host>/.hermes/memories/MEMORY.md`, …
- Plain copies, never symlinks. Commits are authored `memhub <host>` (`memhub@localhost`) with GPG signing and hooks disabled.
- Commands: `memhub history [path]`, `memhub show <rev> <path> [--patch]`, `memhub revert <rev> <path>` (revert builds a normal `Plan` and runs the full pipeline).
- When `history = true` and the history repo does not yet exist, the first local `memhub scan` (without `--all-hosts`) creates a `"baseline scan"` commit. `memhub serve` and `--all-hosts` scans do not auto-create the baseline commit.

---

## 9. Lint engine

Rules are small pure functions over `FileDoc`s in `src/lint.rs`. Each has an ID, severity, and whether it **blocks writes** when introduced by a change.

| Rule | Severity | Blocks write | Detects |
|---|---|---|---|
| `budget` | error | yes | file over char budget (Hermes defaults or `[budgets]` entry) |
| `privacy` | error | yes | email addresses (excluding `git@...`), configured `lint.privacy.extra_patterns` |
| `secrets` | error | yes | API keys, tokens, private keys, credential assignments (regex set) |
| `format` | error | yes | adapter validation errors (unclosed/missing frontmatter; duplicate headings warn) |
| `broken_index` | error | no | Claude `MEMORY.md` link → missing file, or memory file missing from `MEMORY.md` |
| `duplicate` | warn | no | same/near-same entry in another file (3-word shingles + Jaccard ≥ threshold for ≥12 words; exact normalized match for 4–11 words) |
| `drift` | info | no | same `(rel_path, anchor)` differs between hosts (compared against majority version) |
| `stale` | info | no | file mtime older than `stale_days` (default 60) |
| `size` | info | no | single entry larger than `lint.size_bytes` (default 8192 bytes) |
| `misplaced` | info | no | a project name (from `~/Projects` and `lint.projects`) mentioned in a global file whose filename and heading do not name that project |
| `hindsight_duplicate` | info | no | optional (`memhub lint --hindsight`): entry also exists in Hindsight (3-word shingle Jaccard) |

Config supports per-rule disabling (`lint.disable`), threshold tuning (`lint.duplicate_threshold`, `lint.size_bytes`, `stale_days`), and exact allow-list strings (`lint.allow`).

---

## 10. Hosts and remote operation

- Host registry in `~/.config/memhub/config.toml`:

```toml
[[host]]
name = "workstation"
local = true

[[host]]
name = "dev-vm"
ssh = "dev-vm"                  # ~/.ssh/config alias
memhub = "~/.local/bin/memhub"  # default
```

- **Read:** `ssh -o BatchMode=yes -o ConnectTimeout=<n> -- <alias> <memhub> scan --json --host-name <name>`, run across hosts in parallel with a per-command timeout (`ssh.timeout_secs`, default 20 s). Offline or timed-out hosts are reported with their status rather than shown as empty.
- **Write:** `ssh -o BatchMode=yes -o ConnectTimeout=<n> -- <alias> <memhub> apply - --json --host-name <name>` (or `plan` for dry runs) with the `Plan` JSON on stdin. The remote binary runs the full pipeline locally (locks, history, verification); when applied and `history = true`, the controlling host also mirrors the resulting file text into its local history repo.
- **Version check:** Remote applies first query `<memhub> version --json` and refuse to write if major/minor versions differ.
- **Deploy:** `memhub deploy <host>` creates the remote directory, `scp`s the current binary to `<path>.new`, `chmod 755`s and atomically moves it into place, and checks its version.

---

## 11. Web server and UI

- `memhub serve [--port 7171]` binds **`127.0.0.1` only**. Remote access should use an SSH tunnel or Tailscale Serve.
- **Auth & headers:** Random 256-bit token stored at `~/.local/share/memhub/web-token` (`0600`); accepted via `Authorization: Bearer <token>` or a one-time `GET /?token=<token>` redirect that sets an `HttpOnly; SameSite=Strict` cookie. Non-GET requests require an `Origin` matching `http://127.0.0.1:<port>` or `http://localhost:<port>` (when `Origin` is sent). Responses include CSP (`default-src 'self'`, `frame-ancestors 'none'`), `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, and `Referrer-Policy: no-referrer`.
- **Stack:** `axum` serving embedded assets (`static/index.html`, `static/app.css`, `static/app.js` via `include_str!`). Plain JavaScript over the JSON API; no JS build step and no external assets.
- **Theme:** `/api/theme` reads `~/.local/state/omarchy/current/theme/colors.toml`; the page polls every 5 s and updates CSS custom properties live. Catppuccin Mocha is the built-in fallback.
- **Views:** Entries, Lint, History, Hosts (drift & scan diagnostics), and Hindsight (when configured). See [features.md](features.md).

### HTTP API (JSON)

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/api/state` | Version, local host, host status list, scan timestamp, missing/error files, Hindsight summary, lint rule catalog |
| `GET` | `/api/entries?host&agent&rule&q` | Filtered files and entries with attached findings |
| `GET` | `/api/entries/{id}` | Single entry, file metadata, and entry/file findings |
| `GET` | `/api/lint?host` | All findings (optionally filtered by host) |
| `POST` | `/api/rescan?host` | Rescan all hosts (or one host) and return updated state |
| `POST` | `/api/plan` | `Plan` JSON → dry-run `PlanReport` (diff + lint) |
| `POST` | `/api/apply` | `Plan` JSON → applied `PlanReport` (refreshes host state on apply) |
| `POST` | `/api/op` | Named operation (`replace`, `insert`, `delete`, `move`, `copy`, `memory_new`, `memory_rename`, `promote_agents_md`) with `apply: bool` |
| `GET` | `/api/history?host&path&limit` | Commit list for a host or file |
| `GET` | `/api/history/show?host&rev&path` | File contents and commit patch at a revision |
| `POST` | `/api/revert` | Build and dry-run/apply a revert `Plan` for `(rev, path, host)` |
| `GET` | `/api/drift` | Cross-host drift findings with unified diffs against the majority body |
| `GET` | `/api/theme` | Current theme hash, mode, and validated CSS hex variables |
| `GET` | `/api/hindsight?q` | List or recall Hindsight memories |
| `POST` | `/api/hindsight/draft` | Generate a `Draft` from an entry ID |
| `POST` | `/api/hindsight/retain` | Retain a reviewed draft (`confirm: true` required; optional `remove_original`) |

---

## 12. Security

- Loopback-only HTTP listener (`127.0.0.1`); no telemetry; no outbound network calls except user-configured Hindsight HTTP requests and SSH/SCP to configured hosts.
- Strictly bounded file scope (`core::classify` + `paths::rel_to_home`); refuses symlinks on write.
- Blocking lint prevents writes that add emails, configured private identifiers, or secrets; matched sensitive strings are hashed internally and never echoed in finding messages.
- History repository is `0700`; web token, lock files, and `memhub.log` are `0600`. Audit logs never record file contents.
- Remote scan/plan/apply/version invocations validate tokens and use fixed argv with JSON on stdin (no shell interpolation).

---

## 13. Configuration

`~/.config/memhub/config.toml` (all fields optional; sensible defaults apply when the file does not exist):

```toml
history = true
stale_days = 60

[budgets]
"hermes:MEMORY.md" = 2200
"hermes:USER.md"   = 1375

[lint.privacy]
extra_patterns = []          # user-supplied regexes; stored only here, never in memory files

[server]
port = 7171
```

See `README.md` for the full reference including `[heading_levels]`, `[lint]`, `[ssh]`, `[[host]]`, `[[custom]]`, `[hindsight]`, and environment variables.

---

## 14. Technology

| Concern | Choice |
|---|---|
| Language | Rust (stable), edition 2024 (MSRV 1.88+) |
| CLI | `clap` (derive) |
| Serialization | `serde`, `serde_json`, `toml` |
| Frontmatter | Minimal built-in parser (top-level and one nested level) |
| Diff | `similar` |
| HTTP client | `ureq` (Hindsight only; JSON feature only, HTTP without TLS) |
| Hashing | `sha2`, `hex` |
| Atomic write | `tempfile::NamedTempFile::persist` + `sync_all` |
| Locking | `fs2` `flock` |
| Web | `axum`, `tokio`; static assets embedded with `include_str!` |
| Regex | `regex` |
| Similarity | 3-word shingles + Jaccard (no ML) |
| External tools | `git`, `ssh`, `scp` |
| Static build | Optional `x86_64-unknown-linux-musl` target |

---

## 15. Repository layout

```
memhub/
  Cargo.toml
  Cargo.lock
  src/
    main.rs  lib.rs  cli.rs  config.rs  model.rs  core.rs  ops.rs  paths.rs  error.rs
    adapters/ mod.rs markdown_sections.rs hermes_memory.rs single_file.rs frontmatter.rs
    lint.rs  writer.rs  history.rs  hosts.rs  hindsight.rs
    server/   mod.rs api.rs auth.rs theme.rs
  static/     index.html app.css app.js
  tests/
    fixtures/fake_home/…          # synthetic files; no personal data
    common/mod.rs
    roundtrip.rs  lint.rs  cli.rs  hosts.rs  server.rs
  docs/architecture.md  docs/features.md
  README.md
```

---

## 16. Testing strategy

| Layer | Coverage |
|---|---|
| Adapters | Round-trip (`render(parse(x)) == x`) on synthetic fixtures in `tests/fixtures/fake_home`, plus opt-in `cargo test --test roundtrip -- --ignored` against real `$HOME` (read-only) |
| Lint | Positive and negative fixtures for every rule, plus `blocking_introduced` behavior |
| Writer | Dry-run leaves disk untouched; SHA-256 conflict abort; blocking lint abort; failed verify rollback (`MEMHUB_FAULT=verify`, debug-only); Hermes `<file>.lock` contention |
| History | Baseline scan, before/after apply commits, show/patch, and revert |
| Hosts | Fake `ssh`/`scp` shim scripts returning canned JSON; offline, timeout, version mismatch, remote apply, and deploy tests |
| Server | In-process `axum::Router` tests covering token/cookie auth, Origin checks, CRUD/review/apply endpoints, history, and theme polling |
| End-to-end | Temporary `HOME` + XDG directories with synthetic fixtures; tests never touch the real `$HOME` |

---

## 17. Design decisions

1. **Hermes limits:** memhub tracks Hermes budgets in its own `[budgets]` config (defaults `2200` / `1375`) rather than parsing Hermes's internal config format. If Hermes limits are customized, update `[budgets]` to match.
2. **Heading level detection:** `markdown_sections` automatically selects the shallowest heading level yielding two or more sections (e.g. `#` for top-level section files, `##` under a single `# Title`), with per-file overrides in `[heading_levels]`.
3. **Duplicate similarity:** Entries with ≥12 words compare via 3-word shingles and Jaccard similarity (default threshold `0.85`, configurable as `lint.duplicate_threshold`); shorter entries (4–11 words) match only when identical after normalization.
4. **`SOUL.md`:** Managed as a single whole-file `plain_markdown` entry editable through the same safe write pipeline.
5. **Local-only history:** The history repository stays local (`~/.local/share/memhub/history`). Because it is a standard git repository, users who want remote backups can attach a private git remote manually.
