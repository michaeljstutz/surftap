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
- Toolchain: `mise install` (first checkout needs `mise trust`). `mise tasks` lists every task.
- Worktrees: set up with `./scripts/setup-worktree.sh`, not `mise install`, which breaks cargo in every other worktree while it runs. Start the hub with `bindport run hub`. `docs/development.md` lists the files to keep to one open PR at a time.
- Full gate: `mise run ci`. CI runs the same `repo:ci`, `hub:ci`, and `webext:ci` tasks.
- Coverage gate: 90% hub line coverage (`mise run hub:coverage`). Raise it as tests grow; never lower without recording why.

## Invariants
- **Permissions stay minimal:** `extensions/webext` requests only `bookmarks`, `storage`, `alarms`, and `notifications` in `0.1.0`. Future capabilities go behind MV3 `optional_permissions`.
- **No remote code execution:** incoming MCP calls dispatch only into a static, bundled, schema-validated handler table inside the extension.
- **Strict lease enforcement:** unlock windows persist `unlockStartedAt` and `unlockExpiresAt` in `storage.local` and check `unlockStartedAt <= Date.now() < unlockExpiresAt` immediately before every tool call executes; a clock that moved before `unlockStartedAt` closes the window.
- **Cross-language protocol parity:** Rust types in `surftap-protocol` are canonical. After changing wire types, run `mise run protocol:generate` (never edit `protocol/schema/` or `extensions/webext/src/generated/` by hand), update `protocol/fixtures/`, and pass both `hub:test` and `webext:test`.
- **Health check contract:** keep `GET /healthz` returning HTTP 200 JSON with `{"status":"ok",...}`; Docker `HEALTHCHECK` depends on it.
- **Tests bind their own `TcpListener`** and pass it to `serve_with_shutdown`. Never call `shutdown_signal()` from tests (process-wide handlers); use the subprocess pattern in `hub/crates/surftap/tests/cli.rs` for signal paths.

## Conventions
- Actions are SHA-pinned and Docker base images digest-pinned; Dependabot maintains both. It cannot update `mise.toml` or the `jdx/mise-action` `version`/`sha256` inputs: bump those by hand, run `mise lock`, and keep the action `version` identical across workflows. `sha256` is the mise binary checksum for the runner platform: the linux-x64 value everywhere except the per-platform values in `release.yml`.
- Keep the Rust version in step across `mise.toml`, `rust-version` in `hub/Cargo.toml`, and the `Dockerfile` builder tag.
- The extension runs the project-local `vite-plus` through pnpm scripts; CI does not use `setup-vp` because mise pins Node and pnpm.
- Change versions only with `mise run release:bump <version>`, in its own PR (see "Releases" in `README.md`).
- Commit subjects use Conventional Commit-style prefixes, and pull requests merge with a merge commit (never squash or rebase-merge). See `CONTRIBUTING.md`.

## AI Artifacts
Do not commit scratch notes, plans, drafts, or transcripts to the repository. Do not reference local scratch workspaces in any committed file, including source code, comments, docstrings, or documentation. Follow local artifact conventions if the developer's environment provides them; otherwise keep these out of the tree entirely.
