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

## Handshake signing

Each side signs a transcript of length-prefixed fields (big-endian `u32`
length, then the bytes):

- Hub, in `hello_ack`: `surftap-hub-v1`, extension nonce, hub nonce,
  `instanceId`.
- Extension, in `auth`: `surftap-ext-v1`, extension nonce, hub nonce, `hubId`.

`instanceId` and `hubId` are `tgt_` or `hub_` followed by the lowercase
base32 of the first 10 bytes of SHA-256 over the Ed25519 public key. Nonces,
public keys, and signatures travel as base64url without padding.
