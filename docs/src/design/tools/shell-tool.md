# Shell tool

This page settles **D9** and defines the `shell` tool. It is the design for
**M4** in the [roadmap](../../roadmap.md). Path rules the file tools share are
in [path-rules.md](path-rules.md). The approval card the loop already shows is
in [chat-ui.md](../shell/chat-ui.md). The roadmap's D9 is this sandbox. The "D9" heading
in [providers-streaming.md](../providers/providers-streaming.md) is a separate decision about
the model catalog.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| Session grants and the path filter | [path-rules.md](path-rules.md) |
| A host allowlist and its loopback proxy | A later mode on the same profile. The first shell has `deny` and `unrestricted` |
| Subagent shells | `docs/src/design/core/subagents.md` (M5) |
| A dedicated audit file beyond the transcript | Later. The tool result is the record of what ran |
| Collapsing a large stdout or stderr before the model sees it | [shell-output.md](../compression/shell-output.md). The tool still returns the capped streams |

## Problem

The model has to run builds and tests. A command is the one tool that can
`cat` a file the read tools refused, write outside the workspace, or reach
the network. Checking the command string cannot stop that. `git status` and
`npm test` also have to work without an approval card on every call, or the
user learns to approve without reading.

## Decision

One `shell` tool lives in `crates/robi/src/agent/tools/`. The OS profile it builds
lives in `crates/robi/src/agent/sandbox/`. `robi-core` does not spawn a process.
The tool is `Exclusive`.

Every command starts sandboxed. `unsandboxed: true` is the opt-out, and that
call always returns `NeedsApproval`. A sandboxed command that stays inside
the default profile runs immediately. There is no silent fallback, and a
denied command is not retried outside the sandbox.

### `ShellAccess`

One tool, one schema shape, three policies. `Shell::new(ctx, access)` takes:

| `ShellAccess` | Modes | Workspace | Schema |
|---|---|---|---|
| `ReadWrite` | Agent | writable | `unsandboxed`, `write_paths`, `network` |
| `ReadOnly` | Ask | read-only | `read_paths` only; `network` is `deny` |
| `PlanReadOnly` | Plan | read-only, plus `.robi/plans` | `read_paths` only; `network` is `deny` |

A container or microVM session builds the shell with `.isolated(true)`: the
schema drops `read_paths` and `write_paths`, the description says only the
workspace is visible, a call that passes either is refused without a card, and a
blocked-path hint points at `unsandboxed` instead. The session gets no `grant`
tool either. Those sandboxes mount nothing from the host outside the session's
tree; see [container-sandbox.md](container-sandbox.md).

A read-only instance sets `Profile.write = WriteAccess::ReadOnly`. Seatbelt
emits `(allow file-read* (subpath workspace))` instead of the read-write pair,
and bubblewrap `--ro-bind`s the workspace instead of `--bind`. `wide_writes` and
the `protected_write_*` lists degrade to reads. `.git` writes stay denied. The
private temp directory stays writable in both modes: it belongs to the call and
is deleted when it returns, and a read-only `/tmp` breaks innocuous tools.

`PlanReadOnly` adds exactly one writable root through `Profile::extra_writes`:
`<session root>/.robi/plans`. Seatbelt emits `(allow file-write* (subpath …))` for
it, and bubblewrap a recursive `--bind`. Its position in the policy is the
design: **after** the credential denies, so a workspace that *is* `$HOME` still
opens `~/.robi/plans` while the rest of `~/.robi` stays closed, and **before**
the floor, the `.git` write deny, and the session deny lists, so every one of
those still wins inside the directory. The allow is a directory rather than a
file, so the model may `mkdir -p .robi/plans/<name>` and name both files
inside it. The tool creates the top-level `.robi/plans` before building the
profile, because bubblewrap cannot bind a path that does not exist.

The session root, not the main checkout. The tool description promises
`.robi/plans` relative to `cwd`, and the `microvm` guest sees only the session
root, at `/workspace`. A directory in the main checkout was unreachable there, so
plan mode could not write at all in a worktree session. A plan made in a worktree
therefore lives with that tree, and `include = [".robi/plans"]` in `[worktrees]`
seeds the next tree from the main checkout's copy.

Agent mode needs no exception: `WriteAccess::ReadWrite` already covers
`.robi/plans`, so plan files stay editable after the mode switch.

The schema drops the escalation keys in read-only mode, and `execute` refuses
one that arrives anyway (`this mode is read-only`). A refused write also appends
"this mode is read-only: ask the user to switch to Agent for a change" to the
sandbox's blocked-path hint, so the model asks rather than retrying.

The sharp edge is the build cache: `cargo check`, `tsc`, and `eslint` write
`target/` and cache directories, so a read-only profile refuses exactly the
verification commands the prompt recommends. The decision is that Ask and Plan
do not run the build; verification is an Agent task, and the mode copy says so.
A `build_write_paths` setting scoped to `target/` is the follow-up if those
modes ever promise verification.

The host process is the trust root. It holds API keys and computes each
profile. It is not sandboxed.

```mermaid
flowchart TD
  call["shell call"] --> flag{"unsandboxed, extra paths, or unrestricted network"}
  flag -->|no| run["Seatbelt or bubblewrap"]
  flag -->|yes| card["Existing approval card"]
  card -->|approve| wide["That call only"]
  card -->|reject| stop["Rejection result"]
  run --> fail{"sandbox applied"}
  wide --> fail
  fail -->|no| denied["Tool error, command does not run"]
  fail -->|yes| child["/bin/sh -c, own process group"]
```

### Platform

| OS | Mechanism | When it cannot be applied |
|---|---|---|
| macOS | `/usr/bin/sandbox-exec -p` with a generated Seatbelt profile | The sandboxed call is refused |
| Linux | `bwrap`. Landlock does not hide a directory or drop the network namespace, so it is not a second layer | The sandboxed call is refused when `bwrap` is missing |
| Windows | No sandbox in this design | A sandboxed call is refused. `unsandboxed: true` still runs after approval |

This table describes the default `os` mechanism, which ships and stays the
default. A second mechanism runs the command in a gVisor container over the
Docker API, on macOS as well as Linux; `sandbox_mechanism` selects it. See
[container-sandbox.md](container-sandbox.md). A third runs it in a libkrun virtual
machine with its own Docker daemon, for worktree sessions on Apple silicon and on
Linux with KVM; see [microvm-sandbox.md](microvm-sandbox.md). Under `microvm` an
approved `network: "unrestricted"` call opens the network for the rest of the
session, and the tool result carries a `notice` saying so.

### Filesystem

Seatbelt is last-match-wins, and the bubblewrap mounts follow the same
order: a later rule beats an earlier one. A directory grant is applied, then
the floor is applied again, so the grant cannot open an `.env` inside it.
Bubblewrap gets its floor from `masks::floor_files`, which walks the workspace
and every directory granted outside it, and also hides each credential
directory below (`~/.ssh` and the rest) that lies inside the workspace or a
grant. A grant of `~` therefore does not open `~/.ssh` under either mechanism.

Reads start allowed on `/`. Then these trees are denied: `$HOME`, `/Users`,
`/private`, `/var`, `/tmp`, and `/Volumes`. Then these are allowed again:

- The canonical workspace, for read and write.
- A private temp directory created for that command, for read and write.
  Shared `/tmp` stays denied, so the command cannot rendezvous with an
  unsandboxed process through a temp file. Each ancestor of an allowed path,
  including `/private` and `/Users`, allows metadata reads so `realpath` can
  walk to that path. Those ancestors are not readable as files.
- `/private/var/select` and `/var/select`, so `/bin/sh` can read its locale
  file and `xcode-select` can read the `developer_dir` symlink. `/var` and
  `/tmp` themselves may be read as symlinks, so those paths resolve. Their
  other children stay denied. `/var/select` holds only those symlinks.
- The system CA bundle, which the `*.pem` floor would otherwise hide.
- `/dev/null`, for read and write.
- These home trees, read-only, when the directory exists. Each mount is the
  canonical absolute path, after symlink and firmlink resolution, and the
  home deny uses that same resolved home:
  `~/.cargo/bin`, `~/.rustup`, `~/.local/bin`, `~/.pyenv`,
  `~/.local/share/uv`, `~/go/bin`, `~/sdk/go`, `~/.nvm`, `~/.volta`,
  `~/.fnm`, `~/.local/share/fnm`, `~/.bun`, `~/.local/share/pnpm`, and
  `~/Library/pnpm`.
- Session `allow_read` grants that resolve outside the workspace. A write
  grant does not become a shell write root.
- `path_allow_read` and `path_allow_write` from general settings, read from
  the settings store when the profile is built. A line starting with `~/`
  is the home directory, resolved to an absolute path. Read paths open for
  read. Write paths open for read and write. A session write grant still
  does not.

Writes are the workspace and the private temp directory, and the workspace is
read-only for a `ReadOnly` instance. `write_paths` adds paths for that call
only, after approval, and the command stays sandboxed. A read-only instance does
not offer `write_paths` at all. `Profile::extra_writes` adds a read-write root
that is not the workspace: today the only user is Plan mode's `.robi/plans`.

Inside the workspace, `.git` stays readable and write-denied. `git status`
works. A commit, an index update, or any other write under `.git` does not,
until the user approves that call. Approving `write_paths` that names `.git`
or a path inside it opens that path for the command. Approving a write of
the rest of the workspace does not. File tools already ask before they
change a path the filter denies, and `.git` is one of those denies. The
shell is wider than the read tools, which omit `.git` from the transcript.

The floor matches the read tools, and the OS profile enforces it. Case is
folded. The path is canonical after symlink resolution.

- `.env` and `.env.*`
- `*.pem` and `*.key`
- `id_rsa` and `id_ed25519`
- `credentials.json` and `secrets.json`
- `~/.ssh`, `~/.aws`, `~/.kube`, `~/.gnupg`, `~/Library/Keychains`, and `~/.robi`

`.gitignore` says what git tracks. It is not copied into the floor.

A session in its own worktree has no floor inside that tree: every file in it is
tracked or was put there on purpose. The home directories above stay hidden. See
[Protected files](../workspace/worktrees.md#protected-files).

A workspace can open named floor files, or hide more, with the `[files]` table
in `.robi/sandbox.toml`, under every mechanism. Opening needs
`sandbox_project_files` and the user's approval of that exact list; see
[Opening protected files](container-sandbox.md#opening-protected-files).
When a denial names a floor file, the tool result's `hint` points at that
table.

The same file can set the workspace's own `mechanism`. It replaces
`sandbox_mechanism` once the user approves it on a card, and one card can approve
it together with a `[files]` list; see
[Choosing the mechanism per workspace](container-sandbox.md#choosing-the-mechanism-per-workspace).

The card is shown only before the session has a mechanism. The first sandboxed
call that runs stores the value on the session row, and from then on the setting
and the file's `mechanism` no longer apply to that session: no `mechanism` reason
appears on a later card, and a refusal that would name the setting says instead
that a new session is needed.

### Network

`deny` is the default, including DNS. `network: "unrestricted"` keeps the
filesystem profile and needs approval. Any other value is an error. A host
allowlist through a loopback proxy is a later mode on this profile. The
first shell does not start that proxy.

### Environment

The child does not inherit the parent environment. These names are never
copied: `DYLD_*`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, and any name containing
`KEY`, `TOKEN`, `SECRET`, `PASSWORD`, or `CREDENTIAL`.

A sandboxed command has `HOME` set to the real home directory so programs
can resolve `os.homedir()`. The filesystem profile still denies that tree.
A CLI that reads login state from the home directory cannot see it unless a
read allow covers the path. `unsandboxed: true` is how that command runs
with the home directory readable.

`PATH` is built for the call:

- These prefixes, when the directory exists: `/usr/bin`, `/bin`,
  `/usr/sbin`, `/sbin`, `/usr/local/bin`, `/opt/homebrew/bin`.
- Entries from the parent `PATH` whose canonical path is outside `$HOME`
  and outside the workspace, plus entries under the toolchain trees above.
  `.`, a relative entry, and anything else inside the workspace or home are
  dropped, so a repo cannot place its own `ls` first.
- `~/.cargo/bin`, `~/.local/bin`, `~/go/bin`, and `~/.pyenv/shims` when they
  exist, so those bins are present even when the parent `PATH` omitted them.
  Versioned Node, fnm, Volta, Bun, and pnpm bins stay on `PATH` only when
  the parent process already listed them, and only because their tree is a
  read root.
- Directories from `path_entries`, when they exist. A line starting with
  `~/` is the home directory. Each one is also a read allow, so the sandbox
  can open it. Each executable in those directories is reached through a
  wrapper in the private temp directory. The wrapper runs the binary with
  its absolute path as the command name, so a packaged program that opens
  its own file finds that path instead of a name in the workspace.

Also set:

- `TMPDIR`, `TMP`, and `TEMP` to the private temp directory.
- `HOME`, `USER`, and `LOGNAME`. `HOME` is the real home directory. The
  profile still denies that tree except for the toolchain roots and the
  read allows.
- `CARGO_HOME` and `RUSTUP_HOME` when those trees were opened.
- `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` are `/dev/null`, so Git does
  not open `~/.gitconfig` or the system config. An unsandboxed command does
  not set these, and Git reads the user's files.
- The parent `LANG` when it matches a locale token. Otherwise `C.UTF-8`.

An approved unsandboxed command copies the parent `PATH` unchanged,
including relative entries and directories inside the workspace or home,
then appends directories from `path_entries` that exist. The filesystem and
network profile are not applied. Credential files are then reachable
because the user approved that call. Secret names are still dropped.

### Arguments

`requires_approval` looks only at this call. A value that does not parse, or
a `cwd` that does not resolve, returns `AllowImmediately` so `execute`
reports the error and the user is not prompted. The trait has no reason
channel. The summary line shows the command's first argument, such as `curl` or
`find`. The command and its output sit in one bordered panel,
the same shape as an edit card. Closed, the panel shows the last four lines
of output, and follows them while the command runs (see
[Live output](#live-output)). A fade and shadow on the top edge mean earlier
lines were left out. Open, it shows the full command as a `$` prompt, then the whole
output, wrapped, and after approval that open panel is at most four lines
tall. Earlier lines scroll. An approval starts open without that cap: the
title and buttons on the first row, and the command under them.

| Argument | Default | When it asks |
|---|---|---|
| `command` | required | It does not ask on its own |
| `cwd` | workspace root | It must resolve inside the workspace, sandboxed or not |
| `unsandboxed` | false | Always, when true |
| `read_paths`, `write_paths` | empty | When either list is non-empty. The command stays sandboxed |
| `network` | `deny` | When `unrestricted` |

`cwd` uses the same resolution as a read: `~` expands to `$HOME`, a relative
path joins the workspace, and symlinks are resolved. A result outside the
canonical workspace root is an error.

The child is `/bin/sh -c` with the command, in its own process group, with
`cwd` as the working directory. The group is killed at `tool_timeout_seconds`
(default 120). Cancellation kills the same group.

The result is `exit_code`, `stdout`, `stderr`, `truncated`, and `sandboxed`.
Output is capped by `LoopConfig::max_tool_result_bytes` (256 KiB). When
`truncated` is true, the result says so. When a sandboxed command's stderr
shows that a path was blocked, the result adds `hint` naming that path and
telling the model to call again.

A sandbox denial names the blocked path and tells the model to call again
with `read_paths`, `write_paths`, or `unsandboxed`. That call is a new
approval. The refused command is not run again. A stored path rule that is
not a literal prefix, an exact file, or `^.*$` refuses the sandboxed
command. The four allow and deny lists stay as they are. The profile is
emitted in Seatbelt's last-match order from those lists.

### Live output

While a command runs, its output reaches the shell card as it is printed. The
result is unchanged: the model still reads the capped `stdout` and `stderr` when
the command exits, and only that result is stored.

- **Tap.** Each mechanism reads the child's output in chunks: the `os` pipes,
  the container's exec frames, and the microVM's exec events. A `Tap` on
  `sandbox::Launch` gets a copy of every chunk, including chunks past the
  256 KiB cap, so the preview keeps following the tail of a command whose
  result is truncated. A call with no tap copies nothing.
- **Coalescer.** `tools/live_output.rs` reads the tap into one tail of both
  streams, in the order the chunks arrived, capped at 16 KiB. When the cap cuts
  the front, it cuts at a line break if one is in the kept text, and marks the
  tail `cut`. A character split across two reads waits for its other bytes;
  bytes that can never be valid become U+FFFD. It calls
  `ToolRun.report.output` with the whole tail at most every 100 ms when the tail
  changed, and every 2 seconds when it did not. The tool waits for the last
  snapshot before it returns, so the preview never trails the stored result.
- **Only when someone listens.** The tool taps output only when
  `report.wants_output()` is true. The loop's reporter is; a test's or a
  headless caller's `NopReporter` is not.
- **Not stored.** Each tail becomes a `robi.agent.v1.tool_output` frame (see
  [events-sse.md](../shell/events-sse.md)). A frame can be dropped; the next
  one, at most 2 seconds later, repairs it, and a page opened mid-command shows
  the tail on that frame too.

A truncated result keeps the start of each stream, so after a very large
command the closed card's last four lines are the end of that start, not the
live tail it was showing.

## Rejected alternatives

- **An approval card on every command.** The sandbox already bounds an
  ordinary build. Prompting on each one trains the user to approve without
  reading. The card is for the call that leaves the default profile.
- **Retrying a denied command unsandboxed.** OpenCode can ask for
  `bash:unsandboxed` and run the same command again. Robi returns the
  denial. The model asks with `unsandboxed: true`, and the user sees that
  flag before the command runs.
- **Allowing commands by pattern** (`git *`, `npm *`). A pattern is not an
  OS boundary. `cat ~/.ssh/id_rsa` bypasses a denied read.
- **A fixed `PATH` of system directories only.** Gopi's list misses
  `cargo`, `rustup`, and `~/.local/bin`. The constructed `PATH` adds those
  roots and still drops a workspace entry.
- **Inheriting the parent environment.** That copies API keys and
  `DYLD_INSERT_LIBRARIES` into a process the model controls.
- **Leaving the rest of `$HOME` readable.** Codex and Claude's
  sandbox-runtime read most of the home directory and deny a list. A missed
  credential directory is then readable. Robi denies the home directory and
  re-allows the workspace and a short toolchain list.
- **Shared `/tmp` as a write root.** Another process can plant a file there
  for the command to run. The command gets a private temp directory.
- **Bubblewrap plus Landlock.** Landlock does not hide a path or remove the
  network namespace. `bwrap` is the Linux mechanism.
- **A Windows sandbox in this design.** There is no Seatbelt equivalent to
  ship here. A sandboxed call is refused. An approved unsandboxed call is
  the path that still runs.
- **Running unsandboxed when the sandbox cannot be applied.** That path is
  the bypass. The command does not run.

## Failure modes

- An empty `command` is `command is required`.
- `unsandboxed` is not a boolean, or `network` is not `deny` or
  `unrestricted`: the argument is invalid and the command does not run.
- `cwd` does not resolve, or it resolves outside the workspace: the command
  does not run, and the error names the argument the model passed.
- A path rule on the session that the sandbox cannot order is
  `path rule cannot be enforced by the sandbox`, and the command does not run.
- On a platform with no sandbox, or when `sandbox-exec` or `bwrap` fails,
  a sandboxed call is refused. It is not run outside the profile.
- `tool_timeout_seconds` (default 120), or cancellation, kills the process group. The
  result says the command was killed.
- Output past `max_tool_result_bytes` sets `truncated` and keeps the prefix.
- Rejecting the approval card does not call `execute`.
