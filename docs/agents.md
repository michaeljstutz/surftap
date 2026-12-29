# Connecting an agent

Agents reach the hub over Streamable HTTP at `/mcp`. Give each agent its own
token, created on the hub's host (or in the [admin UI](./admin.md)):

```bash
surftap tokens create claude-code   # prints an stp_ token once
surftap tokens                      # lists tokens, their access and browsers, and last use
surftap tokens access claude-code read,write
surftap tokens targets claude-code <instanceId>,<instanceId>
surftap tokens revoke claude-code
```

A new token can only read. Allow more with `--access` when creating it, or
later with `surftap tokens access`: `write` covers creating, changing, and
moving bookmarks, and `delete` covers deleting them. `read` is always
included. A token's access only narrows what the agent can ask for: each
browser's own [settings and approvals](./approvals.md) still apply. A change
takes effect on the next call; a request already waiting in a browser still
runs if you approve it. Tokens created before the hub had this setting keep
full access until you change them.

### Limit a token to certain browsers

A token can use every paired browser, including ones you pair later, unless
you limit it. List the browsers it may use by `instanceId` (`surftap targets`
shows them) with `--targets` when creating it, or later with `surftap tokens
targets`, which replaces the list; `all` lifts the limit. The admin UI's
Tokens page sets the same thing.

The hub refuses a limited token's calls to any other browser with the code
[`token_target`](./errors.md#from-the-hub), before anything is sent to a
browser. `surftap_list_targets` leaves the other browsers out and returns
`targetsLimited: true`. A change takes effect on the next call. If you take a
browser off the list while a request waits there, the request still runs if
you approve it, but the agent can no longer collect its result with
`surftap_await_approval`.

Revoking a browser never gives a token more access. The browser's ID stays on
the token's list, shown as no longer paired, and allows nothing; a token whose
only browser was revoked can use none. After **Forget hub** a browser pairs
again with a new `instanceId`, so add that one to the list. A browser that
pairs again with its old key keeps its `instanceId`, and tokens that list it
can use it again. Take the ID off the list if you do not want that.

Then point the agent at the hub with the token as a bearer credential, for
example in Claude Code:

```bash
claude mcp add --transport http surftap http://127.0.0.1:8277/mcp \
  --header "Authorization: Bearer stp_..."
```

## Stdio bridge

An agent that only speaks MCP over stdio can run `surftap mcp` instead,
which relays each message to the hub. It reads the token from
`SURFTAP_TOKEN`, or from a file passed as `--token-file` (which wins), and
the hub from `--hub` or `SURFTAP_HUB_URL` (default
`http://127.0.0.1:8277`):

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

## Agent skill

[`skills/surftap`](../skills/surftap/SKILL.md) teaches an agent to work
through SurfTap carefully: ask which browser you mean, preview large changes,
wait for approvals, and point you to a restore after a mistake. For agents
that load skills from a folder, copy it there from a checkout of this
repository. For Claude Code:

```bash
mkdir -p ~/.claude/skills
cp -R skills/surftap ~/.claude/skills/
```

## Tools

So far the hub offers `surftap_list_targets` (the paired browsers the token
can use, ranked by an optional query), `surftap_get_capabilities` (a browser's bookmark roots, the
paths they map to, and its access settings), the read tools
`bookmarks_get_tree`, `bookmarks_get_children`, `bookmarks_get`,
`bookmarks_search`, and `bookmarks_backup`, and the changes
`bookmarks_create`, `bookmarks_update`, `bookmarks_move` (all `write`), and
`bookmarks_delete` (`delete`), and `bookmarks_batch`, which runs up to 5,000 of
those in order under one approval; a create in a batch can name its new
folder with a `ref` such as `$daily` for later steps to use, and `dryRun`
previews the changes with only read access. A batch (other than a dry run)
of more than 200 operations, or whose deletes remove more than 50 items,
always asks, even in an unlock window, and its card shows the counts and needs a second click
to confirm them. Changes address bookmarks and folders by ID,
never by path, and cannot touch the top-level folders or managed bookmarks.

Beyond the token's access and browsers, each browser gates its bookmark tools itself; listing targets, checking
capabilities, and collecting an existing request's result with
`surftap_await_approval` need no new approval. See [Approvals and browser
settings](./approvals.md). Updates, moves, deletes, and batches (other
than dry runs) containing any of them save a backup first; see
[Backups and restore](./backups.md).

The hub runs MCP in stateless JSON mode, so it sends no progress
notifications while a call waits, and an agent cannot cancel a waiting
request; it expires or you deny it.
