# Contributing

## Development Setup

```sh
mise trust
mise install
mise run ci
```

`mise run ci` runs every check CI runs. `mise tasks` lists the individual tasks.

See [Development](./docs/development.md) to run a hub locally and to work on
several branches at once.

## Commit Messages

Use Conventional Commit-style subjects, imperative and under 72 characters:

```text
<type>: <imperative summary>
```

Common prefixes:

- `feat`: user-facing features
- `fix`: bug fixes
- `docs`: documentation and repo guidance
- `ci`: CI and release automation
- `build`: build system, packaging, and toolchain
- `deps`: dependency updates
- `docker`: Docker image and base image updates
- `test`: tests and test infrastructure
- `refactor`: behavior-preserving code changes
- `chore`: repository maintenance
- `perf`: performance improvements

Keep each commit focused on one coherent purpose.

## Pull Requests

- Run `mise run ci` before opening a pull request, and mention any skipped
  checks and why.
- Merge with a merge commit. Do not squash or rebase-merge; commit history is
  preserved.
- Delete the branch after merging.
