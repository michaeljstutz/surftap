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

- **Local loopback hardening:** the hub binds to `127.0.0.1` by default,
  validates extension `Origin` and `Host` headers to prevent cross-site
  WebSocket hijacking (CSWSH), and requires a paired per-instance bearer
  token.
- **Remote / Docker hubs:** TLS terminates externally (reverse proxy or
  Tailscale) so extensions connect over `wss://` and MCP clients connect over
  `https://` with bearer authentication.
- **No remote code execution:** MCP tool calls dispatch strictly to static,
  schema-validated handlers bundled inside the extension.
- **User-controlled access leases:** each browser extension enforces its own
  access mode (`off`, `manual`, `pre-accept`, `auto-accept`) and timed unlock
  expiry (`unlockExpiresAt`) independently of the hub.
