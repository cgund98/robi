# Session worktrees

A workspace can give each chat session its own git worktree and branch, so two
sessions never edit the same files. Any git repository works. Give the chat its
own tree with the **Worktree** menu above the new chat composer, or with `/worktree`
in the terminal. The switch starts off, so a chat works in the workspace root
until you turn it on.

A `[worktrees]` table in `<workspace>/.robi/sandbox.toml` adds what a bare tree
has no way to know: files to copy, and setup to run. Without a table the tree is
built from the defaults, with `HEAD` as the base and no setup. The fields and the
approval rules are in [Worktrees](../design/workspace/worktrees.md).

```toml
[worktrees]
include = ["config/dev.toml"]

[worktrees.host]
setup = ["cp \"$ROBI_ROOT_PATH/.env\" .env"]

[worktrees.sandbox]
setup = ["pnpm install --frozen-lockfile"]
```

## Where the work happens

Each tree lives at `<workspace>/.robi/worktrees/<short session id>`. Unless you
name the branch (below), it is named `robi/<short id>` until the session gets a
title, then `robi/<title>-<short id>`. A session is usually named from its first message,
which can land while the tree is still being made, so the branch is renamed when
the tree is ready. Robi adds `/.robi/worktrees/` to the repository's
`.git/info/exclude`, so the main checkout's `git status` stays clean.

Inside its tree a session sees every file, including `.env`, `.env.local`, and
keys that the sandbox hides in the workspace root. The tree holds only tracked
files and what `include` or a setup copied in, so nothing there needs approving
in `[files]`. `~/.ssh` and the other home credential directories stay hidden, and
`[files] hide` still applies.

The branch is shown at the right of the window bar in the desktop app and at the
right of the header in the terminal app. It is muted while the tree is being set
up, plain when it is ready, and red when setup failed.

When you are done, merge the branch from the merge dialog (below), or open the
tree's folder, commit there, and push the branch yourself. Deleting the session
removes the tree, along with any uncommitted changes in it; the delete prompt
says how many files that is. A branch with commits is kept.

Deleting runs in the background, so a slow teardown does not hold anything up.
The chat shows as **Deleting…** in the sidebar until it is gone. If you quit
partway, Robi finishes the next time it starts.

## Seeing every tree

**Worktrees** in the sidebar, under **Search**, opens the list for the current
workspace. In the terminal, type `/worktrees`. The row shows how many trees are
in use out of `worktree_max_per_workspace`, and turns orange when you are at the
limit. Each tree shows its session, branch, how long it has been idle, its
commits and uncommitted files, and how far it is behind your checked-out branch.
From there you can open the session, merge it, or remove it. Folders under
`.robi/worktrees` that no session owns are listed at the end with a **Remove**
button.

## Removing a tree and keeping the chat

**Remove** takes the tree off disk and frees its slot. The chat and the branch
stay. Uncommitted files are saved first and put back when you send another
message in that session, which makes the tree again. If you delete the folder
yourself, the next message makes it again too, from the branch; uncommitted
changes in the deleted folder are gone, and the agent is told so.

Removing also runs in the background, with the current step shown in the list.
You can send to the session again once it is done. If Robi quits while a
teardown command is running, the command runs again when it next starts, so
write teardown commands that are safe to repeat.

Trees idle for `worktree_idle_days` (14 by default) are removed the same way by
a job that runs every six hours. The list says when each tree is due. Set the
setting to `0` to keep idle trees.

## Committing and squashing

**Git → Commit** in the branch chip's menu opens the commit dialog, with the count of
uncommitted files. Untick a file to leave it out. The message starts as a draft
from your model, built from the diff, your recent requests in the chat, the
repository's recent commit subjects, and the branch name, so a ticket key like
`ENG-123` turns up where your team puts it. Edit it, or click **Draft again**.

Commits use your git identity and run your repository's commit hooks on your
machine. The first time, the dialog names the hooks and asks you to approve
them; approval lasts until a hook file changes. When a hook refuses, the dialog
shows its output: **Ask the agent to fix** sends it to the agent, **Commit
without hooks** skips them, and **Try again** runs them again.

By default each commit is a new one. **Squash** turns the branch's commits into
one, optionally with the uncommitted files, and **Undo squash** puts them back
until the branch moves on. Tick **Use the original commit's message** to keep
the first commit's message as it was, as when you fold review fixes back into
it; the dialog remembers the choice. To keep one commit per branch all the time, set the
commit style to single, in settings or for one repository:

```toml
[worktrees]
commit_style = "single"
```

Then each commit folds into the branch's commit, and **Undo squash** puts the
previous version back.

To add a `Co-authored-by: Robi` trailer to these commits, turn on **Co-author
trailer** on the Sandbox settings page.

In the terminal: `/commit Fix the login form` commits everything. `/commit`
alone drafts a message into the field for you to edit and send. `/squash` works
the same way, and `/undo-squash` undoes. Start the message with `--no-verify`
to skip the hooks. When hooks need approval, the line comes back in the field
and sending it again approves them.

## Syncing with the base

**Git → Sync with base** (`/sync` in the terminal) fetches the branch the session
started from and rebases the session's branch onto it, in the session's tree.
Commit first. A conflict stops with the same card as a merge, and the same
choices. Nothing lands anywhere; your main checkout is untouched. Fetching that
one branch is the only network robi uses here, and it never pushes.

**Git → Change base…** (`/sync main` in the terminal) rebases onto a different
branch and makes it the base from then on. Use it when the branch you started
from was merged and deleted: pick `main`, and only your session's commits move
onto it. The old branch's commits, which `main` already has, are left behind.

## Pushing and pull requests

**Git → Push…** (`/push`) pushes the session's branch to its remote with your own
git credentials. Commit first. Tick **Then push the branch** in the commit or
squash dialog to go straight on to the push, and **Then open a pull request**
in the push dialog to go on to the pull request; robi remembers each choice for
next time. After a squash, the remote branch has commits
your branch does not, so the push is refused and robi asks before a force push:
it names the remote, says that commits only there (including someone else's)
will be lost, and waits for **Force push**. In the terminal the warning shows
and `/push --force` comes back in the field; press Enter to send it. Robi forces
with `--force-with-lease`, so a remote that moved since you last fetched is
refused instead of overwritten.

**Git → Open pull request…** drafts a title and a description that fill your
repository's pull request template, from the branch's commits and the chat. Edit
them, pick the target branch and whether it is a draft, and open it. Robi pushes
first when the remote is behind, and links the branch's pull request instead
if one is already open. **Link pull request…** takes a URL or a number for one
you opened elsewhere. In the terminal: `/pr` drafts into the field as
`/pr <title>` with the body on the next lines; send it to open. `/pr link 123`
links.

The pull request needs the GitHub CLI signed in to the remote's host:

```bash
gh auth login --hostname github.com
```

Robi reads the token with `gh auth token` and stores none. Without `gh`, the
menu turns these items off and says what to run; push still works.

The window bar shows the pull request's number and state beside the branch; its
menu has **Open in GitHub**. Robi checks its state every five minutes for chats
you used in the last day (**Check pull requests every** in settings; 0 turns it
off). Once it merges, **Clean up** removes the tree and the local branch, since
the remote has every commit. Deleting the chat leaves the pull request open.

### Review feedback

While the pull request is open, the pull request chip in the window bar shows
how many review comments and failing checks are new. Choose **Feedback** from
its menu to see them grouped by file, then the conversation, then checks.
Review comments start ticked; tick any conversation comment or check you also
want handled, and press **Address selected**: robi sends them to the agent as one message, with the diff each
comment is on and the end of a failing GitHub Actions job's log. The agent is
told the comments are from reviewers and CI, to weigh them rather than obey
them, and not to commit or push. When it is done, **Commit and push…** in the
same sheet commits and pushes.

**Dismiss** hides an item until someone edits or replies to it. **Quote** puts
an item in the composer so you can write your own message around it. Resolved
and outdated threads, and items you already handled, sit under **Earlier**.

In the terminal, `/feedback` puts the new items in the field, one numbered line
each, under `/feedback send`. Delete the lines you do not want and press Enter.
`/feedback dismiss 2` hides the second.

Set **Ticket link** to a URL with `{key}`, such as
`https://linear.app/acme/issue/{key}`, and a drafted description links the ticket
key at the start of the branch name.

The agent is told that robi manages git for the session, and not to commit,
push, rebase, or run `gh` commands that change state itself.

## Merging

**Merge into branch…** in the worktrees list or the branch chip's menu opens the merge
dialog; in the terminal, type `/merge` or `/merge <branch>`. Pick the target
branch: it starts on the branch your main checkout has checked out, and you can
type another, such as `feature/ENG-123`. A name that does not exist is created,
starting from your checked-out branch or from where the session started. Pick
merge, squash, or rebase, and edit the commit message.

With **Remove the worktree when done** on, the tree is removed and the session's
branch deleted once the merge lands. Sending another message starts a new tree
from the target. With it off, the tree stays and keeps its slot.

The session's tree must have no uncommitted changes. **Commit them** in the
dialog commits everything with the message you wrote.

Robi merges your target into the session's tree first, so a conflict shows up
there and never in your main checkout. A card above the composer says how many
files conflict, the branch chip shows a yellow dot, and the conflict panel opens
from the right edge. Close it and reopen it with **Solve conflict…** on the
card or **Solve conflict** at the top of the branch menu. The panel lists the
files and counts the ones you have resolved. Click a path to open it in your
editor. **Keep the session's** or **Keep the target's** takes one side of a
file whole, or of every file at once. **Ask the agent to resolve** has the agent
edit them. When the files are fixed, **Continue** finishes the merge, or moves
on to the next commit of a rebase. **Abort** puts the tree back and lands
nothing. In the terminal the keys are `a`, `o`, `t`, `c`, and `x`.

If your main checkout has uncommitted changes in files the merge touches, robi
stops before landing and names them. Commit or stash them, then **Continue**.

Robi does not push. When the target has no upstream, the result shows the
`git push` command to run.

To run checks before anything lands, add them to the table:

```toml
[worktrees.merge]
check = ["pnpm test"]
```

They run in the session's sandbox after the target is merged into the tree. If
one fails, **Ask the agent to fix** or fix it yourself, then **Continue** to run
it again, or **Land anyway**.

## The first message

Your first message in a session starts the setup and returns at once. While it
runs, the conversation ends with a **Running worktree setup** card that names the
phase, the command running now, and how long it has been running. The terminal's
status strip shows the time too. Your
message is saved in the conversation straight away, even if the setup later
fails, and the agent answers it as soon as the tree is ready. A message sent
while it waits is saved too, and the agent answers both together.

The first time a setup runs, or after its commands change, Robi asks before it
runs them. The card lists every command. Host commands run as you, outside the
sandbox, so read them. **Approve** runs them and remembers the approval for this
exact setup; **Skip for this session** makes the tree without running anything.
In the terminal the keys are `a` and `s`.

## When setup fails

The card shows which phase failed (creating the worktree, host setup, or sandbox
setup), the command, its exit code or timeout, and the end of its output. The
whole output of every command is in `<worktree>.log`, next to the tree; the card
shows the path.

Fix `.robi/sandbox.toml`, then choose **Retry** (`r`). A retry reuses the tree
that was already made. If you changed a command, Robi asks for approval again.
**Continue without setup** (`c`) gives up on the remaining steps and runs your
message in the tree as it is.

| The card says | What to check |
|---|---|
| `` `cmd` exited with N `` | Run the command yourself in the tree's folder. Commands run with `/bin/sh -c`. Variables with secret-looking names are dropped from the environment unless `pass_env` lists them. |
| `timed out after N s (timeout_seconds in [worktrees.host])` | Raise that `timeout_seconds`, or make the step faster. |
| `base = "…" in .robi/sandbox.toml` | The ref does not exist in the main checkout. Fetch it, or change `base`. |
| `.robi/sandbox.toml: unknown field …` | A typo in the table. Sends are refused until it parses. |
| `robi stopped during worktree setup` | Robi quit while setup ran. Your message is still in the conversation; retry, and the agent answers it once the tree is ready. |
| `host setup skipped: worktree_host_setup is off` | The host section did not run on this machine. Set `worktree_host_setup` to `on` if you want it. |

## Which settings apply

Each tree holds a copy of `.robi/sandbox.toml` from the commit it started at.
Robi ignores that copy for the sandbox values and `[worktrees]`: it reads the
file in the workspace root, so an edit you have not committed still applies to
every session.

## Turning the worktree on for one chat

In a git repository, the **Worktree** menu above the new chat composer holds a
switch, next to the **Sandbox** menu. It starts off, and a chat started with it off works in the
workspace root: no tree, no branch, and no slot used. Turn it on and the chat you
start gets a tree from the `[worktrees]` table, or from the defaults when there
is no table. The switch only applies when the chat is created. The app
remembers its position, and the sandbox you chose, for each workspace on this
machine, so the next new chat in that workspace starts the same way. The branch
name is not remembered. In the terminal,
`/worktree` does the same for the next chat.

## Naming the branch

With the switch on, type a name in the **Branch name** field of the same
**Worktree** menu, such as
`ENG-123` and the tree is made on that branch, used exactly as typed: no
`robi/` prefix, and robi never renames it from the chat's title. Leave it empty
and robi names it as above. In the terminal, `/worktree ENG-123` turns the tree
on for the next chat and names its branch.

If a branch with that name already exists, locally or only on a remote, the tree
is checked out on it instead, tracking the remote one. Robi treats that branch
as yours: it never renames it, and removing the worktree or deleting the chat
keeps it.

The name is refused when git would refuse it, when another chat's worktree owns
it, or when it is checked out somewhere, including the main checkout. To catch
names your remote's rules would reject before you push, set a pattern:

```toml
# .robi/sandbox.toml
[worktrees]
branch_pattern = "(ENG|OPS)-\\d+"
```

or set **Branch name pattern** under Settings → Sandbox → Worktrees (the
`worktree_branch_pattern` setting) for every repository. The pattern must
match the whole name. Nothing is created when a name is refused, and the
composer keeps your message.

To rename a branch later, open the branch menu in the window bar and choose
**Git → Rename branch**, or run `/branch ENG-123` in the terminal. That works until
the branch has been pushed, and not for a branch that existed before the chat.

## When a session uses the workspace root

Some workspaces cannot have worktrees: one that is not a git repository, a
subdirectory of a larger repository, or a repository with submodules. A session
there works in the workspace root. The top bar says **No worktree** where the
branch would be; hover it for the reason. The terminal shows the reason once as
a notice.

Tools that read `.gitignore` but not `.git/info/exclude` will still see the
trees under `.robi/worktrees`. Add `/.robi/worktrees/` to `.gitignore` if one of
yours walks into them. Linters with their own ignore list, such as ESLint's flat
config or Prettier, need the directory added there.
