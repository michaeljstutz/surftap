# MCP tool reference

Agents see each tool's description and argument schema from the hub, so this
page is for people choosing settings or reading activity. Every browser tool
takes `target`, the exact `instanceId` from `surftap_list_targets`, plus the
arguments below. The agent's token must be allowed to use that browser. The
exact browser tool types are the `*Args` and `*Result`
definitions in
[`protocol/schema/protocol.schema.json`](../protocol/schema/protocol.schema.json).

## Ungated tools

These need no approval in the browser. `surftap_get_capabilities` asks the
browser, which answers even while paused; the other two run on the hub.

| Tool | Arguments | Returns |
|---|---|---|
| `surftap_list_targets` | `query` (optional): words matched against slugs, display names, aliases, machines, browsers, and profiles | The token's own access as `tokenAccess`; whether it is [limited to certain browsers](./agents.md#limit-a-token-to-certain-browsers) as `targetsLimited`; and the paired browsers it can use, with their online state and, for online ones, access settings; with `query`, ranked candidates and which field matched. It never picks one. |
| `surftap_get_capabilities` | `target` | The browser's modules, its top-level folders and their paths (such as `/bar` and `/other`), warnings for duplicate, unknown, or overridden folders, and its access settings, with the IDs of any folders `write` or `delete` is limited to. Never bookmark contents. |
| `surftap_await_approval` | `requestId` from an `approval_pending` error | The original call's result under `result`, with the `tool` and browser it came from, after waiting up to 45 seconds more. Only the token that made the call can collect it, and only while it may use that browser. |

## Read tools

These need `read` access in the browser, which every token has.

| Tool | Arguments | Returns |
|---|---|---|
| `bookmarks_get_tree` | `folderId` or `path` (optional, at most one); `maxDepth` (up to 40; all levels by default, which fails with `invalid_args` on a tree nested deeper than 40); `includeBookmarks` (`true` by default) | `nodes`: the whole tree, or the subtree at that folder. |
| `bookmarks_get_children` | `folderId` or `path` (exactly one) | `nodes`: the folder's direct children, in order. |
| `bookmarks_get` | `ids` (1 to 1,000) | `nodes`: each item with its path. |
| `bookmarks_search` | `query`, `url`, `domain`, `pathPrefix`, `kind`, `findDuplicates`, `limit` (1 to 1,000; 100 by default); every given filter must match | `nodes` (or `duplicates`, groups sharing a URL), and `truncated` when `limit` cut it short. |
| `bookmarks_backup` | `note` (optional, up to 200 characters) | `backupId` and folder and bookmark counts. The tree is saved on the hub. |

Paths are exact folder titles joined by `/`, starting at a top-level
folder's path, such as `/bar/Dev`. Escape `/` in a title as `\/` and `\` as
`\\`.

## Change tools

`bookmarks_create`, `bookmarks_update`, and `bookmarks_move` need `write`
access; `bookmarks_delete` needs `delete`. Both the browser and the agent's
[token](./agents.md) must allow it. All address items by ID. They
cannot change, move, or delete a top-level folder itself (though one can be
the `parentId` of a create or move unless it is read-only), touch items in
read-only folders such as managed bookmarks, or use URLs other than `http`
and `https`. If the user [limits](./approvals.md#folder-limits) `write` or
`delete` to folders, changes elsewhere are refused.

| Tool | Arguments | Returns |
|---|---|---|
| `bookmarks_create` | `parentId`, `title`, `url` (omit for a folder), `index` (the end by default) | `node`. No backup. |
| `bookmarks_update` | `id`, and `title` and/or `url` | `node` and the `backupId` saved first. |
| `bookmarks_move` | `id`, and `parentId` and/or `index` (counted once moved; the end by default) | `node` and `backupId`. |
| `bookmarks_delete` | `id`, `recursive` (needed for a folder that is not empty) | `node` as it was, and `backupId`. |
| `bookmarks_batch` | `operations` (1 to 5,000), `dryRun`, `stopOnError` (`true` by default) | One outcome per operation attempted (`planned`, `applied`, or `failed`, with its `node` or `error`; later nodes are left out when the result would be too large), `complete`, and `backupId` when one was taken. |

Each batch operation has `op` (`create`, `update`, `move`, or `delete`) and
the fields of its single tool. A create can declare `ref`, `$` followed by
1 to 64 letters, digits, `_`, or `-` (such as `$daily`), which later
operations can use as an `id` or `parentId`. A batch needs `write` for any
create, update, or move and `delete` for any delete; a dry run needs only
`read` and changes nothing. Unless it is a dry run, a batch of more than 200
operations, or whose deletes remove more than 50 items, always asks the
user, even in an unlock window. See
[Approvals](./approvals.md) for when the browser asks, and
[Backups](./backups.md) for what the saved backups are for.

## Bookmark nodes

Tools return items as nodes with `id`, `parentId`, `index`, `kind`
(`bookmark`, `folder`, or `separator`), `title`, `url` (bookmarks only),
`path`, and, where they apply, `dateAdded`, `childCount`, `children`, and a
top-level folder's `role`, `storage`, and `readOnly`.

Errors are listed in [Outcome and error codes](./errors.md).
