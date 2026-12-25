# AGENTS.md

Behavioral guidelines for AI coding agents working in this repository.

## 1. Think Before Coding

Do not assume. Do not hide confusion. Surface tradeoffs.

Before implementing:
- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them. Do not pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what is confusing. Ask.

## 2. Simplicity First

Minimum code that solves the problem. Nothing speculative.

- No features beyond what was asked.
- No abstractions for single-use code.
- No flexibility or configurability that was not requested.
- If you write 200 lines and it could be 50, rewrite it.

## 3. Surgical Changes

Touch only what you must. Clean up only your own mess.

- Do not improve adjacent code, comments, or formatting outside your task.
- Match existing style even if you would write it differently.
- Remove imports, variables, or functions that your changes made unused.

## 4. Goal-Driven Execution

Define verifiable success criteria and loop until every check passes.

## 5. Destructive Actions Need Explicit Instruction

Do not run `git commit`, `git push`, `git rebase`, `git reset --hard`,
`git clean`, or branch/file deletions without explicit instruction.

---

## Project Commands

- Toolchain: `mise install` (pinned in `.mise.toml`; first checkout needs `mise trust`)
- Hub (Rust, run in `hub/`):
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test --all-targets --locked`
  - `cargo build --release --locked`
- WebExtension (TypeScript + WXT, run in `extensions/webext/`):
  - `pnpm install --frozen-lockfile`
  - `pnpm typecheck`
  - `pnpm test`
  - `pnpm build`

## Invariants

- **Permissions stay minimal:** `extensions/webext` requests only `bookmarks`,
  `storage`, `alarms`, and `notifications` in `0.1.0`. Future capabilities go
  behind MV3 `optional_permissions`.
- **No remote code execution:** incoming MCP calls must dispatch strictly into
  a static, bundled, schema-validated handler table inside the extension.
- **Strict lease enforcement:** timed unlock leases (`1m`, `5m`, `10m`, `30m`,
  `1h`) must persist `unlockExpiresAt` in `storage.local` and verify
  `Date.now() < unlockExpiresAt` synchronously on every tool call.
- **Cross-language protocol parity:** changes to wire types, target
  normalization, or bookmark schemas must update `protocol/fixtures/` and pass
  both `hub/` (`cargo test`) and `extensions/webext/` (`pnpm test`).
- **Health check contract:** keep `GET /healthz` returning HTTP 200 JSON with
  `{"status":"ok",...}`; Docker `HEALTHCHECK` depends on it.
- **Tests bind ephemeral ports or test the router in-process:** do not call
  process-wide signal handlers from unit tests.

## AI Artifacts

Do not commit scratch notes, plans, drafts, or transcripts to the repository.
Do not reference local scratch paths in committed files.
