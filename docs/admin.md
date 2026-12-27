# Admin web UI and activity

The hub serves a small admin UI at `/admin` for pairing browsers, renaming
them, editing their aliases, revoking them, and managing MCP tokens. Each
browser's snapshot pages list its snapshots and show their bookmarks, and
can take a snapshot now, compare two snapshots or one with the browser now,
download one as an HTML bookmark file, and plan and apply a restore, with
the same rules as the [`surftap snapshots` commands](./snapshots.md). There is no password: sign in
with a one-time link printed on the hub's host.

```bash
surftap admin              # prints a sign-in link, valid once for 2 minutes
surftap admin logout-all   # signs out every browser session
```

The link points at the host and scheme from `SURFTAP_PUBLIC_URL` (`wss://`
becomes `https://`), so set it before signing in from another machine.
Sessions last 24 hours and end when the hub restarts.

## Activity history

```bash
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
