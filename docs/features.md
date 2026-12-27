# memhub — Features & Web UI Reference

> Companion doc: [architecture.md](architecture.md)

---

## 1. Discovery, parsing, and search

### File discovery
- Automatically discovers known global memory and rules files for **Claude Code** (including per-project auto-memory and `MEMORY.md` indices), **Codex** (`AGENTS.override.md` overrides `AGENTS.md`), **Antigravity**, **Grok Build**, **opencode**, and **Hermes**.
- Supports additional user-defined files via `[[custom]]` in `~/.config/memhub/config.toml`.
- Expected files that do not exist are reported as `"not present"` rather than errors.
- **CLI:** `memhub scan [--agent <agent>] [--all-hosts] [--json]`

### Format-aware parsing
- Splits files into editable entries according to each agent's native format:
  - Markdown heading sections (auto-detected heading level, code-fence aware, preamble preserved)
  - Hermes `§`-delimited entries (`"\n§\n"`)
  - Claude auto-memory files (YAML frontmatter + body) and `MEMORY.md` link index
  - Antigravity rule files (optional YAML frontmatter + body)
  - Plain whole-file Markdown (`~/.hermes/SOUL.md`)
- Every parser/renderer pair is byte-exact (`render(parse(text)) == text`).
- **CLI:** `memhub entries [--agent <agent>] [--path <substr>] [--all-hosts] [--json]`, `memhub get <entry-id> [--json]`

### Budgets
- Tracks Unicode character counts against configured limits (default: Hermes `MEMORY.md` 2200, `USER.md` 1375; extensible via `[budgets]`).
- Hermes counts match Hermes's own calculation (`len("\n§\n".join(entries))`).
- **CLI:** `memhub budgets [--all-hosts] [--json]`

### Full-text search
- Case-insensitive multi-term search across entry titles, anchors, home-relative paths, and bodies.
- **CLI:** `memhub search <terms...> [--all-hosts] [--json]`

---

## 2. Linting

Runs 10 built-in rules (plus optional `hindsight_duplicate` with `--hindsight`):

| Rule | Severity | Blocks new writes | Purpose |
|---|---|---|---|
| `budget` | error | yes | File exceeds character budget |
| `privacy` | error | yes | Email addresses (excluding `git@...`) and configured `lint.privacy.extra_patterns` |
| `secrets` | error | yes | API keys, tokens, private keys, credential assignments |
| `format` | error | yes | Adapter validation failures (unclosed/missing frontmatter; duplicate headings warn) |
| `broken_index` | error | no | Claude `MEMORY.md` links to missing files, or memory files absent from `MEMORY.md` |
| `duplicate` | warn | no | Exact or near-duplicate entries across files |
| `drift` | info | no | Same file + anchor differs across hosts |
| `stale` | info | no | File not modified within `stale_days` (default 60) |
| `size` | info | no | Single entry exceeds `lint.size_bytes` (default 8192) |
| `misplaced` | info | no | Project name (from `~/Projects` or `lint.projects`) mentioned in a global file |

- Existing violations never block unrelated edits; an over-budget file can still be edited if the edit shrinks it.
- **CLI:** `memhub lint [--rule <rule>] [--severity info|warn|error] [--all-hosts] [--hindsight] [--json]` (exits `1` if any error finding exists), `memhub rules [--json]`

---

## 3. Safe editing and version history

### Edit, add, delete, move, copy
- **Edit in editor:** `memhub edit <id> [--apply]` opens `$VISUAL`, then `$EDITOR`, falling back to `vi`.
- **Replace from file/stdin:** `memhub set <id> --body-file <file|-> [--apply]`
- **Insert:** `memhub add --after <id> --body-file <file|-> [--apply]` or `memhub add --path <file> [--first] [--host <name>] --body-file <file|-> [--apply]`
- **Delete:** `memhub rm <id> [--apply]` (for Claude auto-memory files, removes both the memory file and its link in `MEMORY.md`)
- **Reorder:** `memhub mv <id> (--first | --after <id>) [--apply]`
- **Copy to another agent:** `memhub copy <id> --to-agent <agent> [--to-path <file>] [--to-host <host>] [--apply]` (adjusts heading levels or converts to Hermes entry format automatically)

### Claude auto-memory management
- Create a new memory file (with frontmatter) and append its link to `MEMORY.md` in one atomic `Plan`:
  `memhub memory new --project <slug> --name <name> --description "…" --body-file <file|-> [--type project] [--title "…"] [--apply]`
- Rename a memory file, update its frontmatter `name`, and rewrite its `MEMORY.md` link in one `Plan`:
  `memhub memory rename <id> <new-name> [--apply]`

### Review (dry run) and apply
- Every edit command defaults to a dry run showing unified diffs, character counts, and lint results without touching disk.
- Explicit plan execution: `memhub plan <plan.json|->` (dry run) and `memhub apply <plan.json|->` (writes). Input is a `Plan` JSON object (`{"changes": [...], "message": ...}`).
- Applying runs the 12-step safe write pipeline (load, apply, render, round-trip validate, blocking lint check, preview, `flock`, SHA-256 conflict check, before-snapshot, atomic write + `fsync`, read-back verify with rollback, after-snapshot + audit log).

### History and revert
- Local private git repository (`0700`) at `~/.local/share/memhub/history/`.
- The first local `memhub scan` records a baseline commit; every `--apply` records `"before:"` and after commits.
- **CLI:** `memhub history [path] [--host <name>] [--limit 50]`, `memhub show <rev> <path> [--host <name>] [--patch]`, `memhub revert <rev> <path> [--host <name>] [--apply]`

---

## 4. Multi-host management

- **Host registry:** Define local and SSH-reachable hosts in `~/.config/memhub/config.toml` under `[[host]]`.
- **Health check:** `memhub hosts [--json]` reports `local`, `online`, `offline`, `timeout`, `error`, or `version_mismatch`.
- **Parallel scan:** `memhub scan --all-hosts` queries configured hosts in parallel over SSH without letting offline or timed-out hosts block reachable ones.
- **Remote apply:** Targeting a remote entry ID sends the `Plan` over SSH stdin to the remote `memhub` binary, which executes the full pipeline locally (after verifying matching major/minor versions).
- **Drift detection:** `memhub drift [--anchor "## Worker"] [--json]` compares identical `(rel_path, anchor)` entries across hosts and shows unified diffs against the majority version.
- **Binary deployment:** `memhub deploy <host>` copies the current binary to the host's configured `memhub` path (default `~/.local/bin/memhub`) and checks its version.

---

## 5. Promotion and optional Hindsight integration

- **Promote to project `AGENTS.md`:** `memhub promote <id> --to agents-md --project-dir <dir> [--remove-original] [--apply]` copies an entry into `<dir>/AGENTS.md` (and optionally removes the original in the same `Plan`).
- **Hindsight (optional, experimental):**
  - Read/recall memories: `memhub hindsight [--query <text>] [--limit 50] [--json]`
  - Draft and retain: `memhub promote <id> --to hindsight` generates a structured draft (`symptom`, `cause`, `fix`, `verified`, `status`, `tags`); nothing is retained until you pass `--draft <file.json> --apply` (with optional `--remove-original`).
  - Cross-store duplicates: `memhub lint --hindsight` flags local entries that already exist in Hindsight.
  - Note: untested against a live Hindsight server and currently supports `http://` URLs only (no TLS client compiled in).

---

## 6. Web UI

Started via `memhub serve [--port 7171]` on `127.0.0.1` with token/cookie authentication, Catppuccin Mocha fallback styling, and automatic live theme syncing with Omarchy (`~/.local/state/omarchy/current/theme/colors.toml`).

### Views
- **Entries (three panes):**
  - **Left sidebar:** configured hosts with status pills, agents with entry counts (hiding agents with no files on the selected host), and a **New Claude memory** action.
  - **Middle list:** entries grouped by file, rule and unsaved-draft filter chips, full-text search, and **inline budget bars beside budgeted files**.
  - **Right inspector:** entry metadata, inline budget bar, findings cards, action tiles (edit, review draft, copy, add after, move up/down, rename, promote, delete), raw body / editor with live char & budget counters, and a Review diff modal. Unsaved drafts survive view switches and prompt before discarding.
- **Lint:** severity and blocking-write summary cards, filter chips, and a table matching `memhub lint --json`. Clicking a row (or pressing `Enter`) jumps straight to the entry.
- **History:** optional host selector, per-file filter list, commit timeline (`BASELINE`, `BEFORE`, `AFTER`, `REVERT`), patch diff viewer, and **Restore** through the Review modal.
- **Hosts:** status cards for every configured host, cross-host drift diffs, expected missing files, and unreadable files.
- **Hindsight** (shown when `[hindsight]` is configured): memory search/recall list, Control Plane link, and interactive draft/retain modal from entry promotion.

### Keyboard shortcuts

| Key | Where | Action |
|---|---|---|
| `/` | Any view | Focus search input |
| `j` / `k` | Entries, Lint | Select next / previous entry or focus next / previous lint row |
| `Enter` | Lint | Open the focused finding's entry |
| `e` | Entries | Edit selected entry |
| `d` | Entries | Open Review modal for current unsaved draft |
| `Ctrl+Enter` / `Cmd+Enter` | Editor / Review modal | Review draft, then apply confirmed change |
| `l` | Any view | Switch to Lint view |
| `r` | Lint, Hosts | Rescan hosts |
| `?` | Any view | Show shortcut help modal |
| `Esc` | Any view | Cancel modal, exit editor (prompting if unsaved), blur input, or return to Entries |

---

## 7. Cross-cutting behavior & scope

| Feature | Behavior |
|---|---|
| `--json` output | Machine-readable JSON on most commands (`show` outputs raw text/patch; no-op `edit` and `promote --to hindsight --draft` dry runs print plain text) |
| Exit codes | `0` ok, `1` findings / blocked write / generic error, `2` usage, `3` conflict, `4` remote failure |
| Read-only default | Every write requires `--apply` or explicit confirmation in the UI Review modal |
| Privacy & secrets | Blocking lint prevents writes that add emails, configured private identifiers, or secrets |
| Audit log | `~/.local/state/memhub/memhub.log` (`0600`); logs timestamp, host, and plan message only — never file contents |
| Theme | Catppuccin Mocha default; automatically follows Omarchy theme when present |

### Out of scope (v1)
- Managing agent skills, MCP servers, hooks, or plugins.
- Automatic background sync between agents.
- Editing Hindsight memories directly (use the Hindsight Control Plane).
- Windows hosts.
- Multi-user or shared-server mode.
