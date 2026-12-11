# Using an editor

Robi is a coding assistant you run next to an editor. It talks to a model and
changes files in the workspace through a sandboxed shell. Your editor is where
you read the code, jump around, and keep working after Robi has changed
something.

Robi does not replace that editor. It has no buffer, no tabs of open source
files, and no keybindings for writing code. Day-to-day editing stays in the
program you already use.

## Pick your editor

Robi looks for Zed, Cursor, VS Code, and VS Code Insiders on this machine. On
macOS it finds the app in `/Applications` or `~/Applications`, or by Spotlight,
and runs the command-line tool inside the app, so you do not need to install the
`code` or `zed` shell command first. On Linux it looks for `zed`, `cursor`, and
`code` on your login shell's `PATH`.

**Settings → General → Editor** shows what it found. **Auto** is the first one
found, in the order Zed, Cursor, VS Code. Pick another to use it instead.
**System default** opens a file in the app your system uses for its type.
**Rescan** looks again, for an editor you installed while Robi was running.

In `~/.robi/config.toml` the key is `editor`:

```toml
editor = "cursor"
```

The values are `zed`, `cursor`, `vscode`, `vscode-insiders`, `system`, and
`custom`. The full key list is in [Configuration](../reference/configuration.md).

## Open a path

Robi opens a path in three places:

- **A path in a reply.** When the agent writes a path, such as
  `./robi/plans` or `src/api/sessions.ts:42`, Robi checks whether it exists in
  the session's folder. If it does, it is a link. A click opens it, at the line
  when the reply gave one (`:42`, `:42:5`, `:42-60`, or `#L42`). Paths are
  checked as written, from the root of the folder; a bare `mod.rs` that is not
  at the root stays text. A reply that is still streaming gets its links when
  it ends.
- **The file name on an edit card.** A click opens the file at the first
  changed line.
- **The branch chip.** **Open in Zed** (or your editor) opens the session's
  folder. Hover the chevron at the end of that row for your other editors and
  **Reveal in Finder**. A session without a worktree has an open button in the window bar
  instead.

A markdown file, such as a plan or a spec, opens in a preview inside Robi
instead, so you can read it without leaving the chat. The preview renders the
page, and a link to another markdown file opens that one in the same window.
**Open in Zed** (or your editor) at the top opens the file there when you want
to change it.

On an edit card, a right-click on the file name, or the faint chevron after
it, gives the other choices: another detected editor, **Reveal in Finder**,
**Peek** (any other file as plain text, inside Robi), and **Copy path**.

Robi opens the folder along with the file, so the editor shows it in that
project's window.

## Paths in a worktree

A session with its own worktree opens its worktree's copy of a file: the one
the agent changed. Once that worktree is merged or removed, or its folder is
deleted, the same link opens the file in your main checkout instead.

## Use your own command

Pick **Custom command** to run a command of your own. It is one line.
`{file_path}` is the absolute path. `{line}` is the 1-based line.

```toml
editor = "custom"
file_open_command = "subl {file_path}:{line}"
```

That starts `subl` with one argument, the path and line joined by a colon.
Double quotes group one argument, so a path with a space stays one argument.
The line is not run in a shell. When the click has no line, Robi drops `{line}`
and a colon immediately before it, so `subl {file_path}:{line}` becomes
`subl /abs/path`. A folder is passed as `{file_path}` with no line.

If `editor` is unset and `file_open_command` is set, Robi uses the command, so
a command you set before this setting existed keeps working.

## When an open fails

Robi waits up to 10 seconds after it starts the editor. An editor that is still
running then has opened. A program that cannot start, or exits non-zero inside
that window, shows the error: on the edit card for a card's file name, and at
the top of the window for anything else. An editor you picked that Robi did not
find says so, such as `Cursor is not installed`; Robi does not fall back to
another one.

In the terminal app, `/open src/main.rs` opens a path the same way, and `/open`
alone opens the session's folder. The editor is under General in `Ctrl-,`.

## How Robi edits

An Agent-mode turn makes changes with shell commands, not a bespoke editor:

| Job | Command |
|---|---|
| Full overwrite | `cat > path <<'EOF' … EOF`, with the delimiter quoted |
| One exact replacement | a short Python that reads, replaces one occurrence, asserts the count, and writes |
| Delete | `ls path`, then `rm path` |

The system prompt carries those forms, and it also tells the model to verify
before it reports success. Ask and Plan hold a read-only shell, so they can read
and grep but not write.

There is no in-app undo. Because a command is opaque, Robi cannot record which
paths it touched, so a turn records no checkpoint. Git is the undo.

## See what changed

Robi is not where you review a change. A turn's edits are on disk as soon as the
command runs, so `git diff` is the record:

```sh
git status --short     # which paths this session touched
git diff -- path       # what changed in one file
```

The chat streams every tool call as it happens, so the transcript says what ran
and on which path. To keep or discard work, use git: `git checkout -- path`
throws one file away, and `git stash` before a risky turn gives you a clean undo.

See [Reviewing changes with git](code-review.md), and
[Quickstart](quickstart.md) if you have not run a turn yet.
