# Safari Extension Wrapper (Placeholder)

Status: placeholder, not implemented in `0.1.0`.

## Why this directory exists

Apple Safari requires a native macOS Xcode Swift host application wrapper to
package and load a Safari Web Extension, even when the JavaScript and UI logic
is shared with [`../webext/`](../webext/).

## Why Safari is deferred past `0.1.0`

`surftap` `0.1.0` focuses on complete bookmark control. Apple Safari does not
implement the `bookmarks` (or `history`) WebExtension API, so Safari cannot
participate in `0.1.0`.

This directory will host the Xcode wrapper project once `surftap` adds
capabilities that Safari WebExtensions do support (such as `tabs` and
`windows`) and negotiates capabilities dynamically per connected browser.
