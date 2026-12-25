# surftap

Cross-browser WebExtension and Rust MCP hub that exposes live browser
capabilities to local and remote AI agents under per-extension approval rules.

> **Status:** initial monorepo scaffold (`0.1.0` target: complete bookmark
> control on Brave and other Chromium browsers, with a multi-machine Rust hub
> and timed unlock leases).

## Monorepo layout

```text
surftap/
├── .mise.toml                # Pinned Rust, Node, and pnpm versions
├── Dockerfile                # Multi-stage Rust hub container image
├── docker-compose.yml        # Self-hosted multi-machine hub example
├── protocol/                 # Shared wire-protocol docs and cross-language golden fixtures
├── hub/                      # Rust binary (`surftap`): WS/HTTP hub, MCP server, and CLI
└── extensions/
    ├── README.md             # Browser format map
    ├── webext/               # TypeScript + WXT MV3 WebExtension (Chromium first, Firefox-ready)
    └── safari/               # Placeholder for future macOS Xcode Swift wrapper
```

## Quick start

```bash
mise trust
mise install

# Rust hub
cd hub
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo run -- serve

# WebExtension (Chromium MV3)
cd ../extensions/webext
pnpm install
pnpm typecheck
pnpm test
pnpm build
```

Load the unpacked build from `extensions/webext/.output/chrome-mv3` in Brave or
Chrome (`brave://extensions` -> Developer mode -> Load unpacked).

## Docker (multi-machine hub)

```bash
docker compose up --build
```

The hub listens on port `47831` inside the container, persists state and
bookmark snapshots under `/data`, and exposes `GET /healthz` for health checks.

## Documentation

- [AGENTS.md](./AGENTS.md): guidelines for AI coding agents working in this repo
- [SECURITY.md](./SECURITY.md): security model and vulnerability reporting
- [protocol/README.md](./protocol/README.md): wire protocol and golden fixtures
- [extensions/README.md](./extensions/README.md): browser support and format map

## License

MIT. See [LICENSE](./LICENSE).
