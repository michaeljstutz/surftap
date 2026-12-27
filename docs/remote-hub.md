# Remote hubs

To let browsers and agents on other machines use a hub, keep the hub on
loopback and put TLS in front of it with Tailscale Serve or a reverse proxy.
Extensions then connect over `wss://`, and agents and the admin UI over
`https://`. Do not expose the hub's own port beyond loopback: plain HTTP
gives away MCP tokens and admin session cookies to anyone on the network.
[SECURITY.md](../SECURITY.md#remote-hubs) has the requirements this page
follows.

## 1. Put TLS in front

**Tailscale Serve.** With HTTPS certificates turned on for your tailnet,
run on the hub's machine:

```bash
tailscale serve --bg 47831
```

The hub is then at `https://<machine>.<tailnet>.ts.net` for devices on your
tailnet.

**A reverse proxy.** Any proxy works if it passes the original `Host` and
`Origin` headers through unchanged and allows WebSocket upgrades. Caddy does
both by default:

```text
hub.example.com {
    reverse_proxy 127.0.0.1:47831
}
```

CLI commands keep working only on the hub's machine. The admin API refuses
requests carrying the public hostname, so ordinary requests through the
proxy cannot reach it. A client can still send a loopback `Host` through a
proxy that does not check it, such as Tailscale Serve, so the admin key,
which never leaves the hub's machine, remains what guards the API. Caddy
answers only for the hostnames in its config.

## 2. Tell the hub its name

Start the hub with the hostname from step 1 (here `hub.example.ts.net`)
allowed, and the URL extensions should use:

```bash
SURFTAP_ALLOWED_HOSTS=hub.example.ts.net \
SURFTAP_PUBLIC_URL=wss://hub.example.ts.net/ws \
surftap serve
```

With Docker, set both under `environment:` in `docker-compose.yml` and keep
its port published on host loopback only, as it is by default. See
[Configuration](./configuration.md).

## 3. Pair browsers

Run `surftap pair` (or use the admin UI) as before. The pairing string now
carries the `wss://` URL, so a browser on any machine that can reach it can
pair. A browser paired earlier keeps the URL it paired with: one on the
hub's machine can keep using loopback, and one elsewhere has to use
**Forget hub** and pair again.

## 4. Connect agents

Point agents at `https://hub.example.ts.net/mcp` with their token, or run
the stdio bridge on the agent's machine:

```bash
claude mcp add surftap -- surftap mcp --hub https://hub.example.ts.net \
  --token-file ~/.config/surftap-token
```

## 5. Sign in to the admin UI

`surftap admin` on the hub's machine prints a sign-in link using the public
URL (`https://hub.example.ts.net/admin/login#...`). Open it on any machine
within 2 minutes. Sessions last 24 hours.
