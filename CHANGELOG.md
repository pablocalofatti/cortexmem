# Changelog — cortexmem

Persistent vector memory for AI coding agents. All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.4.1] - 2026-12-17

### Security

**Secret handling in two tiers**
- Tier 1, at save time (destructive, close to zero false positives): only credentials identified by a fixed vendor prefix or structure become `[REDACTED:<kind>]`: AWS access key ids (`AKIA`/`ASIA` + 16 base32 characters with at least one digit; all-letter ids such as `ASIAPACIFIC…` and placeholders such as `AKIAXXXX…` or `AKIA0000…` only flag the gates or are left alone), GitLab (`glpat-`, `gldt-`, `glrt-`, `glptt-`, `glcbt-`, `glft-`, `glsoat-`, `gloas-`, `glimt-`, `GR1348941`), GitHub (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`), Anthropic (`sk-ant-`), OpenAI (`sk-proj-` / `sk-svcacct-` / `sk-admin-` + 40 or more characters, or legacy `sk-` + exactly 48 letters and digits; mixed case with digits), Slack (`xox[baprs]-` with a numeric segment, `xapp-`, webhook URLs), Stripe live keys (`sk_live_`, `rk_live_`, `whsec_`), Google API (`AIza`) and OAuth (`GOCSPX-`), npm, Hugging Face, SendGrid, PyPI, DigitalOcean and Telegram bot tokens, OpenRouter (`sk-or-v1-`), Groq (`gsk_`), xAI (`xai-`), Grafana (`glsa_`), Shopify (`shpat_`, `shpss_`, `shpca_`, `shppa_`), Databricks (`dapi`), Atlassian (`ATATT3`) and Square (`sq0atp-`, `sq0csp-`) keys, Discord webhooks, complete PEM/PGP private key blocks (header, base64 body and footer; a lone header, a footerless body or a placeholder body is left alone) and JWTs; kebab-case names that start with a token prefix (`sk-1234-fix-login`, `glpat-rotation-policy`, `sk-ant-design-tokens`, `xoxp-migration-plan-v2`, also with product names, versions and dates such as `GraphQL`, `PostgreSQL`, `OAuth2`, `IPv6`, `2024Q4` or `27T10`) are left alone, a token followed by kebab words (`glpat-<token>-rotation-notes`) is redacted up to the token's shape, `GR1348941` must be followed directly by the token body, Stripe and npm prefixes on camelCase identifiers are left alone, and documentation stand-ins (`xoxb-your-bot-token`, `glpat-xxxx...`, examples cut short with `...`) are left alone; connection-string passwords, `aws_secret_access_key` values and `Authorization: Bearer` tokens are tier 2 only; `[redaction] extra_patterns` are tier 1 too. It applies to observations (insert, topic-key upsert, update, `topic_key`, `type`, `scope`, concepts, facts, files), prompts, search-feedback queries, session summaries, `import` (session directories included), git-sync and cloud pulls and `scrub`; auto-generated concepts skip every word of a value the gates would flag; `mem_save`, `mem_save_prompt`, the HTTP API and the CLI report the redaction count. Generic `key=value` heuristics no longer run at save time, so code and config such as `config['db']['password']`, `${{ secrets.X }}`, `!Ref`, `ConfigService.get<string>('DB_PASSWORD')`, `self.token = token`, `sort_key=...` or ARNs are always stored as written
- Tier 2, at the gates (non-destructive, tuned for recall): `export`, git-sync publishing and `cloud sync` pushes scan with the tier-1 formats plus generic heuristics: `key=value`, `key: value`, `=>`, `:=` and run-on keys (`LLC_DB_PASS=`, `AUTHTOKEN=`, `*_PASS`/`*_PWD`/`*_TOKEN`/`*_SECRET`), PascalCase values (`password=FakePass`, `DB_PASSWORD=MyDbPass`), CLI flags (`-p`, `-a`, `--password`, quoted or not: `sshpass -p '...'`, `redis-cli -a "..."`, `mysql -p'...'`, `docker login -u x -p y`), Markdown credentials (`` Password: `x` ``, `**Password:** x`, `- **Password**: x`, `| password | x |`), prose (`password is x`, `the password for root is x`, `client secret is x`, `Password for staging: x`, `password (staging): x`, `password x`, `login with admin / x`, `credentials admin:x`, `the password=letmein for ...`), Spanish labels (`contraseña: x`, `la contraseña es x`, `clave: x`, `secreto: x`), connection-string passwords (templates and format placeholders such as `{quote_plus(password)}`, `\(password)`, `$dbPassword`, `[YOUR-PASSWORD]`, `host:port?query` emails and `docker://image:tag@sha256:` digests excluded), `aws_secret_access_key` values, `Authorization: Bearer` tokens, footerless PEM key bodies, Stripe test keys, Mailgun `key-` keys, `.netrc`, XML elements and .NET settings, Kubernetes env pairs, YAML block scalars, wallet phrases, cookies, basic auth, Azure keys, capability URLs under secret keys (`WEBHOOK_SECRET=https://.../9f8a...`), bare 40-character AWS secret keys, lowercase hex `sk-` keys (DeepSeek and similar), a high-entropy value stated as a key (`OpenRouter key: ...`, `la key de X es ...`), and `[detection] extra_patterns`. Templates (`${VAR:-default}`, `<%= %>`, `{{ }}`), type annotations, generic method calls, subscripts, class members, self references (`password_confirmation: password`), camelCase identifier references and common non-secret key names stay unflagged
- A gate refusal lists every finding as row (`12` or `session:3`, plus the sync mutation for cloud pushes), field, kind and a masked snippet, marks known token formats, and prints the next steps: `cortexmem scrub --ids <ids> [--dry-run]`, `cortexmem secrets allow <ids> --reason ...`, `--allow-ids` (export and `git-sync run` only) and `--allow-secrets` (local export only); git-sync and cloud push have no bypass besides allowances, and tier-1 findings cannot be let through git-sync, cloud push, `secrets allow` or `--allow-ids` (only a local `export --allow-secrets` skips them)
- New `cortexmem secrets allow <ids>... [--reason]`, `secrets list` and `secrets revoke <ids>...`: allowances live in the `secret_allowlist` table (schema v8), keyed by observation or session id plus a fingerprint of every field the gates scan, so editing the row makes the allowance stale and the row is scanned again; the cloud gate also lets older unacked revisions of an allowed row through when every heuristic value in them is still in the allowed row; `secrets allow` reports rows that also hold a known token format as still blocked; a session allowance covers its directory (home-relative) and summary, and `import --replace` clears every allowance because the ids it was granted for now name other rows
- `cortexmem scrub [--dry-run] [--project P] [--yes]` applies the tier-1 formats to every stored text: it asks for confirmation (unless `--yes`), redacts existing rows, recomputes `content_hash` (also inside unpushed sync payloads), bumps `revision_count` and `updated_at` so git-sync republishes the clean version, retires rows whose redacted topic keys collide, rebuilds FTS and drops stale vectors, then checkpoints the WAL (TRUNCATE), vacuums and checkpoints again with `secure_delete` on so the old text does not linger in the `-wal` file or free pages, and re-embeds the rewritten rows afterwards (the new vectors hold no secret text); the report says whether that purge completed, and when another process (MCP server, `serve`, `git-sync auto`) kept the database busy it tells you to stop them and rerun `scrub`. Scrub uses the tier-1 rules even when `[redaction] enabled = false`. `--project` with a name that matches no stored rows fails with "project not found"
- `cortexmem scrub --ids 12,session:3` applies tier 1 and tier 2 to just those observations (every scanned field), their unpushed sync payloads and the sessions' summary and directory, and drops concepts that repeat a flagged value; `--dry-run` prints each match redacted and as the original text with the value partly masked, and unknown ids are listed as not found
- Scrub sends the clean text to peers: rows git-sync already published are republished as a newer revision, retired rows as tombstones, and rows the cloud already acknowledged get an `upsert` mutation with the scrubbed revision (a retired row gets its tombstone), queued in the same transaction as the scrub; cloud pull now also applies `update` mutations, so `mem_update` edits reach cloud peers too
- Scrub cannot reach copies outside this database: secrets already pushed by git-sync stay in older chunks and the sync repo's history, and the cloud server's mutation log keeps the earlier payloads, so rotate them, rewrite the sync remote's history (`git filter-repo`) and purge the cloud copy
- `[redaction] enabled` / `extra_patterns` (tier 1) and `[detection] extra_patterns` (tier 2) in `config.toml`; with `enabled = false` nothing is redacted at save time and the gates still scan with every rule
- A broken security config is never silent: an unparsable `config.toml` or a `[redaction]` / `[detection]` `extra_patterns` regex that does not compile makes CLI commands that open the database (`save`, `export`, `import`, `scrub`, `secrets`, `auto-tag`, `git-sync run` / `status` / `auto`, `serve`, `cloud sync`, ...) print the offending pattern to stderr and exit non-zero without changing anything; `cortexmem doctor` still runs and reports it as a failed `Config` check; the MCP server logs it at error level and keeps running with the valid patterns. Warnings and errors are now printed to stderr by default (`RUST_LOG` defaults to `warn`), so the embedding-model mismatch warning, skipped unreadable git-sync chunks and similar messages are visible without extra setup

**Export, git-sync and cloud-push secret gate**
- `export` refuses to write when the gate flags rows unless they are allowed or `--allow-secrets` is passed; git-sync runs the same scan before any network or git operation; `cloud sync` refuses to push unacked mutations whose payloads are flagged
- `export` writes the file with mode 0600, and `git-sync init` masks credentials in the printed remote URL
- The gates scan every field scrub can clean: observation title, content, `type`, `scope`, `topic_key`, concepts, facts and files, and session summaries and directories

**HTTP API (`serve`)**
- Every route except `/health` requires `Authorization: Bearer <token>` (the scheme is matched case-insensitively); the token is generated on first `serve` and stored as `http.token` (mode 0600) next to the database, and only printed with `--show-token`
- CORS is closed by default; allowed origins come from `--cors-origin` (repeatable) or `[http] cors_origins` in `config.toml`
- Binding to a non-loopback `--host` is refused unless `--allow-remote` is passed

**Supply chain and installers**
- The npm package is now `@pablocalofatti/cortexmem` (the unscoped `cortexmem` package on npm belongs to someone else); it is published with `--access public --provenance` and its version is synced from `Cargo.toml` in CI
- Releases publish a `SHA256SUMS` asset; `install.sh` and the npm installer verify the downloaded archive against it and refuse to install on a mismatch or a missing entry
- Both installers only follow redirects to `github.com`, `objects.githubusercontent.com` and `release-assets.githubusercontent.com` over HTTPS
- `install.sh` no longer edits shell rc files unless `--modify-path` is passed
- Every GitHub Action is pinned to a full commit SHA; `claude-code-action` moved from `@beta` to v1 and no longer gets `id-token: write`; `@claude` comments only trigger it for owners, members and collaborators, with the same tool allowlist as the review step; Dependabot watches Cargo, GitHub Actions and the Docker base images

### Added

- `export` filters: repeatable `--project`, `--type`, `--exclude-ids`, `--exclude-file`, `--since-id`, `--since`, `--scope` (`project` or `global`, the scopes the memory protocol writes; any other stored scope matches verbatim), `--topic-prefix`; the header records `max_id` (the high-water mark at export time) and the applied filters, so `--since-id` picks up new rows (in-place updates and deletes of older ids are not included)
- Project canonicalization: worktrees resolve to their main repository (`git rev-parse --git-common-dir`), `[projects.aliases]` with `*`/`?` globs, `cortexmem project list`, `cortexmem project detect` (used by the session-start hook) and `cortexmem project merge <from> <to> [--dry-run] [--yes]` (one transaction, retires shadowed topic-key rows; `--dry-run` prints the counts and rolls back)
- `cortexmem reindex --missing` embeds only rows without vectors
- `ort-load-dynamic` cargo feature that loads ONNX Runtime at runtime (`ORT_DYLIB_PATH` or the system `libonnxruntime`), used for the Intel macOS build
- `release-dry-run` PR workflow that builds the release matrix, generates and verifies `SHA256SUMS` and runs `npm pack --dry-run` whenever `Cargo.lock`, `Cargo.toml`, workflows, `npm/` or `scripts/` change

### Changed

**Export and import**
- `export` writes `format_version` and `schema_version`; it still carries soft-deleted rows (tombstones) so `import --replace` followed by git-sync cannot bring deleted memories back, and `--exclude-deleted` leaves them out and marks the export partial
- `scrub`, `project merge` and `import --replace` fail with a hint to pass `--yes` when stdin is not a terminal, instead of `IO error: not a terminal`; `project merge --dry-run` says "Would merge" and `import --dry-run --replace` says the existing data would be replaced and `project list` / `project merge` include projects that only have prompts
- `import` validates the header, tier and `content_hash`, redacts incoming rows, round-trips sessions with dedupe and id remapping, runs in one transaction, supports `--dry-run`, and embeds imported rows (or queues them for `reindex --missing`); `--replace` also clears vectors, search feedback and git-sync state (imported chunk ids, published revisions and checkpoints, so the next git-sync re-imports every chunk) and refuses partial exports unless `--force`; `--yes` skips the replace prompt, `--force` / `--yes` require `--replace`, and `--yes` cannot be combined with `--dry-run` (same rule as `scrub`); `export --since` compares timestamps with `datetime()`; v1.4.0 exports still import
- `import` (without git-sync) applies the same revision ordering to topic-key rows: an incoming row whose topic key already has a live row here replaces it only when it is a newer revision, instead of adding a second live row with the same key
- The MCP server canonicalizes project names through the configured aliases

**Embedding model**
- CLI, MCP, HTTP `serve` and TUI share one constructor, so every entrypoint embeds with the model from `config.toml`; `model status` / `model download` report the configured model
- Schema v5 records the embedding model and dimension in `meta`; on a mismatch with the config the server warns, refuses vector writes and skips vector search until a full `reindex`, re-checking on every write and search. A stored model name with no vectors behind it (written by v1.4.0 on every start) is replaced by the configured one instead of reporting a mismatch, and while the model mismatches `stats`, `git-sync run` and `import` point to a full `reindex` rather than `reindex --missing`
- Full `reindex` is atomic: the new vectors are built first and swapped in one transaction, so a failed model download leaves the old vectors intact, and a run that embeds nothing keeps them too
- A save that cannot be embedded (model unavailable or mismatched) flags the row for `reindex --missing`
- Import, scrub, `project merge` and the vector swap take the write lock up front (`BEGIN IMMEDIATE`), so they wait for a concurrent MCP writer instead of failing with `SQLITE_BUSY`

**git-sync**
- Each sync pulls and imports first, then publishes live rows added or changed since the last sync checkpoint (id cursor plus timestamp per project) whose content is not yet in any chunk, then pushes; a clone behind the remote no longer fails the cycle, and a chunk left unpushed by a failed push is pushed on the next sync
- Edited memories (topic-key upserts and in-place edits, including title/concepts/facts-only updates and reverts to earlier content) are published again; publish dedup compares a revision fingerprint instead of the content hash alone; on import a newer revision replaces the local row with the same `origin_id`, else the same topic key, else (without a topic key) the same content, before content-hash dedup runs (higher `revision_count` wins, then `updated_at`), an older one is skipped
- Schema v6 adds `origin_id`, a stable row identity carried in chunks, exports and cloud payloads, so a content edit of a row without a topic key replaces that row on other clones instead of leaving a stale copy; existing rows and rows from v1.4.0 peers get their `content_hash` as `origin_id`
- Content-hash dedup on import is scoped to the incoming row's project; for git-sync and cloud pull a locally soft-deleted row with the same content in that project still blocks re-import. File `import` dedups a live row against live rows only, and a row never counts as already present because of another row written by the same file, so a memory deleted and later saved again with the same text, and several tombstones with the same text, all survive `export` + `import --replace` (and a merge import into an empty database); an older export still cannot bring back a row deleted here (same `origin_id`); a merge import updates an edited row with the same `origin_id` in place instead of adding a second copy
- `project merge` and topic-key conflict resolution compare timestamps with `datetime()`, so v1.4.0 rows with RFC 3339 timestamps are ordered correctly
- `project merge` resets the target project's git-sync checkpoint so the moved rows are published on the next sync; `import` and cloud pull queue every row they update in place (`git_sync_pending`, schema v9; v10 adds a per-entry `seq`), so the next git-sync cycle publishes that newer revision even when it carries an older `updated_at`, even if a concurrent cycle writes back an older checkpoint, and even if the row is queued again while a cycle is running
- Reading a memory (`mem_get`, search hits) no longer moves `updated_at`; schema v11 adds a local `last_accessed_at` for decay and search recency instead. `updated_at` is the last-writer-wins clock for git-sync, cloud pull and import, so a read on one clone could make two same-revision edits diverge for good, or bring back a row that another machine had deleted when an export taken after the read was imported
- `git-sync init --path` is remembered, so `run`, `status` and `auto` use that directory
- A pulled chunk's rows and its chunk id are recorded in one transaction; imported timestamps are normalized to `YYYY-MM-DD HH:MM:SS`
- `git-sync init --repo` refuses URLs that start with `-`, and git runs without inherited `GIT_DIR` / `GIT_WORK_TREE`
- `stats` and `git-sync run` say how many rows still need `reindex --missing`
- `git-sync auto` keeps running when a cycle fails, whether opening the database or the sync itself: the error goes to stderr and the next attempt waits twice as long per consecutive failure (capped at one hour, or the interval when that is longer), resetting after a success; `--interval` must be at least 1 second
- `git-sync status` takes `--project`, like `run` and `auto`, and reports that project's checkpoint (default: the detected project) and the error of the last failed `run` or `auto` cycle (secrets masked with the built-in rules and `extra_patterns`, also when `enabled = false`)
- Schema v7 remembers published revision fingerprints, so each sync parses only chunk files it has not imported yet (the first sync after upgrading indexes the existing chunks once) and its cost follows new chunks rather than the repository history; rows imported in a sync are never published back, even when this machine's redaction rewrote them (no echo between peers with different `extra_patterns`)
- Synced session directories shorten the home directory to `~`; chunks still carry the host name and git `user.email`
- A symlinked `chunks/` or `chunks/<project>` directory makes git-sync refuse to run, and symlinked chunk files are skipped
- Pulled chunks only import rows for the project they are filed under; rows dated more than 5 minutes in the future are imported with `updated_at` clamped to now; an unreadable chunk file is skipped with a warning instead of failing the sync; a synced row (git-sync or cloud pull) with a tier this version does not know is imported as `buffer` with a warning instead of being dropped for good (file `import` still rejects it in the report)
- Project names are validated before any path join, and only the written chunk file is staged and committed. Upgrade note: v1.4.0 accepted any directory name, so a project whose name has spaces or non-ASCII characters now stops git-sync with an error until you rename it (`cortexmem project merge`) or map it with `[projects.aliases]`; its old `chunks/<name>/` directory is no longer read
- Deletions are still not propagated (only scrub retirements are, see above), but a pulled edit of a row deleted here is skipped unless it was made after the delete; two rows sharing a migrated `origin_id` are told apart by their topic key, and a remote topic row whose content matches a different local topic is imported
- A full `reindex` keeps the `reindex --missing` flag when a row saved while it ran is left without a vector
- `origin_id` is backfilled once (recorded in `meta`), not on every open; rows an older binary writes later read back with their `content_hash` as `origin_id`, and a busy database defers the backfill with a warning instead of failing the open
- When `scrub` rewrites a secret inside a `topic_key`, peers rename their row in place (a strictly newer revision of an origin that names exactly one live row there), and a row scrub retires because its redacted key collides is published as a tombstone with a bumped revision, so peers retire their copy too
- Known limits: legacy v1.4.0 full-dump chunks without `origin_id` that hold two snapshots of an edited row without a topic key import both snapshots on a fresh machine
- `git-sync run/status/auto --project` and `scrub --project` resolve `[projects.aliases]` like `export` and the MCP server (`scrub --project` also covers rows still stored under an alias name, as `export --project` does); `project merge` warns when the target name is not valid for git-sync and says so without prompting when the source project does not exist
- Schema migrations take the write lock and re-check the version, so two processes upgrading the same database at once no longer fail

**Release pipeline**
- Every `cargo build` / `cargo install` uses `--locked`
- `x86_64-apple-darwin` has no prebuilt ONNX Runtime, so it is built with `ort-load-dynamic` as an optional target: the release no longer depends on it and ships without `cortexmem-darwin-x64.tar.gz` if it fails
- Each release binary is smoke-tested with `--version` (aarch64 Linux under QEMU, Intel macOS under Rosetta)
- The release checks that the tag matches the `Cargo.toml` version
- The Homebrew tap dispatch sends each archive's sha256, fails when a required platform is missing from `SHA256SUMS`, leaves out the optional darwin-x64 fields when that archive was not built, and is skipped with a warning when `HOMEBREW_TAP_TOKEN` is not configured
- The release-notes output uses a random heredoc delimiter
- CI and release builds use a pinned Rust toolchain (`RUST_TOOLCHAIN: 1.93.0` in `ci.yml` and `build-release.yml`) instead of whatever `stable` is current, and the Docker image pins `rust:1.93.0-slim-bookworm` and `debian:bookworm-slim` by `@sha256` digest (Dependabot's docker ecosystem bumps them)
- Release tarballs get GitHub artifact attestations (`actions/attest-build-provenance`); `install.sh` and the npm installer run `gh attestation verify` when the GitHub CLI is installed and logged in pinned to the `release.yml` workflow (`--signer-workflow`), and refuse a tarball that fails it, otherwise they warn that only the checksum was verified (`CORTEXMEM_SKIP_ATTESTATION=1` skips the check for older releases). Remaining limit: `publish-npm` still authenticates with the long-lived `NPM_TOKEN` alongside `--provenance`

## [1.4.0] - 2026-03-09

### Added

**Multi-Model Embedding Support**
- Configurable embedding model via `~/.config/cortexmem/config.toml`
- Supported models: AllMiniLML6V2 (default), BGESmallENV15, AllMiniLML12V2
- `cortexmem reindex` command drops all vectors and re-embeds with configured model
- Model name stored in meta table; `doctor` detects config-vs-DB mismatch

**Auto-Tagging**
- TF-IDF keyword extraction fills `concepts` when not provided by agent
- Declarative sentence extraction fills `facts` when not provided
- `cortexmem auto-tag` batch command backfills existing observations
- Stop word removal + simple suffix stemming for quality keywords

**Relevance Learning**
- Search feedback table tracks search→access signals (schema v4)
- `mem_get` after `mem_search` records implicit feedback
- Feedback boost in search ranking: `1.0 + 0.1 * feedback_count` (capped at 2.0)

**Configuration**
- New `~/.config/cortexmem/config.toml` for persistent settings
- `toml = "0.8"` dependency for config parsing

### Changed
- Schema version bumped from 3 to 4 (additive — existing data untouched)
- Search ranking now includes feedback factor alongside recency and access boosts
- Doctor command checks for embedding model mismatch

## [1.3.0] - 2026-03-09

### Added

**Distribution & Installation**
- Homebrew formula support via `pablocalofatti/tap/cortexmem` tap
- npm/npx wrapper (`npm install -g cortexmem`) with platform-specific binary download
- Shell installer (`curl -fsSL .../install.sh | sh`) with platform detection, curl/wget fallback, PATH setup
- Docker image (`ghcr.io/pablocalofatti/cortexmem`) for cloud server deployment
- Multi-stage Dockerfile: `rust:1.83-slim` builder → `debian:bookworm-slim` runtime

**Diagnostics (`cortexmem doctor`)**
- 9 diagnostic checks: database, schema, embedding model, FTS5 index, vector index, MCP config, cloud sync, git sync
- `--fix` flag (placeholder for future auto-repair; prints guidance for now)
- Formatted output with OK/WARN/FAIL status per check

**Setup wizard improvements**
- Auto-detection of installed agents before prompting
- Post-setup verification (runs `cortexmem --version` to confirm binary)
- Added Zed and Cline agent support (now 8 agents total)

**Release workflow**
- Added darwin-x64 target to build matrix (4 targets total)
- npm publish step syncing version from git tag
- Docker build and push to GHCR with version + latest tags
- Homebrew tap update trigger via repository dispatch

### Changed
- `docker-compose.yml` updated to use published GHCR image instead of local build
- Setup wizard `config_path()` and `ALL_AGENTS` are now public for doctor command reuse
- Test suite at 112 integration tests

## [1.2.0] - 2026-03-09

### Added

**Cloud Sync (`--features cloud`)**
- PostgreSQL-backed cloud server with Axum for multi-machine memory sharing
- User authentication with Argon2 password hashing and JWT tokens
- API key authentication for programmatic access
- Project enrollment and per-project sync boundaries
- Push/pull sync endpoints with server-side conflict resolution
- Acknowledgment-based sync protocol ensuring at-least-once delivery
- Client-side sync engine (`cortexmem cloud push` / `cortexmem cloud pull`)
- 10 CLI subcommands under `cortexmem cloud`: `serve`, `register`, `login`, `create-api-key`, `enroll`, `push`, `pull`, `auto-sync`, `status`, `set-server`
- All cloud dependencies behind `cloud` feature flag — zero overhead when unused
- Mutation capture table for tracking local changes between syncs

**Interactive TUI (`cortexmem tui`)**
- Full terminal UI dashboard built with ratatui 0.29 and crossterm 0.28
- 7 screens: Dashboard, Search Input, Search Results, Observation Detail, Timeline, Sessions List, Session Detail
- Catppuccin Mocha color theme with 11 palette constants
- Screen stack navigation with push/pop (Esc to go back)
- Dashboard shows memory statistics: total count, by-tier breakdown, by-type breakdown
- Search with live text input, cursor movement (Left/Right/Home/End), and navigable results
- Observation detail view with scrollable content showing all fields
- Timeline view for chronological exploration around a target observation
- Sessions list and detail views for browsing session history
- Vim-style keybindings (j/k) alongside arrow keys throughout

**Git Sync (`cortexmem git-sync`)**
- Git-based team sync for sharing memories without a cloud server
- Chunk-based JSON export/import with content-hash dedup on import
- 4 CLI subcommands: `init`, `run`, `status`, `auto`
- `git-sync init` — initialize a sync repo (clone remote or init local)
- `git-sync run` — single sync cycle: export, commit/push, pull, import
- `git-sync status` — show sync state (last pushed/pulled seq, errors)
- `git-sync auto` — run sync on a fixed interval (default 300s)
- Sync state tracking in `sync_state` SQLite table

**Cloud integration tests**
- 4 integration tests for cloud auth: password hash/verify, JWT create/verify, invalid JWT rejection, wrong-secret rejection
- CI workflow updated with cloud feature lint and test steps

### Changed
- Test suite expanded with cloud auth integration tests
- CI pipeline now validates cloud feature compilation separately

## [1.1.0] - 2026-03-09

### Added

**HTTP API (`cortexmem serve`)**
- Full REST API via axum 0.8 on port 7437 (localhost-only)
- 16 endpoints: health, CRUD observations, sessions, search, context, timeline, stats, compact, prompts
- CORS enabled via tower-http for local dev tool integrations
- All handlers share `CortexMemServer.call_*()` — zero logic duplication with MCP and CLI

**User prompt storage (`mem_save_prompt`)**
- New `user_prompts` table with FTS5 search (schema v2, additive migration)
- `mem_save_prompt` MCP tool — stores user prompts separately from observations
- `mem_recent_prompts` MCP tool — retrieve recent prompts by project
- `mem_context` enriched — now includes recent prompts alongside observations
- CLI: `cortexmem save-prompt` and `cortexmem recent-prompts` commands

**Hard delete**
- `mem_delete` now accepts `hard=true` for permanent removal
- Hard delete removes from observations, FTS5 index, and vector store
- CLI: `cortexmem delete <id> --hard`

**Cross-platform release binaries**
- Matrix build for 4 targets: darwin-arm64, darwin-x64, linux-arm64, linux-x64
- Archives uploaded as GitHub release assets

**SKILL.md improvements**
- Progressive disclosure enforcement — mandatory `mem_get` after `mem_search`
- Topic key naming conventions with 9 family prefixes
- Workflow state persistence pattern for multi-agent orchestrators

### Changed
- Schema version bumped from 1 to 2 (additive — existing data untouched)
- MCP tool count increased from 14 to 16
- Test suite expanded from 71 to 107 integration tests

## [1.0.0] - 2026-03-09

### Fixed
- **Embedding model mismatch** — switched from NomicEmbedTextV15 (768-dim) to AllMiniLML6V2 (384-dim) matching the sqlite-vec schema
- **Silent search failures** — `call_search` now logs errors instead of swallowing them via `unwrap_or_default()`
- **MCP server startup** — added `CORTEXMEM_DB` env var to override database path for environments where default path is inaccessible

### Added

**Auto-download embedding model**
- Model downloads automatically on first `mem_save` or `mem_search` call — no manual step needed
- MCP Server Setup guide in README with `claude mcp add` command, env vars, and troubleshooting

**Setup wizard**
- Interactive `cortexmem setup` command using `dialoguer` for multi-agent configuration
- Supports 6 AI agents: Claude Code, Cursor, Windsurf, Cline, Roo Code, Continue
- Writes agent-specific MCP JSON config automatically
- For Claude Code: installs Memory Protocol skill, session hooks, and compaction recovery scripts

**Export / Import**
- `cortexmem export` — dump all sessions and observations to JSON, with optional `--project` filter
- `cortexmem import <file>` — merge mode (default) skips duplicates by content hash
- `cortexmem import <file> --replace` — replace mode wipes existing data with confirmation prompt

**Improved topic suggestions**
- `mem_suggest_topic` generates deterministic `{family}/{slug}` topic keys from observation type and title
- Returns existing keys from the same family for consistency

**Database layer**
- SQLite-backed persistent storage using `rusqlite` with bundled SQLite
- Schema for observations table with tier, topic key, scope, access/revision counts, and timestamps
- WAL mode for concurrent read access
- Parameterized queries only — no SQL interpolation

**Full-text search (FTS5)**
- FTS5 virtual table for keyword-based memory search with BM25 ranking
- Porter stemming + unicode61 tokenizer
- Project-scoped search filtering

**Embedding layer**
- Local embedding generation via `fastembed` (all-MiniLM-L6-v2, 384 dimensions)
- No API keys or network access required for inference
- Model download on first use, graceful degradation to FTS5-only if unavailable

**Vector search**
- `sqlite-vec` extension for native vector similarity search inside SQLite
- Cosine similarity KNN ranking for semantic queries
- Embedding vectors stored alongside observations for zero-latency retrieval

**Hybrid search with RRF**
- Reciprocal Rank Fusion (k=60) combining FTS5 BM25 scores and vector similarity
- Recency boost and access frequency weighting
- Unified ranked result list via `mem_search`

**Memory lifecycle**
- 3-tier memory system: `buffer` → `working` → `core`
- SHA-256 content hashing for exact-duplicate detection on `mem_save`
- Topic key upsert — saving with the same `topic_key` updates the existing observation
- Automatic decay scoring based on access count, revision count, and age
- `mem_compact` to promote, archive, or soft-delete observations based on tier rules

**MCP server with 14 tools**
- `mem_save` — save an observation with dedup (content hash + topic key upsert)
- `mem_update` — update fields of an existing observation by ID
- `mem_search` — hybrid FTS5 + vector search with RRF fusion
- `mem_get` — get full observation detail by ID or batch IDs
- `mem_timeline` — chronological context around a target observation
- `mem_context` — recent observations for context recovery at session start
- `mem_suggest_topic` — generate topic keys and find existing matches
- `mem_session_start` — start a session, returns recent context
- `mem_session_end` — end session with optional summary, triggers decay
- `mem_session_summary` — persist a compaction summary mid-session
- `mem_delete` — soft-delete an observation (recoverable)
- `mem_stats` — memory statistics by type and tier
- `mem_compact` — run decay cycle (promote/archive)
- `mem_model` — check or download the embedding model

**CLI**
- `cortexmem mcp` — launch the MCP stdio server
- `cortexmem save` — save an observation from the command line
- `cortexmem search` — hybrid search with type and project filters
- `cortexmem get <id>` — retrieve full observation by ID
- `cortexmem stats` — print memory statistics
- `cortexmem compact` — run memory compaction manually
- `cortexmem model download` — download the embedding model
- `cortexmem model status` — check embedding model status
- `cortexmem export` — export memories to JSON
- `cortexmem import` — import memories from JSON
- `cortexmem setup` — interactive setup wizard

**Claude Code plugin**
- Session hooks (`hooks.json`) for automatic `mem_session_start` and `mem_session_end`
- Compaction recovery script to save context before context window compaction
- Memory Protocol skill (SKILL.md) with full 14-tool reference and usage patterns

**CI / CD**
- `cargo fmt --check` + `cargo clippy -D warnings` + `cargo test` on every PR
- PR gate to block external contributors
- Claude Code Review workflow using `anthropics/claude-code-action` with OAuth token
- Automated release workflow for cross-platform binary publishing

**Testing**
- 71 integration tests covering all MCP tools, search, lifecycle, dedup, export/import
- 2 unit tests for embedding pipeline
- `Database::open_in_memory()` for all DB tests — no temp files

[Unreleased]: https://github.com/pablocalofatti/cortexmem/compare/v1.4.1...HEAD
[1.4.1]: https://github.com/pablocalofatti/cortexmem/compare/v1.4.0...v1.4.1
[1.4.0]: https://github.com/pablocalofatti/cortexmem/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/pablocalofatti/cortexmem/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/pablocalofatti/cortexmem/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/pablocalofatti/cortexmem/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/pablocalofatti/cortexmem/releases/tag/v1.0.0
