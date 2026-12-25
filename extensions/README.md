# Browser Extensions

Browser format map for `surftap`.

| Directory | Format | Covered browsers | Status |
|---|---|---|---|
| [`webext/`](./webext/) | W3C WebExtension MV3 (WXT + TypeScript) | Chromium family (Brave, Chrome, Edge, Vivaldi, Arc, Opera) and Firefox/Gecko (`-b firefox`) | Active (`0.1.0` Chromium; `0.2.0` Firefox) |
| [`safari/`](./safari/README.md) | Apple Safari Web Extension (Xcode Swift wrapper) | Safari (macOS) | Placeholder (deferred past `0.1.0`) |

## Why Firefox lives inside `webext/`

WXT compiles both Chromium MV3 and Firefox MV3 bundles from the same
TypeScript source tree using a normalized `browser.*` API wrapper. Keeping
both targets in `webext/` avoids duplicating bookmark handlers, protocol
parsing, and popup UI across two folders.
