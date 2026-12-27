# memhub

View, lint, edit, and version every coding agent's global memory and rules
files, across several machines, from one place, safely.

memhub manages these files out of the box:

| Agent | Files |
|---|---|
| Claude Code | `~/.claude/CLAUDE.md`, `~/.claude/rules/*.md`, `~/.claude/projects/*/memory/*.md` (auto-memory + `MEMORY.md` index) |
| Codex | `~/.codex/AGENTS.md` (`AGENTS.override.md` wins when present) |
| Antigravity | `~/.gemini/GEMINI.md`, `~/.gemini/AGENTS.md`, `~/.gemini/config/{AGENTS,GEMINI}.md`, `~/.gemini/rules/*.md`, `~/.gemini/config/rules/*.md` |
| Grok Build | `~/.grok/AGENTS.md` |
| opencode | `~/.config/opencode/AGENTS.md` |
| Hermes | `~/.hermes/memories/MEMORY.md`, `USER.md` (`§`-delimited, char budget), `~/.hermes/SOUL.md` |

Additional files can be added via `[[custom]]`, and entries can be promoted
into a project's `<dir>/AGENTS.md` under `$HOME`.

Every write is a dry run until you confirm it, is linted against blocking
rules, is written atomically under the right lock, is verified after writing,
and is recorded in a local git history you can revert from.

## Prerequisites & platform

- **OS:** Linux and Unix-like systems (relies on Unix file modes, `flock`,
  `/dev/urandom`, and `SIGPIPE`; Windows is not supported). On macOS,
  `/proc/sys/kernel/hostname` and `/etc/hostname` are absent, so set
  `MEMHUB_HOSTNAME` (or a local `[[host]]` entry in config) to override the
  `"localhost"` fallback.
- **Build:** Rust **1.88+** (`edition = "2024"` and let-chains).
- **Runtime tools on `PATH`:** `git` (for history snapshots and reverts) and
  `ssh` / `scp` (for multi-host operations and `deploy`).
- **Hindsight (optional):** The built-in HTTP client is compiled without TLS
  (`ureq` JSON-only), so `[hindsight].url` currently supports `http://`
  endpoints only.

## Install & build

```sh
git clone https://github.com/shilai-li/memhub.git
cd memhub
cargo install --path .                                    # build and install memhub into ~/.cargo/bin
```

Or build binaries directly:

```sh
cargo build --release                                     # this machine (target/release/memhub)

# Optional: static Linux binary for copying to remote hosts
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

## Usage

### Inspect and lint

```sh
memhub scan                                               # files per agent, budgets, missing files
memhub entries --agent hermes                             # list entry IDs
memhub get <id>                                           # print one entry body
memhub budgets                                            # char usage vs budgets
memhub lint                                               # exit 1 when any error finding exists
memhub rules                                              # list lint rules and enabled status
memhub search git commit                                  # full-text search over titles, bodies, paths
```

### Safe editing

All mutating commands run as a dry run (showing a unified diff and lint
check) unless `--apply` is passed:

```sh
memhub edit <id>                                          # opens $VISUAL / $EDITOR (fallback: vi), prints diff
memhub edit <id> --apply                                  # … and writes it
memhub set <id> --body-file new.md --apply                # use `-` to read from stdin
memhub add --after <id> --body-file x.md --apply          # or --path <file> [--first] [--host <name>]
memhub rm <id> --apply                                    # Claude memory: removes the file and its index line
memhub mv <id> --first --apply                            # or --after <id>
memhub copy <id> --to-agent antigravity --apply           # optional: --to-path <file> --to-host <host>
memhub memory new --project <slug> --name x \
  --description "…" --body-file b.md --apply              # optional: --type project --title "…"
memhub memory rename <id> new-name --apply
memhub promote <id> --to agents-md --project-dir ~/work/app --apply   # optional: --remove-original

memhub plan plan.json                                     # dry-run a Plan JSON (`-` = stdin)
memhub apply plan.json                                    # apply a Plan JSON (`-` = stdin)
```

### History and revert

```sh
memhub history ~/.hermes/memories/MEMORY.md               # optional: --host <name> --limit 50
memhub show <rev> ~/.hermes/memories/MEMORY.md            # add --patch for commit diff
memhub revert <rev> ~/.hermes/memories/MEMORY.md --apply  # reverts via the full write pipeline
```

### Web UI and global flags

```sh
memhub serve                                              # web UI on 127.0.0.1:7171; open the printed ?token= URL
memhub serve --port 7272                                  # custom loopback port
memhub version
```

Global flags accepted before or after any subcommand:

- `--config <path>` — use a custom config file instead of `~/.config/memhub/config.toml`
- `--json` — machine-readable JSON output for scripts and other agents
  (exceptions: `show` always prints raw file text or patch output; a no-op
  `edit` and a `promote --to hindsight --draft <file>` dry run print plain text)
- `--host-name <name>` — override the local host label (used internally by remote fan-out)

Exit codes: `0` ok, `1` findings / blocked write / generic error, `2` usage,
`3` conflict (file changed underneath or locked), `4` remote failure.

## Web UI

`memhub serve` runs an `axum` server with an embedded plain-JavaScript UI
(no build step and no external network assets):

- **Entries:** three-pane view with host/agent sidebar, file-grouped entry
  list with rule filter chips and inline budget bars, inspector with editor,
  live char/budget counters, and a dry-run Review diff modal before every write.
- **Lint:** findings table matching `memhub lint --json`, with severity and
  blocking filters and click-to-jump.
- **History:** per-file commit timeline, patch diffs, and one-click restore
  through the Review pipeline.
- **Hosts:** host health cards, cross-host drift diffs, missing files, and
  scan errors.
- **Hindsight:** shown when `[hindsight]` is configured.

Press `?` in the UI for keyboard shortcuts (`/` search, `j`/`k` move, `e`
edit, `d` review draft, `Ctrl+Enter` review/apply, `l` lint, `r` rescan in
Lint/Hosts, `Esc` cancel/back).

The UI defaults to the [Catppuccin Mocha](https://catppuccin.com/) colour
palette and automatically follows `~/.local/state/omarchy/current/theme/colors.toml`
when present (polled every 5 s).

## Multiple hosts

Configure hosts in `~/.config/memhub/config.toml`:

```toml
[[host]]
name = "workstation"
local = true

[[host]]
name = "dev-vm"
ssh = "dev-vm"                   # ~/.ssh/config alias
memhub = "~/.local/bin/memhub"   # remote binary path (default)
```

```sh
memhub deploy dev-vm             # copy this binary to ~/.local/bin/memhub and verify version
memhub hosts                     # health: local / online / offline / timeout / error / version_mismatch
memhub scan --all-hosts
memhub drift --anchor "## Worker"
memhub set <remote-entry-id> --body-file x.md --apply   # runs the full pipeline on that host
```

Remote hosts run the same `memhub` binary over SSH (`BatchMode=yes`) with a
fixed argv; plans travel as JSON on stdin. Remote writes are refused when the
remote `memhub` major/minor version differs from the local binary.

## Hindsight (optional, experimental)

> Note: Hindsight integration has not yet been tested against a live Hindsight
> server and currently supports `http://` URLs only (no TLS client compiled in).

```toml
[hindsight]
url = "http://localhost:8888"
bank = "default"
control_plane_url = "http://localhost:9999"
api_key_env = "HINDSIGHT_API_KEY"          # optional env var for Bearer auth
# Optional path overrides (`{bank}` is substituted):
# list_path = "/v1/default/banks/{bank}/memories/list"
# recall_path = "/v1/default/banks/{bank}/memories/recall"
# retain_path = "/v1/default/banks/{bank}/memories"
```

`memhub hindsight --query …` lists or recalls memories,
`memhub promote <id> --to hindsight` prints a JSON draft to review, and
`--draft file.json --apply` retains it (add `--remove-original` to delete the
source entry afterwards). `memhub lint --hindsight` flags entries that already
live in Hindsight.

## Configuration, environment & paths

Default config path: `~/.config/memhub/config.toml` (missing config uses defaults).

```toml
history = true                   # git history in ~/.local/share/memhub/history
stale_days = 60

[budgets]
"hermes:MEMORY.md" = 2200
"hermes:USER.md" = 1375

[heading_levels]                 # override section detection per file
"~/.codex/AGENTS.md" = 1

[lint]
disable = ["misplaced"]
duplicate_threshold = 0.85
size_bytes = 8192
projects = ["memhub"]            # extra project names for the `misplaced` rule
allow = []                       # exact strings ignored by `privacy` and `secrets`

[lint.privacy]
extra_patterns = []              # regexes for account handles or IDs (stored only here)

[server]
port = 7171

[ssh]
program = "ssh"
scp_program = "scp"
connect_timeout_secs = 5
timeout_secs = 20

[[custom]]
path = "~/notes/agent-rules.md"
agent = "codex"
adapter = "markdown_sections"    # markdown_sections | claude_auto_memory | hermes_memory | antigravity_rules | plain_markdown
```

### Environment variables

| Variable | Purpose |
|---|---|
| `XDG_CONFIG_HOME` | Overrides `~/.config` for `memhub/config.toml` |
| `XDG_DATA_HOME` | Overrides `~/.local/share` for `memhub/history` and `memhub/web-token` |
| `XDG_STATE_HOME` | Overrides `~/.local/state` for `memhub/locks` and `memhub/memhub.log` |
| `MEMHUB_HOSTNAME` | Overrides the detected local host name |
| `MEMHUB_LOCK_WAIT_MS` | Lock acquisition wait timeout in milliseconds (default `10000`) |
| `VISUAL`, `EDITOR` | Editor invoked by `memhub edit` (`VISUAL` takes precedence; fallback `vi`) |

### Local files created by memhub

- `~/.local/share/memhub/history/` — private (`0700`) git repository storing before/after file snapshots
- `~/.local/share/memhub/web-token` — `0600` file storing the random 256-bit web UI auth token
- `~/.local/state/memhub/locks/` — `0600` advisory lock files for non-Hermes targets (Hermes files lock sibling `<file>.lock`)
- `~/.local/state/memhub/memhub.log` — `0600` append-only log of timestamps, host names, and commit messages (never logs file contents)

## Security & safety

- **Loopback-only web server:** `memhub serve` binds `127.0.0.1` only. For
  remote access, forward the port over an SSH tunnel or Tailscale Serve.
- **Browser hardening:** Requires a random 256-bit token (`Authorization: Bearer`
  or a one-time `/?token=` visit that sets an `HttpOnly; SameSite=Strict`
  cookie), enforces `Origin` checks on all non-GET requests, and sets strict
  `Content-Security-Policy` (`default-src 'self'`, `frame-ancestors 'none'`),
  `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, and
  `Referrer-Policy: no-referrer`.
- **Bounded file scope:** Only reads and writes paths matching the known
  agent file map, explicit `[[custom]]` entries, or promoted `<dir>/AGENTS.md`
  files under `$HOME`. Refuses to write through symlinks.
- **Blocking guardrails:** Edits that introduce new `budget`, `privacy`
  (emails and configured patterns), `secrets` (keys/tokens), or `format`
  errors are blocked before writing. Pre-existing issues do not block
  unrelated edits, and over-budget files may still be edited if the change
  reduces their size.
- **Atomic writes & recovery:** Acquires `flock` (honoring Hermes's own
  `<file>.lock`), re-verifies `base_sha256`, snapshots the current file into
  the `0700` git repo, writes a sibling temp file + `fsync` + atomic rename,
  re-reads to verify, and restores the snapshot automatically if verification
  fails.
- **No telemetry:** Makes no outbound network calls except to a user-configured
  `[hindsight]` endpoint and SSH/SCP connections to configured `[[host]]`
  aliases.

## Tests

```sh
cargo test                                   # unit, lint fixtures, CLI end-to-end, fake-ssh hosts, web API
cargo test --test roundtrip -- --ignored     # round-trip every real file in your $HOME (read-only)
```

Tests run in throwaway temporary homes built from `tests/fixtures/fake_home`
and never touch your real `$HOME`.

See [docs/architecture.md](docs/architecture.md) and [docs/features.md](docs/features.md) for architecture and feature details.

## License

MIT — see [LICENSE](LICENSE).
