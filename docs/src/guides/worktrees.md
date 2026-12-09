# Session worktrees

A workspace can give each chat session its own git worktree and branch, so two
sessions never edit the same files. Turn it on with a `[worktrees]` table in
`<workspace>/.robi/sandbox.toml`. The fields and the approval rules are in
[Worktrees](../design/workspace/worktrees.md).

```toml
[worktrees]
include = ["config/dev.toml"]

[worktrees.host]
setup = ["cp \"$ROBI_ROOT_PATH/.env\" .env"]

[worktrees.sandbox]
setup = ["pnpm install --frozen-lockfile"]
```

## Where the work happens

Each tree lives at `<workspace>/.robi/worktrees/<short session id>`, on a branch
named `robi/<short id>` until the session gets a title, then
`robi/<title>-<short id>`. Robi adds `/.robi/worktrees/` to the repository's
`.git/info/exclude`, so the main checkout's `git status` stays clean.

The branch is shown at the right of the window bar in the desktop app and at the
right of the header in the terminal app. It is muted while the tree is being set
up, plain when it is ready, and red when setup failed.

When you are done, open the tree's folder, review and commit there, and push the
branch. Deleting the session removes the tree. A branch with commits is kept.

## The first message

Your first message in a session starts the setup and returns at once. While it
runs, the conversation ends with a **Running worktree setup** card that names the
phase, the command running now, and how long it has been running. The terminal's
status strip shows the time too. Your
message waits and runs as soon as the tree is ready. Sending again while it waits
replaces the waiting message.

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
| `robi stopped during worktree setup` | Robi quit while setup ran, and the waiting message was lost with it. Retry, then send the message again. |
| `host setup skipped: worktree_host_setup is off` | The host section did not run on this machine. Set `worktree_host_setup` to `on` if you want it. |

## When a session uses the workspace root

Some workspaces cannot have worktrees: one that is not a git repository, a
subdirectory of a larger repository, or a repository with submodules. A session
there works in the workspace root, and Robi says why once, in faint text above
the composer or as a notice in the terminal.

Tools that read `.gitignore` but not `.git/info/exclude` will still see the
trees under `.robi/worktrees`. Add `/.robi/worktrees/` to `.gitignore` if one of
yours walks into them. Linters with their own ignore list, such as ESLint's flat
config or Prettier, need the directory added there.
