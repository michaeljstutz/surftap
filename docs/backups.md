# Backups and restore

`bookmarks_backup` saves the browser's whole tree on the hub, and
`bookmarks_update`, `bookmarks_move`, `bookmarks_delete`, and any batch that
does more than create save one before changing anything; if the hub cannot save it, nothing changes. Each browser keeps its newest 50
backups plus the first of each day for 14 days. List, view, export, and
compare them with:

```bash
surftap backups                            # newest first, every browser
surftap backups list --target <instanceId>
surftap backups show <backupId>            # the full backup as JSON
surftap backups export <backupId> > bookmarks.html
surftap backups diff <from> [<to>]         # removed, added, moved, changed
surftap backups restore <backupId> [--yes]
```

The [admin UI](./admin.md) also lets you browse, export, compare, and
restore backups.

A backup holds at most 16 MiB of JSON, on the order of 60,000 bookmarks
with typical titles, URLs, and folder paths. In a browser with more, the
backup taken before a change fails with `backup_failed` ("the backup
is larger than this connection may send"), so updates, moves, deletes, and
batches that do more than create change nothing; creates and reads still
work. Remove bookmarks in the browser itself, or hide or protect large
folders in the extension's options, to get back under the limit.

## Export and diff

`export` writes the HTML bookmark file every major browser imports
(managed bookmarks are left out). `diff` matches bookmarks by ID, so both
backups must be of the same browser; without `<to>` it compares with that
browser's bookmarks now, which the hub asks the browser for as
`SurfTap admin`. That request needs `read` access like any other, so the
browser may ask you to approve it.

## Restore

`restore` puts a browser's bookmarks back as they were in a backup: it
recreates deleted items, moves items back to their folders, and reverts
renames and URL changes. It never deletes; items added since the backup
stay. Recreated items go at the end of their folder (a recreated folder keeps
its order inside), and order within a folder is not restored. Separators
and items in managed bookmarks or other read-only folders are skipped and
listed, as are deleted bookmarks whose URL is not `http` or `https` and old
URLs of that kind; such a bookmark that still exists can be moved back and
renamed. The hub compares the backup with the browser's
bookmarks now (asking the browser as for `diff`), prints the plan, and once
you answer `y` (or pass `--yes`) sends it as one batch from `SurfTap admin`
that you approve in the browser; the browser asks every time, even in an
unlock window. If the browser [limits](./approvals.md#folder-limits) `write` or
`delete` to folders and the plan reaches outside them, it refuses the whole
restore; lift the limit in the extension's settings, restore, and set it again.
Unless the restore only recreates items, the batch saves a
backup first. Restoring that backup reverts the restore's moves and
edits, but leaves the items it recreated, since a restore never deletes. A
plan is good for 10 minutes and applies once. Plan again after changing
bookmarks in the browser: an older plan can overwrite a rename or URL change
made in between, recreate an item you already recreated by hand, or stop
partway through when a step no longer applies. The command lists what was
applied and exits with an error when the restore did not finish.
