# Streamlining Roadmap

This page sketches a smaller Robi: one
general-purpose tool instead of a suite of specialised ones, fewer surfaces, and
a shell that spends its width on the conversation. All nine workstreams,
S1 to S9, have shipped. This page records what each one removed and why.

Nothing was deleted to get there. Each backend surface sits behind a Cargo
feature, off by default, exactly as the front end has one switch in
`src/app/surfaces.ts`: [feature-switches.md](design/core/feature-switches.md).

The premise is that a **minimalist harness** can outperform a complex one. A
small tool set with good prompts gives the model fewer ways to choose wrong, and
a shell is the one interface that already knows how to read, search, edit, and
verify a repository. The counter-premise is just as important: every tool we
remove is a guarantee we stop enforcing in code and start enforcing in prompt
copy.

Read [roadmap.md](roadmap.md) first for the shipped milestones. This page
describes M11, which subtracts from them.

## What shipped

Nine workstreams removed a **surface**, and the backend ones removed their
routes and tools too. The first pass kept each backend surface behind a Cargo
feature in `crates/robi/Cargo.toml`, off by default, gating the module, its
registration, and its OpenAPI entry together. S3 and S4 are now past that stage:
the index, the language-server client, and the tree-sitter outline are deleted,
and no flag restores them. The front end keeps its own switch in
`src/app/surfaces.ts`.

| # | What the app lost |
|---|---|
| S1 | `read_file`, `list_dir`, `find`, `grep`, `write_file`, `edit_file`, and `delete_file`. The shell reads, searches, and edits; the prompt carries the forms |
| S2 | The review screen, its route, its three API routes, and the `N files edited` strip. `git diff` is the review path |
| S3 | The index status pill, the `robi.index.v1.progress` event, the `semantic_search` tool, `IndexHub`, the two `/index` routes, and `crates/robi-index` |
| S4 | The five language-server tools, the `lsp` setting, and the LSP client in `agent/lsp/` |
| S5 | The `#/docs` route, the docs screen, the editor, the chat tray, the toggle, and the four docs routes |
| S6 | The permanent left sidebar. Navigation is one bar across the top; the transcript gets the full width |
| S7 | The agent's ability to write from Ask or Plan. Ask holds a read-only shell; Plan may write only `.robi/plans` |
| S8 | A subagent's ability to write. Both child modes are read-only |
| S9 | `todos` and `write_plan`. A plan is `.robi/plans/<name>/PLAN.md` plus `TODO.md`, written and ticked with the shell |

`src/app/surfaces.ts` is the front-end switch: `docsViewer` and `reviewScreen`
are off, `topBarShell` is on. `topBarShell` is a layout flag only — it never
gates a backend call (D5). The `indexStatus` flag is gone: with the index off
there is nothing for it to show.

`crates/robi/Cargo.toml` is the backend switch. `default = []`, and four
features restore one workstream each: `read-tools`, `edit-tools`, `review`,
`docs-viewer`. S3 and S4 are not flags: their code is deleted. `make
lint-restore` and `make test-restore` compile and test the remaining restore
path, and CI runs both — a missing feature edge fails only there. See
[feature-switches.md](design/core/feature-switches.md).

Two prerequisites grew out of S1. **S7** was already required because a shell in
Plan is an editor in Plan. **S8 trimmed** became required because `explore` had
*only* read tools: removing them left it with nothing, so both child modes were
rebuilt on the read-only shell.

## Thesis

| Complex harness | Minimal harness |
|---|---|
| A tool per operation (`read_file`, `edit_file`, `write_file`, …) | One `shell` tool, plus a small set of read-only search tools |
| Tool schemas encode safety | The sandbox and approval policy encode safety |
| In-app review, docs, and index panes | The IDE, git, and a file browser do those jobs |
| A permanent navigation column | A top bar that yields width to the transcript |

The bet is that a strong model with `grep`, `cat`, `git diff`, and a shell writes
better code than a weaker model constrained by bespoke tools. If the bet is
wrong, the model burns turns on shell syntax and the harness gets slower, not
simpler.

## S1 — Shell-first editing

**Shipped as shell-only.** The first plan kept `find`, `grep`, `list_dir`, and `read_code`; the shipped
build removes them too, behind `--features read-tools`. `read_code` went further
still: it was the last user of the tree-sitter outline, so it is deleted with
S3's grammar crates, and `read_file` is the window into a source file. The shell
is the only interface to the workspace by default, and the prompt teaches the
forms.

That widened the prerequisites. `explore` had only read tools and no shell, so
removing them would have left it with nothing: both child modes were rebuilt on
the read-only shell (S8 trimmed). And the prompt now covers reading, searching,
editing, and verifying, not just the three write operations.

### What the model is told

The prompt is the whole interface now, so the hints are product copy and need
the same review as a tool schema. The first cut:

| Job | Hint |
|---|---|
| Read a file | `sed -n '1,120p' path`, `cat path`, `head`/`tail`; no pager, no `less`, no `vim` |
| Read a slice by line | `sed -n '40,80p'` or `awk 'NR>=40 && NR<=80'` |
| Full overwrite | `cat > path <<'EOF' … EOF` — quoted delimiter, so `$` and backticks survive |
| Small exact replacement | A short Python script that reads, replaces one occurrence, asserts the count, and writes |
| Delete | `rm path`, after confirming the path with `ls` |
| Verify | `git diff -- path`, `git status --short`; read the diff before claiming success |
| Avoid | `sed -i` for multi-line or regex-heavy edits, interactive editors, commands that wait on stdin |
| Search | `grep`/`rg`; prefer the tools when they are registered |

Two hints carry most of the risk:

- **`sed -i` is the wrong default.** It is portable enough to seem safe and
  subtly different between GNU and BSD, and an unanchored pattern edits more
  than intended. A Python replace that asserts exactly one match fails closed.
- **`cat <<'EOF'` is the only reliable full overwrite.** An unquoted delimiter
  expands `$VAR` and backticks inside the file being written, which corrupts
  shell scripts and templates. The prompt must show the quoted form.

The existing `shell` tool already returns `exit_code`, `stdout`, `stderr`,
`truncated`, and `sandboxed`, plus a blocked-path hint. That is the feedback
loop the agent needs. Shell output compression (M9) becomes more important here,
because a shell-first agent produces more output, not less.

### What this costs

- **Checkpoints can no longer be recorded automatically.** The edit journal relied on `write_file` and
  `edit_file` to capture a baseline before their first write. A `shell` command
  is opaque, so the harness cannot know which paths it touched. S1 therefore
  depends on S2: either review and undo move to git, or a shell-first session
  has no per-session undo. Pretending to keep checkpoints without intercepting
  writes would be worse than removing them.
- **Ask and Plan must be pinned read-only first.** Once the shell is the editing
  interface, a mode that has a shell has an editor. S7 lands before S1 for that
  reason; without it, the mode policy silently widens.
- **Approval granularity changes.** A denied path currently becomes a prompt for
  that call. Under a shell, approval is for the command, and the command can
  touch many paths. The sandbox and the session path rules must stay the
  enforcement point; the prompt hints are convenience, not a boundary.
- **The prompt gets longer.** Deleting three schemas buys some tokens back, but
  the shell hints spend them.

## S2 — No in-app code review

**Shipped.** The screen, the strip, and `src/features/review/` are deleted. The
API routes are compiled only with `--features review`. Baselines are written
only by the `edit-tools` restore path.

What went:

- `GET /api/v1/chat_sessions/{id}/review`
- `GET /api/v1/chat_sessions/{id}/review/file`
- `POST /api/v1/chat_sessions/{id}/review`
- the `/sessions/:id/review` route and `src/features/review/`

The user reviews in an IDE or with `git diff`, which is where review already
happens for most people. The assistant can be asked to explain a diff, but it
does not own a review surface.

The review screen and checkpoint undo both read `session_file_baselines`, and a
shell-first agent cannot fill that table. Git is the undo. A session that wants
a snapshot can ask for `git stash` or a branch, under the same approval as any
other command. [Reviewing changes with git](guides/code-review.md) is the guide.

## S3 — No semantic index

**Removed.** The first pass gated the workstream behind `--features
semantic-index`. The code is now deleted:

- the `semantic_search` tool (`agent/tools/semantic_search.rs`);
- `IndexHub` and its leases (`agent/index.rs`);
- `GET`/`PUT /api/v1/workspaces/{id}/index` (`web_api/code_index.rs`);
- the `robi.index.v1.progress` event and its constant;
- the semantic engine in docs search, which is now a literal scan;
- `crates/robi-index`, and with it `fastembed`, `sqlite-vec`, `rusqlite`,
  `notify`, and the tree-sitter grammars.

The index status pill and the client's frame handling went in the first pass. A
cold start issues no index work and opens no embedding model, because there is
no embedder or index task left to start.

Agents did not call `semantic_search` enough to justify an embedding runtime, a
vector store, and a background index task. `grep` and `find` are the retrieval
path, and that is a real downgrade for "where is this concept handled?"
questions. The prompt says so honestly: search by identifier and filename first,
then read the hits.

The last user of the tree-sitter outline was `read_code`, so it goes with the
grammars rather than staying as a duplicate of `read_file`. `read_file` is the
window into a source file, and the shell covers the rest.

`~/.robi/index/<workspace_id>/` is no longer written. The workspace asset
cleaner still removes a directory an older install left behind.

## S4 — No LSP diagnostics

**Removed.** The first pass gated the five tools behind `--features lsp-tools`
and kept the client. With no tool driving it, the client is dead weight, so the
whole module is deleted: `agent/lsp/`, `agent/tools/lsp.rs`, and the `async-lsp`
and `futures-io` dependencies. `note_lsp` goes with it; nothing else invalidated
a server cache.

The two smaller decisions:

1. **Diagnostics only, or the whole LSP surface?** The whole surface. If the
   agents do not use diagnostics, they do not use symbol navigation either, and
   five tools sharing one hub is one subsystem, not five.
2. **What replaces verification?** The shell. `cargo check`, `tsc --noEmit`,
   `eslint`, and the project's own test command are already available through
   `shell` and are more honest than a diagnostics snapshot. The prompt hints say
   so.

`docs/src/reference/tools.md` has no language-server section, and the design
page for the client is deleted rather than bannered.

## S5 — No docs viewer

**Shipped.** The route is out of `chatRoutePaths`, `DocsScreen` and `ChatTray`
are out of `ChatChrome`, and the toggle is out of the bar. `src/features/docs/`,
`src/api/docs.ts`, and the docs store are deleted. A `#/docs` hash kept from an
older build is rewritten to the chat on startup.

The agent reads and writes markdown with the shell, so the model never needed
`web_api/docs.rs`. The routes are compiled only with `--features docs-viewer`.
`agent/docs/`, the change reconciliation and merge, stays unconditional so a
return does not have to rebuild it.

Docs search goes with the viewer, and its guide went with it. If search should
survive as a standalone surface, it needs its own entry point, which is a
different feature.

What a return needs is in [feature-switches.md](design/core/feature-switches.md).

## S6 — Top-bar shell

**Shipped.** `TopBar` renders one row over the window frame's strip: the workspace
dropdown, back and forward, the session title (which is also the Recents menu),
then New chat, Settings, and an overflow holding MCP marks and the API health
row. `Sidebar` and `ChatHeader` remain in the tree as the legacy branch behind
`showSurface('topBarShell')`; delete them a release after this shipped.

Remove the permanent left sidebar and give the transcript the full window width.
Everything the sidebar held moves into the top bar:

| Today (sidebar) | Tomorrow (top bar) |
|---|---|
| Workspace switcher | Workspace dropdown at the leading edge |
| Recents session list | Recents dropdown, with the current session title as the trigger |
| New chat | Icon button |
| Workspaces | Item in the workspace dropdown, not a separate page link |
| Settings | Icon button at the trailing edge |
| Chat/Docs toggle | Gone with S5 |
| History back/forward | Icon pair beside the title |
| Index status | Gone with S3 |
| API status, MCP tray | Stay in the top bar; MCP moves into an overflow icon |

The shell already has two vertical layers to work with: `WindowFrame` (the
draggable, route-tinted window chrome) and `ChatHeader` (the session header).
S6 should produce one bar, not two stacked bars. On macOS the leading edge
must leave room for the traffic lights; the existing `WindowFrame` padding rules
are the place to handle that.

Design constraints:

- **One row at the default width.** The title truncates before any control does.
  The primary actions (workspace, recents/new chat, settings) stay visible; the
  rest collapses into one overflow menu.
- **Dropdowns are menus, not panels.** Kobalte primitives styled with the tokens
  in [visual-style.md](design/shell/visual-style.md). No new hex values.
- **Keyboard and focus still work.** Every icon-only button needs an accessible
  name and a shortcut where the sidebar had one. A hover-only menu is not a
  replacement for a visible list.
- **Recents needs search.** A dropdown is worse than a list once a user has more
  than a screenful of sessions. Ship it with a filter field or cap it and link
  to the workspaces page.
- **State lives where it did.** `ChatChrome` keeps owning route and session
  state; only the presentation moves. Do not create a second source of truth for
  the selected workspace.

## S7 — Read-only shell in Ask and Plan

Today the mode's tool set decides who may write, and it does so by withholding
tools: Ask gets no `shell`, Plan gets a `shell` that can write anywhere the
sandbox allows, and Agent gets the edit tools too. Under S1 the shell becomes
the editing interface, so "Plan has a shell" quietly becomes "Plan can edit".
That must not happen.

Make read-only a property of the `shell` tool instance, not a consequence of
which tools were registered:

| Mode | Today | After S7 |
|---|---|---|
| Ask | No `shell` | `shell`, read-only |
| Plan | `shell`, full write inside the sandbox | `shell`, read-only |
| Agent | `shell`, full write inside the sandbox | unchanged |

Implementation shape:

- **A flag, not a second tool.** `Shell::new(ctx)` gains a `ShellAccess::ReadOnly`
  or `ReadWrite`. One tool, one schema, two policies; a separate `read_shell`
  tool would split the prompt and the tests for no benefit.
- **Enforce in the sandbox profile, not in the arguments.** A read-only call
  puts the workspace in `Profile::deny_writes` and refuses `write_paths`
  outright. Checking the command string for `>`, `rm`, or `tee` is not
  enforcement: `python -c`, `cp`, and `git checkout` all write without a
  redirect. The OS profile is the boundary.
- **Drop the write knobs from the schema.** In read-only mode, omit `write_paths`
  and `unsandboxed` from `parameters()`, and say so in `description()`. A
  property the model can set and the tool then refuses is a wasted turn.
- **Refuse, then explain.** A blocked write returns the sandbox's blocked-path
  hint plus "this mode is read-only", so the model asks the user to switch to
  Agent rather than retrying the same command.
- **`git` is read-only or it is not.** `git status`, `diff`, `log`, `show`, and
  `grep` are fine. `git checkout`, `restore`, `stash`, `commit`, and anything
  that writes `.git` are writes. The simplest rule that holds: the read-only
  profile denies `.git` writes along with the working tree, which makes the
  whole family fail closed without a command allowlist.

**Build caches are the sharp edge.** `cargo check` writes to `target/`, `tsc`
and `eslint` write caches, and a test run writes artifacts. A blanket
deny-writes profile therefore refuses exactly the verification commands S1
tells the agent to use. Two honest options:

1. **Scope the exception.** Let a read-only call write to the known build and
   cache directories (`target/`, `node_modules/.cache/`, `.git` excluded), and
   nothing else. This needs a per-project list, so it is a setting, not a
   constant.
2. **Verify in Agent only.** Ask and Plan read and reason; they do not run the
   build. The prompt says so, and a refused `cargo check` is expected.

Prefer the first if the mode prompts promise verification, and the second if
they do not. Do not silently allow the whole workspace and call it read-only.

Ask gains a shell it did not have. That is deliberate: with S1 and S3 in place,
`grep`, `ls`, and `git diff` are how the agent answers questions, and Ask needs
them. If Ask should stay tool-free of the shell, drop that row; do not keep the
shell and leave it unconstrained.

## S8 — Read-only subagents

A subagent cannot ask for approval, and the current code already fails closed:
`FailClosed` turns any `NeedsApproval` call into an `access_denied` result. That
is the right shape, but it is not the same as read-only. A sandboxed write
inside the workspace needs no approval, so a `general` child can still edit
files, run `git checkout`, and leave the workspace changed after the summary is
returned.

Make the child's access read-only in the profile, not in the wrapper:

- **Every child gets `ShellAccess::ReadOnly`.** `general` keeps its shell,
  because command output is what it is for; it loses the ability to write.
  `explore` has no shell and is unaffected.
- **No child can run unsandboxed.** This is already true through `FailClosed`,
  but state it as an invariant and test it directly rather than relying on the
  wrapper. The child registry must not see `unsandboxed`, `write_paths`, or
  `network: unrestricted` in its schema at all. Removing the key is stronger
  than rejecting the value.
- **Keep `FailClosed`.** It is still what stops a child from reading outside the
  session's allowed paths. Read-only narrows writes; fail-closed still bounds
  reads.
- **The summary is the only channel out.** A child that wants a change makes
  it the parent's job: the summary says what to change, and the parent edits
  with its own approval path. That is the same argument as
  [subagents.md](design/core/subagents.md) makes for not giving `explore` a
  shell.

Two consequences to write down:

- `general` subagents become slower for tasks that assume they can fix what they
  find, because every fix becomes a parent turn. That is the price of not having
  an approval channel, and it is better than a silent edit.
- A subagent's transcript is in memory and the parent sees only the summary, so
  a write made by a child is the hardest kind of change to audit. Removing that
  path also removes a class of "where did this edit come from?" bugs.

## S9 — No built-in todos

**Shipped.** The `todos` and `write_plan` tools are gone. A plan is a directory
in the workspace, written and ticked with the same shell the agent uses for
everything else (S1).

### The layout

```
.robi/plans/
  .gitignore                 # one line: *
  ship-mode-registry/
    PLAN.md                  # the prose: what changes, why, in what order
    TODO.md                  # the checklist, and nothing else
```

Flat under `.robi/plans/`, one directory per plan, named from the plan's title
in kebab case — no session subdirectory and no uuid, so `ls .robi/plans` reads
as the list of outstanding work. Splitting the prose from the checklist is what
keeps ticking cheap: marking a step done touches only `TODO.md`, so `PLAN.md`
stays stable for the whole implementation.

Rules, and no more than these:

- **Checkboxes, not frontmatter.** `- [ ]` and `- [x]` in `TODO.md`. Every model
  writes these without being taught, and the user's editor renders them.
- **One ignore file, ignoring itself.** `.robi/plans/.gitignore` holds a single
  `*`. A bare `*` covers every entry in that directory recursively, including
  the `.gitignore` itself, so `git status` stays clean and `git add` picks up
  nothing. A `.gitignore` inside a plan directory would be dead weight: an
  ignored directory's children are already unreachable to git.
- **List first, then name.** Plan mode `ls`es `.robi/plans` and updates an
  existing plan directory for the same work rather than minting a near-duplicate.
- **The files are the source of truth.** No session column and no prompt
  injection. Agent mode lists `TODO.md` and `cat`s both files, which is the same
  pair of shell calls the user makes.

### Plan mode writes one directory

S7 made Plan's shell read-only, and `write_plan` was the only write it had.
Removing the tool without a replacement would leave Plan unable to produce a
plan at all, so Plan's profile gets **one writable directory**.

`Profile::extra_writes` is emitted read-write in both modes, on Seatbelt
(`allow file-write* (subpath …)`) and on bubblewrap (`--bind`, recursive). Its
position in the policy is the whole design:

- **after** the credential denies, so a workspace that *is* `$HOME` still opens
  `~/.robi/plans` while the rest of `~/.robi` stays closed;
- **before** the floor, the `.git` write deny, and the session deny lists, so
  every one of those still wins inside the directory.

The allow is a directory, not a file, so `mkdir -p .robi/plans/<name>` and both
files work without a per-plan rule. `ShellAccess::PlanReadOnly` is the third
variant: read-only schema (no `write_paths`, no `unsandboxed`), read-only
workspace, plus that one extra write root. Agent mode is unchanged — its
read-write profile already covers `.robi/plans`, which is what makes plan files
editable after the plan is built.

### What it cost

- **No validation.** `normalize_todos` used to reject duplicate ids, two
  `in_progress` items, and a 500-character step. A freeform checklist has none of
  that, and that is accepted: those checks mostly caught the model fighting its
  own tool schema.
- **No in-app rendering.** With no tool call to render, `PlanPage`, the plan card,
  and the todo rails went with the tools. The plan is two markdown files in the
  user's editor, which is where D13 landed.
- **The plan is invisible to tools.** `.robi` is hidden and git-ignored, so
  `git status`, `rg`, and the `find`/`grep` tools skip it; only `ls` and `cat`
  see it. That is the price of not polluting every diff.
- **Two sessions can tick the same plan.** A shared directory is the feature —
  the plan is a workspace artifact — and the mitigations are the read-before-write
  rule and distinct names, not a session scope.

### What was deleted, not disabled

Unlike S1–S5 there was nothing worth keeping behind a Cargo feature:

- `tools/todos.rs`, `tools/write_plan.rs`, and `tools/plan_file.rs`;
- the `todos_prompt` block and the `PlanChecklist` source in prompt assembly;
- `SessionPrompt.plan_path` and the `plan_path` argument on `ModelSource::model`;
- `adapters/session_plans.rs` and `domain/chat_session/plans.rs`, replaced by a
  `SessionDataCleaner` that removes only session blobs — a workspace plan
  directory now outlives the session that wrote it;
- the `chat_sessions.plan_path` column, dropped by migration `0003`;
- `PlanPage.tsx`, `TodoList.tsx`, `todoProgress.ts`, and the `write_plan` and
  `todos` cases in `toolCallView.ts`.

## Decisions

- **D1 — Is `read_file` really redundant?** **Settled: it went with the rest.**
  The trade is real — `read_file` reported truncation with an exact continuation
  offset, and `sed`/`wc` is the only substitute. `--features read-tools` brings
  it back on its own if traces show repeated `sed`/`wc` calls.
- **D2 — Do checkpoints return as git-backed?** **Settled: no automatic
  journal.** A shell command is opaque, so no baseline is recorded and there is
  no in-app undo. The prompt points at `git diff`, `git stash`, and a branch. The
  baseline table stays because the `edit-tools` restore path writes it.
- **D3 — Diagnostics only, or all LSP tools?** **Settled: all five.** They share
  one hub, and leaving four registered buys nothing. The `lsp` setting is gone.
- **D4 — Do docs routes leave with the UI, or stay for a future client?**
  **Settled: they leave, behind `--features docs-viewer`.** `agent/docs/` stays
  unconditional, so the reconciliation and merge path is intact for a return.
- **D5 — One switch or two?** **Settled: one module of front-end flags, and one
  Cargo feature per workstream.** `src/app/surfaces.ts` holds `docsViewer`,
  `reviewScreen`, and `topBarShell`; `indexStatus` is gone with the index.
  `topBarShell` is a layout flag that gates no backend behavior, which is what S6
  shipping on its own required. The backend flags are in
  [feature-switches.md](design/core/feature-switches.md).
- **D6 — What happens to `read_code`?** **Settled: deleted.** It lived behind
  `read-tools` while the outline was still there. It was the last user of
  tree-sitter, so it went when the grammar crates did, rather than staying as a
  second `read_file`. A return means a parser and a new outline, not a flag.
- **D7 — Does Ask get a shell?** **Settled: a read-only one.** With `grep` and
  `git diff` gone from the tool set, Ask needs the shell to answer anything.
- **D8 — Build caches under a read-only profile?** **Settled: verify in Agent
  only.** The read-only profile refuses `target/`, so `cargo check` and a test
  run fail in Ask and Plan, and the mode copy says so. A `build_write_paths`
  setting scoped to `target/` is the follow-up if those modes ever promise
  verification.
- **D9 — Do `general` subagents keep a shell at all?** **Settled: yes,
  read-only.** If the traces show it is useless for them, the follow-up is to
  drop the shell from both child modes and make delegation purely
  read-and-summarize.
- **D10 — Where does the checklist live?** **Settled:**
  `.robi/plans/<name>/TODO.md`, with the prose in `PLAN.md` beside it. Not a
  session directory and not one fixed file: the directory name says what the plan
  is, and the split keeps stable prose apart from a changing checklist.
- **D11 — Does Plan mode get a one-path write exception?** **Settled: yes,
  directory-scoped.** `Profile::extra_writes` opens `.robi/plans` read-write for
  Plan's shell instance and nothing else. The allow is recursive, so the model
  may name its own directory and files inside it.
- **D12 — Is the plan file git-tracked?** **Settled: no.**
  `.robi/plans/.gitignore` holds a single `*`, which ignores the directory
  recursively including itself. The user opts in by deleting that file.
- **D13 — Does anything still render a plan in-app?** **Settled: no.** With S5
  and S9 shipped there is no plan surface: the plan is markdown in the user's
  editor. A read-only page over the workspace file route is the follow-up if it
  is ever wanted.
