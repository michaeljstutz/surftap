# Protocol Contract

The Rust types in `hub/crates/surftap-protocol` are the source of truth for the
wire protocol shared by `hub/` and `extensions/webext/`.

## Generated files

- `schema/protocol.schema.json`: JSON Schema (draft 2020-12) exported from the
  Rust types with `schemars`.
- `extensions/webext/src/generated/`: TypeScript types
  (`json-schema-to-typescript`) and precompiled Ajv validators generated from
  that schema. The validators contain no `eval` or `new Function`, so they run
  under the MV3 content security policy.

After changing a protocol type, run `mise run protocol:generate` and commit the
results. `mise run hub:test` fails if the schema is stale, and
`mise run webext:test` fails if the generated TypeScript is stale.

## Unknown fields

The extension rejects unknown keys in hub messages. The hub tolerates unknown
fields in extension messages, so a newer extension can add optional fields
without a protocol version bump.

## Fixtures

Both `mise run hub:test` and `mise run webext:test` load the JSON files in
`fixtures/`.

- `fixtures/target-routing.json`: target key normalization cases (ASCII
  whitespace, `-`, and `_` removed; ASCII letters lowercased; non-ASCII passed
  through unchanged), a sample target identity, and the unlock durations.
- `fixtures/bookmark-node.json`: normalized `BookmarkNode` trees for the
  Chromium `bar` and `other` roots, covering `folder` and `bookmark` kinds.
  `menu`, `mobile`, `separator`, and Firefox root GUIDs are not covered yet.
- `fixtures/handshake-vectors.json`: the protocol version, RFC 8032 Ed25519
  test 1, fixed hub and extension keys with their derived `hubId` and
  `instanceId`, nonces, the expected signing transcripts, and their
  signatures. Rust (`ed25519-dalek`) and WebCrypto must both reproduce them.
- `fixtures/pairing-vectors.json`: a pairing secret and its encodings,
  pairing-string parse cases, the commitment, MAC and code inputs, both MACs,
  and the confirmation code (with and without an alias). Rust (`hmac`, `sha2`)
  and WebCrypto must both reproduce them.

## Handshake signing

Each side signs a transcript of length-prefixed fields (big-endian `u32`
length, then the bytes):

- Hub, in `hello_ack`: `surftap-hub-v1`, extension nonce, hub nonce,
  `instanceId`.
- Extension, in `auth`: `surftap-ext-v1`, extension nonce, hub nonce, `hubId`.

`instanceId` and `hubId` are `tgt_` or `hub_` followed by the lowercase
base32 of the first 10 bytes of SHA-256 over the Ed25519 public key. Nonces,
public keys, and signatures travel as base64url without padding.

## Keepalive

After `ready`, the extension sends `ping` once 20 seconds pass without a
message from the hub, and the hub answers `pong`, also while a pairing request waits for approval. The traffic keeps the
Chrome MV3 service worker from idling out, and a missing `pong` tells the
extension to reconnect.

## Tool calls

After `ready`, the hub sends `call` with a `callId`, the tool name, the
calling MCP token's name, its `callerId`, and the arguments. `callerId` is
derived from the token and is never reused, unlike the name, which a new
token may take after the old one is revoked. The extension answers with
`call_result` (the tool's result) or `call_error` (a `ToolErrorCode` such as
`unknown_tool`, `invalid_args`, `approval_required`, or `not_found`, plus a
message) carrying the same `callId`.
Calls may overlap, and answers may come in any order. `callId` counts up per
connection and wraps at 2^32.

A call that needs the user's approval is answered at once with
`call_pending` (`callId`, the browser's `requestId`, and `expiresAt` as an
RFC 3339 time), and its final `call_result` or `call_error` (such as `denied`,
`expired`, or `paused`) follows later on the same `callId`. Calls with the
same `requestId` share one approval. The hub gives each request its own
`apr_` ID for MCP clients, holds the MCP call for up to 45 seconds, and then
answers with `approval_pending`; the request ends when its connection closes.
A browser with too many waiting requests answers `too_many_pending`.

The extension also sends `status` after `ready` and whenever its gate changes:
its `Access` report and how many requests wait for approval.
`surftap_list_targets` shows the latest one for each connected browser.

The tool name is a plain string rather than an enum, so an extension that
handles `call` but predates a tool answers `unknown_tool` instead of rejecting
the message. The extension runs only tools in its bundled handler table.
Argument types (such
as `GetTreeArgs`, which the extension validates and which reject unknown
fields) and result types (such as `Capabilities` and `NodesResult`, where the
hub ignores fields it does not know) are in the schema.

Every message is limited to 64 KiB. A result whose JSON text is longer
than 8192 UTF-16 code units goes as `call_result_part` messages instead:
consecutive pieces of that text, never splitting a surrogate pair, the
final one marked `last`. The hub holds up to 16 MiB of such text per
connection, across all calls answering in parts at once.

A running call can ask the hub to save a snapshot first: the extension sends
the JSON text of a `SnapshotData` (every node, flat and in tree order) as
`snapshot_part` messages, split the same way and counted against the same
16 MiB. After the `last` piece the hub answers `snapshot_saved` with a
`SnapshotResult`, or `snapshot_failed` with a message, on that `callId`. A
call that changes bookmarks must not go ahead without `snapshot_saved`.

## Pairing

A new extension pairs over `/ws` before it has a key the hub trusts:

1. The hub shows a pairing string: its WebSocket URL with an 80-bit secret in
   the fragment, as 16 Crockford base32 characters in groups of four, e.g.
   `wss://hub.example.ts.net/ws#7K2M-QX9D-4HRT-W8NP`. The extension accepts
   the secret in any case, with or without dashes.
2. `pair_hello` (extension): public key, `machine`, `profile`, optional
   `alias`, `meta`, and `extCommit`, a SHA-256 commitment to a fresh nonce.
3. `pair_hello_ack` (hub): `hubId`, hub public key, hub nonce, and `hubMac`.
   The extension stops unless `hubMac` verifies.
4. `pair_confirm` (extension): the nonce behind `extCommit` and `extMac`.
5. Both sides show a 6-digit confirmation code. After the operator approves
   at the hub, it sends `pair_complete` and stores the key; the extension
   then reconnects with the normal handshake.

`extNonce`, `hubNonce`, `extCommit`, `hubMac`, `extMac`, and both public keys
travel as base64url without padding and enter transcripts as their decoded
bytes. Labels, `hubId`, `instanceId`, `machine`, `browser`, `profile`, and the
alias enter as UTF-8. Labels and inputs, each a length-prefixed transcript as
above:

- Commitment: SHA-256 of `surftap-pair-commit-v1`, extension nonce.
- MAC fields: `hubId`, hub public key, `instanceId`, extension public key,
  `extCommit`, hub nonce, `machine`, `meta.browser`, `profile`, alias (empty
  when absent).
- `hubMac`: HMAC-SHA256 keyed by the secret over `surftap-pair-hub-v1` and the
  MAC fields.
- `extMac`: the same over `surftap-pair-ext-v1`, the MAC fields, and the
  extension nonce.
- Code: the first 4 bytes of SHA-256 over `surftap-pair-code-v1`, the MAC
  fields, and the extension nonce, as a big-endian `u32` mod 1,000,000,
  zero-padded to six digits (`fixtures/pairing-vectors.json` includes a code
  with leading zeros).

The commitment stops a man-in-the-middle who holds a leaked secret from
choosing its nonce last and trying values until both codes match. Other
`meta` fields stay informational and unauthenticated.
