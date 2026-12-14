# Worktrees

A workspace can give each chat session its own git worktree. Two sessions then
run in separate directories, on separate branches, and share no build output and
no git index. The `[worktrees]` table in `.robi/sandbox.toml` is optional: it
says which files to copy and what setup to run, and without it a tree is made
from the defaults (`base = HEAD`, no include, no setup).

The switch is per session. The new-chat toggle starts off, so every session works
in the workspace root until someone turns it on, or the terminal runs
`/worktree`.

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
branch_pattern = "(ENG|OPS)-\\d+"
commit_style = "stack"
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

[worktrees.merge]
check = ["pnpm test"]
network = "deny"
```

| Field | Default | Meaning |
|---|---|---|
| `include` | `[]` | Literal relative paths copied from the workspace root before any setup runs. No patterns, nothing outside the workspace, nothing under `.git`. |
| `branch_prefix` | `worktree_branch_prefix` | Overrides the setting for this repository. Applies to generated names only. |
| `branch_pattern` | `worktree_branch_pattern` | A regular expression a typed branch name must match in full. Overrides the setting for this repository; `""` turns the check off here. Not part of the approval digest. |
| `commit_style` | `worktree_commit_style` | `stack` or `single`. How the commit dialog commits on this repository's branches; see [Commit and squash](#commit-and-squash). Not part of the approval digest. |
| `base` | `HEAD` | The ref the branch starts from, resolved in the main checkout. |
| `pass_env` | `[]` | Names of parent variables passed to both setups. Names only. |
| `host.setup`, `host.teardown` | none | Commands run on the host, as the user, outside every sandbox. |
| `sandbox.setup` | none | Commands run in the session's sandbox. |
| `sandbox.network` | `unrestricted` | `deny` for a setup that downloads nothing. |
| `merge.check` | none | Commands run in the session's sandbox after the target is merged into the tree and before it lands. A failure stops the merge. |
| `merge.network`, `merge.timeout_seconds` | `unrestricted`, the sandbox default | As for `sandbox`. |

A `setup` or `teardown` is either an array of strings, each run with `/bin/sh -c`,
or one string naming a script path relative to the workspace root. The first
failing command stops the rest.

The table is read whatever `sandbox_project_files` says, because making a
worktree widens nothing; the parts that carry risk are the setups and `include`,
and those need the approval below.

`ProjectFile` in `container/config.rs` accepts `worktrees` only so its
`deny_unknown_fields` stops refusing the table. `agent/worktree/config.rs` parses
and checks it, with `deny_unknown_fields` on each sub-table.

## Global settings

| Key | Default | Range |
|---|---|---|
| `worktree_branch_prefix` | `robi/` | A prefix `git check-ref-format --branch` accepts once a name is appended. |
| `worktree_branch_pattern` | empty | A regular expression a typed branch name must match in full. Empty means no check. |
| `worktree_max_per_workspace` | `8` | 1 to 64. |
| `worktree_host_setup` | `on` | `off` refuses every host section on this machine and never runs its teardown. |
| `worktree_idle_days` | `14` | 0 to 365. `0` turns the idle job off. |
| `worktree_merge_strategy` | `rebase` | `merge`, `squash`, or `rebase`: what the merge dialog starts on. |
| `worktree_commit_style` | `stack` | `stack` or `single`. The table's `commit_style` wins. |
| `commit_coauthor_trailer` | `off` | `on` adds `Co-authored-by: Robi <noreply@robi.invalid>` to commits made from the commit and squash dialogs. |

`worktree_setup_grants` is a fourth stored key but not a setting: it is not in
`known_setting`, so the HTTP routes cannot read or write it. Only the approval
route adds a digest, which is why a checked-in setup cannot approve itself.

## Lifecycle

### Making the tree

A session created without `worktree: true` never reaches the steps below.
Create stores a `root` record with the reason "This session works in the
workspace root", the gate reads `root` and runs the turn in the workspace root,
and the session holds no slot against `max_worktrees`. That is the default: the
new-chat toggle starts off.

A session created with `worktree: true` gets its record before the first send.
Create calls `Worktrees::request`, which writes the `preparing` record from the
table, or from `config::defaults` when the workspace has no table. A workspace at
the cap, or one that cannot hold a tree, records the reason instead, so the create
still succeeds and the user reads the sentence on the row.

A send to a session in a workspace with `[worktrees]` returns before the tree
exists. `submit` runs a fast gate, `Worktrees::begin`, and answers `Held` (HTTP
`202` with `status: "held"`) unless the tree is already `ready`:

1. Read `[worktrees]`. A table that does not parse refuses the submit with
   `.robi/sandbox.toml: <reason>`.
2. A workspace that is not a git repository root, sits inside another repository,
   or declares submodules stores state `root` with a `message` naming the reason,
   once. No later send retries.
3. Check `worktree_max_per_workspace`. Over it: the submit is refused (`409`)
   with a sentence naming the least recently used session that has a worktree,
   by its title, and the setting and its limit of 64.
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

A held instruction is stored in the transcript before `submit` answers, so a
failed setup, a refusal, or a stopped process never loses it. The runtime slot
keeps only a marker that a turn is owed. A second send while it waits is stored
too, and one turn answers both. When the build reaches `ready`, the runtime starts
that turn with `Agent::run_stored_input`, which runs from the stored message and
appends nothing. Approving, skipping, retrying, or continuing starts the build
again, or the turn when nothing is left to run. A build that fails leaves the
turn owed.

For `Build`, the session's `Turn` lease is taken before the message is stored,
so a chat another process drives is refused with nothing written.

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
`setup_failed` with a message saying so. The instruction is already stored, so
the message asks for a retry. With no marker in the slot after a restart, a
retry or approval that reaches `ready` runs the turn when the transcript's last
message is an unanswered user message. A row whose turn lease another live
process holds is left alone.

### Where the trees live

`<workspace>/.robi/worktrees/<short session id>`, with the log at
`<worktree>.log` and the marker at `<worktree>.json`, both outside the tree so
they never show in its `git status`.

The short id is the **last** eight hex characters of the session id. Session ids
are UUIDv7, whose first eight characters are the top of a millisecond timestamp
and change only every 65 seconds; naming trees by them gave two sessions made in
the same minute one directory. The tail is random. Every short id a person reads
(branch names, tool cards, `Untitled · <short id>`) is the same slice.

A build never makes or reuses a tree at a path another session's row holds,
while that row holds a tree (a removed or merged row frees its path). It fails at
`create` with `<path> is already the worktree of session "<title>"`, leaves the
other tree, branch, and log alone, and the user starts a new session. Rows written
before the change keep their stored paths, so this is what catches a pair that
already collided.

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

A session created with `branch` uses that name as typed: no prefix, and robi
never renames it. The create checks it before the row exists, so a refused name
leaves no session behind. In order, each a refusal naming the reason:

1. `git check-ref-format --branch` rejects it, or it starts with `-`: `400`.
2. It does not match `branch_pattern`, or `worktree_branch_pattern` when the
   table has none, anchored to the whole name: `400`, quoting the pattern and
   where it came from.
3. Another session's row in the workspace holds it, in any state but `root`
   and `merged` (a removed tree is made again from its branch): `409`, naming
   that session.
4. It is checked out somewhere, the main checkout included: `409`, with the
   path.

A workspace that cannot hold a tree skips the checks: the session works in the
root and the name is never used.

`worktree_branch_source` on the row records where the name came from:

| Value | Meaning |
|---|---|
| `generated` | Robi named it, as below. |
| `user` | Typed at create, or renamed. Robi never renames it. |
| `existing` | The name was a local branch, or a branch only a remote had, before the session. The tree is made on it instead of a new branch: `git worktree add <path> <branch>` for a local one, `git worktree add --track -b <branch> <path> <remote>/<branch>` for a remote one (`origin` wins when several remotes have it). The base is the merge base with the table's `base`, so the counts are the branch's own commits. Robi never renames it, and removing or deleting the session keeps it whatever it holds. Merging with **Remove the worktree when done** still deletes it, as for any merged branch. |

**Rename.** `POST .../worktree/branch` with `{"name"}` renames the branch to a
typed name and sets the source to `user`. It runs the checks above, refuses a
name that is already a local branch, and is allowed only while the tree is
`ready`, no merge is stored, the session is idle, and the branch has no
upstream. An `existing` branch is refused. The window bar's branch menu has
**Rename branch**; the terminal has `/branch <name>`.

A generated name is `<prefix><short session id>` when the tree is made. When the session's first
title is written, the branch is renamed once to
`<prefix><title slug>-<short id>`, only while it has no upstream. A later title
rename does not rename the branch.

The first title is usually written from the first message, which can land while
the tree is still `preparing`, when a rename does nothing. The runtime renames
there as well, at the moment the build finishes and only when the row has a
title. Both paths call the same idempotent rename, so a session named before its
tree was ready still ends up on the title branch.

## The approval

`include`, both setups, and `teardown` come from whoever wrote the repository, so
they need the user's approval, recorded by one digest. The digest covers the
workspace root, `include`, `pass_env`, every command including `merge.check`,
and the contents of any script file one names. Pulling a commit that edits the setup therefore asks
again.

The host half runs as the user: it can read everything the user can, including
`~/.ssh`, and reach the network. It is the reason the card draws it first and with
the warning colour.

## Environment

Both setups receive `ROBI_ROOT_PATH`, `ROBI_WORKTREE_PATH`, `ROBI_BRANCH`,
`ROBI_SESSION_ID`, and `ROBI_SESSION_SHORT`. The environment is built, never
inherited: secret-named variables from the parent are dropped, except the names in
`pass_env`. `PATH` is the exception: it is this process's, with the login shell's
missing entries and `path_entries` appended (`sandbox::host_path`), as an approved
unsandboxed command gets.

The sandbox setup reads the main checkout. `path_deny`'s literal paths are denied
to it, and its patterns that are not anchored to the tree (`*.secret`,
`application.properties`) are hidden in the checkout, as the built-in floor is. The setup log names tracked files in the tree that the
floor or `path_deny` matches, since the tree's own floor is open.

## Which sandbox.toml applies

A tree has its own `.robi/sandbox.toml`, the one in the commit it was cut from.
The container values (`image`, `runtime`, `memory_mb`, `network`, and the rest)
are read from the workspace root's copy instead, for the session's commands and
for the sandbox setup. An uncommitted edit there applies to every session, and
an agent that edits the file inside its tree does not change its own sandbox.
`[worktrees]` is read from the workspace root too. `[files]` is still read from
the session's root.

## Protected files

A worktree holds tracked files and nothing else. Every file added after it is made
was put there on purpose, by `include`, by an approved setup, or by the agent. The
workspace part of the floor is therefore **not** applied inside a worktree, for
either setup or the agent. The home credential trees stay hidden, `[files] hide`
still applies, and the `.git` write deny does not change.

`Profile::workspace_floor` carries the decision; the shell sets it from
`ToolContext::in_worktree`, which is true when the session's root is not the
workspace root. Each mechanism reads it:

- Seatbelt keeps its floor regexes, each wrapped in
  `(require-all (regex …) (require-not (subpath <tree>)))`, so a floor file
  outside the tree, in a granted directory or the main checkout a setup reads,
  stays denied.
- bubblewrap and the container get no `/dev/null` masks: `masks::floor_files`
  returns an empty list without walking the tree.
- The read tools drop the floor patterns and keep `..` and `.git`
  (`PathRules::with_worktree_defaults`).

The `[files]` allow lists and `sandbox_project_files` matter only for sessions in
the workspace root; inside a worktree there is nothing for them to open.

## Seeing the trees

`GET /api/v1/workspaces/{id}/worktrees` lists every session in the workspace
whose row holds a tree, plus removed sessions whose branch still exists. Each
entry carries the state, whether the directory is on disk, uncommitted and
committed counts, how far the branch is behind the main checkout's branch, any
merge or rebase git has in progress there, and when the idle job will remove it.
`used` counts the rows that hold a slot: `preparing`, `awaiting_setup`, `ready`,
and `setup_failed`. Removed and merged rows hold none.

The list also names leftovers: directories under `.robi/worktrees` that no row
points at, and `git worktree list` entries there whose directory is gone.
`DELETE .../worktrees/orphans/{name}` removes one; the name must be a single path
component.

The web shell reaches the list from the **Worktrees** row under **Search** in the
sidebar, which shows `used/max` and turns to the warning colour at the cap. The
terminal reaches it with `/worktrees`. The cap refusal names both.

## Removing a tree

`POST /chat_sessions/{id}/worktree/remove` takes the tree off disk and keeps the
chat and the branch. The request stores the state `removing` and answers `202`;
the removal runs in the background and reports each step on
`robi.session.v1.cleanup`. Before removing, robi saves uncommitted work,
untracked files included, as a commit under `refs/robi/snapshots/<session id>`.
The commit is built with a temporary index, so neither the branch nor the tree's
own index moves. Then the teardown runs as it does on delete,
`git worktree remove --force` drops the directory, and the row becomes
`removed`. When git cannot remove a directory under `.robi/worktrees`, such as
one an earlier removal left half done, robi deletes it itself and prunes git's
record. A tree locked with `git worktree lock` is left alone.

The route refuses while this process runs a turn on the session or builds its
tree, while a merge is stored on the row, and while git is mid-merge in the tree.
Another process's turn is caught by the `Turn` lease, which the job holds until
it ends. While the row reads `removing`, a send, a worktree decision, and every
merge step are refused with `409`.

A removal that fails puts the row back in its earlier state and publishes
`robi.app.v1.error` saying why.

## Making a tree again

Making a tree, the first time or again, first drops the session's sandbox
container. A container mounts the tree's directory when it is created and does
not follow a new directory at the same path. Removing a tree drops it too.

A send to a `removed` or `merged` session, or to a `ready` one whose directory is
gone, goes through the build path again. The cap is checked first, because a
removed tree holds no slot. The tree is made from, in order:

1. the session's branch, when it still exists;
2. the recorded base commit, on a new branch of the same name;
3. the table's `base`.

After the tree is back, a snapshot ref is cherry-picked without committing, then
deleted. robi prefixes the held message with a `[robi]` line saying what was
restored or lost, so both the user and the model see it. The same sentence is the
row's message, shown above the composer, until that held turn starts; then
robi clears it from the row, and the transcript keeps it.

The shell tool refuses a call whose session root is missing, with a message
saying a send makes it again. It does not recreate the tree mid-turn, because
that would run setup inside a tool call.

## Merging

The merge dialog lands the session's branch on a local branch. The target
defaults to the branch the main checkout has checked out. A name that does not
exist is created at landing, from the main checkout's `HEAD` or from the
session's own base. Refused: the session's own branch, a name
`git check-ref-format --branch` rejects, a remote-tracking name, a branch checked
out in another worktree, and a detached main checkout with no name given.
Merging needs git 2.38 or later, for `merge-tree --write-tree`.

`GET .../worktree/merge?target=&from=` previews without touching a tree: the
conflicting files from `merge-tree`, the files and commits that would land,
uncommitted files in the session's tree, and uncommitted files in the main
checkout that the merge would touch.

`POST .../worktree/merge` stores the choice on the row as `worktree_merge` JSON,
takes the workspace's merge lease, and runs:

1. **Refuse uncommitted work.** The dialog's **Commit them** button calls
   `POST .../worktree/commit` with no `hooks`, which commits every change in
   the tree with the user's identity and skips the hooks.
2. **Integrate.** In the session's tree, `git merge --no-ff` the target tip, or
   `git rebase` onto it for the rebase strategy. Conflicts stop here, in the
   session's tree, never in the main checkout.
3. **Check.** Run `[worktrees.merge] check` in the session's sandbox, under the
   same approval digest as the setups.
4. **Land.** When the target is checked out in the main checkout: refuse if git
   is mid-operation there or if any uncommitted file there is one the merge
   changes; otherwise `git merge` (or `--squash` and commit, or `--ff-only` after
   a rebase) there. When the target is checked out nowhere: build the commit with
   `commit-tree` and move the ref with `update-ref`, giving the old value (or the
   zero id for a new branch) so a concurrent move fails. A target that moved
   since step 2 is integrated again, up to three rounds.
5. **Finish.** With **Remove the worktree when done** on (the default), the tree
   is removed, the branch is deleted with `-D` (after a squash or rebase it is
   not an ancestor, but its work has landed), and the row becomes `merged` with
   the message `merged into <target> at <sha7>`. A later send starts a new tree
   from the target. With it off, the tree is reset to the landed commit, which
   changes no file, so a second merge brings only new work.

Robi never pushes. When the target has no upstream, the result carries
`git push -u <remote> <target>` for the user to run.

The agent's sandbox cannot write the tree's git directory, which lives under the
main checkout's `.git`. So robi does every `git add`, commit, and continue; the
agent only edits files. It can read git: the OS and container sandboxes open the main
`.git` read-only at its host path, so the tree's `gitdir:` pointer resolves and
`git status`, `log`, and `diff` work. What the user can do when a merge stops:

| Where it stopped | Actions |
|---|---|
| Conflicts in the tree | **Ask the agent to resolve** sends an instruction naming the files. **Keep the session's** or **Keep the target's** for one file. **Continue**, once the conflicted files have no markers left, stages every change in the tree (`git add -A`: a merge or sync starts from a clean tree, so the agent's edits to other files, a formatter run, and a deleted file are all part of the resolution) and finishes git's step. **Abort** runs `git merge --abort` or `git rebase --abort`. |
| `[worktrees.merge] check` failed | **Ask the agent to fix**. **Continue** commits what changed and runs the check again. **Land anyway** skips it. **Abort**. |
| The main checkout refused | Commit or stash the named files there, then **Continue**. **Abort**. |

A stop the user acts on (a conflict, a failed check, a refusal from the main
checkout) keeps the merge stored for the card. An error that ends the start, such
as another merge holding the workspace or a git failure, aborts git's step and
clears the stored merge, so a retry is not refused as already running. The merge
dialog stays open while its own request runs and reads the merge that request
stored as its own.

Whether git is mid-merge is read from the tree every time (`MERGE_HEAD`,
`rebase-merge`, `rebase-apply`, `CHERRY_PICK_HEAD`), so a merge the user finished
or aborted in a terminal is seen as it is. The stored row only records what the
user chose. Every merge route refuses while the session is running a turn.

The routes that change a tree or a branch (commit, removing a leftover, and
every merge step) run the step in a spawned task and wait for it. Axum drops
a handler when its connection closes, so without the task a page reload could
stop a merge after it landed and before the row said so: the branch moved and
the tree gone, with the row still `ready` and the merge stored.

## Commit and squash

The branch chip's **Git** submenu has **Commit (n)**, **Squash** once the
branch has two commits, **Undo squash** while there is one to undo, and **Sync
with base**. The
terminal has `/commit`, `/squash`, `/undo-squash`, and `/sync`. Each is refused
while the session runs a turn, a merge or sync is stored, or git is mid-merge or
mid-rebase in the tree. The code is `agent/worktree/history.rs`; sync is in
`merge.rs`.

**Commit.** `GET .../worktree/commit` lists the uncommitted paths (porcelain
status, untracked files included, renames by their new name), the `numstat`
totals, the commit style, the branch's commits beyond the squash point, the
last commit's message and the oldest one's, the hook files, whether they are approved, and whether
an undo is available. `POST .../worktree/commit` takes `message`, optional
`paths` (each must be one of the changed paths), optional `amend`, `hooks`
(`run` or `skip`, absent is `skip`), and `approve_hooks`. It runs `git add -A --
<paths>` and `git commit [--only -- <paths>]`, so the index holds nothing else
afterwards. With `paths` absent it takes every change.

**Commit style.** `stack` makes a new commit each time; squash is on demand.
`single` keeps one commit beyond the base: once the branch has a commit, a
commit amends it (`amend` absent means "let the style decide"). The dialog says
"folds into" the existing commit, and the old tip is kept for **Undo squash**.

**Hooks.** A user commit runs `pre-commit`, `prepare-commit-msg`, `commit-msg`,
and `post-commit` (the executable ones under `git rev-parse --git-path hooks`)
on the host, outside every sandbox, with a 300 second limit. Because they are
the repository's code, a set runs only once approved: the digest is a SHA-256
of each hook's name and content, stored as `hooks-<hex>` in
`worktree_setup_grants` beside the setup digests. An unapproved set answers
`hooks_need_approval` and runs nothing; the same request with
`approve_hooks: true` stores the grant and runs them. A changed hook is a new
digest and asks again. A refusal answers `refused` with git's and the hook's
output, keeps the branch as it was, and remembers the output for the process:
`POST .../worktree/commit/ask` sends it to the agent as a user message, marked
as tool output and not an instruction, asking for a fix and no `git commit`.
**Commit without hooks** sends `hooks: "skip"` (`--no-verify`).

**Draft.** `POST .../worktree/commit/draft` asks the default model for a
message, the way the session titler names a chat: a 45 second limit, nothing
written to the transcript. The prompt carries the branch name (for a ticket
key), the last 20 subjects on `HEAD` (for the house style), the subjects the new
message replaces (the amended commit, or every squashed one), the chat's last
three user messages (600 characters each, for the why), the `numstat`, and the
patch, cut to 6 KiB a file and 24 KiB in all with markers where text was left
out. The reply loses code fences and quotes. The dialog fills the field when it
arrives unless the user has typed; **Draft again** replaces it.

**Squash.** `POST .../worktree/squash` takes `message`, `include_uncommitted`,
`hooks` (absent is `run`), and `approve_hooks`. The squash point is
`merge-base HEAD <base>`, where `base` is the commit the tree started from or
last synced onto. It needs two commits beyond it, or one with uncommitted work
folded in. It saves the tip at `refs/robi/undo/<session>/before`, runs
`git reset --soft <point>`, and commits: the index after the reset, or with
`include_uncommitted`, `add -A` first. A refused commit resets back to the old
tip and drops the undo refs. On success `refs/robi/undo/<session>/after` records
the new tip. **Use the original commit's message** in the dialog sends the
preview's `first_message`, the full message of the oldest commit, as `message`,
and asks for no draft. The co-author setting still applies to it.

**Undo squash.** `POST .../worktree/squash/undo` runs `git reset --soft` to the
`before` ref, but only while both refs exist and `HEAD` is still `after`. Files
and uncommitted work are untouched, so an amended change becomes uncommitted
again. Any other commit forgets the refs, as do removal, parking, a sync, and a
merge that removes the tree. `undo_available` on the worktree detail says
whether the menu shows the item.

**Co-author trailer.** With `commit_coauthor_trailer` on, a commit or squash
message gains `Co-authored-by: Robi <noreply@robi.invalid>` unless it already
has it.

**Sync with base.** `POST .../worktree/sync` rebases the branch onto the newest
base. The recorded `base_ref` picks it: `origin/main` fetches `main` from
`origin` (`git fetch --quiet --no-tags`); a local branch with an upstream
fetches the upstream; a local branch without one is used as it is; `HEAD` uses
the main checkout's branch the same way. That fetch is the only network robi
does. It refuses uncommitted work. When `HEAD` already contains the tip it
answers `synced` with `already: true` and records the tip as the base.
Otherwise it stores a `MergeRequest` with strategy `rebase` and
`sync_ref: refs/remotes/<remote>/<branch>` and runs the merge flow's integrate
step against that ref. A conflict stops exactly as a merge does, with the same
card, keys, and routes (`continue`, `abort`, `side`, `ask`); the row's
`merge_sync` is true so the card and the conflict panel say **Sync conflict**
and **Keep the base's**.
Once integrated, a sync runs no check and lands nowhere: the row's `base`
becomes the tip, `base_ref` the label, and the answer is `synced`. The row
keeps no note: the shell shows the answer as a passing notice ("Synced onto
origin/main", or "Already up to date with …") that clears itself after four
seconds. Rows that still held an older `synced onto <label> at <sha7>` note are
cleared by `0013_clear_sync_notes.sql`.

**Change base.** `POST .../worktree/base` with `{"base"}` is a sync onto another
branch (`Worktrees::sync_onto`). The base is a local branch or `<remote>/<branch>`
for a known remote; anything else is a `409` before anything runs, and an empty
one a `400`. It resolves and fetches the same way. When the recorded `base`
commit is an ancestor of `HEAD`, the request also stores `sync_from` with it, and
the rebase is `git rebase --onto <tip> <old base>`: only the session's own
commits move. That is the case it exists for: a session started from a feature
branch that was squash-merged and deleted. A plain rebase would replay the
feature's commits onto a base that already holds their squash, and conflict.
On success `base_ref` is the new branch, as after a sync.

In `single` style the branch has one commit, so a sync rebases that one commit:
squash and sync are the same action there.

## Idle trees

A job removes trees left idle for `worktree_idle_days`, keeping their chats. A
tree's last activity is the latest of the row's `last_used_at` and the
modification times of the tree's git `index` and `logs/HEAD`, so a user who
commits in the folder by hand keeps it alive. The job runs five minutes after
start and every six hours after that, under the `worktree-prune` lease so one
process takes each pass. It skips busy sessions, trees being prepared, trees
with a stored merge, and trees git is mid-operation in. A removal goes through
the same path as the remove route, snapshot included, and the row's message says
how many days it was idle.

At startup each process also runs `git worktree prune` in every workspace with a
`[worktrees]` table or a session that has a tree.

## Deleting a session

`DELETE /chat_sessions/{id}` stores `deleting_at` on the row and answers `202`.
A background job then stops any running turn, waits for a worktree build in
progress, runs the teardown (only when the current digest is approved and the
host setup ran), removes the tree and the sandbox, deletes the session's data,
and deletes the row. Each step is a `robi.session.v1.cleanup` frame, and
`robi.session.v1.deleted` ends it. A branch with commits beyond the base is kept
and that frame names it in `kept_branch`; steps that failed without stopping the
delete are in `warnings`. Deleting a removed or merged session deletes its
snapshot ref as well.

While `deleting_at` is set, a send, a change to the session, and every worktree
step are refused with `409`, the session holds no slot under the cap, and
pruning skips it. Asking to delete it again is accepted. A delete that arrives
during a removal waits for the removal to finish. A delete that fails clears
`deleting_at` and publishes `robi.app.v1.error`.

## Interrupted cleanups

Either job can outlive its process. At startup each process looks for rows with
`deleting_at` or the state `removing` and runs the job again. A session another
process holds is left to it and tried again every five seconds for two minutes,
which covers a restart where the old process is still shutting down. Every step tolerates having already happened, with one
exception to know about: a teardown command that was running when the process
died runs again. A removal that had already saved its snapshot does not save it
a second time, so a half-removed tree cannot replace a good snapshot.

## Status

Shipped: the table, the three settings, the migration and DTO, the background
build with the held instruction, creation with the cap, `include`, the branch
rename, host and sandbox setup with the digest approval and the four decisions,
teardown, removal on delete, the stored failure message and setup log, the
progress event, the startup sweep, the branch in the terminal header and the
window bar, and the transcript setup card and the approval and failure cards in both front ends.
Also shipped: the worktrees list, removal with a snapshot, making a tree again,
merging with the conflict card, the idle job, and the session list mark.

Also shipped: a branch name typed at create, the branch pattern, checking out
an existing local or remote branch, and renaming the branch before it is pushed.

Also shipped: push with the force-push warning, opening and linking a pull
request, following its state, and the `<git>` prompt block. They are in
[push and pull requests](change-requests.md), and review comments and failing
checks come back as one message from the
[feedback panel](change-requests.md#review-feedback).

Not yet: per-workspace idle days.

How to read a failure and fix the table is in the
[worktrees guide](../../guides/worktrees.md).
