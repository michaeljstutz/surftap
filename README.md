# surftap

Cross-browser WebExtension and Rust MCP hub that exposes live browser
capabilities to local and remote AI agents under per-extension approval rules.

> **Status:** initial monorepo scaffold (`0.1.0` target: complete bookmark
> control on Brave and other Chromium browsers, with a multi-machine Rust hub
> and timed unlock leases).

## Monorepo layout

```text
surftap/
├── mise.toml                 # Pinned toolchain (Rust, Node, pnpm, linters) and CI tasks
├── mise.lock                 # Locked tool checksums for mise.toml
├── Dockerfile                # Multi-stage Rust hub container image
├── docker-compose.yml        # Self-hosted multi-machine hub example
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

# Run the hub locally (binds 127.0.0.1:47831)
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

The hub listens on port `47831` inside the container (published on host
loopback only) and exposes `GET /healthz` for health checks. `/data` is a
named volume holding the hub's identity key (`hub.key`), the local admin key
(`admin.key`), paired-extension state, MCP token hashes, and bookmark
snapshots (`snapshots/`). Outside Docker the data dir defaults to
`$XDG_DATA_HOME/surftap` or `~/.local/share/surftap` (`SURFTAP_DATA_DIR`
overrides). Only one hub can serve from a data dir at a time. The hub refuses to
start unless the data dir, its state, and both keys are owned by the user
running it, nothing there is writable by others, and the keys are unreadable
by others. Requests must use a loopback `Host`; add other hostnames, such as a
Tailscale name, with `SURFTAP_ALLOWED_HOSTS`.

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

Paste the pairing string into the extension popup with a machine and profile
name (and an optional alias), check that the popup and the CLI show the same
code, then approve it. `surftap_list_targets` matches a search against each
target's slug, display name, and aliases. An alias must not name another
target, and a target has at most 8. The extension keeps its key in the
browser and reconnects on its own; **Forget hub** in the popup deletes the key and the
pinned hub, so the browser has to pair again.

The CLI reads `admin.key` from the data dir and talks to the hub at
`SURFTAP_HUB_URL` (default `http://127.0.0.1:47831`). Pairing strings contain
the hub's WebSocket URL; when extensions connect through a TLS proxy or
Tailscale, start the hub with `SURFTAP_PUBLIC_URL` (for example
`wss://hub.example.ts.net/ws`).

## Admin web UI

The hub serves a small admin UI at `/admin` for pairing browsers, renaming
them, editing their aliases, revoking them, and managing MCP tokens. Each
browser's snapshot pages list its snapshots and show their bookmarks, and
can take a snapshot now, compare two snapshots or one with the browser now,
download one as an HTML bookmark file, and plan and apply a restore, with
the same rules as the `surftap snapshots` commands below. There is no password: sign in
with a one-time link printed on the hub's host.

```bash
surftap admin              # prints a sign-in link, valid once for 2 minutes
surftap admin logout-all   # signs out every browser session
surftap activity           # recent calls to browsers, newest first (--limit N)
```

The hub records every call an agent or the admin makes to a browser: when,
which token (or the admin), which browser and tool, and how it ended (`done`,
`waiting` for your decision, or why it failed, such as `denied`, `expired`,
`offline`, or `timeout`). A waiting call updates once the browser answers,
and one that never got an answer (for example across a hub restart) shows
`no answer`. Batches also record their operation count and whether they were
a dry run. The record never holds titles, URLs, or search words. The hub
shows the newest 10,000 calls (the admin UI's Activity page the latest 200)
and saves them to `activity.jsonl` in the data dir, which can hold up to
twice that many lines, including older calls, before the hub rewrites it to
the calls it keeps.

The link points at the host and scheme from `SURFTAP_PUBLIC_URL` (`wss://`
becomes `https://`), so set it before signing in from another machine.
Sessions last 24 hours and end when the hub restarts.

## Connecting an agent

Agents reach the hub over Streamable HTTP at `/mcp`. Give each agent its own
token, created on the hub's host (or in the admin UI):

```bash
surftap tokens create claude-code   # prints an stp_ token once
surftap tokens                      # lists tokens and when each was last used
surftap tokens revoke claude-code
```

Then point the agent at the hub with the token as a bearer credential, for
example in Claude Code:

```bash
claude mcp add --transport http surftap http://127.0.0.1:47831/mcp \
  --header "Authorization: Bearer stp_..."
```

An agent that only speaks MCP over stdio can run `surftap mcp` instead,
which relays each message to the hub. It reads the token from
`SURFTAP_TOKEN`, or from a file passed as `--token-file` (which wins), and
the hub from `--hub` or `SURFTAP_HUB_URL` (default
`http://127.0.0.1:47831`):

```bash
install -m 600 /dev/null ~/.config/surftap-token   # then paste the token into it
claude mcp add surftap -- surftap mcp --token-file ~/.config/surftap-token
```

A token file keeps the token out of shell history and process lists. The
bridge writes only MCP messages to stdout and relays up to 32 requests at
once, so a call waiting for your approval holds up nothing else. When the
hub refuses the token, cannot be reached, or does not answer within its
longest call time plus 30 seconds, the bridge answers that request with a
JSON-RPC error saying so. It stops if it can no longer write to stdout.

So far the hub offers `surftap_list_targets` (paired browsers, ranked by an
optional query), `surftap_get_capabilities` (a browser's bookmark roots, the
paths they map to, and its access settings), the read tools
`bookmarks_get_tree`, `bookmarks_get_children`, `bookmarks_get`,
`bookmarks_search`, and `bookmarks_export_snapshot`, and the changes
`bookmarks_create`, `bookmarks_update`, `bookmarks_move` (all `write`), and
`bookmarks_delete` (`delete`), and `bookmarks_batch`, which runs up to 5,000 of
those in order under one approval; a create in a batch can name its new
folder with a `ref` such as `$daily` for later steps to use, and `dryRun`
previews the changes with only read access. A batch (other than a dry run)
of more than 200 operations, or whose deletes remove more than 50 items,
always asks, even in an unlock window, and its card shows the counts and needs a second click
to confirm them. Changes address bookmarks and folders by ID,
never by path, and cannot touch the top-level folders or managed bookmarks.
Each browser gates every tool except the first two itself. By default a call
asks first: the browser shows a notification, the toolbar badge counts waiting
requests, and the SurfTap popup shows a card per request with Deny, Approve
once, and Approve + unlock (a window of 1 minute to 1 hour, for the
capabilities the card names, or every gated one). You can also click Unlock ahead of time.
The agent's call waits up to 45 seconds for your answer; after that it
returns `approval_pending` with a `requestId`, and the agent calls
`surftap_await_approval` to keep waiting and collect the result. A request
expires after 10 minutes, and a browser holds at most 5 at once. Pause all
denies waiting requests and blocks every gated tool until it ends or you
resume; `surftap_get_capabilities` still answers.

The extension's settings page (Settings in the popup, or the browser's
extension options) chooses, for each of `read`, `write`, and `delete`: Ask
first (the default), Only while unlocked (refused without asking outside an
unlock window), Always (no asking, though Pause all still blocks it, and
large batches and changes the hub admin starts still ask), or Not offered.
Setting `write` or `delete` to Always asks you to confirm. Taking a
capability out of the gated settings also takes it out of an open unlock
window. The page
also shows the hub this browser is paired with and whether it is connected;
pairing stays in the popup.

The settings page can also protect folders (any folder but the top-level
ones, up to 100). Agents and the hub admin cannot see a protected folder's title or
anything in it: reads and searches leave it out, changes to it or into it
fail as if it did not exist, and its parent folders can be moved and renamed
but not deleted. Positions inside a parent still count the protected folder,
so indexes can skip a number and `childCount` leaves it out. Snapshots hold
an empty, untitled stand-in in its place; comparisons, restores, and exports
leave it out, and a bookmark moved into a protected folder since a snapshot
looks deleted to a restore of it. Protection applies from then on: snapshots
taken before it still hold the folder in full. Taking protection off asks you
to confirm.

The page also lists the browser's top-level folders, each with its ID, item
count, and first few items, as the browser reports them and as SurfTap reads
them now. A top-level folder can be given a role (`bar`, `other`, `menu`,
`mobile`, or `managed`), which sets its path, made read-only, or hidden,
which works like protecting a folder. A top-level folder the browser does
not recognize is read-only at `/x-<id>` until it has a role; giving it one,
or any change that lets agents write to a folder they could not before,
asks you to confirm. Managed bookmarks and folders the browser does not let
extensions change stay read-only whatever their role. Two folders with one
role get qualified paths, as when the browser has both account and local
ones. Every override shows as a warning in `surftap_get_capabilities`, and
Reset to detected drops them all.

The hub runs MCP in stateless JSON mode, so it sends no progress
notifications while a call waits, and an agent cannot cancel a waiting
request; it expires or you deny it.

`bookmarks_export_snapshot` saves the browser's whole tree on the hub, and
`bookmarks_update`, `bookmarks_move`, `bookmarks_delete`, and any batch that
does more than create save one before changing anything; if the hub cannot save it, nothing changes. Each browser keeps its newest 50
snapshots plus the first of each day for 14 days. List, view, export, and
compare them with:

```bash
surftap snapshots                          # newest first, every browser
surftap snapshots list --target <instanceId>
surftap snapshots show <snapshotId>        # the full snapshot as JSON
surftap snapshots export <snapshotId> > bookmarks.html
surftap snapshots diff <from> [<to>]       # removed, added, moved, changed
surftap snapshots restore <snapshotId> [--yes]
```

`export` writes the HTML bookmark file every major browser imports
(managed bookmarks are left out). `diff` matches bookmarks by ID, so both
snapshots must be of the same browser; without `<to>` it compares with that
browser's bookmarks now, which the hub asks the browser for as
`SurfTap admin`. That request needs `read` access like any other, so the
browser may ask you to approve it.

`restore` puts a browser's bookmarks back as they were in a snapshot: it
recreates deleted items, moves items back to their folders, and reverts
renames and URL changes. It never deletes; items added since the snapshot
stay. Recreated items go at the end of their folder (a recreated folder keeps
its order inside), and order within a folder is not restored. Separators
and items in managed bookmarks or other read-only folders are skipped and
listed, as are deleted bookmarks whose URL is not `http` or `https` and old
URLs of that kind; such a bookmark that still exists can be moved back and
renamed. The hub compares the snapshot with the browser's
bookmarks now (asking the browser as for `diff`), prints the plan, and once
you answer `y` (or pass `--yes`) sends it as one batch from `SurfTap admin`
that you approve in the browser; the browser asks every time, even in an
unlock window. Unless the restore only recreates items, the batch saves a
snapshot first. Restoring that snapshot reverts the restore's moves and
edits, but leaves the items it recreated, since a restore never deletes. A
plan is good for 10 minutes and applies once. Plan again after changing
bookmarks in the browser: an older plan can overwrite a rename or URL change
made in between, recreate an item you already recreated by hand, or stop
partway through when a step no longer applies. The command lists what was
applied and exits with an error when the restore did not finish.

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
images report the next patch version with a dated suffix, such as
`0.1.1-nightly.20270102.42`.

## Documentation

- [CONTRIBUTING.md](./CONTRIBUTING.md): setup, commit messages, and pull requests
- [AGENTS.md](./AGENTS.md): guidelines for AI coding agents working in this repo
- [SECURITY.md](./SECURITY.md): security model and vulnerability reporting
- [protocol/README.md](./protocol/README.md): wire protocol and golden fixtures
- [extensions/README.md](./extensions/README.md): browser support and format map

## License

MIT. See [LICENSE](./LICENSE).
