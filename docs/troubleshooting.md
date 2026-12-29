# Troubleshooting

## The hub does not start

- **`another hub is already serving from <dir>`**: a hub is already running
  with that data dir. Stop it, or give this one another `--data-dir`.
- **`<path> must be owned by the user running the hub`**: run the hub as the
  user that owns the data dir. In Docker, use a named volume; a host bind
  mount must be owned by the container's `surftap` user (uid 10001).
- **`<path> is accessible to other users; run chmod go-rwx on it`**: do what
  it says. The hub will not run from a dir or state others can change, or
  with keys or tokens others can read.
- **`cannot create the admin socket`**: the hub could not create `admin.sock`
  in its data dir. Unix socket paths are limited to about 100 characters, so
  a deeply nested `SURFTAP_DATA_DIR` can be too long; use a shorter path.
- **`must be a ws:// or wss:// URL with a host`**: `SURFTAP_PUBLIC_URL` is the
  WebSocket URL extensions use, such as `wss://hub.example.ts.net/ws`, not an
  `https://` URL.

## CLI commands fail

- **`cannot use the hub's admin socket (is the hub running with this data dir?)`**:
  start the hub, or run the command with the hub's `SURFTAP_DATA_DIR`. The
  admin commands only work on the hub's own machine, as its user; from
  elsewhere, use the [admin UI](./admin.md). In Docker, use
  `docker compose exec surftap surftap <command>`.
- **`cannot reach the hub at <path>/admin.sock`**: the hub that made the
  socket has stopped. Start it again; it replaces the old socket.
- **`cannot read the admin key (has the hub started with this data dir?)`**:
  run the command as the hub's user, with the same `SURFTAP_DATA_DIR`.
- **`the admin commands need a Unix socket`**: they run only on Linux and
  macOS. Use the [admin UI](./admin.md) instead.

## The browser does not connect

The popup shows the connection state, with the reason under it.

- **Offline** with a reason such as `connection closed`: the hub is not
  running or not reachable at the URL the popup shows. The extension retries
  on its own, waiting longer each time.
- **`a different hub answered at this address`**: the hub at that URL has
  another identity key, usually because its data dir was replaced or lost.
  Restore the old data dir, or use **Forget hub** and pair again.
- **`unsupported protocol version`**: the extension and the hub are from
  different releases. Update both to the same one; the pairing is kept.
- **Needs pairing** (`unknown instance; pair again`, `instance was revoked;
  pair again`, or `the hub no longer trusts this browser`): the hub no longer
  knows this browser. Use **Forget hub** in the popup and pair again.
- **Pairing**: `No pairing session is open at the hub, or it expired` means the
  pairing string is used or stale; run `surftap pair` again. `The pairing
  string did not match the hub` means it was mistyped or came from another
  hub.
- **`403 host not allowed`** in the hub's responses: the URL's hostname is not
  allowed. Add it to `SURFTAP_ALLOWED_HOSTS` (see
  [Configuration](./configuration.md)).

## An agent cannot use the hub

- **HTTP 401**: the token is missing, mistyped, or revoked. `surftap tokens`
  lists valid tokens; create a new one if needed.
- **HTTP 403 `browser requests not allowed`**: the request carried an
  `Origin` header. MCP clients must not send one; web pages cannot call the
  hub.
- **`the SurfTap hub refused the token; check SURFTAP_TOKEN or --token-file`**
  from `surftap mcp`: as for HTTP 401.
- **`token_access`**: the agent's token may not make this kind of change.
  Allow it with `surftap tokens access <name> read,write` (add `delete` for
  deletes) or on the admin UI's Tokens page.
- **`token_target`, or a paired browser missing from
  `surftap_list_targets`**: the agent's token is limited to other browsers.
  `surftap tokens` shows which. Set the full list with `surftap tokens targets
  <name> <instanceId>,<instanceId>`, or change it on the admin UI's Tokens
  page. A browser that paired again after **Forget hub** has a new
  `instanceId` to add.
- **`approval_pending`**: the call is waiting for you to approve it in the
  SurfTap popup, or is still running after approval. The agent can call
  `surftap_await_approval` with the `requestId` to keep waiting. See
  [Approvals](./approvals.md).
- **`target_offline`** or **`target_disconnected`**: the browser is not
  connected to the hub. Open it and check the popup.
- **`target_busy`**: the browser has 64 calls in progress, often many
  waiting for approval. Answer or let the open prompts expire, then retry.
- **`unknown_request`** from `surftap_await_approval`: the request expired,
  belongs to another token, or the hub restarted, and its result is gone.
  The call may still have run: before repeating a change, check
  `surftap activity` and the browser's bookmarks. Reads can simply be
  repeated.

`surftap activity` shows recent calls to browsers, which token made each,
and how it ended.
