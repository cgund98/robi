# Shell tool

This page settles **D9** and defines the `shell` tool. The sandbox it runs
commands in is [Sandboxing](sandbox.md). Path rules the file tools share are
in [path-rules.md](path-rules.md). The approval card the loop already shows is
in [chat-ui.md](../shell/chat-ui.md). The roadmap's D9 is this sandbox. The "D9" heading
in [providers-streaming.md](../providers/providers-streaming.md) is a separate decision about
the model catalog.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| Session grants and the path filter | [path-rules.md](path-rules.md) |
| The sandbox: mechanisms, the floor, network, environment, `sandbox.toml` | [sandbox.md](sandbox.md), [os-sandbox.md](os-sandbox.md), [container-sandbox.md](container-sandbox.md), [microvm-sandbox.md](microvm-sandbox.md) |
| A host allowlist and its loopback proxy | A later mode on the same profile. The first shell has `deny` and `unrestricted` |
| Subagent shells | `docs/src/design/core/subagents.md` |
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
tree; see [Sandboxing](sandbox.md#the-profile).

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
  flag -->|no| run["The session's sandbox"]
  flag -->|yes| card["Existing approval card"]
  card -->|approve| wide["That call only"]
  card -->|reject| stop["Rejection result"]
  run --> fail{"sandbox applied"}
  wide --> fail
  fail -->|no| denied["Tool error, command does not run"]
  fail -->|yes| child["/bin/sh -c, own process group"]
```

### The sandbox

Every sandboxed call runs under the session's mechanism: `os` (Seatbelt or
bubblewrap), `container`, or `microvm`. What each enforces, and how the settings
and `.robi/sandbox.toml` shape it, is in [Sandboxing](sandbox.md); the default
mechanism's filesystem, network, and `PATH` rules are in
[OS sandbox](os-sandbox.md). This page is the tool's side: the arguments, the
approval, and the result.

When a denial names a floor file, the tool result's `hint` points at the
workspace's `[files]` table. When it names a path a `path_deny` pattern or a
`[files].hide` glob matches, the `hint` says the user hid it on purpose. Under
`microvm` an approved `network: "unrestricted"` call opens the network for the
rest of the session, and the tool result carries a `notice` saying so.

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
- **Inheriting the parent environment.** That copies API keys and
  `DYLD_INSERT_LIBRARIES` into a process the model controls.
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
- The sandbox cannot be applied: the call is refused, and it is not run outside
  the profile. Each mechanism's page lists its causes.
- `tool_timeout_seconds` (default 120), or cancellation, kills the process group. The
  result says the command was killed.
- Output past `max_tool_result_bytes` sets `truncated` and keeps the prefix.
- Rejecting the approval card does not call `execute`.
