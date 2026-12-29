# Security Policy

## Supported versions

`surftap` is pre-1.0 and has no release yet; nightly images are built from
`main`. Only the latest release and `main` receive security fixes. There are
no backports.

## Reporting a vulnerability

Report suspected vulnerabilities privately via GitHub's **Report a
vulnerability** button under the repository's **Security** tab (Security
Advisories). Do not open a public issue for security bugs.

Please include the affected version or commit, reproduction steps, and impact.
This is a small project maintained on a best-effort basis: expect an initial
response within roughly a week.

## Security model

The hub serves an unauthenticated `GET /healthz` (service name and version),
an extension WebSocket at `/ws`, an admin web UI under `/admin`, and
Streamable HTTP MCP at `/mcp`. The admin API the CLI uses is not on the
network: the hub serves it only on `admin.sock` in its data dir, a Unix
socket only the hub's user can open, inside a directory only that user can
write. The CLI checks the socket's owner and mode before sending the local
admin key, which the API also requires, and the API refuses any request
carrying an `Origin` header.

The hub binds to `127.0.0.1` by default (`SURFTAP_BIND` changes it). On every
bind address it checks `Host` against loopback names and
`SURFTAP_ALLOWED_HOSTS` on every route except `/healthz` (DNS rebinding),
and the extension WebSocket refuses any `Origin` but a browser extension's
(cross-site WebSocket hijacking).

The hub and each extension hold their own Ed25519 keys and prove possession
on every connection, the hub first. Neither side stores the other's private
key, so a leaked hub data volume cannot impersonate an extension, and an
impostor process on the hub port cannot send commands. Pairing uses a
one-time pairing string carrying an 80-bit secret that authenticates the
public-key exchange. Both sides then show a matching 6-digit code, and the
hub stores the new key only after the user confirms.

The admin web UI has no password. `surftap admin` asks the admin API for a
one-time sign-in link (256-bit token in the URL fragment, 2-minute lifetime).
Redeeming it sets an in-memory session cookie (`HttpOnly`, `SameSite=Strict`,
`Secure` when the public URL is `wss://`) that lasts 8 hours or until the hub
restarts or `surftap admin logout-all` runs. A session works only with the
`Host`, port included, it signed in at. Every write must carry an `Origin`
header naming the page's own origin (`https` at the `wss://` public URL's
host, `http` anywhere else), failed sign-ins are limited to 10 per minute
across all clients, and pages are sent with a strict Content Security Policy.
Over plain HTTP the cookie can be read on the network; the UI and CLI warn
when the hub is reached that way from a non-loopback host.

Browsers send cookies to every port of a host, so any other web service on
the hub's host that you open in the same browser receives the session
cookie. Binding sessions to their `Host` stops it from being replayed
through a browser, but such a service can send its own requests with any
`Host`. Do not sign in to the admin UI from a browser that also visits
untrusted web services on the same host name, such as `127.0.0.1`; on a
shared machine, sign out when done.

The admin key and admin web sessions are not accepted as MCP credentials,
and nothing on the hub can approve a request for the browser. An admin can
create MCP tokens and change their access and browsers, though, and a token
can call tools subject to those and each browser's settings. The browser
calls the admin can start are a backup request, which the browser gates
like any read, and a restore. A restore runs only a plan the hub worked out
from its stored backups, never operations the admin supplies; it reaches
the browser as one `bookmarks_batch` that the browser gates like any other
and always asks the user to approve, even in an unlock window. It never
deletes, and saves a backup first unless it only recreates items.

Every `/mcp` request needs a named token (`stp_` plus 256 random bits) as a
bearer credential, including from loopback. The hub keeps only each token's
SHA-256 hash, in a file only its user can read, and logs calls with the token's
name. Requests carrying an `Origin` header are refused, which keeps web pages
out. Each token has its own access: `read`, plus `write` and `delete` when
granted. The hub refuses a call the token's access does not cover before
anything reaches the browser. New tokens can only read; tokens saved by a hub
without this setting keep full access. A token can also be limited to certain
browsers, matched only by `instanceId`, which is derived from the browser's
key. The hub refuses its calls to any other browser before anything is sent,
without saying whether that browser is paired, leaves the others out of
`surftap_list_targets`, and does not hand over a waiting call's result once
its browser is off the list. A token without a limit can use every browser,
including ones paired later. Revoking a browser leaves its ID on the lists that
name it, where it allows nothing, so a limit never empties or lifts by itself;
only pairing the same key again, which the user confirms, brings that browser
back. The stdio bridge, `surftap mcp`, takes its token from `SURFTAP_TOKEN` or
a file named by `--token-file`, never from its command line, where other
users of the machine could read it, and warns when its hub URL is plain HTTP
to another host. The extension runs calls only from a fixed table of bundled handlers and
checks each call's arguments against the protocol schema.

The read tools return bookmark titles, URLs, and paths, so each browser gates
them itself; neither the hub nor a token can open the gate. Reads need the
`read` capability, which defaults to prompting: outside an unlock window, a
read waits until the user approves or denies it in the popup, or it expires
after 10 minutes. The card shows the calling token's name, the tool, its
arguments, and a digest of both; the token name is chosen by whoever created
the token, so treat it as a label, not proof of identity. An identical
request from the same token (by its ID, not its name) joins the waiting
one, and at most 5 wait at once. The extension checks its stored window and pause state immediately
before each call runs, including after approval. The hub keeps approval
results in memory for about 15 minutes (the prompt's 10 plus time for the
largest batch to run), up to 64 MiB and 1024 requests in
total, and only
the token that made a request can collect it; a later token with the same
name cannot. A clock that moved back before the
window's start, or a browser restart, closes the window; Pause all blocks
every capability and survives restarts. The per-capability settings change
only from the extension's settings page: the background worker accepts the
change only from that page, and the hub has no way to make it. `surftap_get_capabilities` is not
gated and returns only the top-level folders and access settings.

Protected folders, chosen on the same page, are cut out of the tree before
any tool reads it: reads, searches, and backups see only an empty,
untitled stand-in with the folder's ID and position, and a change that names
a protected folder or anything in it, or moves something into it, fails as
not found. A folder holding a protected folder cannot be deleted. A change
that saves a backup checks its targets again once the backup is saved,
so protecting a folder while one uploads stops it. A batch also checks
before each change against the protection settings as they are then: the
item it changes, and a move's destination, must not be inside a protected
or hidden folder, and a folder it deletes must not hold one. A step that
fails this check fails with `conflict`; changes made before it stay, and
`stopOnError` decides whether later steps run. The hub leaves stand-ins out of comparisons,
restores, and exports. Protection keeps contents away from agents and the
hub from then on; it does not hide that a folder exists or where it sits,
and backups taken before it still hold the folder in full. If the stored
settings cannot be read, the browser offers no capability until they are
saved again from the settings page.

The same page can limit `write` and `delete` to chosen folders. The extension
enforces this; the hub only passes the limit on to agents. A change outside is
refused with `not_offered` before the user is asked, and the browser checks
again after approval, once a backup is saved, and before each step of a batch,
against the settings and folders as they are then. The same narrow window
remains as for a delete, in which another change could slip in before the
browser acts. Changes the hub admin starts get no exception. A chosen folder
cannot itself be changed, a limit whose folders are gone allows nothing, and an
item cannot be moved into a folder `delete` is limited to from outside, so write
access cannot be used to delete more. Protected and hidden folders are cut out
first, so choosing one allows nothing. Agents get folder IDs, not names,
because `surftap_list_targets` and `surftap_get_capabilities` need no approval.
A refusal can tell an agent, before any approval, whether an ID is inside the
limit; IDs outside it, protected, and unknown get the same answer. An extension
too old to know folder limits rejects settings that have one, and offers nothing.

The same page can override how a top-level folder is read: give it a role,
make it read-only, or hide it as if protected. An override never makes a
folder writable without a role, nor managed bookmarks or a folder the
browser marks unmodifiable writable at all, and each one shows as a
warning in the capabilities report.

These settings can be exported to a file and imported from one, only on that
page; the hub cannot start or see either. The file is not signed or encrypted,
and it holds the titles of protected folders, of folders `write` or `delete` is
limited to, and of the folders above them. Anyone could have written a file, so
the page lists what it would change, and asks again before giving agents more
access or skipping a protected folder, override, or limit folder it cannot
match. An import never removes a protected folder or lifts a folder limit, and
never adds a capability to an open unlock window. The background worker saves
it in one write, and only if the settings are still the ones the user reviewed.
A file from a newer version, or with any field this version does not know, is
refused whole.

Changes go through the same gate: creating, renaming, and moving need the
`write` capability and deleting needs `delete`, both prompting by default. A
change names its target by ID, refuses the top-level folders and anything in
a folder the browser marks read-only (such as managed bookmarks), and accepts
only `http` and `https` URLs, so an agent cannot plant a `javascript:`
bookmarklet. Before an update, move, or delete, the browser saves a backup
on the hub and refuses to change anything if that fails. A delete then reads
its target again and stops if it or anything in it changed during the
upload; this narrows, but cannot close, the window in which another change
could slip in before the browser deletes. Last, the browser checks the
gate once more, since an unlock window can close while the backup uploads.

A batch needs `write` for any create, update, or move and `delete` for any
delete; each setting must allow it, and one approval covers both. A batch
holds at most 5,000 operations. Unless it is a dry run, one with more than
200, or whose deletes would remove more than 50 items (counting everything
inside deleted folders), always asks, even in an unlock window, and the card
needs a second click to confirm its counts. If by the time it runs its
deletes would remove more items in total than the card showed, it refuses
and the agent must ask again. A batch whose result would be too large for
the hub to accept is refused before it changes anything; if failed steps
make the result larger than planned, later outcomes leave out their nodes. A dry run
needs only `read` and changes nothing. The browser checks every step against
the tree as the earlier steps leave it before changing anything, so a batch
that cannot run as a whole is refused outright. Unless it only creates, it
then takes one backup for all of it and, as for a single delete, stops if
anything a delete would remove changed during the upload, including items
earlier steps move into a deleted folder. Before each delete it checks that
the folder holds exactly what the plan expects, so a failed earlier step
cannot make it remove items the plan meant to keep. It checks the gate right
before each step's change, after any read the step makes, so a closing unlock window or Pause all stops a batch partway; the
result lists what was applied and, when one was taken, the backup to
restore from.

Backups hold a browser's whole tree, titles and URLs included. The browser
sends one only while running a call it has allowed: `bookmarks_backup`
needs the `read` capability, and a change sends one after its own gate
allows it. The hub
writes each as a gzipped file readable only by its user, under
`backups/<instanceId>/` in the data dir, keeps the newest 50 per browser
plus the first of each day for 14 days, and shows them only through the admin
API, `surftap backups`, and the signed-in admin web UI. The web UI escapes
bookmark titles and URLs and shows URLs as text, never as links. The admin can ask a browser for a backup (to
compare against its bookmarks now); the request goes through that browser's
`read` gate like any call and shows on the card as `SurfTap admin`. Its
caller ID is outside the namespace token IDs use, so no token can collect
its result. Exports are sent as downloads and never rendered by the hub, and
the file itself carries a policy that blocks scripts, so a `javascript:`
bookmark in it does not run if the file is opened in a browser (importing
keeps it as a bookmark).

The hub also records each call to a browser in `activity.jsonl` in the data
dir, a file readable only by its user: the time, the token's name, the
browser, the tool, the outcome, the hub's approval request ID for a call that
waited, and a batch's operation count and dry-run flag. It never
records arguments or results, so titles, URLs, search words, and anything in
a protected folder stay out of it. Saving the record is best effort: if the
file cannot be written, the call still runs and the hub logs a warning. A
record file that is not private stops the hub from starting, like its other
state.

The hub refuses to start unless its data dir, both keys, and `state.json` are
owned by the user running it and private (see the [README](./README.md#docker-multi-machine-hub)). It trusts the
directories above the data dir: anyone who can rename an ancestor can swap in
another hub-owned data dir, such as an old copy with revoked pairings. Keep
the data dir under a path only you and root can modify, such as your home
directory or the Docker volume.

## Remote hubs

Reach a hub from other machines only over TLS: terminate it in a reverse
proxy or with Tailscale, so extensions connect over `wss://` and MCP clients
and the admin UI over `https://`. Plain HTTP exposes MCP tokens and admin
session cookies to the network. Add the hub's hostname to
`SURFTAP_ALLOWED_HOSTS`, and set `SURFTAP_PUBLIC_URL` to its `wss://` URL so
pairing strings and admin sign-in links use it. The proxy must pass the
original `Host` (with any non-default port) and `Origin` through unchanged,
since admin UI writes must carry an `Origin` of `https://` plus that `Host`, and must allow
WebSocket upgrades on `/ws`. The admin API is not reachable through the
proxy at all, since it is only on the data dir's Unix socket; the CLI stays
on the hub's machine, and the admin web UI does not use the API. See
[Remote hubs](./docs/remote-hub.md) for setup.
