# Admin web UI and activity

The hub serves a small admin UI at `/admin`. Its Browsers page pairs browsers,
shows whether each is online and its extension version, and renames,
re-aliases, and revokes them. Tokens creates and revokes MCP tokens
and sets what each may do and in which browsers, and Backups and
Activity cover every browser. The footer shows the hub's version. Each
browser's backup pages list its backups and show their bookmarks, and can
take a backup now, compare two backups or one with the browser now,
download one as an HTML bookmark file, and plan and apply a restore, with
the same rules as the [`surftap backups` commands](./backups.md). There is no password: sign in
with a one-time link printed on the hub's host.

```bash
surftap admin              # prints a sign-in link, valid once for 2 minutes
surftap admin logout-all   # signs out every browser session
```

The link points at the host and scheme from `SURFTAP_PUBLIC_URL` (`wss://`
becomes `https://`), so set it before signing in from another machine.
Sessions last 8 hours, end when the hub restarts, and work only at the
host and port they signed in at.

Browsers share cookies across ports, so another web service on the hub's
host name receives the session cookie when you visit it. Sign in only from
a browser that does not visit untrusted local web services, and run
`surftap admin logout-all` if one may have seen the cookie.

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

The Activity page shows times in your browser's time zone, with a button to
switch to UTC.
