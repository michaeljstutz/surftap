# surftap

Cross-browser WebExtension and Rust MCP hub that exposes live browser
capabilities to local and remote AI agents under per-extension approval rules.

> **Status:** pre-release. `0.1.0`, not yet released, targets complete
> bookmark control on Brave and other Chromium browsers, with a multi-machine
> Rust hub and timed unlock leases. Nightly images are published from `main`.

## Monorepo layout

```text
surftap/
├── mise.toml                 # Pinned toolchain (Rust, Node, pnpm, linters) and CI tasks
├── mise.lock                 # Locked tool checksums for mise.toml
├── Dockerfile                # Multi-stage Rust hub container image
├── docker-compose.yml        # Self-hosted multi-machine hub example
├── assets/                   # Project icon shown in Paseo
├── docs/                     # User guides linked from this README
├── scripts/                  # Worktree setup for parallel development
├── skills/                   # Agent skill for using SurfTap's tools well
├── protocol/                 # Shared wire-protocol docs and cross-language golden fixtures
├── hub/                      # Rust workspace
│   └── crates/
│       ├── surftap/          # Binary: WS/HTTP hub, MCP server, and CLI
│       └── surftap-protocol/ # Wire types shared with clients
└── extensions/
    ├── README.md             # Browser format map
    ├── webext/               # TypeScript + WXT MV3 WebExtension, Vite+ checks (Chromium first, Firefox-ready)
    └── safari/               # Placeholder for future macOS Xcode Swift wrapper
```

## Quick start

```bash
mise trust
mise install

# Every check CI runs (repo, hub, webext)
mise run ci

# Run the hub locally (binds 127.0.0.1:8277)
cd hub && cargo run -p surftap -- serve
```

Individual groups: `mise run hub:ci`, `mise run webext:ci`, `mise run repo:ci`.
`mise tasks` lists every task.

Load the unpacked build from `extensions/webext/.output/chrome-mv3` in Brave or
Chrome 137 or later (`brave://extensions` -> Developer mode -> Load unpacked).

## Docker (multi-machine hub)

```bash
docker compose up --build
```

Prebuilt images for `linux/amd64` and `linux/arm64` are published to
`ghcr.io/michaeljstutz/surftap`: `latest` and `vX.Y.Z` for releases, and
`nightly` (plus `sha-<commit>`) for each merge to `main`. To use one, replace
the `build:` block in `docker-compose.yml` with
`image: ghcr.io/michaeljstutz/surftap:latest`.

The hub listens on port `8277` inside the container (published on host
loopback only) and exposes `GET /healthz` for health checks. `/data` is a
named volume holding the hub's identity key (`hub.key`), the local admin key
(`admin.key`) and admin socket (`admin.sock`), paired-extension state, MCP token hashes, and bookmark
backups (`backups/`). Outside Docker the data dir defaults to
`$XDG_DATA_HOME/surftap` or `~/.local/share/surftap` (`SURFTAP_DATA_DIR`
overrides). Only one hub can serve from a data dir at a time. The hub refuses to
start unless the data dir, its state, and both keys are owned by the user
running it, nothing there is writable by others, and the keys are unreadable
by others. Requests must use a loopback `Host`; add other hostnames, such as a
Tailscale name, with `SURFTAP_ALLOWED_HOSTS`. Reach the hub from other machines only
over TLS, through a reverse proxy or Tailscale; see
[Remote hubs](./SECURITY.md#remote-hubs).

## Pairing a browser

Run the CLI on the hub's host, as the hub's user (in Docker,
`docker compose exec surftap surftap pair`):

```bash
surftap pair                       # prints a pairing string, then asks you to confirm the code
surftap targets                    # lists paired browsers, whether they are online, and their names
surftap targets rename <instanceId> "Studio Mac"
surftap targets alias <instanceId> desk studio   # replaces the aliases; give none to clear them
surftap targets revoke <instanceId>
```

Choose **Pair this browser** in the extension popup, which opens a tab, and
paste the pairing string there. Change the machine and profile names if you
like (and add an optional alias), check that the tab and the CLI show the same
code, then approve it. `surftap_list_targets` matches a search against each
target's slug, display name, and aliases. An alias must not name another
target, and a target has at most 8. The extension keeps its key in the
browser and reconnects on its own; **Forget hub** in the popup deletes the key and the
pinned hub, so the browser has to pair again.

The CLI reads `admin.key` from the data dir and talks to the hub over the
data dir's owner-only Unix socket, `admin.sock`, so it runs as the hub's
user on the hub's machine or inside its container (Linux and macOS only).
Pairing strings contain
the hub's WebSocket URL; when extensions connect through a TLS proxy or
Tailscale, start the hub with `SURFTAP_PUBLIC_URL` (for example
`wss://hub.example.ts.net/ws`).

## Using surftap

- [Getting started](./docs/getting-started.md): install the hub and
  extension, pair a browser, and connect an agent
- [Connecting an agent](./docs/agents.md): MCP tokens, HTTP and stdio
  connections, and the tools the hub offers
- [Approvals and browser settings](./docs/approvals.md): approval cards,
  unlock windows, Pause all, access settings, and protected folders
- [Backups and restore](./docs/backups.md): automatic backups, export,
  diff, and restore
- [Admin web UI and activity](./docs/admin.md): signing in, managing browsers
  and tokens, and the record of calls to browsers
- [Remote hubs](./docs/remote-hub.md): reach a hub from other machines over
  TLS with Tailscale Serve or a reverse proxy
- [Configuration](./docs/configuration.md): flags, environment variables,
  logging, and the data dir
- [Troubleshooting](./docs/troubleshooting.md): common errors and what to do

Reference:

- [MCP tools](./docs/tools.md): each tool's access, arguments, and results
- [Outcome and error codes](./docs/errors.md): error codes and activity
  outcomes
- [CLI](./docs/cli.md): every `surftap` command
- [Architecture](./docs/architecture.md): how the hub, extension, and
  protocol fit together

## Releases

Each release publishes the hub image, hub binaries for Linux and macOS
(x86_64 and arm64), and Chrome and Firefox zips of the extension, with a
`SHA256SUMS` file, on the GitHub release. To cut one:

```bash
mise run release:bump 0.1.0        # sets the hub and extension version
# open a PR with the bump and merge it, then tag the merge commit on main:
git tag -a v0.1.0 -m v0.1.0 && git push origin v0.1.0
```

The release workflow refuses a tag that is not on `main` or does not match
the version in `hub/Cargo.toml` and `extensions/webext/package.json`. Nightly
images and extension builds report the next patch version with a dated
suffix, such as `0.1.1-nightly.20270102.42`.

## Documentation

- [CONTRIBUTING.md](./CONTRIBUTING.md): setup, commit messages, and pull requests
- [AGENTS.md](./AGENTS.md): guidelines for AI coding agents working in this repo
- [SECURITY.md](./SECURITY.md): security model and vulnerability reporting
- [protocol/README.md](./protocol/README.md): wire protocol and golden fixtures
- [extensions/README.md](./extensions/README.md): browser support and format map

## License

`surftap` is source-available under the Functional Source License,
Version 1.1, ALv2 Future License (`FSL-1.1-ALv2`): each release converts to
the Apache License 2.0 two years after it is published. See
[LICENSE](./LICENSE).
