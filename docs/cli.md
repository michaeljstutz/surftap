# CLI reference

`surftap <command> --help` prints each command's options. Flags and
environment variables are in [Configuration](./configuration.md).

## Hub

| Command | Does |
|---|---|
| `surftap serve` | Starts the hub. |
| `surftap mcp [--hub <url>] [--token-file <path>]` | Bridges a stdio MCP client to a hub; see [Connecting an agent](./agents.md#stdio-bridge). |

## Admin

These run on the hub's machine, as its user, and talk to the running hub.

| Command | Does |
|---|---|
| `surftap pair` | Prints a pairing string, then asks you to confirm the code the browser shows. |
| `surftap targets` | Lists paired browsers, whether they are online, and their names. |
| `surftap targets rename <instanceId> <name>` | Sets the name a browser is shown under. |
| `surftap targets alias <instanceId> [<alias>...]` | Replaces a browser's aliases; give none to clear them. |
| `surftap targets revoke <instanceId>` | Revokes a browser's key and disconnects it. |
| `surftap tokens` | Lists MCP tokens and when each was last used. |
| `surftap tokens create <name>` | Creates a token and prints it once. |
| `surftap tokens revoke <name>` | Revokes a token; clients using it are refused from then on. |
| `surftap admin` | Prints a one-time sign-in link for the [admin UI](./admin.md), valid for 2 minutes. |
| `surftap admin logout-all` | Signs out every admin UI session. |
| `surftap activity [--limit <n>]` | Shows recent calls to browsers, newest first; 50 by default. |
| `surftap snapshots [list [--target <instanceId>]]` | Lists snapshots, newest first, or one browser's with `--target`. |
| `surftap snapshots show <snapshotId>` | Prints a snapshot as JSON. |
| `surftap snapshots export <snapshotId>` | Prints a snapshot as an HTML bookmark file browsers import. |
| `surftap snapshots diff <from> [<to>]` | Shows what changed between two snapshots of one browser, or since `<from>` when `<to>` is left out. |
| `surftap snapshots restore <snapshotId> [--yes]` | Plans and applies a restore; see [Snapshots and restore](./snapshots.md#restore). |

`targets` and `tokens` with no subcommand list, like their `list`
subcommands.
