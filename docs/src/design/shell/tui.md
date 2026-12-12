# Terminal shell

A second front end: the same agent, sessions, and tools, rendered in a terminal
instead of a webview. The `robi-api` HTTP surface stays exactly as it is; the TUI
does not call it. It links `crates/robi`, builds the same `AppState` the API
builds, and drives the same services.

This is a **surface** page, like [frontend-layout.md](frontend-layout.md), not a
milestone. It adds no capability to the loop and changes nothing in `robi-core`.
It exists because the domain layer already separates a service from a controller,
so a second front end is a rendering problem and not a rewrite.

**Scope is the chat surface only.** Review and docs are not built here. Both
were deleted from the GUI, so a terminal copy would resurrect a surface the product has decided against.
`git diff` and the user's own editor are the review path; the docs screen is not
replaced at all.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| The turn lifecycle, approvals, tool execution order | [agent-loop.md](../core/agent-loop.md) |
| The CloudEvents envelope, the bus, and the SSE route | [events-sse.md](events-sse.md) |
| The per-session actor and `ChatRuntime` | [chat-runtime.md](chat-runtime.md) |
| Store, schema, migrations | [persistence.md](../persistence/persistence.md) |
| What a tool card shows, and when approval pauses | [chat-ui.md](chat-ui.md) — the TUI reaches parity with it, and does not restate it |
| Theme tokens | [visual-style.md](visual-style.md). `tui/theme.rs` is its terminal peer |
| Crate layout and the process model | [how Robi works](../../concepts/how-robi-works.md) |

## Problem

The agent is reachable only through a Tauri window. That costs a webview, a
window manager, and a display for work that is mostly text: a transcript, a diff,
a list of sessions. A terminal front end reaches the same sessions from a shell,
over SSH, and inside an editor pane.

The naive implementations are both wrong:

- **A TUI that speaks HTTP.** It re-introduces the whole wire layer between two
  processes on one machine, replaces `robi_core::message::Message` with the
  `ChatMessage` DTO, and stops working when the API is not running.
- **A TUI that re-implements the domain.** A copy of the session lifecycle in a
  second binary, drifting from the first.

The reason neither is necessary: `bootstrap::build_app_state` is HTTP-free.
`bootstrap::router` is the optional half, and only `robi-api` and `src-tauri`
call it.

## Decision

**A module in `crates/robi`, a binary in the same package, behind a cargo
feature. In-process. Elm-shaped. One event subscription. Refetch, never append.**

```mermaid
flowchart LR
  subgraph P["one process"]
    T[robi<br/>tui::app] --> S[bootstrap::build_app_state]
    S --> D[domain services]
    R[SerializedChatRuntime] --> A[Agent loop]
    D --- R
    A -->|BusEventSink| B[(EventBus)]
    B -->|EventSubscription| T
  end
```

`AppState` is the whole contract. Its fields — `workspace_service`,
`chat_session_service`, `chat_message_service`, `settings_service`, `event_bus`,
`mcp`, `originals`, `image_source`, `locks` — are the same handles
the Axum handlers take. A controller is `State<AppState>` plus `Path` plus `Json`;
the TUI is an `Arc<AppState>` plus a keymap.

### Where it lives

A module, not a crate.

```text
crates/robi/
  src/tui/
    mod.rs           # run(): terminal lifecycle, the feature gate
    app.rs           # App, Msg, update()
    action.rs        # Action: the effect update() asks for
    effects.rs       # Action -> service call, on the runtime
    keys.rs          # (Mode, KeyEvent) -> Msg
    command.rs       # the built-in `/` commands, `/open` today
    lifecycle.rs     # init/restore and the panic hook
    theme.rs         # Style constants; the peer of visual-style.md
    persist.rs       # ~/.robi/tui.json
    state/           # transcript, sessions, workspaces, composer,
                     # approval, prompt, confirm, status, detail
    view/            # header, transcript, detail, composer, prompt,
                     # strip, sessions, workspaces
  src/bin/robi.rs
```

`Cargo.toml` gains a feature and a binary:

```toml
[features]
tui = ["dep:ratatui"]

[dependencies]
ratatui = { workspace = true, optional = true }

[[bin]]
name = "robi"
path = "src/bin/robi.rs"
required-features = ["tui"]
```

`ratatui` and `crossterm` are declared once in `[workspace.dependencies]`, per
the existing rule that versions cannot drift. Take `crossterm` from
`ratatui::crossterm`, not as a second direct dependency: ratatui 0.30 pins its
own and a second version in the tree fails to typecheck on `KeyEvent`.

### Why not a crate

The rule in `AGENTS.md` is to add a module and split only for one of four
reasons. Only the second applies — a heavy, optional dependency — and a cargo
feature isolates it just as well without moving code:

- `robi-api` and `src-tauri` do not compile ratatui, because they do not enable
  `tui`.
- `cargo tree -p robi-core` is unchanged. That is the audit that matters.
- No item becomes `pub` only so a second crate can reach it. `tui` is `pub` so
  the binary can call `tui::run`, which is a real entry point.

Promote to `crates/robi-tui` when one of these is true, and not before: a
headless `robi-cli` needs the same module (the split `AGENTS.md` already
anticipates, "a new binary with no code moved"); the TUI's tests need to run
without the web stack; or a measured build cost appears. The promotion is a move
plus a manifest, because the module is already shaped like one.

Rejected instead of a new crate now: `robi-index` and `robi-lsp` were the
splits with a real dependency argument, and both are deleted. A crate
for one binary that depends on `crates/robi` in both directions is the "split
that happened too early" anti-signal.

### Process model

In-process, no listener, no port. `robi` shares `ROBI_DATABASE_URL` with
`robi-api` and `src-tauri`, so all three see the same sessions. With that
variable unset it opens the desktop app's database — the app's own in a release
build, the `dev` one in a debug build, which is the condition
`src-tauri`'s `is_dev()` applies. The rule is in `bootstrap::desktop_database_url`,
and [file-locations.md](../../reference/file-locations.md) states it for users.

### Distribution

Each release carries a tarball per target, beside the desktop bundles:

| Asset | Target | Runner |
|---|---|---|
| `robi-v<X.Y.Z>-aarch64-apple-darwin.tar.gz` | arm64 macOS | `macos-latest` |
| `robi-v<X.Y.Z>-x86_64-unknown-linux-gnu.tar.gz` | x86_64 Linux | `ubuntu-22.04` |

Each holds one directory, `robi-v<X.Y.Z>-<target>/`, with `robi` and `LICENSE`.
`checksums.txt` on the release covers them with the bundles.

The Linux tarball is built on 22.04, which sets its glibc floor at 2.35, so one
file runs on 22.04 and 24.04 both. Nothing in `crates/robi` needs more: SQLite is
bundled, `reqwest` is rustls, and `bollard` is pure Rust. The desktop bundles
still build on 24.04, and a binary that needs the system's WebKitGTK is why they
are separate.

Only `tui` is enabled, so the shipped binary is the default harness. The binary is stripped, and on macOS re-signed
ad-hoc after stripping, because `strip` voids the signature `ld64` wrote and an
arm64 binary without one does not run. Nothing is notarised, so a downloaded
macOS binary needs `xattr -d com.apple.quarantine`.

`--version` on the packaged binary is the release smoke test: it proves the
tarball runs and that the tag and `CARGO_PKG_VERSION` agree.

### The workspace argument

```
robi [PATH]
```

`PATH` is the workspace the process opens, and it is **the** answer to which
sessions the reader starts with: the remembered workspace from `tui.json` is not
a fallback. Without an argument the path is the working directory, so
`cd ~/code/pocket && robi` and `robi ~/code/pocket` are the same session
list. The argument is canonicalised before it is compared, because the store keeps
a canonical root and one directory has many spellings.

A path with no workspace row behind it is a **prompt**, not a silent fallback to
some other workspace: `No workspace at this path.` with the path under it, and two
answers — `y` creates the workspace there (`open_workspace`, the same call the
`POST /workspaces` route makes), `n` opens the switcher so an existing workspace
can be chosen. Opening anything else on the reader's behalf would show them a
session list that is not the one they asked about.

**The switcher opens over the question, not instead of it.** `n` pushes the
workspaces overlay on the mode stack above `workspace-missing`, so the question
stays the page: the panel draws over it, dimmed, without its `y`/`n` line because
the panel owns the keyboard. `Esc` closes the panel and returns to the question;
choosing a row — or creating one from the panel's create screen — pops both. The
first cut left the question first and opened the overlay in the chat, so
`Esc`-ing the overlay landed the reader in a chat frame with no workspace, no
session, and no way to answer.

Two flags and one path, not a flag set:

```
-h, --help      Print the help and exit.
-V, --version   Print `robi <version>` and exit.
--              Treat every later argument as a path.
```

`--` exists so a directory whose name starts with a dash has a spelling. A second
path is a mistake worth naming on stderr before the alternate screen, because a
terminal that ignores an argument opens the wrong chat. Everything is parsed
before the terminal is taken raw, and before the TTY check, so `robi --version |
cat` works. A usage error exits 2, to tell it apart from a run that started and
failed.

`args::parse` in `tui/args.rs` returns the decision; `bin/robi.rs` owns the TTY
check, the logger, and the exit code. The split is what makes the flags a unit
test rather than a terminal session.

`SerializedChatRuntime` is per-process and in memory: `running_session_ids` is
not persisted, and an actor belongs to the process that started it. Two front
ends on one database therefore mean two runtimes, which can drive two turns on
one session.

Ownership across processes is a per-session lease, not a database lock: the TUI
takes `Open` on the session it displays and `Turn` through the runtime, so a
second process may read that session and may not submit to it. The lease, the
`redb` handle invariant it depends on, and what parallel processes still share
are in [parallel-front-ends.md](parallel-front-ends.md).

**Two terminals in one workspace are allowed.** There is no `~/.robi/tui.lock`:
the whole-home lock is gone. A session another process owns still renders — its
transcript, tool names, arguments, and statuses come from the chat database —
and each tool result it holds is replaced by `open in another process (pid N)`,
with the same sentence in the footer. A submit to that session is refused with
`Conflict`, which reads as a footer notice naming the pid, and the draft stays in
the composer.

### The loop

`self.view(&App)` is a pure function of state. `update()` is a pure function
`(State, Msg) -> (State, Vec<Action>)`. Effects run on the runtime and report
back as a `Msg`. The four sources feed one `select!`:

```rust
loop {
    tokio::select! {
        Some(msg) = input.recv()          => app.update(msg),
        Some(env) = events.recv()         => app.update(Msg::Agent(env)),
        _ = tick.tick()                   => app.update(Msg::Tick),
        Some(done) = results.recv()       => app.update(Msg::Done(done)),
    }
    for action in app.take_actions() { effects::run(&state, action, &results); }
    terminal.draw(|frame| app.view(frame))?;
    if app.should_quit() { break; }
}
```

`ratatui::crossterm::event::read` blocks. It cannot run on the runtime: it would
hold a worker for as long as the user takes to press a key. A dedicated
`std::thread` reads events and sends them into a `bounded(64)` mpsc. A resize
event arrives on the same channel.

### Interfaces

```rust
pub fn run(state: AppState, options: Options) -> std::io::Result<()>;

pub struct App { /* AppState, view state, mode stack, actions */ }

pub enum Msg {
    Key(KeyEvent),
    Agent(EventEnvelope),      // what the bus carries
    Tick,                      // 250 ms: spinners, elapsed, catch-up
    Done(ActionOutcome),       // one effect finished
    Resize,
}

pub enum Action {
    Submit { session: SessionId, text: String, files: Vec<FileAttachment> },
    StartSession { workspace: WorkspaceId, text: String, files: Vec<FileAttachment> },
    Decide { session: SessionId, call: ToolCallId, decision: Decision },
    Stop(SessionId),
    Compact(SessionId),
    Reload(SessionId),               // refetch the transcript
    LoadMessage { session: SessionId, message: MessageId },
    Rename { session: SessionId, title: String },
    Delete(SessionId),
    Create,
    LoadSettings { generation: u64 },
    SaveSetting { key: &'static str, value: Option<String> },  // from the surface's table
    LoadMcpConfig { workspace: WorkspaceId },
    OpenFile { path: String, line: Option<u32> },
}

impl App {
    pub fn update(&mut self, msg: Msg);
    pub fn take_actions(&mut self) -> Vec<Action>;
    pub fn view(&self, frame: &mut Frame);
    pub fn should_quit(&self) -> bool;
}
```

Every `Action` names a service call. `effects::run` is the only module that
touches `AppState`, and it is the only place a `.await` exists:

| `Action` | Call |
|---|---|
| `Submit` | `chat_message_service.submit_instruction`, after `image_source.store` for each pending image |
| `Decide` | `chat_message_service.decide_tool_call` |
| `Stop` / `Compact` | `chat_message_service.stop` / `.compact` |
| `Reload` | `chat_message_service.list_messages` |
| `LoadMessage` | `chat_message_service.get_message` |
| `RenameSession` / `StartSession` | `chat_session_service.*`; `StartSession` creates the row and submits the first message in one effect |
| `DeleteSession` / `RemoveWorktree` | `jobs.delete` / `jobs.remove`, the background jobs the routes start. The outcome says the work was accepted; `robi.session.v1.cleanup` reports its steps |
| `LoadWorkspaces` / `CreateWorkspace` / `DeleteWorkspace` | `workspace_service.*`; a delete closes that workspace's MCP connections |
| `LoadSessions` | `list_chat_sessions` plus `running_session_ids` |
| `LoadMcp` / `FocusMcp` | `mcp.status` / `mcp.focus`, the peer of `GET`/`POST /workspaces/{id}/mcp` |
| `Probe` | `list_workspaces` inside a three-second timeout: the strip's health mark |
| `CompletePath` | the tools' resolver, then one `read_dir`, directories only |
| `LoadSettings` | `settings_service.get_many`, with each secret reduced to `configured` |
| `SaveSetting` | `settings_service.set` / `.remove`; the secret flag is re-read from `known_setting`, never carried on the action |
| `LoadMcpConfig` | `workspace_service.get_workspace`, then `McpHub::config_files` on `blocking::call`; the file text is dropped |
| `Attach` | resolve, read, sniff, slice, and classify one file the reader named |
| `OpenFile` | `agent::workspace::launch`: the session's root, the resolved editor, then the opener on `blocking::call` |

`SubmitOutcome::AwaitingApproval` is unreachable from the real runtime — nothing
constructs it outside `web_api`'s mapping, which turns it into a `Conflict` — so
the terminal keeps the arm as a defensive no-op. A paused turn is answered on the
selected card, not by a modal.

### State ownership

The transcript is not built from deltas. `message_delta` moves the phase to
**Responding** and no more; `message_added`, `message_updated`, and
`tool_call_updated` mean refetch that row. This is the rule the web shell already
follows, and in a TUI it is load-bearing rather than tidy: the bus drops a queued
`message_delta` when a subscriber falls behind (`make_room` in `domain/events`),
so a transcript rendered from deltas silently loses tokens.

`tool_output`, the live output of a running shell command, is ignored: a
terminal shell card shows the stored result once the call finishes.

Two refetches of one URL can be in flight together, so each `Action` carries the
generation it was issued at, and a `Done` whose generation is stale is dropped.
The GUI solves the same problem with an epoch in `useAgentEvents`; the mechanism
is the same and the reason is not obvious, so it is written here.

State lives in one of three places, and nothing is duplicated between them:

| Where | Holds | Survives |
|---|---|---|
| `AppState` services | every domain fact | restart |
| `App` | the mode stack, scroll offset, composer buffer, expansion flags | the process |
| `~/.robi/tui.json` | workspace, open session, expansion flags, scrollbar, layout | restart |

## Parity map

Every GUI surface that is on today, and its TUI form.
Review and docs, which the GUI no longer has, are out of scope here as well;
see [Not built](#not-built). The index status is gone with
the index itself, so nothing in the frame carries an index line.

| GUI surface | TUI form |
|---|---|
| `Transcript` + `AssistantMarkdown` | scrollable buffer, turn-grouped, styled spans; a user message is a raised band, a reply is prose on the canvas, and a rule separates the turns |
| `Composer` textarea, drafts per session | text area, draft kept per session in `App`, in memory |
| Send / Stop button | `Enter` / `Esc` (`Ctrl-C` also stops) |
| `ActivityLine`, streaming | status strip above the composer: `Thinking for 4s` and animated dots, at the end of the transcript |
| Turn footer `Worked for …` | one gray row under each closed turn, from the turn's first and last message ids |
| `ToolCallCard` and its six variants | one background band per call, no border, muted heading and `$`; the per-variant bodies, and `Enter` on the selected card opens the whole body in a scrollable detail view |
| Approval buttons on a card | **in-transcript**: `a` / `r` / `A` act on the selected card, with the reason as a one-line prompt |
| `RecentsMenu` (filter, rename, delete) | sessions overlay: filter-as-you-type, running spinner, waiting dot, `Ctrl-R` rename, `Ctrl-D` delete behind a confirm; `New session…` is the first row |
| `WorkspaceSwitcher` | workspace overlay: the eight most recent, then `Manage workspaces…` and `New workspace…` |
| `WorkspacesPage` | `manage` view: every workspace with its own filter and remove, `Ctrl-N` to create; the create screen's typed path with directory completion |
| `robi` workspace argument | `robi [PATH]`, the working directory by default; a path with no workspace is a prompt, not a fallback |
| `ErrorNotices`, the API health row | status strip above the composer: `! <error>`, `! health: …`, `sending…`, `stopping…` |
| MCP marks in the overflow menu | one word on the header's right, left of the branch: `MCP Online` / `MCP Failed` (per-server detail later) |
| `WorktreeChip` in the window bar | the header's right edge: the Powerline branch glyph (U+E0A0) and the branch, muted while the tree is made or waits, the header's ink when ready, `--danger` when setup failed, absent in the workspace root. The desktop environment menu and panel (sandbox, path, base, change counts) have no terminal equivalent yet |
| `SandboxChip` in the window bar | the header's left, after the session title: `os`, `container`, `microvm`, or `default` while nothing is stored. Absent on the landing page, where the choice is a draft, not a fact |
| `WorktreeStatus` above the composer | an approval or failure card in place of the composer, with `a` / `s` or `r` / `c` |
| `WorktreeSetupItem` in the transcript | a band after the last message while the tree is made: `Running worktree setup · <phase>`, then `$ <command>  (1/2)`; the strip keeps `Setting up worktree · 0:42` |
| New chat | `Ctrl-N`: the landing page, and no session until the first message |
| `EmptyGreeting` + welcome composer | the landing page: the greeting centred in green, the composer under it |
| Mode `ChoiceMenu` | `Ctrl-T` cycles, `/mode` names one; the word on the composer's facts row, in the mode's ink, is the state |
| `ModelEffortMenu` | `Ctrl-M`: one overlay with a model group and an effort group, `Use default` in each |
| `SkillMenu` | `@` completion over the composer, with `· manual` and scope; accepting leaves `@id ` |
| `ContextMeter` | the token count at the right edge of the composer's facts row |
| Compact | `Ctrl-L` or `/compact`, behind a confirmation; divider row on `transcript_compacted` |
| Composer command surface | `/models`, `/sessions`, `/workspaces`, `/new`, `/rename`, `/mode`, `/compact`, `/scrollbar`, `/help` — each a keybinding's twin |
| Nothing (the design promised `?`) | `?` from the transcript, or `/help`: a page of every key and command |
| General settings | settings surface, section rail |
| Model provider settings | settings surface, secrets masked |
| Permissions settings | settings surface, two toggles |
| Sandbox settings | settings surface, six container fields, the three path lists, and two choices |
| MCP settings | settings surface: servers, the two config paths, trust, logs |
| Audit log | settings surface: a paged service-call table, `Enter` expands a body |
| `Composer` attachments | `/attach` and `/detach`; images by path |
| `MermaidDiagram` | source fence |
| `FilePreview`, `openPath` | `/open [path]`, in the resolved editor |

## Not built


| Not built | Why |
|---|---|
| **Review surface** — diff list, file tree, approve/reject, reject-with-reason | Removed from the GUI, and there is no terminal equivalent worth writing. `git diff` is the review path. A TUI copy would put a surface the product removed back in front of the user |
| **Docs surface** — tree, viewer, find, search, editor | Removed from the GUI and not replaced. The agent still reads and edits docs through the shell; a human reads them in their editor |
| **In-app file preview** (`FilePreview` dialog) | The GUI needs a second destination so a path can render inside the app. `/open` has one destination — the editor — so there is no dialog to reproduce |
| In-terminal markdown editor | Roadmap non-goal: "not a code editor" |
| Clipboard image paste, drag-and-drop | No terminal protocol worth the complexity. Paths only, through `/attach`. Pasting *text* does work: see [the keyboard model](#keyboard-model) |
| Image and diagram rendering | No portable cell-accurate graphics; the source is shown, and an image is a `[name, 1.2 MB]` chip |
| An `@` file picker over the workspace | Dropped for `/attach`: a menu over a per-workspace index needs an `ignore` walk, a relaxed `@` token rule and a Cargo feature edge, and a path typed after a command is the same gesture with none of that |
| OS notifications | Tauri-only. Bell and title change instead |
| UI scale, pointer resize | Terminal-owned layout |
| A second `EventSource`-style reconnect | The subscription is in-process and does not disconnect |

## Keyboard model

A mode stack, so `Esc` unwinds one level and is predictable. Exactly one mode
owns the keyboard; `chat` is the base.

| Mode | Enter from | Leave with |
|---|---|---|
| `chat` | startup; also the landing page when no session is open | `Ctrl-C` when idle, or `q` when idle |
| `workspace-missing` | the first listing, when the path has no workspace | `y` creates it; `n` or `Esc` opens the switcher *above it*, and closing that returns here |
| `sessions` | `Ctrl-S` | `Esc`; `Ctrl-W` replaces it |
| `workspaces` | `Ctrl-W` | `Esc`, which steps back a screen before closing; `Ctrl-S` replaces it |
| `manage` | the switcher's `Manage workspaces…` row | `Esc`, back to the chat; `Ctrl-S` and `Ctrl-W` replace it |
| `models` | `Ctrl-M`, or `/models` | `Enter` writes and closes; `Esc` closes |
| `help` | `?` from the transcript, or `/help` | `Esc`, back to the chat |
| `complete` (the `/` and `@` menu) | typing the sigil in the composer | `Enter`/`Tab` accept; `Esc` closes the menu alone; it closes itself when nothing matches |
| `settings` | `Ctrl-,` | `Esc` |
| `detail` | `Enter` on a card | `Esc`, back to the transcript |
| `prompt` (reject reason, rename) | `r` on a pending card, `Ctrl-R` | `Enter`, or `Esc` which keeps the text where that matters |
| `confirm` (delete a session or workspace, compact) | `Ctrl-D` / `Del` in a list, `Ctrl-L`, `/compact` | `y` accepts; `n` or `Esc` cancels back to the list |

A session delete names what goes with the session on its second line: the
uncommitted files its worktree will lose, whether its branch is removed or kept
because it has commits, and a running turn. The worktree counts come from a
`LoadWorktree` sent when the question opens, and the line gains them when they
land.

A session being deleted stays in the overlay as `deleting: <step> (n/total)` and
cannot be opened. If it was the open one, the next session is opened at once. A
tree being removed shows its step in the worktrees list.

The confirmation is its own mode rather than a flag on the list because the list's
field owns printable keys: `y` would otherwise be a character in a filter and an
answer to a question at once. One overlay at a time, also by design: `Ctrl-S` and
`Ctrl-W` replace rather than stack, so one `Esc` always closes what is on top.

**Managing workspaces is a view, not a screen of the switcher.** The switcher is a
menu — eight rows, two actions, gone in one keystroke — and a full list stacked on
it read as the same thing twice, with the menu's frame still visible around it.
`manage` owns the frame the way `detail` does: a title with its position, a filter,
the list, and its own hint row. `Enter` opens, `Ctrl-N` creates, `Ctrl-D` removes
behind the confirmation, `Esc` returns to the chat.

There is no `approval` mode. A pause is state, answered on whichever card is
selected, so it does not need the keyboard to itself — the design's own
"a terminal has no disabled composer" problem is solved by the selection instead
of by covering the frame.

Global bindings, checked before the mode's own map:

| Key | Does |
|---|---|
| `Ctrl-C` | Decline a paused batch. Otherwise: cancel a confirmation, stop the running turn, close an overlay. Idle: quit |
| `Esc` | Unwind one level: the reason prompt, then the detail view, then the selection (handing the keyboard back to the composer), then stop the turn. Never quits |
| `q` | Quit, idle only **and transcript focus only** |
| `Ctrl-N` | New chat: the landing page, with no session created until the first message. A new workspace from inside the workspace overlay |
| `Ctrl-R` | Rename: the open session from `chat`, the selected one from the sessions overlay |
| `Ctrl-S` / `Ctrl-W` / `Ctrl-M` | Sessions / workspaces / model + effort |
| `Ctrl-,` | Settings |
| `Ctrl-L` | Compact |
| `Tab` / `Shift-Tab` | Move focus between the transcript and the composer |
| `↑` / `↓`, `j` / `k` | Move the selection block to block. The selected block is painted on `--surface-hover`, every row of it; a card waiting on a decision — idle turn, `pending`, `not_started` — says **requires approval** in `--accent` blue on its heading, with animated dots after the phrase |
| Mouse wheel | Scroll the transcript (three rows a notch) |
| `PageUp` / `PageDown` | Scroll by a screen, and release the follow lock |
| `Ctrl-U` / `Ctrl-D` | Half a screen |
| `Home` / `End` | The first row / the last, which re-arms the follow lock |
| `Ctrl-T` | Cycle the mode: ask → plan → agent |
| `Ctrl-M` | The model and effort picker |
| `Ctrl-L` | Compact, behind a confirmation |
| `Ctrl-B` | Hide the scrollbar, or show it. A display preference, so it works from either focus |
| `?` | The help page — transcript focus only, because `?` typed in the field is a character |
| `/` | Commands, and `@` skills, as completion over the field |

**Focus is part of the keymap, not a check inside a handler.** From T1 the
composer is on screen for the whole life of the process, so `q` cannot mean
"quit" while it may be a character someone is typing. The map is
`(Mode, Focus, Key) -> Command`, and the composer holds focus by default
because typing is what a chat is for. The composer's own bindings:

| Key | Does |
|---|---|
| `Enter` | Send |
| `Ctrl-J` (and `Alt-Enter`) | Newline, without sending |
| `Tab` / `Shift-Tab` | Give the keyboard to the transcript, and back |
| `Esc` | Stop the running turn |

`Ctrl-J` is named first for a reason: some terminals deliver `Alt-Enter` as
`Esc`, `Enter`, and with `Esc` bound as the interrupt that sequence would stop
the turn and then send the draft. `Alt-Enter` stays bound where a terminal
reports it as one key.

**A paste is text, never keystrokes.** The app asks the terminal for bracketed
paste (DECSET 2004) at startup and releases it on the way out, so a pasted block
arrives as one `Msg::Paste` instead of being typed at the field. Anything else is
a bug with a message attached: typed one character at a time, the first newline
in a pasted block is `Enter`, so a pasted message was sent a line at a time. The
block goes to the field a keystroke would reach — the composer, the prompt, a
filter, the path field, a settings value — and no character in it is a binding,
so a paste cannot send, stop, turn, or quit however it is spelled. A field that
holds one line gets the block flattened, with each break a space, and the
composer keeps the breaks as breaks and normalises `\r\n` and a bare `\r` to
`\n`. A terminal that ignores the request degrades to the old behaviour; the
key path is still the one that submits.

With the transcript focused, the keys act on the selected block:

| Key | Does |
|---|---|
| `↑` / `↓`, `j` / `k` | Select the previous / next block |
| `Enter` | Open the selected card in the detail view. Nothing on a paragraph |
| `a` / `r` / `A` | On a selected pending card: approve, reject with a reason, approve all |
| `Esc` | Clear the selection, and put the keyboard back in the composer |

The arrows select rather than scroll, and that is a real cost: one-row scrolling
is gone, and what is left is the wheel, `PageUp`/`PageDown`, `Ctrl-U`/`Ctrl-D`
and `Home`/`End`. `↑` on an **empty** composer hands the keyboard to the
transcript and selects the last block, so the gesture still works from the field
people start in.

An overlay's field owns printable keys, exactly as the composer does, so its
actions are control keys and `j`/`k` are text:

| Mode | Keys |
|---|---|
| `sessions` | typing filters; `↑`/`↓` and `PageUp`/`PageDown` select, starting on the open session with `New session…` one `Up` above it; `Enter` opens, or goes to the landing page on the action row; `Ctrl-N` does the same; `Ctrl-R` renames; `Ctrl-D` or `Del` deletes; `Esc` closes |
| `workspaces` (recent) | `↑`/`↓` select; `Enter` opens the row, or the screen the action row names; `Ctrl-N` opens the create screen; `Esc` closes |
| `workspaces` (new) | typing is the path; `Tab` accepts the highlighted directory; `↑`/`↓` pick a candidate; `Enter` opens the path as typed; `Esc` goes back |
| `manage` | typing filters; `↑`/`↓` select; `Enter` opens; `Ctrl-N` creates; `Ctrl-D` or `Del` removes; `Esc` closes |
| `workspace-missing` | `y` creates the path's workspace; `n` or `Esc` opens the switcher |
| `confirm` | `y` accepts; `n` or `Esc` cancels |
| `Esc` | Drop the selection |

**The arrows scroll, and the field keeps them while it holds text.** `↑`/`↓` map
to a one-row scroll from either focus, and `app::update` hands the key back to
the text area when the composer is non-empty — a multi-line draft is navigated
with arrows, and taking the caret away would make the field unusable. An empty
field has no caret to move, so there the arrows scroll the transcript, which is
the gesture people try first. `←`/`→` always belong to the caret.

The wheel goes through the same `scroll_by` call as the keys, so the follow lock
behaves identically however the reader scrolled. Mouse reporting is enabled by
`tui::lifecycle` next to raw mode and disabled before the alternate screen goes;
only wheel events are read, so text selection still works the usual way.

The trade is `PageUp`/`PageDown`: with the composer focused they reach the text
area's own scrolling, not the transcript. `Tab` moves focus to the transcript
first.

There is no `editor` mode and no key that opens a file. The screen belongs to the
TUI for its whole life: an external program is started and left to its own
window, so there is nothing to suspend for. Opening a file is `/open`, a
composer command, which is why it does not appear in this table.

### The landing page

A workspace with no session open — `Ctrl-N`, a fresh workspace, or the moment after
the last session is deleted — is the terminal's peer of the webview's welcome: one
centred group, the greeting and the composer together, with the header above and
the hint below.

```
 robi · workspace · New chat
────────────────────────────────────────

              Good morning

 Message robi…
 
 Enter send · Esc stop · Ctrl-J newline · Tab focus · ↑↓ select
```

- The greeting is `greeting.ts`'s three words, in `--mode-ask` green. The clock is
  **read once at startup** and carried on `App`, so `update` and `view` stay pure
  functions of state and a frame test is not a clock test.
- The header names the chat `New chat`, which is what `sessionDisplayTitle` returns
  for a chat with no row. `no session` stays for the frame with no workspace at all.
- **No session exists yet.** `Ctrl-N` used to create the row immediately, which
  meant a workspace opened, skimmed, and left collected an untitled session every
  time. Now `Action::StartSession` creates the row *and* submits the first message
  in one effect, and the outcome carries both: the session is selected and the
  transcript shown as soon as it exists. A create that succeeds and a send that is
  refused still leaves the row — the text goes back into the field and one `Enter`
  retries it.
- The composer keeps its per-session draft, so text typed on the landing page is
  parked under the draft key the GUI's `composerDrafts.ts` uses for a chat with no
  row yet. **A send that is taken drops that draft with the field.** The row exists
  before the send is reported, so opening the new session parks the message under
  the landing page's key a moment before `Composer::take_sent(None)` runs; taking
  the draft as well as the buffer is what keeps a sent message from coming back on
  the next `Ctrl-N`.

### The composer band

The webview puts the mode, model and effort controls inside the composer, and the
terminal does the same: the band's last row carries them, on the band's own surface,
one cell in from each edge like the field above it.

```text
 src/app.rs (40-80)  [shot.png, 1.2 MB]
 Message robi…

Agent · GLM-5.3 · OpenCode Go · High            214k / 1.0M · 21%

```

**The right edge keeps a cell too, and it is there for the meter.** The token count
is the rightmost thing in the frame; drawn against the terminal's last column it
reads as clipped rather than placed, and on a terminal whose scrollbar steals a
column it disappears. `PAD_X` is one cell on each side, so the band's contents stop
one cell short while the surface still fills the rect it was given.

**The attachments row is the band's first content row, and only when there is
something on it.** A chip is what the message *carries* and the text is what it
says, so the chips sit above it — the same order the transcript's user band uses,
so a sent attachment stays where the reader last saw it. `name (1-10)` for a text
file, `[name, 1.2 MB]` for an image: the weight is there because a terminal cannot
show the picture, so the number is the only evidence the bytes are real. The row
is cut with an ellipsis rather than wrapped, because a second row would move the
text being typed, and it costs `Composer::height` exactly one row.

`Backspace` on an empty field takes the last attachment off, which is the peer of
the GUI chip's `×`; `/detach <name>` is the spelling that takes one you name, and
`/detach` alone takes them all.

**The facts row is boxed in by a blank row on each side.** The facts say what the
next send will carry; the text is what is being typed, so a gap above stops the mode
line reading as part of the message. The gap below keeps it off the band's bottom
edge, so it is a caption on the band rather than the field's last line. The band is
four rows taller than the text — a padding row, the text, a blank row, the facts row,
a blank row — and `App::body_height` follows `Composer::height`.

**The meter is the row's right edge, with one cell of band past it.** `facts::split`
hands the meter its own segment and `view/facts.rs` pads to the right of the row, so
the number sits where the eye expects it; the cell after it is still `--bg-surface`,
because the padding is inside the fill rather than beside it.

**Every span on the row carries the band's background.** The theme's text helpers are
built for the canvas, so a `theme::faint()` separator here paints `--bg-canvas` in the
middle of a `--surface` band, which reads as a dark dot. The background is patched
last, the same rule `rows::row` follows and for the same reason: a colour helper must
not be able to punch a hole in a band.

- **Clipping order**: the meter goes first, then the provider, then the effort, then
  the model. The mode word is never cut — it is the one fact the row exists to state
  and the one `Ctrl-T` changes.
- The provider name is derived from the id's prefix (`ProviderKind::display_name`),
  never stored: one less field to fall out of step with the model.
- **Before the first settings read** the row names the mode and nothing else. A
  guessed model id would be the band lying about what the next send carries.
- The model's name is the catalog's, with the `OCG - ` prefix where the webview's
  `modelDisplayName` adds one, so the two front ends label a model the same way.

### One cell of indent, no rail

**Every row of text starts one cell in, and nothing is drawn in front of it.** The
frame used to keep two cells of margin and draw a `▍` rail down the left edge of
every band. Both became leading spaces in anything copied out of the terminal, and
the transcript and the composer are exactly what people copy. `INDENT` is one cell
now: enough to keep the text off the edge, small enough that a pasted line needs no
tidying.

- **A band is a background, not a drawn edge, and it reaches the frame.** A user
  message and a tool call sit on their own surfaces filled to the content width,
  indent cell included, so the surface runs from the terminal's first column to the
  last. A reply is prose on `--bg-canvas` with no surface under it. Colour carries
  what the rail used to: a waiting card writes its question in `--attention`, and a
  diff line is tinted.
- **The two bands differ in hue, because that is the only thing left to say which
  is which.** `BG_USER` is `#15202c`, a faint blue; `BG_CARD` is `#251c11`, a faint
  orange. Each is the colour its old rail wore — `--accent` and `--mode-plan`'s
  orange — at about one part in eight over the canvas. Two near-blacks a pixel apart
  in value said nothing once the rail was gone, and `#181817` against `#1a1a19` is
  exactly that pair. `--bg-user`'s faint blue is the value that token carried before
  the webview swapped it for a neutral gray.
- **A card owns its tone end to end.** Its heading, `$` marker, diff rows, cursor
  marker and attention row all paint `BG_CARD`, so nothing punches a hole in the
  band. Inline code stays `--code-bg` (`#1a1a19`) on the canvas: a chip is not a
  card, and the two must not share a fill.
- **A rule separates the turns.** One row of `─` in `--rule` runs across the frame
  before each user message but the first, so the boundary between one exchange and
  the next is a horizontal divider rather than a vertical one. The frame's chrome
  keeps its rule under the header; nothing else draws one. A rule that sat above the
  composer landed on top of the activity line whenever a turn was running, and read
  as part of it.
- **One column stays clear on the right** for the scrollbar. The content is wrapped
  to `content_width` (the frame width minus that column), so the bar never covers a
  character and appears and disappears without a rewrap.
- **The chrome takes the same indent.** The header, the status strip, a prompt, and
  the footer hint are text without a band, so `view::inset` moves each of them one
  cell in. A rule is not text and keeps the full width.

The bands keep a blank row above and below their text. That padding is vertical,
so a copied message gains empty lines but never a character, and the background
runs through it as one unbroken surface.

### The mode on the facts row

| Mode | Token | Ink |
|---|---|---|
| Agent | `--accent` | `#55a2fb` |
| Ask | `--mode-ask` | `#6fbf7a` |
| Plan | `--mode-plan` | `#e39a3c` |

**The composer's facts row wears it.** The mode word is drawn in the mode's own ink,
on the band's own surface, and `Ctrl-T` changes both the word and its colour. That is
the one place in the frame where a mode is visible: the transcript has no rail left to
colour, and a message's background is the same `--bg-user` in every mode.

The stamp on a user message (`Message::mode`, an opaque label `robi-core`'s loop writes
and never reads back) is still stored and still travels with the message. Nothing
paints it now. If per-turn mode colour comes back, it needs a surface that does not
sit in front of the text.

**A waiting card says `requires approval` on its heading, in `--accent` blue.** The
heading is the card's first line and the one the eye lands on, so the phrase lives
there and nowhere else: the body used to repeat it as `waiting for approval` on a row
of its own, and `not started` in the heading named the store's enum — true of every
call the model has just asked for, and no explanation of why the card was sitting
there. The rest of the heading stays `--ink-muted`, so the blue is the one thing on
the card that reads as something to act on. Animated dots follow the phrase in a
fixed three-cell field, so a dot arriving never moves the ones already lit.

**A `description` argument is a heading only when it is a title.** `shell` and
`delegate` take a `description` that names the card, and it replaces the tool's
name. Other tools use the same key for content: an MCP tracker's `description` is
an issue body, and drawn as a heading it pushed the tool's name and `requires
approval` off the card. So the heading takes the description only when it is one
line of at most `tool_card::HEADING_LABEL_MAX` (60) cells; anything else shows the
tool's name, and the full argument is still in the card's body. A held call says
`requires approval` after a description too. A collapsed card draws its heading on
one row, and when it has to cut, it cuts the label and keeps `· requires approval`
whole.

**A review is drawn as a report.** A `delegate` call with mode `review` shows its task
under the heading. Finished, its body is the counts by severity (or **No problems
found**, or **Incomplete**), any warnings, and one line per finding with its severity,
path, and title. Opened, it adds the summary and each finding's detail and
suggestion. The stored JSON is never shown.

### One overlay style

Every panel over the frame — the sessions list, the workspaces switcher, the manage
view, the model picker, the `/` and `@` menu, and a confirmation — is drawn by
`rows::panel` and `rows::row`. That is not tidiness: it is what stops one surface
having a background the next one lacks.

- **`rows::panel`** erases the rect (`Clear`, then a canvas `Block`), draws one
  `Block::bordered()` with `--ink-faint` sides and a strong title, and hands back the
  inner rect. A panel that forgot the clear let the transcript's empty state read
  through it; a panel that built its own background painted a darker rectangle than
  the one beside it. One function, one answer.
- **`rows::row`** paints each row's background *last*, over the span's own style, and
  pads to the panel's width. A theme helper carries `--bg-canvas`; composed in the
  other order it replaces a selection with the canvas, which is the bug that made the
  first cut of these panels look wrong on screen.
- **A heading is a row too.** A group label in the picker is painted on the same band
  as any other row, so the label does not end in a ragged darker patch.
- **The completion menu** is the one panel that places itself instead of centring: it
  belongs at the caret, one keystroke above the field. It uses the same border and
  fill, so the difference is its position alone.

**A confirmation is a panel**, in `view/confirm.rs`. A question that takes the keyboard
should look like it takes the keyboard, and the row it used to occupy came out of the
transcript — so asking about a compaction moved the transcript under the reader's eyes.
It takes no layout row: `App::prompt_rows` counts the one-line prompt only.

### The two sigils

| Prefix | Kind | Source | On submit |
|---|---|---|---|
| `/` | built-in command | `tui/command.rs`, a fixed table | the terminal acts, and the field clears |
| `@` | skill mention | `list_skills` for this workspace | sent as text, unchanged |

- **`/` lists commands and nothing else.** Each one is a keybinding's twin, or —
  for `/attach`, `/detach` and `/open` — a command whose whole value is a path no
  keystroke could carry; those print no key and the menu omits the separator
  rather than leaving one dangling. See *Composer commands*. A `/` token that
  names a skill is refused with the sigil to use instead:
  `"/create-skill is a skill — type @create-skill"`. Two prefixes only stay
  distinct if each one holds its side.
- **`@` lists this workspace's user-invocable skills**, marked `· manual` when the
  model may not invoke them and with their scope. Accepting rewrites the token in place
  and adds a space; the message is then sent as typed, and the runtime loads the skill
  from the mention.
- **A leading token that names nothing is refused**, and the text stays exactly as it
  was typed. `/nope` is never sent to the model as prose, because the terminal acting
  as though a command ran is worse than saying it does not exist.
- **Only the first token of the first line decides.** `either/or` mid-message, a path,
  and a mention the domain cannot resolve are prose; `agent::skills::loads_for_text`
  already ignores an unknown mention, and refusing a message for what it says in the
  middle would be the terminal reading over the user's shoulder.
- A refusal is a `Notice::error` in the footer — an answer to a keystroke — while a
  failure the app *observed* stays on the strip.
- **The domain reads both sigils.** `agent::skills::mention_ids` matches `[ @/ ]` after
  whitespace, so the webview keeps `/` and the terminal adds `@`, with one loader
  behind both.

The menu is `Mode::Complete` while it is open, because `keys::command` is a pure
function of `(Mode, Focus, KeyEvent)` and cannot see whether a menu is up: `↑`/`↓`
move, `Enter`/`Tab` accept, `Esc` closes the menu alone (so it never becomes the
interrupt, and a running turn is not stopped by dismissing a menu), and every other
printable key goes to the field, after which the query is recomputed and the menu
closes itself when nothing matches. A picked command takes one more `Enter` to run,
which is why a reader typing `/detach` and pressing `Enter` twice is the documented
gesture and not a quirk: the first `Enter` accepts the row.

### The status strip

One row between the transcript and the composer, and it is the only place a
status is shown: T3 moved `sending…`, `stopping…`, and the activity line here
from under the band, because a reader looks in one place or the terminal makes
them hunt. A blank row sits between it and the band's top edge
(`view::STRIP_GAP`), so the activity line reads as a caption over the field
rather than as its first row; the row is not kept when the strip is idle, and
`App::body_height` adds it only while there is something to say. One thing is said at a time, in this order — the first true one wins:

| Row says | When |
|---|---|
| `! <message>` in `--danger` | a `robi.app.v1.error` frame, or a read that failed |
| `! health: <reason>` in `--danger` | the five-second store probe did not answer |
| `stopping…` | a stop is in flight |
| `sending…` | the submit itself has not come back yet |
| `Setting up worktree · 0:42` + dots | the open session's worktree is being made; the progress widget runs too, and the command is the transcript's setup card |
| `Thinking for 4s` / `Responding for 4s` + dots | a turn is running |
| nothing — the row is not drawn | idle, nothing failed |

The activity line is the webview's `ActivityLine`: its words (`Thinking for 4s`),
its dots, and its place at the end of the transcript — which in a terminal is the
row directly above the composer. The dots sit in a fixed three-cell field, so the
text before them never shifts. An error outlives a turn and outranks it, so the
error is what stays on the row.

**A notice is not a status.** The footer under the band keeps the hint and the
answer to the last keystroke — `nothing to send`, `a title is required`,
`stopped`, `one call decided — the next one is waiting` — because those answer
something the reader just did and belong next to what they did it in. A failure
the app *observed* — a failed read, a refused decision, a rename the service
refused — is not an answer to a keystroke: it goes on this strip and stays there
until a read succeeds.

**A failed turn is a row in the transcript, not the strip.** A `turn_finished`
frame with outcome `failed` (a provider's `400`, a stream that closed, the
iteration cap) puts `! <message>` in `--danger` under the last turn, wrapped and
never cut, because the provider's reason is what tells the reader what to change.
The strip was the wrong place for it: the frame also reloads the transcript, and
that successful read cleared the strip in the same frame, so the reader saw
nothing. The row is not stored. It stays through reloads of the session and goes
when the next turn starts or the reader opens another session.

### The worktree card

A session whose worktree waits for approval or failed its setup shows a card in
place of the composer, at most 14 rows. Approval lists the host and sandbox
commands and `include`, with `a approve · s skip`. Failure shows the phase, the
stored message (the command, its exit code, and the end of its output), the log
path, and `r retry · c continue without setup`; `c` is left out when the tree was
never made. Other plain keys are swallowed while the card is up, so typing does
not land in a hidden field. A send held for the worktree clears the field with the
notice `message held until the worktree is ready` and reloads the transcript.
The runtime stored the message before it answered, so it shows as an ordinary
user message above the setup card, and a switch away and back keeps it.

A session that works in the workspace root for a reason (not a repository,
inside another repository, submodules) gets that reason once as a notice, not a
card: there is nothing to decide.

A tree that existed before and is being made again titles the setup band
`Recreating worktree · <phase>` instead of `Running worktree setup`, and the
status strip says `Recreating worktree`. The row's message is the service's
`RECREATING` constant while that build runs.

### The merge card

While the open session's worktree has a merge stored, a card takes the
composer's place, as the worktree card does. It reads the merge status on every
session reload and when a turn ends.

| The merge | Card | Keys |
|---|---|---|
| conflicted | the files, one marked `›`; `commit n of m` for a rebase | `↑`/`↓` select, `a` ask the agent to resolve, `o` keep the session's side, `t` keep the target's, `c` continue, `x` abort |
| check failed | the check's output | `a` ask the agent to fix, `c` check again, `l` land anyway, `x` abort |
| blocked by the main checkout | the message and the files | `c`, `x` |
| integrated, waiting to land | one line | `c`, `x` |

Other plain keys are swallowed, and `Enter` says `finish or abort the merge
first`. Every action is refused with a notice while the session runs a turn.

### The worktrees list

`/worktrees` opens a full-screen list shaped like the workspace switcher. The
title row shows `n/max worktrees`, yellow at the cap, and the idle-days sentence
(`idle trees removed after 14 days`, or `idle trees kept`). Each tree takes two
rows: the title, branch, and state with `missing`, in-progress, and `merging into
X` tags, then `idle N days · removed in N days · +commits · uncommitted · behind
<host>`. Leftover directories follow under their own heading.

| Key | Does |
|---|---|
| `Enter` | open the session |
| `m` | the merge view for that session |
| `x`, `Del` | remove the tree, or the leftover, behind a confirmation that names what is kept |
| `y` | show the path in the footer; the terminal has no clipboard helper |
| `j`/`k`, `↑`/`↓` | move |
| `Esc` | back |

The list rereads on session updates while it is open.

### The merge view

`/merge [branch]`, or `m` in the list. The target field starts with the argument,
or the main checkout's branch once the first preview answers; `Tab` cycles
through local branches that match. The preview reruns after half a second
without typing, and an answer for an older target is dropped. A status line
reads host, existing, new branch, or refused with the reason.

| Key | Does |
|---|---|
| `↑`/`↓` | switch between the target and message fields |
| `Ctrl-F` | for a new branch: start from the main checkout's branch or the session's base |
| `Ctrl-S` | cycle merge, squash, rebase |
| `Ctrl-R` | toggle **remove the worktree** (on by default; sending another message recreates it) |
| `Ctrl-K` | commit the tree's uncommitted files with the message; `Enter` is refused while there are any |
| `Enter` | merge |

A merge that lands leaves a footer notice, `merged into X at <sha7>`, with `;
worktree removed` and the push command when they apply. Any other result goes
back to the session, where the merge card shows.

The session list draws the branch glyph and a short branch after the title:
muted while the session holds a tree, faint once it is removed or merged. The
header shows the branch faint for removed and merged, and hides it for root.

The header keeps the title on the left whole. When the row is too narrow for the
right side, the MCP word goes first, then the branch is cut in the middle so its
prefix and short id stay, then it goes too.

### The progress widget

At the right edge of the same strip, a row of eight `▪` cells: the track in
`--ink-faint`, one head in `--ink` — the same leading-edge rule `visual-style.md`
gives the desktop shell's running spinner. The head advances one cell every two
ticks, so a pass takes four seconds.

It is an **indeterminate** marquee, not a bar: a model turn reports no
percentage, and a widget that filled would claim to know how much is left. It
shows while a turn runs or a stop is in flight, and disappears when idle. The
status is clipped to make room for it, never the other way round.

### The turn footer

A closed turn ends with one gray row, `Worked for 2m 5s`, in `--ink-muted` — the
webview's `turnDuration.ts` label, from the same two facts: the turn's first
message id and its last. Both are UUIDv7s, so the timestamp leads the bytes and
the gap is the turn's duration without the store keeping one.

A turn is open while the phase is busy or a call is still waiting on a decision,
and an open turn has no footer; it gets one when it closes. A single-message turn
has no gap to report, and a compaction divider is not a turn's work, so neither
gets one. The row is not a block: the arrow keys step over it. One blank row
separates it from the turn — the same gap the transcript keeps between blocks —
so it reads as the turn's footnote rather than its last sentence.

### The scrollbar

When the transcript is taller than its viewport, the one column of the right
gutter carries a scrollbar: a full-height track in `--rule` and a proportional
thumb in `--ink-faint`, both `│` (`\u{2502}`) and `┃` (`\u{2503}`) — two weights
of the same box-drawing line, so the cells line up and a moving thumb changes
only how much ink one column carries. The thumb is at least one cell long, so a
transcript a hundred screens long still shows where it is; its position is
`offset / max_offset` of the travel, so the bottom row of the frame is the last
row of the transcript while following.

It is **chrome in the gutter, not a column of the text**. The transcript is
wrapped to `content_width`, so the bar costs no wrap width and no row, and the
scroll arithmetic stays exactly what `state::transcript` computed. Nothing is
drawn when every row fits: a bar is a statement that there is more, and a
full-height thumb on a short conversation is a lie. Nothing is drawn either when
the frame runs to the terminal's edge, because there is no column to draw in.

It never brightens with focus or scroll, unlike the desktop shell's webview
scrollbar: the transcript already uses colour to mark a waiting card, and a second
thing that lights up would be a second answer to the same question.

**`Ctrl-B` and `/scrollbar` turn it off.** The bar is a preference, not a
structure: a reader who navigates with the wheel, `PageUp`, or `Home`/`End` loses
nothing by hiding it, and a terminal that already scrolls its own scrollback gains
a column. Off, the bar's column goes back to the text — `content_width` drops
`GUTTER_RIGHT` and the rows re-wrap into the full frame — so the frame does not
keep a margin with nothing in it. The setting is written to `tui.json` as
`scrollbar` and survives a restart; a file from before the toggle reads as `true`.

**One line is a toggle, not a third state.** The bar is either drawn when the
transcript overflows or it is not: there is no "always" and no "auto" to choose
between, because the overflow rule is the only one that ever said something true.

### Assistant markdown

Assistant prose is rendered as markdown, not as its source characters. The
terminal's peer of `AssistantMarkdown.tsx` is `tui/state/markdown.rs`, which
feeds the text to [`tui-markdown`](https://crates.io/crates/tui-markdown) — a
`pulldown-cmark` front end that returns a ratatui `Text` — and then wraps it into
the transcript's own rows.

- **The palette is a `StyleSheet`, not a post-pass.** The renderer asks for a
  `Style` per construct and every answer is a token from `tui/theme.rs`, so the
  desktop and the terminal cannot drift. Headings drop their `#` marker and carry
  weight instead; level 1 also underlines. Code, links, quotes, list markers,
  table boxes and GFM alerts each get a token.
- **Rows stay row-exact.** A `Row` carries styled byte ranges, so wrapping a
  marked-up paragraph is the same `split_cells` the plain path uses, and the
  scroll offset is still one row per visual line.
- **A table is cut, not wrapped.** The renderer draws its box to its own width;
  wrapping would tear the borders apart, so an over-wide table is truncated with
  an ellipsis, which keeps the columns aligned.
- **Syntax highlighting is off.** The `highlight-code` feature pulls in
  `syntect`, which is a large build cost for one view; fenced code renders in
  `--code-ink` on `--code-bg` with its language tag intact. Turning it on later is
  one manifest line and one `Options` call.
- Images render as their alt text, and a mermaid fence renders as its source —
  T6's rule, unchanged. There is no portable cell-accurate way to draw a diagram,
  so the fence keeps its `mermaid` tag and shows the source under it, and a test
  in `state/markdown.rs` pins that rather than a reader discovering it.

A selected card is answered in place: `a` approve, `r` reject with a reason, `A`
approve every call still waiting, `Ctrl-C` decline them all, and `Enter` to read
the whole body. Where the reason field is open every printable key is text, so
`Enter` refuses the selected card with what was typed and `Esc` closes the field
and keeps the text. A card that already ran takes only `Enter`: an approval key on
it is answered with a notice rather than a decision.

## Composer commands

`/` and `@` are the two prefixes, and each one is honest about what it does: see
*The two sigils*. A command never reaches the model; a skill mention always does.

| Command | Argument | Key | Does |
|---|---|---|---|
| `/models` | none | `Ctrl-M` | the model and effort picker |
| `/sessions` | none | `Ctrl-S` | the sessions overlay |
| `/workspaces` | none | `Ctrl-W` | the workspace switcher |
| `/new` | none | `Ctrl-N` | the landing page |
| `/rename` | optional title | `Ctrl-R` | the rename prompt, or the title outright |
| `/mode` | optional `ask`\|`plan`\|`agent` | `Ctrl-T` | cycle, or set that mode |
| `/compact` | none | `Ctrl-L` | the confirmation, then the compact |
| `/scrollbar` | none | `Ctrl-B` | hide the scrollbar, or show it |
| `/help` | none | `?` | the help page |
| `/settings` | none | `Ctrl-,` | the settings surface |
| `/attach` | `<path>` | — | put a file or an image on this message |
| `/detach` | optional `name` | — | take that attachment off, or every one |
| `/open` | optional `path` | — | open a path, or the session's folder, in the editor |
| `/sandbox` | optional `default`\|`os`\|`container`\|`microvm` | — | the sandbox the next chat runs in; cycles the four with no argument. `microvm` turns `/worktree` on and holds it |
| `/worktree` | optional branch | — | give the next chat its own worktree, or take that back. With a name, turns it on and names the next chat's branch. Taking it back is refused while `/sandbox` is `microvm` |
| `/branch` | `<name>` | — | rename the open chat's worktree branch; on the landing page, the same as `/worktree <name>` |
| `/worktrees` | none | — | the worktrees list for the open workspace |
| `/merge` | optional branch | — | the merge view for the open session, targeting that branch or the main checkout's |
| `/commit` | optional message | — | commit every change in the open chat's tree, running the hooks. With no message, a drafted one comes back in the field as `/commit <draft>`. `--no-verify` first skips the hooks; when hooks need approval the line comes back and sending it again approves them |
| `/squash` | optional message | — | squash the branch's commits into one, the same way as `/commit` |
| `/undo-squash` | none | — | put the branch back on its tip from before the last squash or fold |
| `/sync` | optional branch | — | fetch the base and rebase the branch onto it; a conflict shows the merge card, titled **Sync conflict**. `/sync main` changes the base to `main` first and moves only the commits after the old base |
| `/push` | optional `--force` | — | push the branch. A refusal as not a fast-forward shows the force-push warning and puts `/push --force` in the field; sending it forces with `--force-with-lease` for that one push |
| `/pr` | optional | — | alone, draft a title and body into the field as `/pr <title>` with the body on the next lines; with text, push if behind, then link the branch's open pull request or open one; `link <url or number>` links one |
| `/feedback` | optional | — | alone, read the open pull request's review feedback and put the new items in the field, numbered, under `/feedback send`; delete the lines not to send and press Enter to send the rest to the agent as one message. `send N…` and `dismiss N…` take the last list's numbers |

**Every command is a keybinding's twin, or takes an argument no key could carry.**
A twin is the discoverable spelling of a key a reader may not know yet, and
`state/help.rs` prints the pair. `/attach`, `/detach`, and `/open` have a `—` in
the Key column because what they need is a path, and a keystroke has nowhere to
put one. `/merge` and `/branch` take a branch the same way, and `/commit` and `/squash` a message. `/undo-squash`, `/sync`, `/push`, `/pr`, and `/feedback` have no key for the reason the worktree list has none. `/worktree`, `/worktrees`, and
`/sandbox` with no argument are the exceptions: every chord worth giving them is taken, and the
list is opened rarely enough that the command is the way in. They print no key in the menu, because `· ` with nothing after it reads as a
column that failed to render.

`Arg` is `None`, `Optional` or `Required` in the table, so `/open [path]`,
`/attach <path>` and `/detach [name]` are three entries and no new parser. A
command given an argument it does not take is refused by name rather than ignored.

**`/attach` reads, `/open` launches**, and that is the whole difference between
their path rules: `/attach` resolves a relative path against the workspace and
also accepts `~` and an absolute one, because reading a file the reader named is
what they asked for and the caps bound what comes back; `/open` refuses both,
because it hands the path to an editor that will show it in the root the reader
is working in. That root is the session's worktree while it is on disk, and the
workspace root once the tree is merged, removed, or missing. `/open` with no path
opens that root as a folder.

**`/attach path:40-80` attaches those lines.** The suffix is recognised only when
everything after the last `:` is digits or digits-dash-digits, so `a:b.rs` and
`C:\src\x.rs` keep their colons. The cap applies to what is attached rather than
to the file, which is what makes a range the answer to the 64 KiB limit on a file
that cannot be attached whole — and a range past the end clamps and reports the
lines it actually took, so a chip never claims lines the file does not have.

### The help page

`/help`, or `?` from the transcript, opens a dedicated view — the shape `manage` and
`detail` use, because a reader who opened it went somewhere on purpose. Sections, in
the order a reader meets them: **Sending**, **Moving**, **Approvals**, **Overlays and
views**, **Composing**, **Commands**, **Leaving**.

**The list is data, and it fails the build rather than drifting.** `state/help.rs`
holds `SECTIONS` of `Entry { keys, what, command }`, and `section_of(Command)` is an
exhaustive `match` over `Command`: a new keybinding is a new `Command` variant, so the
crate does not compile until the binding is classified. Two tests close the rest — no
key is listed twice in one section, and every entry is filed in a section
`section_of` gives it. A command genuinely in two places says so: `Ctrl-C` stops a
turn, declines a paused batch and leaves from idle, and `Alt-Enter`/`Ctrl-J` are two
spellings of one `Newline`.

**The Commands section is generated** from `command::BUILT_INS`, so a new command
appears on the page the moment it exists. `/help` is also the one command whose key
was documented and missing: the global bindings table has promised `?` since T0, and
T4 finally maps it.

The guard's honest scope: it catches an unclassified or misfiled *command*, not a
stale *key string*. `keys` is prose, so rebinding `Ctrl-T` and leaving the row alone
would pass every test. Documenting every binding is enforced; keeping every string
true is a review duty.

### The settings surface

`Ctrl-,`, or `/settings`: a dedicated view like `manage` and `help`, because six
sections and thirty-six rows do not fit a panel over a chat and a reader who is
changing a credential stays a while.

**The rail is the GUI's nav.** General, Model providers, Permissions, Sandbox,
MCP, Audit log — in the order `src/features/settings/` lists them, so the two
front ends configure the same things in the same order. Below 60 columns the rail
is not drawn and the section rides on the title row (`settings · Sandbox`); `h`/`l`
still move it, so no key changes with the width. At `MIN_WIDTH` (40) an eighteen
column rail would leave the pane nothing to show.

**Four kinds, and each answers a question the terminal cannot ask.**

| Kind | Keys | `Enter` sends |
|---|---|---|
| `Text` | models, numbers (`worktree_idle_days` and `change_request_poll_seconds` among them), URLs (`change_request_ticket_url` among them), the three path lists, the container's image and runtime | the buffer, or `remove(key)` when it is empty |
| `Secret` | the four credentials | the buffer, and **nothing** when it is empty |
| `Toggle` | the five `on`/`off` keys plus `sandbox_project_files` | the flipped word |
| `Choice` | the four effort keys (optional), `sandbox_mechanism` (`os`, `container`, `microvm`), `sandbox_network`, `worktree_merge_strategy`, `worktree_commit_style`, `commit_coauthor_trailer`, `change_request_draft_default` (fixed; the trailer is a choice because a toggle reads an unset key as on) | the next value, wrapping |

`Choice` exists because a stored value is not always a word a reader recognises —
`sandbox_network` is `on` and means `Sandboxed` — and because it makes a mistake
unrepresentable: `reasoning_effort` is stored unvalidated and `parse_effort` then
fails the *turn*. Its optional flavour starts by leaving `inherit` and wraps back
to it last, which is where the delete lives. `Toggle` does the same job for the six
keys the service would otherwise answer with a `400`.

**An empty value deletes, and the default returns.** `SettingsService::set`
refuses an empty string, so "clear this" is `remove(key)`; the read that follows
writes the key's default back through the store. For the container's five fields
that is `cgundlach13/robi-agent:0.1.0`, `runc`, `4096`, `2`, `512`. The GUI cannot do this:
its `onBlur` cannot tell "cleared" from "unchanged", so it reverts. A terminal has
an explicit `Enter`, which can.

**Sandbox is one section, not four.** `SandboxSettings.tsx` has four headings; a
rail already says which page you are on, and four dividers would cost rows a
24-row terminal does not have. Its ranges are **not** copied here — 256–65536 MiB,
64–8192 processes, and `sandbox_cpus`'s ceiling is `available_parallelism()` on the
machine the terminal is running on. A copy would drift and would be wrong on the
host that matters, so the fields are `Text` and the service's own sentence is what
a refused write shows.

**A secret is one bit.** The read returns its value over HTTP unless the controller
omits it; the terminal omits it one step earlier, in `effects`, so `App` never
holds a credential and no `Debug` of one can appear in a log. The row draws eight
bullets, the band starts empty, and re-sending a value is the only way to change
one.

**A write is followed by a read.** `SettingSaved` shows `saved · <label>`, then
re-issues `LoadSettings` and `LoadModels`: the surface, the facts row, and the
picker all read one store, so there is no second copy to drift. A `SettingFailed`
puts the service's message in the surface's own footer row — the status strip is
behind this view — and the re-read is what reverts the row.

**The MCP section is read-only.** One row per server (title, status, tool count,
from the status already loaded for the header), the two config paths, `not trusted`
on the project file when its hash does not match, and where each server's log
lands. The file *text* is not read into the app: the terminal never becomes an
editor, and a config file is one `cat` away.

**Two surfaces are deliberately absent.** *Display* is a webview UI scale with no
terminal meaning. **Editor** (`editor`) and **Custom command**
(`file_open_command`) are in General, because `/open` reads them.

### The audit log

The webview's audit log is client state: `src/state/requestLog.ts`, fed by the
`auditRequests.ts` middleware over `openapi-fetch`, 250 entries, memory only. The
terminal makes no HTTP at all, so its peer boundary is `effects::dispatch` — one
row per service call, with the call's name, whether it failed, its duration, and
the outcome's own one-line summary as the body.

**The names are exhaustive.** `Action::label` and `ActionOutcome::summary` are
`match`es with no `_` arm, so a new effect states what it is called and what it is
worth saying before it can ship.

**Three calls are skipped**, for the reason the webview skips `/api/v1/health`:
`Probe` is a heartbeat, `CompletePath` runs once per keystroke, and `SaveView`
happens while the process is leaving. A table of those would be noise around the
calls a reader opened the page to see. `/attach` and `/open` are **not** skipped:
one reads a file the reader named and one starts a program, which is exactly what
a reader opens the table to check.

**The table has no cursor of its own.** The surface already has one row cursor and
one page size; a second cursor inside one section would be a mode within a mode.
`Enter` expands the row under the cursor, and an expansion is keyed by the row's
sequence number, so a call arriving at the front moves the expansion down with the
row it belongs to rather than onto its neighbour.

## Shared logic

Logic a `web_api` controller owned and the TUI also needs is lifted into
`domain`, `adapters`, or `agent`, never copied: attachment ingestion
(`domain::chat_message::attachment`), the pickable model list
(`adapters::model_source::pickable_models`), the user-invocable skills
(`agent::skills::user_invocable`), model and effort resolution
(`effective_choice`), and the file opener (`agent::workspace::launch` for the
root and the editor, `agent::workspace::{argv, open}` for the command line).
The audit log is the exception: the webview's lives in the client over HTTP, so
the terminal records its own on `effects::dispatch`.

## Persisted UI state

`~/.robi/tui.json`, written atomically on quit and on a change to the open
workspace or session. Not the settings store: settings are product
configuration, this is view state, and a scroll offset does not belong in a
settings screen.

Keys mirror the GUI's client state so the two can be compared: active workspace,
open session, tool-card expansion, and the workspace recents (the GUI keeps
`robi.recentWorkspaceIds` in local storage for the same reason — the switcher
lists the eight most recently *selected*, and the service only knows creation
order). Recents are unbounded, like the GUI's list; an id whose workspace has gone
is skipped when the list is read. Version 3 added them; an older file loads with
an empty list. Version 4 added `scrollbar`, the `Ctrl-B` toggle; an older file
loads with the bar on. Expansion is **one key per call id**, not
the GUI's `id`, `id:diff`, `id:answer`: a terminal card is one band, so there is
nothing for the extra keys to address. Scroll position and the last mode are not
written — a rewrap invalidates a row offset, and a mode is where the reader is
rather than a fact about the session. **Composer drafts are not here:**
they are held in memory per session, keyed the way `composerDrafts.ts` keys them,
because typed text can be a secret and the GUI does not persist it either. Never
a secret otherwise. Nothing in the file is required to start: a missing or
malformed file starts at the defaults, because a bad scroll offset must not stop
the app from opening.

Dropped because the surface is gone or terminal-owned: per-document scroll,
collapsed directories, docs-tray width, UI scale.

## Rejected alternatives

1. **A TUI that calls the HTTP API.** Rejected. It needs `robi-api` running to
   be useful, moves every message through JSON and the `ChatMessage` DTO, and
   loses `robi_core::message::Message` — a strictly better type with the approval
   and execution status enums intact. Nothing about a same-machine second front
   end justifies a socket.
2. **A TUI as a Tauri-managed sidecar.** Rejected. Same cost as 1, plus
   process lifecycle. Process placement stays **D3** and this page does not
   reopen it.
3. **A new crate now.** Rejected, above. A feature gate isolates the dependency
   without moving code, and the promotion path is intact when a headless binary
   arrives.
4. **Component architecture, with a trait per widget holding its own state.**
   Rejected. Immediate-mode rendering wants a pure `view`; interior mutability
   per component is how a transcript ends up with two sources of truth. TEA is
   also what the roadmap calls "the Bubble Tea update loop" when it says to leave
   it behind — that entry is about the desktop shell, where a webview needs a
   reactive store. In a terminal, immediate mode plus a pure `update` is the
   idiomatic shape, and it is closer to `gopi`'s behavior than the rewrites.
5. **Rendering the transcript from `message_delta`.** Rejected. The bus drops a
   queued delta under backpressure by design, so the transcript would lose
   tokens. Deltas move the phase; stored rows refetch.
6. **An in-terminal editor for the docs screen.** Rejected twice over. There is
   no docs screen here, and a terminal cannot match cursor, selection, and undo
   without becoming an editor, which the roadmap names as a non-goal. The one
   handoff is `/open`, which starts the user's own program and keeps the screen.
7. **A TUI-only settings file.** Rejected. Settings are already
   `SettingsService` over `~/.robi/config.toml` and `secrets.toml`;
   a second store would fork the meaning of "default model".
8. **`tui-realm` or a retained-mode framework.** Rejected. It solves a problem
   this app does not have (reusable widgets with lifecycle) and puts a small
   corpus between a maintainer and a fix.

## Failure modes

- **Panic while the terminal is raw.** Half-drawn frame, echo off, shell prompt
  invisible. `ratatui::init` installs its own panic hook; `tui::lifecycle` wraps
  it so the process log line is written first. `restore` runs on the error path
  and on `SIGTERM`.
- **Debug tracing on stderr.** `logs::init()` adds a stderr layer under
  `debug_assertions`, which overwrites the frame. The TUI initializes the file
  layer only.
- **Two front ends on one database.** Two `SerializedChatRuntime`s can drive two
  turns on one session and interleave the transcript. The per-session lease in
  [parallel-front-ends.md](parallel-front-ends.md) is the answer: `Turn` refuses a
  second submit and names the holder in a `Conflict`. It also keeps the per-session
  `redb` handle exclusive, which is the failure that would otherwise come first —
  an unreadable transcript, not an interleaved one.
- **A slow service call.** It runs in `effects::run` on the runtime and cannot
  block the pump. Filesystem and SQLite work is already inside
  `agent::blocking::call`; the TUI adds no new blocking path.
- **A drop of a burst of frames.** Deliberate. The catch-up reload recovers what
  the render missed, and the phase does not advance past an unstored row.
- **A stale `Done`.** Two reloads of one session land out of order. Every action
  carries a generation; a lower one is discarded. The GUI's epoch rule.
- **An approval for a session that is not on screen.** Bell, and a notice naming
  it. The turn is paused either way, so it cannot be missed indefinitely; T3's
  session list is where it is answered.
- **A decision that lands while the actor is running.** The runtime refuses it
  with a `Conflict`, so only one decision is ever in flight: `A` and `Ctrl-C` while
  paused queue the rest, and only an `awaiting_approval` frame releases the next.
  A refusal keeps the call listed and shows the message.
- **A pause restored from the database.** The actor belonged to the process that
  started it, so a pause found by a later process is decided by a new one: the
  decision settles the call in the store and resumes the turn here. The lease in
  [parallel-front-ends.md](parallel-front-ends.md) narrows it rather than removing
  it: a paused turn keeps its `Turn` until the call is answered or the process
  exits, so a second process cannot resume it, but a crash mid-pause releases the
  lease and the next process may.
- **`turn_finished` closing a live pause.** The worst failure in this phase,
  because it degrades into the previous one: the pause opens on
  `awaiting_approval` and a paused `turn_finished` tears it down a frame later, so
  a live pause is reported as a stale one. `turn_paused` reads the outcome before
  closing anything, and one test feeds the real pause sequence — built from
  `Event::AwaitingApproval` and `Event::TurnFinished { Paused }`, not from
  hand-written JSON — and asserts the pause is still up afterwards.
- **A pause with nothing selected.** A pause takes the selection to the waiting
  card, so the keys are on the thing that needs an answer. If the row has not
  loaded yet the selection waits for the reload, and the bell and the title have
  already said something is waiting.
- **A send during a pause or a running turn.** Both are *allowed*, and both do what
  the webview does: the pending calls are rejected and a running turn is
  interrupted with its instruction replaced. That is `ChatRuntime::submit`'s
  behaviour, inherited rather than re-implemented. The one thing the terminal adds
  is clearing its own pause state as soon as the send is taken.
- **The selection and the follow lock.** A turn streaming while the reader has
  selected an older block must not yank the view to the bottom. `reveal` runs on
  selection only; growth still follows the end while nothing is selected.
- **The open session is deleted.** The next session in the list is opened, and an
  empty list lands on the greeting rather than on a dead composer: the landing page
  is what "no session" looks like, and its composer creates the next row when a
  message is sent. A `robi.session.v1.deleted` frame takes the same path.
- **A list refresh that keeps the open session.** A rename in another window
  refetches the rows and **not** the transcript: a refresh is not a selection
  change, or the reader's scroll position would be thrown away by someone else's
  edit.
- **A failed probe while the store is wedged.** The mark says so after three
  seconds; the query keeps its connection until it returns, so the timeout bounds
  the report and not the query. The frame stays live throughout.
- **A workspace removed out from under a running session.** Its rows cascade away
  and the actor keeps running against them: the HTTP handler has the same hole,
  and closing it is a domain change, not a surface one.
- **A path completion on a huge directory.** One `read_dir` per keystroke, cut to
  eight candidates. The read is on `spawn_blocking`, so it cannot stall the pump.
- **A stale completion or list answer.** Each carries the generation it was
  issued at; a lower one is dropped. Two keystrokes can be in flight together.
- **A remembered session that is still listed.** `tui.json` names the open
  session, so the first session listing is not a "selection change" and used to
  skip the read: the frame stayed empty and `Enter` on that row seemed to do
  nothing until another session had been opened and come back from. The first
  listing now always opens a session **and reads it**, and `Enter` on the open
  session issues a read of its own.
- **An abandoned new chat.** `Ctrl-N` creates nothing, so a reader who opens a
  workspace, opens a new chat, and leaves without typing has left no row behind.
  The session appears with the first message, in the same effect that sends it.
- **A first send that fails.** The row exists by then, so it is kept: the session
  opens with its empty transcript, the text is back in the field, and the failure
  is on the status strip.
- **A path with no workspace.** The startup prompt, not a fallback. Starting the
  terminal in a directory nobody opened before is the ordinary case: opening some
  other workspace would show a session list the reader did not ask about, and
  silently creating one would leave a row they did not want. `y` and `n` are the
  two answers, and the prompt returns on the next start because the path is still
  the path.
- **Declining the prompt and then closing the switcher.** The question is still
  the page underneath, so `Esc` comes back to it rather than to a chat frame with
  nothing open. Only a chosen workspace — or a created one — answers it; `Ctrl-C`
  still leaves.
- **A panel over an empty transcript.** The empty state is centred exactly where
  a panel lands, so a `Block` that only tints its background left the sentence
  legible behind the list. The panel clears its rectangle first; the same call is
  the reason a list row's highlight is a band and not just font colour.
- **Terminal too small.** Below 40×12 render one centered message instead of a
  broken layout.
- **No TTY** (`robi` in a pipe or CI). Refuse to start with a line on stderr,
  rather than drawing escape codes into a file.
- **Quit with a turn running.** Confirm; on confirm, `Stop` then exit, so the
  transcript is left resolvable. Never drop the process mid-turn.
- **`/open` with an editor that is not installed, or one that hangs.** An
  editor the setting names but detection did not find is one message under the
  composer (`Cursor is not installed`), never a fallback to another program.
  Auto picks the first editor found, then the system app. The editor is waited on
  for at most 10 seconds and then left running, so a hanging editor cannot freeze
  the frame; the TUI never suspends its own terminal for it.

## Testing

- `update()` is a pure function, so it is tested without a terminal, without a
  database, and without a network — the same discipline as `robi-core`.
- **A `TestBackend` frame test is for a notable bug, not for coverage.** The UI
  is not snapshot-tested per view: a golden frame fails on every cosmetic change
  and says nothing about behaviour, and the interesting logic — grouping,
  wrapping, the follow lock, the card's geometry, the keymap — lives in pure
  functions that are cheaper to test and fail more precisely. A frame test earns
  its place when a bug was visible only on screen:
  - an empty workspace list claimed there was no workspace when the process had
    opened a different database;
  - a tool card needed to be a band, not a bordered box;
  - the left rail and the two-cell gutter put characters in front of every line, so
    a copied message arrived indented; one cell of indent, the bands, and the rules
    between turns replaced them;
  - user and tool bands needed different backgrounds and tones, read from the
    buffer, not from a glyph;
  - the frame's margins, which also caught the footer padding twice;
  - an assistant heading and table painted their own `##` and `|` characters
    instead of rendering as a document.
  - the transcript's scrollbar: absent while the rows fit, one track-or-thumb
    cell on every body row once they do not, and a thumb that ends on the last
    row while following and starts on the first at the top.
  Frames assert on substrings and on cell colours, never on a golden file, so a
  token change that does not move the layout does not fail.
- Keymap: `(Mode, Focus, Key)` is a table, and **one** test walks it — `q` quits
  only with transcript focus, `Enter` sends where `Ctrl-J` and `Alt-Enter` insert
  a newline, no key means two things in one mode, and `Esc` from each mode
  returns to `chat`. Not one test per binding.
- The lists: one test each for the filter (case-insensitive on the title the row
  shows), the marks (`awaiting` over `running` over idle), the recent order (a
  stale id skipped, a duplicate not listed twice), `split_path` on `~`, an
  absolute path, a trailing separator and a bare name, and the selection clamp.
- The sessions rows: row zero is the action and names no session; the gaps around
  it bound the selection; a session that vanishes takes its row with it; an empty
  list still has the action row.
- The landing page: `Ctrl-N` creates nothing and shows the greeting focused on the
  composer; `Enter` issues exactly one `StartSession` carrying the typed text and
  keeps it until the actor takes it; the outcome opens the session, clears the
  field and goes busy; a refused send keeps the row, restores the text and puts the
  error on the strip; a fresh workspace with no sessions and the delete-the-last
  case both land here; the greeting's three bands each draw their own word, from a
  fixed greeting rather than the wall clock; the greeting is `MODE_ASK` and sits
  above the composer, centred.
- The startup path: a typed path with no workspace shows the prompt (`y` issues one
  `CreateWorkspace` for that exact path, `n` opens the switcher and creates
  nothing); a path that *is* a workspace becomes active and leads the recents; a
  refresh after startup does not re-prompt. `n` then `Esc` returns to the question
  with its key line, `n` opens it again, and choosing a row or creating one from
  the panel answers the question for good. A remembered session is read on the
  first listing, `Enter` on the open session still reads it, and a later refresh
  still does not.
- Panels and bands: the switcher's `Manage workspaces…` and `New workspace…` rows
  are highlighted from their first cell to the panel's inner edge (asserted on cell
  backgrounds, not glyphs); the panel leaves no transcript text behind it; the
  manage view draws its own title, list and hint with no composer; the sessions
  panel puts `New session…` above the sessions and highlights it the same way.
- The overlays: a session frame issues exactly one `LoadSessions` and **no**
  `Reload`; a refresh that keeps the open
  session selects nothing and a refresh that loses it opens the next; `Ctrl-D`
  then `n` issues nothing and keeps the selection, then `y` issues one delete; a
  rename prompt is pre-filled and sends one `RenameSession`, and an empty title
  stays in the field with a reason; the create screen issues one `CreateWorkspace`
  with the typed path and keeps it on a refusal; a completion answer for text the
  field no longer holds is dropped by its generation.
- The strip: a failure sets `! <message>` in `DANGER`, a successful reload clears
  it while a successful probe does not, the probe fires once per twenty ticks and
  never while one is in flight, `sending…`/`stopping…` outrank the activity line,
  and an error outranks both. A frame test asserts the strip is two rows above
  the composer band with a blank row between, that an idle app has no strip row at
  all and no gap for it, and that the prompt takes a row off the transcript. A
  blank row above the header and one under the hint are asserted too.
- The header: the branch at the right edge after the MCP word; a narrow row
  drops the word, then shortens the branch keeping its short id, then drops it.
- The worktree: a progress frame puts the phase and command in a transcript
  card and the clock on the strip, and the card goes when the tree is ready; a failed setup puts
  its card in place of the field, asks for the detail once, swallows other keys,
  and sends `retry` on `r`; an approval card sends `approve` on `a`; a held send
  clears the field, leaves the session idle, and reloads, so the stored message
  sits above the setup card, with one copy on screen.
- The header: one word on the right, absent with no servers, and `MCP Failed`
  when any server has failed; frame tests assert the label and the cell colour. A
  frame test asserts the row under it is one unbroken rule that starts at the
  frame's edge and ends at the header's right edge.
- A retrieve card: the page text is absent from the frame, the hint is there, and
  the detail view opened from the card holds both paged lines. The card builder's
  own test pins the same two facts against `card` and `full_body`.
- The turn footer: `Worked for 12m 42s` from two ids 12m 42s apart, none while a
  turn is open, one per closed turn when the last is still going, none for a
  single-message turn or a compaction divider, and a rebuild only when the last
  turn opens or closes — a `Thinking` → `Responding` delta leaves the rows
  untouched. A test pins the one blank row between a closed turn and its footer,
  and another pins the blank row between the last message and the strip's
  activity line.
- The composer and the pump, one test each: a send records one `Submit` and keeps
  its text until the actor takes it; the two refusals (blank, no session) each say
  why inside that same test; `Esc` stops a running turn and `Ctrl-C` stops or
  quits; and a real `EventBus` publishing `turn_started` → `message_delta` →
  `message_added` → `turn_finished` ends idle with exactly one `LoadMessage` for
  the stored row and one `Reload` at the end.
- Reopening a paused session: a transcript that loads with a `pending` +
  `not_started` call selects that call's card, and `a` then issues one `Decide`; a
  call that ran without asking selects nothing; a session switch drops the
  previous session's pause. A switch **back** to a session whose turn is still
  running keeps that turn busy, so its in-flight call comes back as *running…* and
  no approval opens for it.
- Selection: the arrows walk the prose and then each card; a selection survives an
  upsert of its own row and is dropped when its block goes; `Enter` opens the
  detail view on a card and does nothing on a paragraph. Frames assert the
  *background* of a cell, not a glyph: a selected band, paragraph, and card are all
  `BG_SELECTED`, the fill reaches the end of the row, and the unselected rows keep
  their own tone. A waiting card's heading says `requires approval` in `ACCENT` while
  the rest of it stays `INK_MUTED`, a settled card says neither, and `not started`
  appears on no card at all. The dots cycle `1, 2, 3` over six ticks, and the row count
  and scroll offset are asserted unchanged across them — the marker must not move
  the layout. Clearing a selection with `Esc` returns focus to the composer: the
  keys that acted on the block mean nothing once it is gone, and typing is what a
  chat is for.
- A pause takes the keyboard off an **empty** composer and leaves it alone when
  there is a draft: the card is selected either way, and only an empty field hands
  the focus over.
- The approval keys: `a` in the composer is a character and `a` on the transcript
  approves the selected card; an approval key off target says so rather than
  deciding; one decision in flight at a time; `A` queues the rest and the next
  `awaiting_approval` releases exactly one; `Ctrl-C` declines the batch and does
  not `Stop`; and a call from a later iteration is never swept into the queue.
- `Esc` and `Ctrl-C`: `Esc` unwinds the prompt, then the detail view, then the
  selection, then stops the turn, and never quits; `Ctrl-C` keeps stop-or-quit and
  gains decline-the-batch while paused.
- A send while a turn runs, and a send while a turn is paused, are both taken and
  recorded as one `Submit`: the runtime decides what they mean.
- A tool call's two states: a `pending` + `not_started` call in a **running** turn
  is `running…` with no blue phrase, no approval list and no overlay; the same
  call in an **idle** turn says `requires approval` in blue, and the two are
  asserted on the same fixture so a predicate that loses the phase fails both.
- The detail view renders the whole body — a two-hundred-line shell result is 203
  lines, past the band's forty-line cap — and `Esc` returns with the selection
  where it was.
- The `/` command surface: `/open` on a path inside the workspace issues one
  `OpenFile` with the open session; `/open` alone issues one for the session's
  folder; an absolute path and a `~` path each produce a footer error and no
  action. An editor that is not installed comes back as `OpenFailed` with no
  program started.
- Attachments: `/attach src/app.rs:40-80` issues one read carrying the whole
  argument, because the range is the effect's to split; a blank argument and a
  two-line one refuse with no read; a file already attached refuses by its source;
  a read that lands after a session switch is dropped; the count and the text
  total are enforced against what is already on the message.
- `/detach`: a unique basename removes one, an unknown name removes none and says
  so, and no argument removes all and counts them back. `Backspace` in an empty
  field removes the last; with text it still deletes a character.
- A message carrying only an attachment is sendable, and a refused send keeps both
  the text and the chips. The band grows one row for the chips row, and a sent
  attachment reads as `app.rs (40-80)` in the user band beside
  `[image, image/png]`. A send that is taken drops the draft it came from: the
  first message of a new chat leaves nothing behind for the next `Ctrl-N` to
  restore.
- Paste: `Event::Paste` becomes one message and never a run of keys. A block with
  newlines lands in the composer with its newlines, and issues nothing — no send,
  no stop, no quit — so a pasted message cannot be sent a line at a time. A
  one-line field gets the block flattened, with each break a space. The landing
  page gets text and creates no session.
- A card's long line: a 4800-cell result costs a handful of rows in the
  transcript, its cut marked with `…`, and the same call in the detail view shows
  all of it, wrapped to the frame with no cells lost. The heading and the subject
  are cut the same way, and a cut is measured in cells so a wide run cannot
  overflow the frame.
- A mermaid fence renders as its own source with the language on the fence line
  and does not panic.
- A skill whose id collides with a built-in is listed but not selectable, and
  typing it still resolves to the built-in.
- Persistence: `tui.json` round-trips; a malformed file starts at defaults; a
  secret-looking key is never written.
- The debug-build stderr regression: a unit test asserts the TUI's log
  initializer installs no stderr layer.
- `cargo test -p robi --features tui` joins `make test`, and clippy runs
  `--all-features` so the feature-gated module is still linted.
- The overlay panels and the status row are checked by frames for position and
  colour, not by a golden file: the MCP summary sits at the header's right edge,
  a `!` is `DANGER`, `MCP Online` is `SUCCESS`, and a `Worked for` row is
  `INK_MUTED`.

- the two sigils: prose sends; a leading `@id` sends unchanged; `/nope`,
  `@nope`, a lone sigil, `/create-skill` and an argument where none is taken each
  refuse with their own sentence; a sigil mid-line and a command on a second line
  are prose. A refusal leaves the field exactly as it was and sets a `DANGER`
  footer notice.
- the two menus: the trigger (line start, after a space, inside a word, a
  second line, a bare sigil), the rows a query matches, `· manual` and scope, and
  the replacement length on a multibyte line — with a test that the rewrite
  *replaces* the token, because `delete_str` runs forward from the cursor.
- the surfaces: `mode_ink`'s three values are the tokens', the facts row keeps the
  band's background under each one, a user band's first cell carries its band tone
  even though it is the indent, and a reply's carries `--bg-canvas`. **The two bands
  are asserted to differ in hue, not only in brightness** — that is the regression
  that made a message and a tool call indistinguishable — and every part of a card is
  asserted to share `BG_CARD`, so none of them can punch a hole in its band. A
  **waiting card in a plan-mode turn is blue and not `MODE_PLAN`** — the case the old
  shared value made invisible.
- the keys: `Ctrl-T` cycles and issues one `SetSessionMode`, and on the landing
  page changes the draft and issues nothing; `Ctrl-M` opens the picker on the row in
  force; `Ctrl-L` is refused while a turn runs and opens the confirmation when idle,
  where `n` sends nothing and `y` is one `Compact`.
- the help page: every entry is filed where `section_of` puts it, no key is
  listed twice in a section, every `BuiltIn` appears in the generated Commands
  section, `/help` names `?`, and the scroll stops at both ends. `/help` opens with
  no session at all; `?` from the composer is a character and from the transcript
  opens the page; `PageDown` inside it moves the page and leaves the transcript's
  offset alone.
- the band: the meter ends one cell inside the band, and the cell after it is still
  `--bg-surface` rather than the canvas, so the padding is inside the fill. The facts
  row is the band's last row with a blank row above it — both
  asserted on cell contents, the fill trimmed before the gap is judged empty —
  and a cell test pins the separator's background to `--surface`, because a
  `--bg-canvas` dot in a band is invisible to a glyph assertion. The row drops the
  meter, then the provider, then the effort as the band narrows, never the mode.
- the scrollbar toggle: `/scrollbar` and `Ctrl-B` reach the same setting, the
  command clears the field and names the new state on the strip, the change is one
  `SaveView`, and a frame with the bar hidden draws no bar and wraps its rows to
  the column the bar was holding.
- one overlay style: the picker and the completion menu both draw a bordered
  panel with a title, a panel row's cell background is the panel's own, and a
  confirmation reports `prompt_rows() == 0` — it is a panel, so the transcript keeps
  its rows. The picker's groups put effort first, and the test walks to the first
  model by *kind* rather than by counting rows, so a reorder fails only where it is
  wrong.
- the table: four tests hold it against the store — every key is one
  `known_setting` returns, a `Secret` field is exactly a secret key, every `Choice`
  option is a value the service accepts, and no key appears twice. A fifth pins the
  six section titles to `SettingsLayout.tsx`'s pages.
- the surface: `Ctrl-,` and `/settings` land on General with the rail's six
  titles; the Sandbox page shows the defaults the first read wrote (`OS`,
  `cgundlach13/robi-agent:0.1.0`, `4096`, `Sandboxed`, `off`); a 50-column frame folds the rail
  and names the section in the title. A stored credential draws bullets and
  `plain(key)` is `None`, which is the reduction asserted rather than assumed.
- the writes: the second `Enter` sends exactly one `SaveSetting` with the
  buffer appended to the stored value; an empty buffer on a secret sends **nothing**
  and on a plain key sends `None`; a toggle sends the other word and the row follows
  the keystroke before the store answers; a `Choice` advances `on` → `off`; a
  `SettingFailed` puts the service's sentence in the footer and issues one
  `LoadSettings`; a `SettingSaved` names the field and re-reads models **and**
  settings. `Esc` closes the band, and the second `Esc` leaves.
- the keys: `j`/`k` move the row, `PageDown` moves a page, `q` does nothing,
  and the audit table's `Enter` expands the selected row, draws its body, and folds
  it again. `Ctrl-C` closes the settings, help, and detail views instead of
  quitting, which it had done from all three.
