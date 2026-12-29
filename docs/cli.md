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
| `surftap targets revoke <instanceId>` | Revokes a browser's key and disconnects it. Tokens limited to it keep its ID on their list and gain no other browser. |
| `surftap tokens` | Lists MCP tokens, their access, when each was last used, and, under a limited token, the browsers it may use. |
| `surftap tokens create <name> [--access <access>] [--targets <targets>]` | Creates a token and prints it once. `<access>` is `read`, `write`, and `delete` separated by commas; `read` is the default and always included. `<targets>` is `instanceId`s separated by commas, or `all` (the default), which includes browsers paired later. |
| `surftap tokens access <name> <access>` | Changes what a token may do, from its next call on. |
| `surftap tokens targets <name> <targets>` | Replaces the browsers a token may use, from its next call on; see [Limit a token to certain browsers](./agents.md#limit-a-token-to-certain-browsers). |
| `surftap tokens revoke <name>` | Revokes a token; clients using it are refused from then on. |
| `surftap admin` | Prints a one-time sign-in link for the [admin UI](./admin.md), valid for 2 minutes. |
| `surftap admin logout-all` | Signs out every admin UI session. |
| `surftap activity [--limit <n>]` | Shows recent calls to browsers, newest first; 50 by default. |
| `surftap backups [list [--target <instanceId>]]` | Lists backups, newest first, or one browser's with `--target`. |
| `surftap backups show <backupId>` | Prints a backup as JSON. |
| `surftap backups export <backupId>` | Prints a backup as an HTML bookmark file browsers import. |
| `surftap backups diff <from> [<to>]` | Shows what changed between two backups of one browser, or since `<from>` when `<to>` is left out. |
| `surftap backups restore <backupId> [--yes]` | Plans and applies a restore; see [Backups and restore](./backups.md#restore). |

`targets` and `tokens` with no subcommand list, like their `list`
subcommands.
