# Worktrees

A workspace can give each chat session its own git worktree. Two sessions then
run in separate directories, on separate branches, and share no build output and
no git index. A workspace opts in with a `[worktrees]` table in
`.robi/sandbox.toml`; without it every session works in the workspace root, as
before.

The proposal this follows is Claude Code's and Cursor's shape: one tree per
session, project-defined setup, ignored files copied across by an explicit list,
and the end point a branch the user pushes. Robi splits the setup in two, so the
steps that need the host do not make every dependency's install script run as the
user.

## The table

```toml
# <workspace>/.robi/sandbox.toml
[worktrees]
include = ["config/dev.toml"]
branch_prefix = "robi/"
base = "origin/main"
pass_env = ["NPM_TOKEN"]

[worktrees.host]
setup = ["cp \"$ROBI_ROOT_PATH/.env\" .env"]
teardown = ["docker compose -p \"robi-$ROBI_SESSION_SHORT\" down -v"]
timeout_seconds = 300

[worktrees.sandbox]
setup = ["pnpm install --frozen-lockfile"]
network = "unrestricted"
timeout_seconds = 900
```

| Field | Default | Meaning |
|---|---|---|
| `include` | `[]` | Literal relative paths copied from the workspace root before any setup runs. No patterns, nothing outside the workspace, nothing under `.git`. |
| `branch_prefix` | `worktree_branch_prefix` | Overrides the setting for this repository. |
| `base` | `HEAD` | The ref the branch starts from, resolved in the main checkout. |
| `pass_env` | `[]` | Names of parent variables passed to both setups. Names only. |
| `host.setup`, `host.teardown` | none | Commands run on the host, as the user, outside every sandbox. |
| `sandbox.setup` | none | Commands run in the session's sandbox. |
| `sandbox.network` | `unrestricted` | `deny` for a setup that downloads nothing. |

A `setup` or `teardown` is either an array of strings, each run with `/bin/sh -c`,
or one string naming a script path relative to the workspace root. The first
failing command stops the rest.

The table's presence is the switch. It is read whatever `sandbox_project_files`
says, because making a worktree widens nothing; the parts that carry risk are the
setups and `include`, and those need the approval below.

`ProjectFile` in `container/config.rs` accepts `worktrees` only so its
`deny_unknown_fields` stops refusing the table. `agent/worktree/config.rs` parses
and checks it, with `deny_unknown_fields` on each sub-table.

## Global settings

| Key | Default | Range |
|---|---|---|
| `worktree_branch_prefix` | `robi/` | A prefix `git check-ref-format --branch` accepts once a name is appended. |
| `worktree_max_per_workspace` | `8` | 1 to 64. |
| `worktree_host_setup` | `on` | `off` refuses every host section on this machine and never runs its teardown. |

`worktree_setup_grants` is a fourth stored key but not a setting: it is not in
`known_setting`, so the HTTP routes cannot read or write it. Only the approval
route adds a digest, which is why a checked-in setup cannot approve itself.

## Lifecycle

### Making the tree

A send to a session in a workspace with `[worktrees]` returns before the tree
exists. `submit` runs a fast gate, `Worktrees::begin`, and answers `Held` (HTTP
`202` with `status: "held"`) unless the tree is already `ready`:

1. Read `[worktrees]`. Absent: run in the workspace root. A table that does not
   parse refuses the submit with `.robi/sandbox.toml: <reason>`.
2. A workspace that is not a git repository root, sits inside another repository,
   or declares submodules stores state `root` with a `message` naming the reason,
   once. No later send retries.
3. Check `worktree_max_per_workspace`. Over it: the submit is refused with a
   sentence naming the least recently used session that has a worktree.
4. Write the row: path, branch, state `preparing`, phase `create`.

The slow part, `Worktrees::build`, runs on a background task that holds the
session's turn lease:

1. Add `/.robi/worktrees/` to the repository's `info/exclude`, once.
2. Resolve `base` to a commit in the main checkout, then
   `git worktree add -b <prefix><short id> <path> <commit>`. A retry reuses a
   tree or branch that is already there.
3. If anything needs approval and the digest is not approved, state
   `awaiting_setup`, and stop.
4. Copy `include`, run the host setup, then the sandbox setup, and move to `ready`
   or `setup_failed`.

The held instruction waits in the runtime slot. A second send while it waits
replaces it. When the build reaches `ready`, the runtime starts that turn.
Approving, skipping, retrying, or continuing starts the build again, or the turn
when nothing is left to run. A build that fails keeps the instruction held.

`include` is copied after the approval, not before: it is repository code choosing
which of the user's files to copy.

### Progress and failures

Each phase writes `setup_phase` and `phase_started_at` to the row, and publishes
`robi.session.v1.updated`. Each setup command also publishes
`robi.session.v1.worktree` with the phase, the command, its index and count, and
when it started. Both front ends draw a setup card at the end of the transcript from these.

A failure stores a `message` on the row: the command, its exit code or timeout,
and the last 20 lines (at most 4 KB) of its output. A timeout names the table that
sets it, for example `timeout_seconds in [worktrees.host]`. A bad `base` names the
field. The full output of every command goes to `<worktree>.log`, beside the tree,
which `GET /worktree` returns as `log_path`.

On startup, a row left in `preparing` by a process that stopped is marked
`setup_failed` with a message saying so. The held instruction lived in that
process's memory, so the message asks the user to send it again. A row
whose turn lease another live process holds is left alone.

### Where the trees live

`<workspace>/.robi/worktrees/<short session id>`, with the log at
`<worktree>.log` and the marker at `<worktree>.json`, both outside the tree so
they never show in its `git status`.

Inside the workspace, so the trees are found with the project and removed with
it. Two things keep them out of the way:

- `info/exclude` lists `/.robi/worktrees/`, so `git status` in the main checkout
  is clean. Tools that read `.gitignore` but not `info/exclude` still see the
  trees; add the line to `.gitignore` if one of yours walks them.
- A session in the workspace root gets the directory in its read and write deny
  lists: a Seatbelt deny, a bubblewrap tmpfs, a container tmpfs mount. The floor
  scan skips it too. A container made before the first tree existed keeps seeing
  it until it is recreated.

### The branch name

`<prefix><short session id>` when the tree is made. When the title task writes the
session's first title, the branch is renamed once to
`<prefix><title slug>-<short id>`, only while it has no upstream. A later title
rename does not rename the branch.

## The approval

`include`, both setups, and `teardown` come from whoever wrote the repository, so
they need the user's approval, recorded by one digest. The digest covers the
workspace root, `include`, `pass_env`, every command, and the contents of any
script file one names. Pulling a commit that edits the setup therefore asks
again.

The host half runs as the user: it can read everything the user can, including
`~/.ssh`, and reach the network. It is the reason the card draws it first and with
the warning colour.

## Environment

Both setups receive `ROBI_ROOT_PATH`, `ROBI_WORKTREE_PATH`, `ROBI_BRANCH`,
`ROBI_SESSION_ID`, and `ROBI_SESSION_SHORT`. The environment is built, never
inherited: secret-named variables from the parent are dropped, except the names in
`pass_env`.

## Protected files

A worktree holds tracked files and nothing else. Every file added after it is made
was put there on purpose, by `include`, by an approved setup, or by the agent. The
workspace part of the floor is therefore **not** applied inside a worktree, for
either setup or the agent. The home credential trees stay hidden, `[files] hide`
still applies, and the `.git` write deny does not change.

The `[files]` allow lists and `sandbox_project_files` matter only for sessions in
the workspace root; inside a worktree there is nothing for them to open.

## Ending the work

The user opens the worktree folder, runs and reviews the change there, then
commits and pushes the branch and opens a PR. Robi does not merge into the main
checkout.

Deleting the session removes the tree. The teardown runs first, and only when the
current digest is approved and the host setup ran. A branch with commits beyond
the base is kept and the delete result says so.

## Status

Shipped: the table, the three settings, the migration and DTO, the background
build with the held instruction, creation with the cap, `include`, the branch
rename, host and sandbox setup with the digest approval and the four decisions,
teardown, removal on delete, the stored failure message and setup log, the
progress event, the startup sweep, the branch in the terminal header and the
window bar, and the transcript setup card and the approval and failure cards in both front ends.

Not yet: the session list mark, the prompt block, and the floor-scope change that
reopening the workspace patterns inside a worktree requires under Seatbelt,
bubblewrap, and the container.

How to read a failure and fix the table is in the
[worktrees guide](../../guides/worktrees.md).
