# Architecture

SurfTap has three parts: a browser extension that holds the user's
bookmarks and decides every call it receives, a hub that agents talk to, and a protocol
crate whose types both sides share.

```text
agent ──MCP over HTTP (/mcp, token)──┐
                                     │
CLI ──admin API (admin.sock, key)────┤
                                     ├── hub ──WebSocket (/ws, Ed25519)── extension ── browser bookmarks
admin web UI (/admin, session) ──────┘    │
                                          └── data dir: keys, pairings, tokens, backups, activity
```

## A tool call

1. An agent calls a browser tool on `/mcp` with its token. The hub checks
   the token, that it may use the browser with that `instanceId`, and that
   its access covers the call, then sends the call over that browser's
   WebSocket.
2. The extension's background worker checks the arguments against the
   protocol schema and dispatches only into its fixed table of bundled
   handlers.
3. The handler checks the browser's gate: the capability's setting, any
   unlock window, and Pause all. If the call needs approval, it shows a
   notification and a card in the popup and waits for the user.
4. A change other than a create (or a batch of only creates) asks the hub
   to save a backup first, then reads its targets again and checks the
   gate once more before calling the browser's bookmarks API.
5. The result goes back to the hub, which records the call in the activity
   history, checks the result against its type, and returns it to the
   agent. If the user has not answered within 45 seconds, the agent gets
   `approval_pending` and collects the result later with
   `surftap_await_approval`.

The hub can only refuse a call: a token's access and browsers narrow what
reaches a browser. The extension decides whether a call that reaches it runs,
and only the user's actions in the browser change its settings.

## Hub

`hub/crates/surftap` is one binary: the server (`surftap serve`) and the
CLI. The server is a single axum app on one port:

| Route | Source | Serves |
|---|---|---|
| `/ws` | `ws.rs` | Extension connections: the handshake, pairing, and tool calls. |
| `/mcp` | `mcp.rs` | MCP for agents (Streamable HTTP, stateless JSON), authenticated by tokens (`tokens.rs`). |
| `/admin/api` | `admin.rs` | The CLI (`client.rs`), only on the data dir's Unix socket `admin.sock`, authenticated by `admin.key`. |
| `/admin` | `web.rs`, `web/` | The admin web UI, with one-time sign-in links and sessions. |
| `/healthz` | `lib.rs` | Health checks. |

Every route but `/healthz` passes the `Host` check in `filter.rs`. Other
modules: `approvals.rs` (calls waiting for the user), `activity.rs` (the
call record), `backups.rs`, `diff.rs`, `restore.rs`, and `netscape.rs`
(backup storage, comparison, restore plans, and HTML export), `store.rs`
(the data dir and its permission checks), `pairing.rs`, and `bridge.rs`
(`surftap mcp`).

## Extension

`extensions/webext` is an MV3 WebExtension built with WXT.

- `entrypoints/background.ts` and `src/controller.ts`: the background worker,
  which keeps the hub connection (`src/connection.ts`, `src/channel.ts`,
  `src/handshake.ts`) and runs tool calls.
- `src/tools.ts`: the static handler table; `src/access.ts`: the gate;
  `src/prompts.ts`: approval requests.
- `src/bookmarks.ts`, `src/mutations.ts`, `src/batch.ts`, `src/roots.ts`: the
  read and change tools and how top-level folders map to paths.
- `src/limits.ts`: the rule that keeps changes inside the folders the user
  limits them to.
- `src/settings-file.ts`: the exported settings file and what importing one
  would change.
- `entrypoints/popup`: approval cards, unlock, and Pause all;
  `entrypoints/pair`: the pairing tab; `entrypoints/options`: the settings
  page. They share `assets/theme.css`.
- `src/keys.ts`: the extension's Ed25519 key, kept in IndexedDB.

## Protocol

`hub/crates/surftap-protocol` defines every message and tool type. Its JSON
Schema and the extension's TypeScript types and validators are generated
from it, and shared fixtures check that both sides agree on handshake and
pairing cryptography. See [protocol/README.md](../protocol/README.md).

[SECURITY.md](../SECURITY.md) describes the security model in full.
