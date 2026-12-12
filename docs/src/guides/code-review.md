# Reviewing changes with git

Robi edits your workspace directly. There is no screen for accepting changes:
once a tool call runs, the change is on disk, and the record of it is your git
repository plus the tool calls in the transcript.

This is the same loop you would use for a teammate's branch. Read the diff, keep
what you want, throw away what you do not.

## See what a session changed

```sh
git status --short        # paths this session touched
git diff                  # everything uncommitted, in full
git diff -- path/to/file  # one file
```

The chat helps here: every edit and shell call streams into the transcript as it
runs, so you can read which paths a turn touched without leaving the app. Ask
the assistant to explain a diff and it reads the same output.

If the workspace is not a git repository, `git init` first, or ask the assistant
to. Without version control there is no undo, so start one before a large task.

## Ask for a review

In agent mode, ask for a code review: "review my changes", or "review this against
`release-2`". Say what to look at if you care about something in particular. A
separate read-only agent reads the change and reports back.

- It covers everything from where your branch left the default branch to your
  working tree, with uncommitted and new files. Name a commit or branch to compare
  with something else.
- The card shows a verdict and one row per finding: how serious, where, and what.
  Open a row for the detail and a suggestion. Click the path to open the file.
- **Incomplete** means the reviewer stopped early. It does not mean the change is
  clean.
- Ask for fixes in the same message, or after you read the report. The assistant
  checks each finding before it acts, and says which it rejected.

Pick the reviewer's model and effort under **Settings → General → Model Defaults →
Review**. A review is sent to that model's provider, the same as a chat turn.

### Give the reviewer instructions

The reviewer reads the project's `AGENTS.md`. It also reads two keys from a
[PR-Agent](https://github.com/qodo-ai/pr-agent) file, `.pr_agent.toml` at the root
of the repository:

```toml
[pr_reviewer]
extra_instructions = """
Check that every new query has an index.
Ignore generated files under api/gen.
"""

[pr_code_suggestions]
extra_instructions = "Prefer the helpers in src/lib over new ones."
```

Everything else in the file is ignored. When the commit you compare with has the
file, that copy is used, so a change cannot relax its own review. The card says which
copy applied, and warns when the file could not be read or your copy differs.

## Keep or discard

| Goal | Command |
|---|---|
| Throw away one file's changes | `git checkout -- path/to/file` |
| Throw away everything uncommitted | `git reset --hard` |
| Save the current state before a risky turn | `git stash` (restore with `git stash pop`) |
| Keep a change | `git add -p` then `git commit` |
| Work on a throwaway branch | `git switch -c attempt-1` |

On a new file, `git checkout --` does nothing until it is tracked; delete it
with `rm` or `git clean -i` instead.

## Approvals are not review

Approving a tool call is a decision about **running** the command, not about
keeping its result. Approving `write_file` writes the file. The change stays
until git says otherwise.

That distinction is why the diff matters. The approval card says what is about
to happen; `git diff` says what did.

## A turn that went wrong

1. `git status --short` — see which paths moved.
2. `git diff -- path` — read the change.
3. `git checkout -- path` or `git reset --hard` — revert what you do not want.
4. Say what went wrong in the next message. The transcript still holds the tool
   call that made the change.

For a long task, commit before you start and commit again whenever the diff
reads correctly. Each commit is a checkpoint you can return to.
