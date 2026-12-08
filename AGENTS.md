## Project Map

FaceRecog is a greenfield rewrite of legacy SeekU into a self-hosted Rust monolith (`axum`, `ort`, `sqlx`) serving a React + TypeScript SPA, backed by PostgreSQL + `pgvector` and Caddy LAN HTTPS in Docker Compose. See `docs/stack.md` and `docs/adr/` for the chosen layers and rationale.

The Rust backend crate lives at the repository root (`src/`, `migrations/`, `tests/`), the React + TypeScript SPA lives in `web/`, and the container stack lives in `compose.yaml`.

- Planning docs live at `GLOSSARY.md` and under `docs/` (indexed in `## Agent skills` below).
- `legacy/` is a read-only git submodule of legacy SeekU kept strictly as historical evidence. Never edit it, and never build migrations from legacy SQL Server tables or `DataSet/` photos (`NFR-009`).

## Commands

Worktree environment setup (run inside a linked worktree, also configured as the T3 Code `Setup Worktree` script):

- `bash scripts/setup-worktree.sh`: creates or reuses a disposable per-worktree `pgvector/pgvector:0.8.7-pg18` Docker container on an isolated localhost port, enables `vector` in `facerecog_dev` and `facerecog_test`, writes worktree-local `DATABASE_URL`, `TEST_DATABASE_URL`, `APP_PORT`, and `WEB_PORT` into `.env`, and installs SPA dependencies when present.
- `bash scripts/prune-worktree-envs.sh [--drop|--current|--all]`: lists or removes disposable worktree PostgreSQL containers after worktrees are deleted.

Rust backend (repository root; tests need PostgreSQL + `pgvector` at `TEST_DATABASE_URL` from the environment or `.env`, and create and drop a throwaway database per test):

- `cargo fmt --all -- --check`: checks formatting.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: lints with warnings as errors.
- `cargo test --workspace --locked`: runs unit and integration tests.
- `cargo run -- migrate`: applies pending `sqlx` migrations from `migrations/` to `DATABASE_URL` and exits.
- `cargo run` (or `cargo run -- serve`): applies migrations, then serves `/health`, `/healthz`, `/api/*`, and the built SPA from `WEB_DIST_DIR` (default `web/dist`) on `BIND_ADDR`.
- `cargo run -- admin bootstrap --username <name> --display-name "<name>"` (or `facerecog admin bootstrap ...` in the container): creates the first `Admin` `Operator` once, applying migrations first, and refuses if any `Admin` exists. It reads the password from `FACERECOG_BOOTSTRAP_PASSWORD`, else one line of piped stdin, else a hidden prompt, never from a flag. There is no web setup route.
- Session cookies are `Secure` by default. Set `COOKIE_SECURE=false` only for local plain-HTTP development.
- `cargo run -- models download [--models-dir <dir>]` (or `facerecog models download`): fetches the pinned `YuNet 2023mar`, `AuraFace glintr100`, and `facenox` ONNX weights into `MODELS_DIR` (default `models`), verifies size and SHA-256 atomically, and skips already-verified files. Needs no database; see `MODELS.md`.

React + TypeScript SPA (run inside `web/`, `pnpm` version pinned by `packageManager`):

- `pnpm install --frozen-lockfile`: installs dependencies.
- `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`: CI checks. The build writes `web/dist`.
- `pnpm dev`: serves the SPA on `WEB_PORT` and proxies `/api` and `/health` to the backend on `APP_PORT`.

Container stack (Rancher Desktop or Podman Desktop on Windows 11; Docker Engine on Linux/macOS):

- `docker compose --env-file .env.example -f compose.yaml config --quiet`: validates the Compose file (CI).
- `cp .env.example .env`, set `POSTGRES_PASSWORD`, then `docker compose up -d --build`: builds the `facerecog` image and starts it with PostgreSQL + `pgvector`. The server applies migrations on startup.
- `docker compose down` stops the stack. Add `-v` to also delete the database volume.
- In a linked worktree, the disposable container already binds `POSTGRES_PORT`. Run the full stack with a separate env file and project name, for example `docker compose -p facerecog-check --env-file <file> up -d --build`, with different `POSTGRES_PORT` and `APP_PORT` values.

## Scope and Checks

- Align changes with `GLOSSARY.md`, `docs/stack.md`, `docs/adr/`, `docs/process/`, and `docs/requirements/`: use canonical glossary terms (`Person`, `Operator`, `Kiosk`, `Attendance Record`, `Consent Record`, `Scan Event`, `Audit Log`) instead of `_Avoid_` synonyms, and ask the user before adding or replacing a stack layer.
- Keep every runtime, build, and UI dependency free of paid commercial tiers for public schools (for example, Apache-2.0 Rancher Desktop or Podman Desktop rather than Docker Desktop; see `ADR 0004` and `ADR 0005`).
- Keep ONNX model weights out of Git (`ADR 0003`). Fetch them at setup time via `facerecog models download` and record license and provenance caveats in `MODELS.md`.
- Preserve RA 10173 privacy and audit boundaries (`NFR-003` to `NFR-005`): store `vector(512)` embeddings only in PostgreSQL `pgvector` behind an active `Consent Record` (with Guardian Consent under age 18); keep offline browser `IndexedDB` zero-PII (no cached roster, names, photos, `LRN`, or embeddings); keep `Scan Events` free of raw camera snapshots by default; keep `Audit Log` append-only.
- Target CPU-only commodity hardware with post-lock recognition latency at or under 500 ms p95 across 4 concurrent Kiosks (`NFR-008`).
- For docs-only changes, verify relative links resolve, glossary terms match `GLOSSARY.md`, and requirement IDs (`BR-NNN`, `FR-NNN`, `NFR-NNN`) stay consistent.
- Once code exists, run format, lint, typecheck, and tests for every touched package before committing or opening a PR, and include covered requirement IDs in test names.

## Private Data

- Keep private data out of the repository and GitHub across code, tests, fixtures, docs, comments, commit messages, PR and issue text, and review replies.
- Treat any data about a real person, device, or network as private: names, email addresses, usernames, host names, domains, IP addresses, local paths, device names, tokens, and recorded content.
- When a value looks private (such as a local path or domain from the user's machine), treat it as private. Never copy values from local configuration, logs, traces, or command output into a commit.
- Use reserved values in examples and tests: `example.com`, `user@example.com`, `192.0.2.0/24`, `198.51.100.0/24`, and `/home/user`.
- Search the diff and commit message for private data before committing or pushing.
- If private data is already on GitHub, stop and tell the user. Never rewrite pushed history without approval.

## Writing

Apply these human-readable output rules across all replies, summaries, questions, commit messages, PRs, issues, and docs:

- Write in plain spoken English, the way a clear colleague explains something. State the concrete point directly and skip filler framing ("at its core", "the key insight", "TL;DR"), importance flags, and tidy closers.
- Use normal sentence case. Prefer periods over long comma chains, keep each sentence to one or two commas, and split sentences when clauses pile up.
- Separate clauses with periods, commas, colons, or parentheses. Never use em dashes (U+2014).
- Give each concept one name and keep it, matching `GLOSSARY.md` for domain terms.
- Format chat replies, reports, and choices for narrow panes (such as T3 Code's center pane): use short scannable bullets or `Option A` / `Option B` blocks instead of wide Markdown tables. Keep any chat table to at most three short columns with no paragraph cells.
- Translate code facts into plain English in user questions and chat summaries. Keep raw `file:line` citations, database table or column names, and internal step or gap IDs (`T1`, `E12`, `G1`) in written repo docs or a compact appendix.
- Ask one open decision per numbered question (2 to 4 lines) with a clear recommended answer and a one-sentence reason. Group settled items into a short quick-confirmations list separate from open questions.

## Git and Pull Requests

- Target `dev` (default branch) for feature and chore pull requests; reserve `main` for release promotions from `dev`.
- Use Conventional Commits without gitmoji, for example `feat(kiosk): add stability lock timer`.
- Name branches `username/feat/short-name`.
- Rebase when pulling.
- Keep `Co-authored-by` for real people only. For an agent or model, add an `Assisted-by: <harness>:<model>` trailer to the commit body instead.
- In any PR or issue written by an agent, include the user's request, the scenario, and the harness and model.
- Use the `pr` skill to create, open, publish, or update pull requests. It covers proof-backed descriptions, validation reporting, visual evidence, and review follow-up.

## Agent skills

### Issue tracker

Issues, specs, and tickets live in Jira through T3 Code's issue tools. See `docs/agents/issue-tracker.md`.

### Triage labels

Default triage labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`), no overrides. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the root and ADRs in `docs/adr/`. See `docs/agents/domain.md`.

### Requirements

`docs/requirements/<area>.md` and `docs/requirements/trace.md`, IDs `BR-NNN`/`FR-NNN`/`NFR-NNN`, legacy SeekU submodule at `legacy/` (`6cd8cb2d85cffd09b41c645304fdb8151af95f86`). See `docs/agents/requirements.md`.

### Process maps

`docs/process/<process>.md`. See `docs/agents/process.md`.

### Tech stack

`docs/stack.md` with ADRs in `docs/adr/`. See `docs/agents/stack.md`.
