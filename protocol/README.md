# Protocol Contract

Golden fixtures shared by `hub/` (Rust, `surftap-protocol` crate) and
`extensions/webext/` (TypeScript). No schema files exist yet; the types live in
`hub/crates/surftap-protocol/src/lib.rs` and
`extensions/webext/src/protocol.ts`.

## Parity rule

Both `mise run hub:test` and `mise run webext:test` load the JSON files in
`fixtures/`. Both sides reject keys their types do not declare, and the Rust
side checks that each fixture round-trips unchanged.

- `fixtures/target-routing.json`: target key normalization cases (ASCII
  whitespace, `-`, and `_` removed; ASCII letters lowercased; non-ASCII passed
  through unchanged), a sample target identity, and the unlock durations.
- `fixtures/bookmark-node.json`: normalized `BookmarkNode` trees for the
  Chromium `bar` and `other` roots, covering `folder` and `bookmark` kinds.
  `menu`, `mobile`, `separator`, and Firefox root GUIDs are not covered yet.

Update fixtures alongside any protocol change so Rust and TypeScript stay in
lockstep.
