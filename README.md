# cortexmem

Persistent memory for AI coding agents. Hybrid search (FTS5 + semantic vectors), session lifecycle, and memory decay — all in a single Rust binary with zero external services.

cortexmem gives your AI agent **memory that survives across sessions and context compactions**. It stores decisions, patterns, bug fixes, and discoveries in a local SQLite database and retrieves them using a combination of keyword search (BM25) and semantic vector similarity (RRF fusion).

## Why cortexmem?

AI coding agents forget everything between sessions. Context windows get compacted. Decisions get lost. You end up re-explaining the same architecture choices, debugging the same issues, and losing institutional knowledge.

cortexmem fixes this:

- **Persistent memory** — observations survive across sessions and context compactions
- **Hybrid search** — FTS5 keyword matching + vector similarity with RRF fusion
- **Memory lifecycle** — buffer → working → core tiers with automatic decay
- **Deduplication** — content hash + topic key upsert prevents duplicate observations
- **Session tracking** — session start/end with summaries for context recovery
- **Zero infrastructure** — single binary, local SQLite, no servers or API keys needed
- **Works with any agent** — MCP protocol (stdio) compatible with Claude Code, Cursor, Windsurf, and more

## Quick Start

### Install

Choose your preferred installation method:

**Homebrew (macOS/Linux)**
```bash
brew install pablocalofatti/tap/cortexmem
```

**npm / npx** (from v1.4.1)
```bash
npm install -g @pablocalofatti/cortexmem
# or run without installing:
npx @pablocalofatti/cortexmem setup
```

> **Warning:** the unscoped npm package `cortexmem` is **not** this project; it belongs to another author. Never run `npm install -g cortexmem` or `npx cortexmem`. Only the scoped `@pablocalofatti/cortexmem` package is published from this repository (with npm provenance).

**Shell installer**
```bash
curl -fsSL https://raw.githubusercontent.com/pablocalofatti/cortexmem/main/scripts/install.sh | sh
# also add ~/.cortexmem/bin to PATH in your shell rc file:
curl -fsSL https://raw.githubusercontent.com/pablocalofatti/cortexmem/main/scripts/install.sh | sh -s -- --modify-path
```

The shell and npm installers verify each download against the release's `SHA256SUMS` and only follow redirects to GitHub release hosts. `SHA256SUMS` ships in the same release as the binary, so it catches corruption but not a tampered release: when the GitHub CLI is installed and logged in (`gh auth login`), the installers also run `gh attestation verify` to check the tarball's build provenance and refuse to install if it fails; without `gh` they print a warning and rely on the checksum alone. You can verify a downloaded tarball yourself with `gh attestation verify cortexmem-<platform>.tar.gz --repo pablocalofatti/cortexmem`. Set `CORTEXMEM_SKIP_ATTESTATION=1` only to install a release published before attestations were added. The shell installer leaves your rc files alone unless you pass `--modify-path`.

**Intel Macs:** the `darwin-x64` build loads ONNX Runtime at runtime instead of bundling it. Install it with `brew install onnxruntime`, or point `ORT_DYLIB_PATH` at a `libonnxruntime.dylib` (1.23 or newer).

**Docker (cloud server only)**
```bash
docker pull ghcr.io/pablocalofatti/cortexmem:latest
docker run -p 8080:8080 ghcr.io/pablocalofatti/cortexmem:latest
```

**From source**
```bash
cargo install --locked --path .
```

The embedding model downloads automatically on first use, or download manually:
```bash
cortexmem model download
```

### Set Up Your Agent

```bash
cortexmem setup
```

The interactive wizard configures cortexmem as an MCP server for your AI agent. Supports:

| Agent | Config Location |
|-------|----------------|
| Claude Code | `~/.claude.json` → `mcpServers` |
| Cursor | `~/.cursor/mcp.json` |
| Windsurf | `~/.codeium/windsurf/mcp_config.json` |
| Cline / Roo Code | `.vscode/cline_mcp_settings.json` |
| Continue | `~/.continue/config.json` |
| OpenCode | `~/.config/opencode/config.json` |
| VS Code | `.vscode/mcp.json` |
| Zed | `~/.config/zed/settings.json` |
| Gemini CLI | `~/.gemini/settings.json` |

For Claude Code, the wizard also installs the Memory Protocol skill (session hooks, compaction recovery, and the SKILL.md that teaches the agent when and how to save observations).

### Verify

```bash
cortexmem stats
cortexmem model status
```

### Diagnostics

```bash
cortexmem doctor
```

Runs 9 checks on your installation: database, schema, embedding model, FTS5 index, vector index, MCP config, cloud sync, and git sync status. Use `--fix` to auto-repair common issues.

## How It Works

### MCP Tools (16 tools)

cortexmem exposes 16 tools via the [Model Context Protocol](https://modelcontextprotocol.io/):

| Tool | Description |
|------|-------------|
| `mem_save` | Save an observation (decision, pattern, bug fix, etc.) with dedup |
| `mem_update` | Update fields of an existing observation by ID |
| `mem_search` | Hybrid FTS5 + vector search with RRF fusion |
| `mem_get` | Get full observation detail by ID |
| `mem_timeline` | Chronological context around a target observation |
| `mem_context` | Recent observations for context recovery at session start |
| `mem_suggest_topic` | Generate topic keys and find existing matches |
| `mem_session_start` | Start a new session, returns recent context |
| `mem_session_end` | End session with optional summary, triggers decay |
| `mem_session_summary` | Persist a compaction summary mid-session |
| `mem_delete` | Delete an observation (soft by default, `hard=true` for permanent) |
| `mem_stats` | Memory statistics by type and tier |
| `mem_compact` | Run decay cycle (promote/archive by access patterns) |
| `mem_model` | Check or download the embedding model |
| `mem_save_prompt` | Save a user prompt to the prompt log for cross-session tracking |
| `mem_recent_prompts` | Retrieve recent user prompts by project |

### Observation Types

| Type | Use For |
|------|---------|
| `decision` | Architectural choices, trade-offs, rationale |
| `pattern` | Recurring code patterns, conventions, idioms |
| `bug_fix` | Root cause, fix, and prevention notes |
| `discovery` | Learned behavior, undocumented APIs, gotchas |
| `milestone` | Major completions, release notes |

### Search Architecture

```
Query
  ├─ FTS5 (BM25 keyword matching)
  ├─ Vector KNN (semantic similarity, 384-dim embeddings)
  └─ RRF Fusion (k=60) + recency boost + access frequency
       → Ranked results
```

If the embedding model isn't downloaded, search degrades gracefully to FTS5-only — still useful, just without semantic understanding.

### Memory Lifecycle

Observations flow through three tiers based on access patterns:

```
buffer → working → core
  │         │        │
  │         │        └─ Frequently accessed, high value (preserved)
  │         └─ Moderate access, proven useful (promoted on access)
  └─ New observations start here (archived if unused)
```

`mem_compact` evaluates each observation and promotes or archives based on access count, revision count, and age.

## Interactive TUI

```bash
cortexmem tui
```

Launch a full terminal dashboard with 7 screens:

| Screen | Description |
|--------|-------------|
| Dashboard | Memory stats: total count, by-tier, by-type |
| Search | Live text input with cursor, press Enter to search |
| Results | Navigable result list with scores and concepts |
| Detail | Full observation view with scrollable content |
| Timeline | Chronological exploration around a target observation |
| Sessions | Browse all sessions with summaries |
| Session Detail | Full session info with linked observations |

**Keybindings:** `j/k` or arrow keys to navigate, `Enter` to open, `Esc` to go back, `q` to quit, `s` or `/` to search, `n` for sessions.

Uses the Catppuccin Mocha color theme.

## Cloud Sync

Share memories across machines with a PostgreSQL-backed sync server. Requires the `cloud` feature flag:

```bash
cargo install --locked --path . --features cloud
```

### Server

```bash
# Start the cloud sync server
cortexmem cloud serve --port 8080

# Or with a custom database URL
DATABASE_URL=postgres://user:pass@host/cortexmem cortexmem cloud serve
```

### Client

```bash
# Point to your cloud server
cortexmem cloud set-server https://your-server.example.com

# Register and log in
cortexmem cloud register --username alice --password secret
cortexmem cloud login --username alice --password secret

# Enroll a project for syncing
cortexmem cloud enroll --project myproject

# Push/pull manually
cortexmem cloud push --project myproject
cortexmem cloud pull --project myproject

# Or auto-sync on an interval
cortexmem cloud auto-sync --project myproject --interval 300
```

Authentication uses Argon2 password hashing + JWT tokens. API keys are also supported for programmatic access (`cortexmem cloud create-api-key`).

## Git Sync

Share memories with your team via a git repository — no cloud server needed:

```bash
# Initialize a sync repo (local or remote)
cortexmem git-sync init --repo git@github.com:team/memories.git

# Run a single sync cycle
cortexmem git-sync run --project myproject

# Keep the sync repository somewhere else (remembered by run, status and auto)
cortexmem git-sync init --path ~/team-memories

# Check sync status (defaults to the project detected for this directory)
cortexmem git-sync status --project myproject

# Auto-sync every 5 minutes (failed cycles are retried with backoff, up to 1h apart)
cortexmem git-sync auto --interval 300 --project myproject
```

Each `git-sync run` does four steps in order:

1. **Secret gate.** Rows waiting to be published are scanned with the tier-2 detector (see [Secret handling](#secret-handling)). If anything is flagged, the sync stops before it touches git and lists each row, field and masked snippet; clean the rows with `cortexmem scrub --ids`, or let false positives through with `cortexmem secrets allow` (or `git-sync run --allow-ids` for one run), then retry.
2. **Pull and import.** Fetches, rebases and imports teammates' new chunks under `chunks/<project>/`.
3. **Publish.** Writes the rows changed since the last checkpoint that are not already in a chunk to a new chunk, then commits it.
4. **Push.**

In-place edits sync too: topic-key upserts, `mem_update` (title, content, concepts, facts or files) and reverts to earlier content. Each row carries a stable `origin_id`, so a content edit replaces the row on other clones instead of adding a copy (rows from v1.4.0 peers fall back to matching by topic key or content). When two clones edit the same row, the higher `revision_count` wins, then the newer `updated_at`. Deletions are **not** propagated. Rows imported by sync have no embeddings until you run `cortexmem reindex --missing`; `stats` and `git-sync run` remind you when any are pending.

Chunks pushed to the shared remote include each row's content, the sync host name (`HOSTNAME`), your git `user.email` and session directories (with your home directory shortened to `~`). Symlinked chunk directories or files in the sync repo are refused or skipped. Project names must match `[A-Za-z0-9._-]`; v1.4.0 projects with spaces or other characters need `cortexmem project merge` or a `[projects.aliases]` entry before they can sync.

## CLI

```bash
# Save an observation
cortexmem save --title "Auth decision" --content "Chose JWT over sessions" --type decision

# Search memories
cortexmem search "authentication" --limit 10 --type decision

# Get full observation
cortexmem get 42

# View stats
cortexmem stats

# Run compaction
cortexmem compact

# Export/Import
cortexmem export --output backup.json --project myproject  # refuses if the secret gate flags rows
cortexmem export --allow-ids 12,session:3  # let rows the gate flagged through for this export only
cortexmem export --exclude-deleted     # leave soft-deleted rows out (partial: --replace needs --force)
cortexmem export --since-id 120 --exclude-ids 148        # new rows only: in-place updates and deletes of older ids are not included
cortexmem import backup.json --dry-run  # validate and report counts, write nothing
cortexmem import backup.json            # merge mode (skips duplicates), single transaction
cortexmem import backup.json --replace  # replace mode (wipes observations, sessions, vectors, feedback, tombstones not in the file, git-sync state and every secret allowance)
cortexmem import part.json --replace --force  # filtered/incremental exports are refused by --replace unless forced
cortexmem import backup.json --replace --yes  # skip the confirmation prompt (non-interactive)
cortexmem reindex --missing             # embed imported rows that have no vector yet
cortexmem reindex                       # re-embed everything (e.g. after changing the model)

# Secrets
cortexmem scrub --dry-run               # list known token formats in stored data (masked), write nothing
cortexmem scrub --project myproject     # redact known token formats in place after a confirmation prompt (--yes skips it)
cortexmem scrub --ids 12,session:3 --dry-run  # preview every finding (heuristics too) in rows a gate refused, masked before/after
cortexmem scrub --ids 12,session:3      # redact them in those rows and their unpushed sync payloads only
cortexmem secrets allow 12 --reason "docs placeholder"  # not a secret: let the row through every gate until it changes
cortexmem secrets list                  # allowed rows, marked stale once the row was edited
cortexmem secrets revoke 12             # scan the row again
```

### Secret handling

cortexmem handles secrets in two tiers:

- **Tier 1, at save time (destructive).** Only credentials identified by a fixed vendor prefix or structure are rewritten to `[REDACTED:<kind>]`: AWS access key ids (`AKIA`/`ASIA` + 16 base32 characters with at least one digit; an all-letter id and fill placeholders such as `AKIAXXXX…` only flag the gates), GitLab (`glpat-` and the other `gl*-` prefixes), GitHub (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`), Anthropic (`sk-ant-`), OpenAI (`sk-proj-` / `sk-svcacct-` / `sk-admin-` + 40 or more characters, or legacy `sk-` + exactly 48 letters and digits; mixed case with digits), Slack (`xox[baprs]-` with a numeric segment, `xapp-`, webhook URLs), Stripe live keys (`sk_live_`, `rk_live_`, `whsec_`), Google API (`AIza` + 35) and OAuth (`GOCSPX-`), npm (`npm_` + 36), Hugging Face, SendGrid, PyPI, DigitalOcean and Telegram tokens, OpenRouter (`sk-or-v1-`), Groq (`gsk_`), xAI (`xai-`), Grafana (`glsa_`), Shopify (`shpat_`, `shpss_`, `shpca_`, `shppa_`), Databricks (`dapi`), Atlassian (`ATATT3`) and Square (`sq0atp-`, `sq0csp-`) keys, Discord webhooks, complete PEM private key blocks (header, base64 body and footer; a header mentioned in prose, a header without a footer and a placeholder body are left alone) and JWTs (`eyJ…`.`eyJ…`.signature). Kebab-case names that start with a token prefix (`sk-1234-fix-login`, `glpat-rotation-policy`, `xoxp-migration-plan-v2`) and documentation stand-ins (`xoxb-your-bot-token`, `glpat-xxxx...`, examples cut short with `...`) are left alone. Connection-string passwords, `aws_secret_access_key` values and `Authorization: Bearer` tokens are tier 2. Your `[redaction] extra_patterns` are tier 1 too. This runs on save, upsert, update, prompts, search feedback, session summaries, `import` (session directories included), git-sync and cloud pulls, and `scrub`. Auto-generated concepts never repeat a value the gates would flag. Code and config such as `config['db']['password']`, `${{ secrets.X }}`, `!Ref DBPassword`, `ConfigService.get<string>('DB_PASSWORD')` or `password=hunter2` are stored as written.
- **Tier 2, at the gates (non-destructive).** `export`, `git-sync` publishing and `cloud sync` pushes scan with the tier-1 formats plus generic heuristics tuned for recall: `key=value`, `key: value`, `=>`, `:=` and run-on keys (`LLC_DB_PASS=`, `AUTHTOKEN=`, PascalCase values like `password=FakePass`), CLI flags (`-p`, `-a`, `--password`, quoted or not; `sshpass`, `redis-cli`, `mysql`, `docker login`), Markdown (`` Password: `x` ``, `**Password:** x`, `| password | x |`), prose (`password is x`, `client secret is x`, `Password for staging: x`, `password (staging): x`, `password x`, `login with admin / x`, `credentials admin:x`, `the password=letmein for ...`), Spanish labels (`contraseña: x`, `la contraseña es x`, `clave: x`, `secreto: x`), the password of `scheme://user:pass@host` (unless it is a template or format placeholder such as `${DB_PASSWORD}`, `$dbPassword`, `{password}`, `{}`, `{cfg.password}`, `{quote_plus(password)}`, `\(password)`, `%s`, `#{pw}`, `$(DB_PASS)`, `%(password)s` or `[YOUR-PASSWORD]`, a stand-in word such as `password`, a `host:port?query` holding an email, or a `docker://image:tag@sha256:` digest), `aws_secret_access_key` values, `Authorization: Bearer` tokens (not templates, calls, camelCase variables, `UPPER_SNAKE` or lowercase word-list placeholders), PEM key bodies without a footer, Stripe test keys, Mailgun `key-` keys, `.netrc`, XML, Kubernetes env pairs, cookies, basic auth, lowercase hex `sk-` keys (DeepSeek and similar), a high-entropy value stated as a key (`OpenRouter key: ...`, `la key de X es ...`) and `[detection] extra_patterns`. A flagged row is never changed; the gate refuses and lists each row (`12` for an observation, `session:3` for a session), the field and a masked snippet, then the next steps:
  - `cortexmem scrub --ids <ids> [--dry-run]` redacts every finding in just those rows (and their unpushed sync payloads); `--dry-run` shows each match redacted and as the original text with the value masked;
  - `cortexmem secrets allow <ids>... [--reason]` marks false positives; the allowance is stored with a fingerprint of the row's scanned fields, so any edit makes it stale and the row is scanned again (`secrets list`, `secrets revoke`);
  - `--allow-ids <ids>` on `export` and `git-sync run` lets the rows through for that run only;
  - `export --allow-secrets` skips the whole gate, tier-1 findings included, for a local export only. git-sync and cloud push have no bypass besides allowances.

Tier-1 findings (known token formats and `[redaction]` patterns) cannot be let through git-sync or cloud push, nor by `secrets allow` or `--allow-ids`; only a local `export --allow-secrets` skips them. Scrub them and rotate the credential.

`scrub` cleans this machine's database and the payloads not yet pushed, and sends the clean revision to peers: git-sync republishes the rewritten rows (and the rows it retired as tombstones), and rows the cloud already holds get an `upsert` mutation with the scrubbed text. Secrets that already reached git-sync still stay in older chunk files and in the sync repo's history, and the cloud server's mutation log keeps the earlier payloads. Rotate every leaked credential, rewrite the sync remote's history (for example with `git filter-repo`) and purge the cloud copy.

```bash
# Projects
cortexmem project list                  # projects with observation/session counts
cortexmem project detect                # the project name this directory resolves to
cortexmem project merge old-name new-name --dry-run  # show what would move
cortexmem project merge old-name new-name --yes  # move rows from one project into another

# Embedding model
cortexmem model download
cortexmem model status
```

### HTTP API (`cortexmem serve`)

`cortexmem serve` starts a local REST API on `127.0.0.1:7437`. Every route except `/health` requires `Authorization: Bearer <token>`. The token is generated on first start and stored in `http.token` next to the database (mode `0600`); the path is printed on start, the value only with `--show-token`.

```bash
cortexmem serve                                   # loopback only, no CORS
cortexmem serve --show-token                      # also print the token to stdout
cortexmem serve --cors-origin http://localhost:5173  # allow one browser origin (repeatable)
cortexmem serve --host 0.0.0.0 --allow-remote     # non-loopback hosts are refused without --allow-remote
curl -H "Authorization: Bearer $(cat "$HOME/Library/Application Support/cortexmem/http.token")" http://127.0.0.1:7437/stats  # macOS
curl -H "Authorization: Bearer $(cat "$HOME/.local/share/cortexmem/http.token")" http://127.0.0.1:7437/stats              # Linux
curl -H "Authorization: Bearer $(cat "$(dirname "$CORTEXMEM_DB")/http.token")" http://127.0.0.1:7437/stats              # custom CORTEXMEM_DB
```

`serve` speaks plain HTTP. With `--allow-remote` the bearer token and every memory cross the network unencrypted, so put a TLS-terminating reverse proxy in front of it (or use an SSH tunnel) instead of exposing the port directly.

CORS origins can also be set in `config.toml`:

```toml
[http]
cors_origins = ["http://localhost:5173"]
```

## Architecture

```
┌─────────────────────────────────────────┐
│              cortexmem binary           │
├──────────┬──────────┬───────────────────┤
│   CLI    │   MCP    │    Memory Mgr     │
│  (clap)  │ (rmcp)   │  (dedup, decay)   │
├──────────┴──────────┴───────────────────┤
│          Hybrid Search (RRF)            │
│       FTS5 BM25  +  Vector KNN         │
├──────────────────┬──────────────────────┤
│   SQLite (WAL)   │  fastembed (ONNX)    │
│ FTS5 + sqlite-vec│  all-MiniLM-L6-v2   │
└──────────────────┴──────────────────────┘
```

- **Single binary** — no daemon, no port management, no docker
- **SQLite WAL** — concurrent reads, single-writer, ~5ms queries
- **fastembed** — local ONNX inference, no API keys, Apple Silicon native
- **384-dim embeddings** — all-MiniLM-L6-v2 via fastembed

## MCP Server Setup

### Using `claude mcp add` (recommended)

The easiest way to register cortexmem as an MCP server:

```bash
# Install the binary
cargo install --locked --path .

# Register with Claude Code
claude mcp add --transport stdio cortexmem -- cortexmem mcp

# Verify it's connected
claude mcp list
```

### Using the setup wizard

```bash
cortexmem setup
```

The wizard auto-detects your agent and writes the MCP config for you.

### Manual configuration

Add to your agent's MCP config:

```json
{
  "cortexmem": {
    "command": "cortexmem",
    "args": ["mcp"],
    "type": "stdio"
  }
}
```

If the binary isn't on your `PATH`, use the full path:

```json
{
  "cortexmem": {
    "command": "/Users/you/.cargo/bin/cortexmem",
    "args": ["mcp"],
    "type": "stdio"
  }
}
```

### Environment variables

| Variable | Description | Default |
|----------|-------------|---------|
| `CORTEXMEM_DB` | Override database file path | `<data_dir>/cortexmem/cortexmem.db` |
| `RUST_LOG` | Log filter for stderr (e.g. `cortexmem=debug`) | `warn` (warnings and errors only) |

### Configuration file

`config.toml` sits in the platform config directory (`~/Library/Application Support/cortexmem/config.toml` on macOS, `~/.config/cortexmem/config.toml` on Linux):

```toml
[redaction]
enabled = true                        # tier 1: redact known token formats on save; when false, the gates still scan with every rule
extra_patterns = ["INTERNAL-[0-9]{6}"]  # tier 1 user patterns: redacted on save as [REDACTED:custom] and never allowed through a gate

[detection]
extra_patterns = ["CUSTOMER-[0-9]{8}"]  # tier 2 user patterns: never change stored text, only flag rows at export, git-sync and cloud push
# An invalid regex in either section (or an unparsable file) makes CLI commands exit with an error and `cortexmem doctor` report it

[projects.aliases]
"myapp-*" = "myapp"                   # directory names (with * and ? globs) mapped to one project
```

### Troubleshooting

| Problem | Solution |
|---------|----------|
| MCP server not showing up | Use `claude mcp list` to check. Try `claude mcp add` instead of editing settings.json manually |
| "unable to open database file" | Set `CORTEXMEM_DB` to a writable path, or ensure the data directory exists |
| Binary not found | Use the full path to the binary (e.g. `~/.cargo/bin/cortexmem`) |
| Embedding model missing | The model auto-downloads on first `mem_save` or `mem_search`. Or run `cortexmem model download` manually |

## Data Storage

All data lives in a single SQLite database:

| Platform | Location |
|----------|----------|
| macOS | `~/Library/Application Support/cortexmem/cortexmem.db` |
| Linux | `~/.local/share/cortexmem/cortexmem.db` |

## Plugin System (Claude Code)

When you run `cortexmem setup` with Claude Code, it installs:

- **Session hooks** — automatically call `mem_session_start` and `mem_session_end`
- **Compaction recovery** — saves context before context window compaction
- **Memory Protocol skill** — full reference for all 16 MCP tools with usage patterns

```
~/.claude/
├── hooks.json              ← session start/end hooks
├── scripts/
│   ├── session-start.sh
│   ├── session-end.sh
│   └── compaction-recovery.sh
└── skills/cortexmem/
    └── SKILL.md            ← Memory Protocol instructions
```

## License

MIT
