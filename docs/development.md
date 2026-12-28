# Development

How to set up a checkout, run a development hub, and work on several branches
at once in separate worktrees.

## First-time setup

You need [mise](https://mise.jdx.dev) and
[BindPort](https://github.com/bindport/bindport), which gives each worktree its
own port. [Paseo](https://github.com/getpaseo/paseo) is optional.

Run this once in the main checkout:

```bash
mise trust
./scripts/setup-worktree.sh
```

The script installs the pinned tools and fetches the hub's and extension's
dependencies. Run it in any worktree you create without Paseo.

In a new worktree, the script reuses the main checkout's `mise trust` approval
only if `mise.toml` is identical. If it differs, review it and run `mise trust`
yourself.

## Run a hub

```bash
bindport run hub                 # build and start the hub
bindport open hub --print        # print its address
mise run hub:cli admin           # print a sign-in link for the admin UI
mise run hub:cli pair            # pair a browser
```

Each worktree's hub has its own port, which stays the same across restarts, and
keeps its data in the gitignored `data/` folder at the root of the worktree.
`mise run hub:cli` runs any [CLI command](./cli.md) against that hub.

Without BindPort, `mise run hub:dev` starts the hub on `127.0.0.1:8277`, so
only one can run at a time.

## Paseo workspaces

`paseo.json` configures new worktrees. Setup runs `scripts/setup-worktree.sh`,
and each workspace has these scripts:

| Script | What it does |
|---|---|
| `hub` | Runs the hub on the workspace's BindPort port |
| `admin-link` | Prints a sign-in link for that hub's admin UI |
| `extension` | Builds the Chromium extension |
| `check` | Checks formatting, lints, and types |
| `test` | Runs the hub and extension tests |
| `ci` | Runs `mise run ci`, one worktree at a time |

Paseo reads the setup commands from the branch a worktree starts from, so
changes to them reach new worktrees only after they merge.

Do not turn on a Paseo tunnel for the hub. It gives the hub a public address.

## Test from another machine

To use a browser on another machine with a worktree's hub, forward the hub's
port over SSH. Run this on the machine with the browser, with the port from
`bindport open hub --print`:

```bash
ssh -N -L 29449:127.0.0.1:29449 <dev-machine>
```

The admin links and pairing strings the hub prints then work there unchanged.
Use the same port number on both sides.

To test the extension as well, build it in the worktree with
`mise run webext:build` and copy it over:

```bash
rsync -a <dev-machine>:<worktree>/extensions/webext/.output/chrome-mv3/ ~/surftap-dev/<branch>/
```

Load that folder with Load unpacked. The browser treats each folder as a
separate extension with its own pairing, so builds from several branches can be
loaded side by side. After copying a new build, reload the extension on the
extensions page.

## Work on several branches

Use one worktree, one branch, and one pull request per change. Branches that
change different areas can move in parallel. Keep each of these to one open pull
request at a time, because parallel edits conflict or need regenerating:

- the wire protocol: `hub/crates/surftap-protocol/`, `protocol/`, and
  `extensions/webext/src/generated/`
- `hub/Cargo.toml` and `hub/Cargo.lock`
- `extensions/webext/pnpm-lock.yaml`
- `mise.toml` and `mise.lock`

If `main` changes a file your branch also changes, merge `main` into the branch
and run `mise run ci` again before merging.

Each worktree has its own `hub/target`, which starts at about 2 GB and grows
well past 10 GB with tests and coverage. Do not share one `CARGO_TARGET_DIR`
between worktrees: builds wait on each other and overwrite the same binary.
Archiving a Paseo worktree deletes its build output, along with its `data/`
folder.

## Troubleshooting

| Problem | What to do |
|---|---|
| `Config files ... are not trusted` | Review `mise.toml`, then run `mise trust` in that checkout. mise can ask again after `mise.toml` changes |
| `Tool not installed for shim: cargo` | Another checkout may be running `mise install`, which reinstalls Rust each time. Wait a few seconds and retry. If it persists, run `./scripts/setup-worktree.sh` |
| The hub has no port or the wrong one | Run `bindport doctor` and `bindport status` in that worktree |
| The hub returns 403 to a browser on another machine | Open it as `127.0.0.1` or `localhost` through the SSH forward, not by the dev machine's name |
