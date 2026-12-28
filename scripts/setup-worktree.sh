#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

is_trusted() { [[ "$(cd "$1" && mise trust --show)" == *"/mise.toml: trusted"* ]]; }

# Trust does not always carry over to worktrees. Reuse the main checkout's
# approval only when the config is byte-identical.
if ! is_trusted .; then
    main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
    if is_trusted "$main" && cmp -s "$main/mise.toml" mise.toml; then
        mise trust mise.toml
    else
        echo "setup-worktree: review mise.toml, run 'mise trust' here, then rerun $0" >&2
        exit 1
    fi
fi

# `mise install` always reinstalls Rust, and cargo calls in other worktrees fail
# while it does. Skip it when nothing is missing.
missing="$(mise ls --current --missing --no-header)"
if [[ -n "$missing" ]]; then
    mise install --locked
fi
mise exec -- cargo fetch --locked --manifest-path hub/Cargo.toml
mise run webext:install
