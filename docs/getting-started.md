# Getting started

This guide runs a hub on one machine, pairs a Chromium browser (Brave,
Chrome, or another, version 137 or later) on the same machine, and connects
an agent. To reach the hub from other machines afterwards, see
[Remote hubs](./remote-hub.md).

## 1. Install the hub

Pick one:

- **Release binary.** Download the `surftap-v<version>-<target>.tar.gz` for
  your platform (Linux or macOS, x86_64 or arm64) and `SHA256SUMS` from the
  GitHub release, check it, and put `surftap` on your `PATH`:

  ```bash
  sha256sum --check --ignore-missing SHA256SUMS   # macOS: shasum -a 256 -c --ignore-missing SHA256SUMS
  tar -xzf surftap-v*-*.tar.gz surftap
  mkdir -p ~/.local/bin && install -m 755 surftap ~/.local/bin/
  ```

  Make sure `~/.local/bin` is on your `PATH`.

- **Docker image.** `ghcr.io/michaeljstutz/surftap` for `linux/amd64` and
  `linux/arm64`. Use the repository's `docker-compose.yml`, replacing its
  `build:` block with `image: ghcr.io/michaeljstutz/surftap:latest` (or
  `:nightly`). See [Docker](../README.md#docker-multi-machine-hub).

- **From source.** With the repository checked out, run `mise trust` and
  `mise install`, then `cd hub && cargo install --locked --path crates/surftap`.

## 2. Start the hub

```bash
surftap serve
```

or `docker compose up -d`. The hub listens on `127.0.0.1:8277` and keeps
its keys and state in its data dir (see [Configuration](./configuration.md)).
Keep it running; the steps below talk to it. With Docker, run each
`surftap` command below as `docker compose exec surftap surftap ...`.

## 3. Install the extension

Unzip the release's `chrome` zip, or build it from source with
`mise run webext:install` and then `mise run webext:build`, which writes
`extensions/webext/.output/chrome-mv3`.
Open `brave://extensions` or `chrome://extensions`, turn on Developer mode,
choose Load unpacked, and select the unzipped folder. Pin the SurfTap
toolbar button.

Each merge to `main` also uploads an unpacked nightly build, kept for as long
as the repository keeps workflow artifacts (90 days by default). Download the
one that matches the newest nightly image with the
[GitHub CLI](https://cli.github.com), then load the folder, or click reload on
the extension's card if you already loaded it:

```bash
run=$(gh run list -R michaeljstutz/surftap -w ci.yml -b main -s success -L 1 --json databaseId -q '.[0].databaseId')
rm -rf ~/.local/share/surftap-ext
gh run download "$run" -R michaeljstutz/surftap -n surftap-chrome-nightly -D ~/.local/share/surftap-ext
```

Keep the run ID: without it, `gh` can pick an older build.

## 4. Pair the browser

```bash
surftap pair
```

Click the SurfTap toolbar button and choose **Pair this browser**, which
opens a tab. Paste the pairing string there, change the machine and profile
names if you like (and add an optional alias), and submit. Check that the tab
and the terminal show the same 6-digit code, then confirm in the terminal.
The popup then shows the browser as Online. More in
[Pairing a browser](../README.md#pairing-a-browser).

## 5. Connect an agent

Create a token for the agent and give it to the agent's MCP settings, for
example in Claude Code:

```bash
surftap tokens create claude-code   # read only; add --access write,delete to allow changes
claude mcp add --transport http surftap http://127.0.0.1:8277/mcp \
  --header "Authorization: Bearer stp_..."
```

The token can use every browser you pair; to limit it to some, see
[Limit a token to certain browsers](./agents.md#limit-a-token-to-certain-browsers).
Agents that only speak stdio can use `surftap mcp` instead; see
[Connecting an agent](./agents.md).

## 6. Try it

Ask the agent to list your browsers, then to search your bookmarks. The
search needs `read` access, so the browser shows a notification and the
popup a card: approve it once, or approve and unlock for a while. See
[Approvals and browser settings](./approvals.md) for what each choice
allows, and `surftap activity` for a record of the calls.

If something does not connect, see [Troubleshooting](./troubleshooting.md).
