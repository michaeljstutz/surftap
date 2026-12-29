# Configuration

The hub and CLI take their settings from flags or environment variables. A
flag wins over its variable.

## `surftap serve`

| Flag | Variable | Default | Meaning |
|---|---|---|---|
| `--bind` | `SURFTAP_BIND` | `127.0.0.1:8277` (`0.0.0.0:8277` in the Docker image) | Address and port the hub listens on. |
| `--data-dir` | `SURFTAP_DATA_DIR` | `$XDG_DATA_HOME/surftap`, else `~/.local/share/surftap` (`/data` in the Docker image) | Where the hub keeps its keys and state. |
| `--allowed-host` | `SURFTAP_ALLOWED_HOSTS` | none | Hostnames accepted in the `Host` header besides `localhost`, `127.0.0.1`, and `[::1]`. Repeat the flag or separate names with commas. |
| `--public-url` | `SURFTAP_PUBLIC_URL` | `ws://127.0.0.1:<port>/ws` | The `ws://` or `wss://` URL extensions use to reach the hub. It goes into pairing strings, and admin sign-in links use its host and scheme (`wss://` becomes `https://`). |

Requests whose `Host` is not allowed get `403 host not allowed`, except
`GET /healthz`. See [Remote hubs](./remote-hub.md) for reaching the hub from
other machines.

## CLI commands

`pair`, `targets`, `tokens`, `admin`, `activity`, and `backups` talk to a
running hub on the same machine, through the Unix socket `admin.sock` in its
data dir. They run on Linux and macOS only:

| Flag | Variable | Default | Meaning |
|---|---|---|---|
| `--data-dir` | `SURFTAP_DATA_DIR` | as for `serve` | The hub's data dir, holding `admin.key` and `admin.sock`. Run these commands as the user the hub runs as. |

## `surftap mcp`

| Flag | Variable | Default | Meaning |
|---|---|---|---|
| `--hub` | `SURFTAP_HUB_URL` | `http://127.0.0.1:8277` | The hub to relay to. This can be a remote `https://` URL. |
| `--token-file` | none | none | A file holding the `stp_` token. Wins over `SURFTAP_TOKEN`. |
| none | `SURFTAP_TOKEN` | none | The `stp_` token, when no token file is given. |

## Logging

Logs go to stderr at `info` level. Set `RUST_LOG` to change it, for example
`RUST_LOG=debug` or `RUST_LOG=surftap=debug`. The default leaves out the text
of tool errors, which can name bookmarks and folders; `RUST_LOG=info` or
`RUST_LOG=debug` includes it.

## Data dir

| Path | Holds |
|---|---|
| `hub.key` | The hub's identity key. Extensions pin it; losing it means pairing every browser again. |
| `admin.key` | The key CLI commands present to the admin API. |
| `admin.sock` | The Unix socket the hub serves the admin API on while it runs, readable and writable only by its user. |
| `state.json` | Paired browsers: their public keys, names, and aliases. |
| `tokens.json` | MCP token names, SHA-256 hashes, access, and any limit to certain browsers. |
| `activity.jsonl` | The [activity history](./admin.md#activity-history). |
| `backups/` | Bookmark [backups](./backups.md), one folder per browser. |
| `hub.lock` | Held while a hub serves from this dir, so only one can. |

The hub creates the dir and files private to its user (`0700` and `0600`).
It refuses to start if the dir, `state.json`, `tokens.json`, or a key is
owned by another user, if the dir or `state.json` can be written by others,
or if the keys or `tokens.json` have any group or other permissions. Copy
the whole dir to keep pairings, tokens, and backups; putting back an old
copy also restores revoked pairings and tokens.
