# Feature switches

The streamlining roadmap removed backend surfaces without deleting them. The
front end still has one switch for that, `src/app/surfaces.ts`. This page
describes its backend counterpart: one Cargo feature per workstream, in
`crates/robi/Cargo.toml`, all off by default.

Read [streamlining.md](../../streamlining.md) for what each workstream removes.
The design pages for the gated surfaces were deleted with them; `git log` on
`docs/src/design/` has them if a flag comes back on.

## The flags

| Feature | Restores | Workstream |
|---|---|---|
| `read-tools` | `read_file`, `list_dir`, `find`, `grep` | S1 |
| `review` | the `/chat_sessions/{id}/review` routes and the baseline reader | S2 |
| `edit-tools` | `write_file`, `edit_file`, `delete_file` | S1 |
| `docs-viewer` | `/workspaces/{id}/docs` and its literal search | S5 |

`default = []`. The streamlined harness ships; a feature is the return path.

S3 (the semantic index) and S4 (the language-server tools) are past the feature
stage. Their code, `crates/robi-index`, and the LSP client are deleted, so no
flag restores them. See [streamlining.md](../../streamlining.md) for what a
return would need.

## What a flag brings back

- **`edit-tools`** registers `write_file`, `edit_file`, and `delete_file`. The
  model edits with exact search-and-replace, never a patch it wrote, and a
  match that is not exact fails. Each tool returns the diff of what landed. The
  first write of a path in a session stores the file's prior body as a
  baseline, so the session can be diffed and reverted without git.
- **`review`** serves `GET /api/v1/chat_sessions/{id}/review` and its file
  routes, which diff those baselines against the disk. The app has no screen
  that calls them.
- **`read-tools`** registers `read_file`, `list_dir`, `find`, and `grep`. Their
  path rules are the same ones `shell` uses, in
  [read-tools.md](../tools/read-tools.md).
- **`docs-viewer`** serves the four `/workspaces/{id}/docs` routes: a markdown
  listing, a literal search, a read, and a save that sends a change set and
  three-way merges it against the disk. The front end for them is deleted:
  `src/features/docs/`, `src/api/docs.ts`, and `src/state/docsStore.ts` would
  need to come back, along with the route in `chatRoutePaths`.

## The edges

One feature edge is left, and it is not decoration:

- **`edit-tools = ["review"]`** — the edit tools and their tests use
  `review::{diff, hunks_for_session, reject}` to render a change. Writes without
  the review half would be writes with no diff.

Two dependencies arrive with a feature rather than with the default build:

- **`read-tools = ["dep:ignore"]`** — `find` and `grep` walk with `ignore`.
  `globset` is not here: the MCP `tools` filter needs glob matching in every
  build, so that dependency is unconditional.
- **`docs-viewer = ["dep:ignore"]`** — the docs listing and its literal search
  walk with `ignore`.

`review/diff.rs` is **unconditional**: `agent/docs/merge.rs` is kept in the tree
(S5) and needs it. Only `review/session.rs` is gated.

## The rule

Gate three things together, and gate nothing else:

1. the **module** (`#[cfg(feature = "…")] mod …;`),
2. its **registration** in `tools/mod.rs` or `web_api/mod.rs`,
3. its **OpenAPI entry** — every `paths(...)` and `schemas(...)` it contributes.

Never gate a handler body. Never gate an item in `robi-core`: the loop learns
nothing about these features. A struct field only a gated module reads goes with
that module, with `#[cfg]` on the field line itself, in the struct and in every
literal that sets it.

## Testing the restore path

The default build compiles no gated module, so a wrong `#[cfg]` is invisible
until every feature is on:

```sh
make lint-restore   # cargo clippy --workspace --all-targets --all-features
make test-restore   # cargo test --workspace --all-features
```

CI runs both in the `rust-restore` job. Treat a change to the feature graph as a
change to that job's cost, not to its existence.

`--all-features` is not the old behaviour. With every feature on, Ask has a
read-only shell it never had and subagents cannot write — that is S7 and S8, and
it stays on in both builds.
