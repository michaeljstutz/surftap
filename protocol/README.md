# Protocol Contract

Shared wire-protocol definitions and golden fixtures for `hub/` (Rust) and
`extensions/webext/` (TypeScript).

## Parity rule

Both `hub/` (`cargo test`) and `extensions/webext/` (`pnpm test`) load and
validate the JSON files in `fixtures/`:

- `fixtures/target-routing.json`: target key normalization rules (`"Mac Mini"`,
  `"mac-mini"`, and `"macmini"` fold identically) and structured target fields.
- `fixtures/bookmark-node.json`: normalized cross-browser `BookmarkNode`
  representation covering Chromium and Firefox root roles (`bar`, `other`,
  `menu`, `mobile`) and node kinds (`bookmark`, `folder`, `separator`).

Update fixtures alongside any protocol change so Rust and TypeScript stay in
lockstep.
