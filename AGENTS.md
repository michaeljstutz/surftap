# AGENTS.md

Behavioral guidelines for AI coding agents working in this repository.

## 1. Think Before Coding
Don't assume. Don't hide confusion. Surface tradeoffs.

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
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

Ask yourself: Would a senior engineer say this is overcomplicated? If yes, simplify.

## 3. Surgical Changes
Touch only what you must. Clean up only your own mess.

When editing existing code:
- Do not improve adjacent code, comments, or formatting.
- Do not refactor things that are not broken.
- Match existing style, even if you would do it differently.
- If you notice unrelated dead code, mention it. Do not delete it.

When your changes create orphans:
- Remove imports, variables, or functions that YOUR changes made unused.
- Do not remove pre-existing dead code unless asked.

The test: Every changed line should trace directly to the user's request.

## 4. Goal-Driven Execution
Define success criteria. Loop until verified.

Transform tasks into verifiable goals:
- "Add validation" becomes "Write tests for invalid inputs, then make them pass"
- "Fix the bug" becomes "Write a test that reproduces it, then make it pass"
- "Refactor X" becomes "Ensure tests pass before and after"

For multi-step tasks, state a brief plan:
1. [Step] -> verify: [check]
2. [Step] -> verify: [check]
3. [Step] -> verify: [check]

Strong success criteria let you loop independently. Weak criteria require constant clarification.

## 5. Destructive Actions Need Explicit Instruction
Don't mutate state outside the working tree without being told to.

- Includes `git commit`, `git push`, `git rebase`, `git reset --hard`, `git clean`, branch or file deletion, and dependency installs that modify lockfiles.
- Drafting an artifact is not an instruction to apply it. Writing a commit message is not an instruction to commit. Writing a script is not an instruction to run it.
- Default action after producing an artifact is to present it. The user applies it.

---

## Project Commands
- Toolchain: `mise install` (pinned in `mise.toml`, locked in `mise.lock`; first checkout needs `mise trust`)
- Full local CI: `mise run ci` (runs `repo:ci`, `hub:ci`, `webext:ci`; CI runs the same tasks)
- Hub (Rust workspace in `hub/`):
  - `mise run hub:fmt` / `hub:clippy` / `hub:test` / `hub:audit` / `hub:build`
  - Coverage gate: `mise run hub:coverage` (90% line coverage via `cargo llvm-cov`). Raise it as tests grow; never lower without recording why.
- WebExtension (TypeScript + WXT + Vite+ in `extensions/webext/`):
  - `mise run webext:install` (`pnpm install --frozen-lockfile`)
  - `mise run webext:check` (`vp check`: Oxfmt, Oxlint, type check)
  - `mise run webext:test` (`vp test`)
  - `mise run webext:build` (`wxt build`, Chromium MV3)
- Run the hub: `cargo run -p surftap -- serve` from `hub/`

## Layout
- `hub/` is a Cargo workspace. `crates/surftap` is the binary and server
  library; `crates/surftap-protocol` holds wire types shared with clients. Put
  new crates under `hub/crates/` and shared dependency versions in
  `[workspace.dependencies]`.
- `extensions/webext/` builds every WebExtension target (Chromium, Firefox).
  `extensions/safari/` is reserved for the Xcode wrapper.
- `protocol/fixtures/` is the cross-language contract both sides test against.

## Invariants
- **Permissions stay minimal:** `extensions/webext` requests only `bookmarks`,
  `storage`, `alarms`, and `notifications` in `0.1.0`. Future capabilities go
  behind MV3 `optional_permissions`.
- **No remote code execution:** incoming MCP calls must dispatch strictly into
  a static, bundled, schema-validated handler table inside the extension.
- **Strict lease enforcement:** timed unlock leases (`1m`, `5m`, `10m`, `30m`,
  `1h`) must persist `unlockExpiresAt` in `storage.local` and check
  `Date.now() < unlockExpiresAt` immediately before every tool call executes.
- **Cross-language protocol parity:** changes to wire types, target
  normalization, or bookmark schemas must update `protocol/fixtures/` and pass
  both `mise run hub:test` and `mise run webext:test`. Both sides reject
  fixture keys their types do not declare.
- **Target normalization is ASCII-only:** remove ASCII whitespace, `-`, `_`;
  lowercase ASCII letters; pass other characters through. Do not add Unicode
  case folding on one side only.
- **stdout belongs to protocols:** the hub logs to stderr. `surftap mcp` uses
  stdout for JSON-RPC.
- **Health check contract:** keep `GET /healthz` returning HTTP 200 JSON with
  `{"status":"ok",...}`; Docker `HEALTHCHECK` depends on it.
- **Tests bind their own `TcpListener`** and pass it to `serve_with_shutdown`;
  do not call `shutdown_signal()` from tests, since it installs process-wide
  signal handlers. Use the subprocess pattern in
  `hub/crates/surftap/tests/cli.rs` for signal-path coverage.
- **Readiness follows signal registration:** call `shutdown_signal()` before
  logging that the hub is listening, so an early SIGTERM still shuts down
  gracefully.

## Conventions
- CI uses SHA-pinned actions with `# vX.Y.Z` comments and digest-pinned Docker
  base images. Dependabot maintains both, but NOT `mise.toml` (it cannot parse
  it) or `jdx/mise-action`'s `version:`/`sha256:` inputs: bump those by hand
  (`mise outdated` lists tools), run `mise lock`, and keep the mise action
  inputs identical across `ci.yml` and `audit.yml`.
- Keep the Rust version in step across `mise.toml`, `rust-version` in
  `hub/Cargo.toml`, and the `rust:` builder tag in `Dockerfile`.
- The extension uses the project-local `vite-plus` package through pnpm
  scripts; mise pins Node and pnpm, so CI does not use `setup-vp`. WXT owns
  `dev` and `build`; Vite+ owns format, lint, type check, and tests.
- Versioning: `Cargo.toml` and `package.json` stay at `0.0.0` until a release
  workflow exists. Do not bump by hand.

## AI Artifacts
Do not commit scratch notes, plans, drafts, or transcripts to the repository. Do not reference local scratch workspaces in any committed file, including source code, comments, docstrings, or documentation. Follow local artifact conventions if the developer's environment provides them; otherwise keep these out of the tree entirely.
