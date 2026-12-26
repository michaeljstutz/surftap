# Security Policy

## Supported versions

`surftap` is pre-1.0 (`0.0.x`, initial scaffold). Only the latest release and
`main` receive security fixes. There are no backports.

## Reporting a vulnerability

Report suspected vulnerabilities privately via GitHub's **Report a
vulnerability** button under the repository's **Security** tab (Security
Advisories). Do not open a public issue for security bugs.

Please include the affected version or commit, reproduction steps, and impact.
This is a small project maintained on a best-effort basis: expect an initial
response within roughly a week.

## Current state

The scaffold hub serves only an unauthenticated `GET /healthz` (service name
and version). It has no WebSocket, MCP, pairing, or token handling yet, and
the extension does not connect to it. Do not expose the hub beyond loopback
until the controls below are implemented.

## Planned security model (`0.1.0`)

These are design requirements, not shipped behavior:

- **Connection filtering:** the hub binds to `127.0.0.1` by default. On every
  bind address it rejects web-page `Origin` headers on the extension
  WebSocket (cross-site WebSocket hijacking) and checks `Host` against an
  allowlist (DNS rebinding).
- **Mutual authentication:** the hub and each extension hold their own Ed25519
  keys and prove possession on every connection, the hub first. Neither side
  stores the other's private key, so a leaked hub data volume cannot
  impersonate an extension, and an impostor process on the hub port cannot
  send commands.
- **Pairing:** a one-time pairing string carries an 80-bit secret that
  authenticates the public-key exchange. Both sides then show a matching
  6-digit code, and the hub stores the new key only after the user confirms.
- **Agent and admin credentials:** MCP clients use named, individually
  revocable tokens stored as hashes. The admin interface is unlocked only by a
  CLI command run on the hub host, and admin credentials cannot call MCP tools.
- **Remote / Docker hubs:** TLS terminates externally (reverse proxy or
  Tailscale) so extensions connect over `wss://` and MCP clients over
  `https://`.
- **No remote code execution:** MCP tool calls dispatch strictly to static,
  schema-validated handlers bundled inside the extension.
- **User-controlled access:** each browser extension decides which
  capabilities it offers and when they are available (always, or only inside
  a timed unlock window the user opens), independently of the hub. Approvals
  happen only in the browser.
