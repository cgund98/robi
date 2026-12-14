# Chat UI

This page is how the shell shows a chat with no tools. It covers the draft
session, the transcript the window stores, the activity line, and the composer
lock. Look and tokens stay in [visual-style.md](visual-style.md). Event
delivery stays in [events-sse.md](events-sse.md).

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| Streaming caret and painting `message_delta` text | Later on this page. The assistant row is stored only when the model stream finishes, so this cut does not paint tokens |
| Syntax highlighting, copy, retry, edit-and-resend | Later on this page. Assistant text is Markdown; highlighting is not |
| Mermaid diagrams | This page. A fenced `mermaid` block renders as a diagram in assistant text, on a plan page, and in the markdown file preview |
| Grant and session-allow editing | [path-rules.md](../tools/path-rules.md) |
| Creating the session row | [persistence.md](../persistence/persistence.md). The shell delays that call |
| `/id` skill mentions and the **Using** row | [skills.md](../reach/skills.md) |
| A shell card showing the uncompressed command output | [shell-output.md](../compression/shell-output.md). The transcript body the model sees may be the compressed view |
| An MCP card showing the bounded server text | [mcp-output.md](../compression/mcp-output.md). The transcript body the model sees may be the compressed view |

## Draft session

**New session** does not `POST /chat_sessions`. It selects a client-only draft:
no database row, no sidebar row, bar title “New chat”. Choosing it
again while it is already open does nothing. While that draft is selected,
**New chat** is the open state.

The first send creates the session, then `POST /chat_sessions/{id}/messages`
with `{ "instruction" }`. The greeting stays up until that post answers: the
text stays in the field, read-only, and Send shows a spinner. On `202` the shell
selects the session, marks it thinking when the status is `accepted`, keeps a
local echo of the user text until a fetched user message with that text is new
in the list, and reads the transcript once to catch frames that landed before
the chat was open. If the reader opened another chat while the post was out,
the new session is listed and they stay where they are. If the post fails, the
shell deletes the empty session and the greeting keeps the text and its
attachments.

Between the greeting and its composer sits the new-chat options row
(`NewChatOptions`), centred, with the stack's one gap above and below it. It
holds the **Sandbox** menu and, when the workspace list reports `enabled`, the
**Worktree** menu. Neither is in the composer, and the docked composer of an
existing chat shows neither.

The Worktree menu is a Kobalte popover rather than a dropdown menu, so its text
field takes every key. Its trigger reads `Worktree · Off`, `Worktree · On`, or
`Worktree · <branch>` once a name is typed. Inside are a switch
(`role="switch"`, `data-testid worktree-toggle`) and a labelled **Branch name**
field (`data-testid worktree-branch`), disabled while the switch is off; an empty
field lets robi name the branch. The switch starts off, so a new chat works in the workspace
root; turning it on sends `worktree: true` on the create post, which makes a tree
from the workspace's `[worktrees]` table or from the defaults when there is none.
The position is the store's `draftWorktree`. It and the sandbox choice are kept
in localStorage per workspace, under `robi.newChat.<workspace id>` as
`{"worktree", "sandbox"}` (`src/state/newChatChoices.ts`). The store reads that
record when a workspace's sessions load and writes it on every change, so each
workspace's new chats start where its last one was set, across reloads. A stored
MicroVM reads back with the worktree on. The typed name is the store's `draftBranch`; it is sent as `branch` only
while the switch is on, cleared once the chat is made or the workspace changes,
and never stored.

The **Sandbox** menu is a Kobalte dropdown
whose items are **Default**, **OS**, **Container**, and **MicroVM**. Default's
second line names where it comes from, from `GET /api/v1/workspaces/{id}/sandbox`:
`Settings · container`, or `sandbox.toml · microvm, needs approval`. The menu
fetches that when it opens. The choice is the store's `draftSandbox`, remembered per
workspace beside the switch. An override skips the workspace's own declaration and
its card, so a remembered one does that to every new chat in that workspace until
it is set back to **Default**. The create post carries it as `sandbox_mechanism`.

**MicroVM** runs only in the chat's own worktree, so choosing it turns the
worktree switch on and locks it there (`sandboxNeedsWorktree` in
`src/features/sandbox/requirements.ts`). A locked switch keeps full strength
rather than dimming, because it is on rather than unavailable, and its detail
line says why it will not move. Choosing another sandbox unlocks it and leaves it on.

Submission is blocked while the draft asks for a sandbox it cannot have: **Send**
is disabled, and a line under the card's controls says which piece is missing. In
a workspace that cannot make worktrees the line names that instead and suggests
another sandbox. `sendInstruction` refuses the same draft as a backstop, and the
server answers `400` to a create that asks for `microvm` without
`worktree: true`.

Only an explicit MicroVM choice is gated this way. **Default** can resolve to
`microvm` through the setting or `sandbox.toml`, which the menu only learns when
it fetches the resolution, so a Default chat with the switch off is caught by the
refusal on its first sandboxed command instead.

## Sandbox status

The window bar shows the sandbox the open chat runs in, on the left after the
title: `OS`, `Container`, `MicroVM`, or `Default` while nothing is stored. The
value cannot be changed; a click opens the environment panel. The tooltip says where the value came from, `override` or `default`,
and that a different sandbox means a new chat: the VM's disk, the container's
caches, and the egress grant belong to one mechanism, so `PATCH` does not accept
the field.

App load lists sessions and selects the most recent. An empty list opens the
draft.

**Each chat has its own route.** A session is `#/sessions/{id}`; the draft is
the index route. Choosing a session pushes its route, so the window's back and
forward controls — and the side mouse buttons — walk the chats in the order
they were opened. A forward entry is dropped once a new chat is pushed. Back or
forward selects whatever session the route names. App load opens the most
recent session on its own route; the draft route stays the draft. The route is
restored on reload, so a reload returns to the same chat.

The window bar shows “New chat” on the draft and the session title once a row exists, at the bar's left. MCP server marks sit on the right of that line in both cases. To their right, a mark appears when `GET /api/v1/health` fails or does not answer within 3 seconds. Hovering the mark says whether the check timed out, which HTTP status came back, or the error message. The shell checks every 5 seconds and removes the mark after a successful check. The first click on a session that has not been opened in this window shows a spinner and “Loading conversation” until its transcript loads. A later click on the same session does not. Until a prompt is submitted, a greeting
sits in the center — **Good morning**, **Good afternoon**, or **Good evening**,
from the local hour — with the composer in a card under it. The first echo or
stored message returns the title, the transcript, and the bottom composer.

The pencil on a session opens a rename dialog with the stored title. The dialog
is a Radix dialog. An unset title starts the field empty. Save sends `PATCH`
with the trimmed title. Cancel and Escape leave the title as it is. An empty
title is refused in the dialog and is not sent.

The `×` on a session opens a delete confirm dialog, also a Radix dialog, in
place of a native `window.confirm`. It names the session and says the delete
cannot be undone. When that session's agent is running it adds a muted line,
**A running turn will be stopped.** When the session has a worktree, the dialog
reads `GET /worktree` on open and says what goes with it: a `--danger` line,
**3 uncommitted files in its worktree will be lost.**, when there are any, then a
muted line that the worktree and branch are removed, or that the branch is kept
because it has commits. **Delete** sends `DELETE`; the server stops
the running actor first, so the request can take a moment. While that request
is in flight, **Delete** carries a spinner and both buttons are disabled, and
Escape and an outside click do not close the dialog. A failure shows the error
line and keeps the dialog open. Success closes it and the session leaves the
list.

## Transcript

Zustand holds the session list, the active id, messages keyed by session, and
a per-session phase: `idle`, `thinking`, or `responding`.

The list keeps the latest row in view while the reader is at the bottom.
Scrolling up, including a trackpad or wheel gesture upward, releases that
follow so a message update does not pull the view back down. A tool request
or other growth at the end does not release it: the view moves to the new
bottom, including when that block is taller than the screen. Returning to
the bottom resumes it. Switching chats starts at the bottom again. A repeated
`message_delta` that does not change the phase does not render the list again.

The transcript is HTTP, not the event stream.

| Trigger | Request |
|---|---|
| Select a session, or the event stream opens | `GET /chat_sessions` and `GET /chat_sessions/{id}/messages`. The two transcript reads share one request while one is in flight, unless something was stamped locally since it started |
| `message_added`, `message_updated`, `tool_call_updated` | `GET /chat_sessions/{id}/messages/{message_id}`, then upsert that row. One GET is in flight per message, and a newer frame schedules one more. A list reload keeps a row upserted after the list started |
| `turn_finished` | The session and the message list again |
| `robi.session.v1.created`, `robi.session.v1.updated` | That session again, unless the frame already carried the new title. A fetch that started earlier keeps a local title and a session inserted after it started. The message list is left as it is |
| `robi.session.v1.deleted` | Drop that session from the list |
| `robi.app.v1.error` | Record `message` and show it at the top of the shell until it is dismissed |
| Phase is `thinking` or `responding`, and no frame for that session has arrived for 2 seconds | The session and the message list again |

`message_delta` does not change message text. `kind: "reasoning"` sets
**Thinking**. `kind: "text"` sets **Responding**. Other delta kinds are
ignored. `turn_started` sets **Thinking**. `turn_finished` sets `idle`, then
refetches the session and the message list without taking the phase from
`has_pending_agent`. The actor clears that flag after the event. A
`turn_started` during the refetch stays **Thinking**. A reload while a turn
is already running still restores the phase from `has_pending_agent`. A failed turn draws its message in `--danger` on a surface card under the last row of
that session's transcript. A send the server refuses, such as the worktree cap,
draws its reason in the same place instead of the top banner, and goes on the
error log without opening a notice. A refused first send from the new-chat page
has no transcript to draw in, so the reason goes under the greeting's composer
in `--danger` (`draftError`). The next send or opening a chat clears it. It stays until the next instruction is sent for that
session. Because the message is stored per session, opening a chat whose turn failed
later shows it. The message, and every other shell error, is also kept in memory and
listed under Settings → Audit log until Robi restarts. That page also lists the last 250 API calls, newest first, 50 per page, with method, OpenAPI path, status, and duration. Clicking a row shows that response body. `GET /api/v1/health` is left out. An API response outside 2xx, and a request that throws, is written to the error list too,
without a second notice. A fetch this page aborted, including the 10-second
timeout, is not. Several can be open at once. Each one floats over the transcript under the window title, so one appearing or clearing does not move the page, and names
the chat when it has one. Dismiss hides it. The audit log keeps it. Above the
errors, in the same stack and shape but in plain ink with `role="status"`, sit
passing status notes (`state/statusNotes.ts`): the result of a sync or base
change, "Synced onto origin/main" or "Already up to date with main". Each clears
itself after four seconds, has its own Dismiss, and is not an error, so the audit
log does not keep it. The 2-second refetch is what paints a stored turn when the frame that
would have loaded it was dropped. A frame for the session on screen resets that wait. A frame for another session does not.

Opening the stream refetches even on the first connect. A frame published
before the socket existed is recovered from the store. Reconnect does not
replay deltas.

## Tool calls

An assistant message renders its text as Markdown, then one row per tool
call. Headings, lists, tables, links, and fenced code are elements. Syntax
highlighting is not applied. A `tool` message is not shown again; the result
lives on the call. User text stays plain, and a word with no spaces, such as a
long URL, breaks to fit the bubble.

A user message sent by the feedback panel's **Address selected** is drawn as a
card instead of text (`FeedbackMessage`, parsed by `feedbackParse.ts`). The
header names the pull request and the item count. Each `<feedback>` item is one
collapsed row: its kind, author, file and lines or check name, and the first
line of its text. A row opens to the diff hunk, the full text, a check's log
excerpt, and a link to the item; long text folds as it does in the panel. The
framing the agent was given folds under
**What the agent was told**. A message that does not parse stays plain text.
The stored message, and what the agent reads, are unchanged.

The bottom of a finished turn is one row: **Worked for Ns** on the left, and a copy
icon on the right when that turn has assistant text. Hovering it says **Copy markdown**.
After a click the tooltip says **Copied**. The button copies that message's
Markdown as stored. A finished turn ends with a muted line, **Worked for
Ns**, measured from the user message to the last message in that turn.
A turn that is still running, or waiting on approval, does not show it.

Tool rows from later iterations of the same turn sit in that same stack, with
no extra gap between quiet rows.

### Folded runs

A turn's assistant messages read as reply text and **runs**: the tool calls
with no reply text between them, across as many messages as they span. A run
folds into one quiet line once a reply with text follows it in the same turn.
The run the agent is working on has no reply after it, so it stays open while
the turn runs: the user watches every call since the last reply, the first run
of a turn included. When the next reply streams in, the run above it folds. A
user message folds the last run of the turn before it too, so a user who
interrupts after a series of calls and sends their own message sees that run
fold, from the moment the message shows as sent. The newest turn, when it ends
without a reply (an error or a stop) and nothing follows it, leaves its last run
open. A run that holds a call waiting on approval never folds.

The folded line is in `--ink-muted`, then a chevron. It counts calls by kind, in
the order each kind first appears, joined with `, `:

| Tool | Phrase |
|------|--------|
| `shell` | `ran N commands` |
| `web_search` | `searched the web N times` (`once` for one) |
| `web_fetch` | `fetched N pages` |
| `delegate` | `ran N agents` |
| `retrieve` | `retrieved N outputs` |
| `grant` | `requested N grants` |
| `skill` | `loaded N skills` |
| MCP and any other | `called N tools` |

Then `, N rejected` in `--ink-faint` for calls the user refused, and `, N
failed` in `--danger` for calls that failed, were cancelled, or timed out, each
only when above zero. A rejected call is never also counted as failed. So
**Ran 4 commands, 1 failed**. A click opens the run in place, showing the cards
as below, and a second click folds it. The click is remembered across
transcript refreshes, as a card's is. The rule is `turnItems` and the label is
`runLabel` in `src/features/chat/toolRuns.ts`.

### Cards

An edit card has a little space above and below it. A shell card has a little space above and below it, so two panels do not touch.
It starts closed, running or not. A click opens or closes it, and that choice
sticks across transcript refreshes. A closed shell card is still a bordered
panel: the row, then the command on one truncated line, then the last four lines
of output, which is what a command's failure is usually about. It does not
scroll. While the command runs, those four lines follow the end of its live
output (`robi.agent.v1.tool_output`; see [events-sse.md](events-sse.md)), so
the user watches progress without opening the card. When there is more output
than the four lines, or the live tail was cut at the front, the top line fades into
the output fill under a soft inner shadow: there is more above, and opening the
card shows it. A carriage return rewinds its line, so a progress bar shows its
latest state. A reload or a switch back to the session shows the tail on the
next frame, within 2 seconds. An open shell card shows the whole command, then
the output in a body that scrolls, eight lines tall. While the command runs, the
body shows the live tail, at most the last 16 KiB, and stays
scrolled to the end, until the user scrolls up to read; scrolling back to the
end follows again. Once the call finishes, the card shows the stored result. The command, open or closed, is syntax colored; see
[Shell command highlighting](visual-style.md#shell-command-highlighting). The card is two regions with no rule between them: the row and the
command on `--tool-head-bg`, and the output under them on `--tool-output-bg`, one
neutral step darker. While the command runs, the output region ends with three dots in `--ink-muted` that pulse in turn: the whole region when there is no output yet, or a line under the output so far. The dots hold still under `prefers-reduced-motion`. A finished command with no output shows only the first region.
An opened MCP card splits its arguments and result the same way, and the
retrieve body, the other result panels, and the delegate answer sit on
`--tool-output-bg`. A `skill` call is a quiet line too: a book icon, **Load skill**, and the skill id. It does not open: the skill's body goes to the model, not the user, so there is nothing to show. A load that failed (an unknown or manual-only skill) opens to the error like any failed row. A finished read is a quiet line: an icon, a verb (`Read`, `Grepped`, `Found`,
`Listed`), and the path or pattern. A `read_file` call that names `offset` and
`limit` adds the inclusive window after the path, in `--ink-faint`, as `L240-299`.
`limit` alone is `L1-N`. `offset` alone is `L240`. A call that reads the whole file
shows no window. A finished `write_file`, `edit_file`, or
`delete_file` is a bordered card: the path the tool was called with
(`scratch/test.md`, `../gopi/test.md`, `/tmp/test.md`), the `+` / `−` counts beside
it, and 4 diff lines starting at the first added or removed line. Context above that change stays out of the closed card. Added and removed lines carry a left accent in
`--diff-add` or `--diff-del`. Clicking the `+` / `−` counts while the card is closed opens the rest, at most 24
lines, then `N more lines` when the change is longer. Clicking the name, whether the card is open or closed, opens the file in the editor ([Paths and the editor](#paths-and-the-editor)) at the first changed line; a markdown file opens in the preview instead. A program that fails to start, or exits non-zero inside 10 seconds, shows the API error on the card. A right-click on the name, or the chevron after it, opens the path menu, whose **Peek** shows the file in the preview. A running call shows a spinner.
A failed call shows the verb and target in `--danger`. Clicking a row that has a result or an error opens
the body: numbered file text, match lines, paths, or the error. The row stays
closed until that click. Every opened body is a bordered panel, the same shape as a shell card: the header sits
on the panel, and a rule divides it from the body — numbered file text, match lines, paths, or the error.

There is no plan card and no todo rail. A plan is a file the agent
writes with the shell — `.robi/plans/<name>/PLAN.md` plus `TODO.md` — so a plan
turn streams ordinary `shell` cards and the checklist is read in the user's
editor. See [tools.md](../../reference/tools.md).

A `delegate` call is one collapsed row. Explore reads **Exploring**, then the
counts it has so far: unique `read_file` paths as files, and `grep` or `find`
calls as searches, as in **Exploring 9 files, 5 searches**. A count of zero is
left off. The line uses `--ink-muted`. General reads **General**, and shows the
running spinner while the call is running. Clicking the row opens the panel:
the description and one row per child tool. General also shows a tool-call
count. A spinner sits on a child step that is still running. A denied or failed step
uses `--danger`. The answer the parent model received is behind an **Answer**
control inside that panel and stays closed until that click. Closing the row
hides the panel. The rows update when `tool_call_updated` refetches the
assistant message. A review reads **Reviewing** and its command count while it
runs, and **Review** with the reason when it did not run, such as no changes. Those
refetches collapse to one in flight and one trailing
GET. With the review screen off there is no strip to refresh; the sidebar
reads the phase map, and `turn_finished` clears the running mark there.

A finished review is not a row. `turnItems` gives it its own place in the turn, and
it never folds: the runs on either side of it fold without it. `ReviewReport` draws
the result, read by `reviewView.ts`, as a card the width of the turn. The header is
**Code review**, the base commit and **working tree**, and the counts by severity, or
**No problems found**, or **Incomplete** in `--warn`. An incomplete review also says
it stopped early and never says no problems were found. Then come the summary, any
warnings, and one collapsed row per finding: the severity (`--danger`, `--warn`, or
`--ink-muted`), the path and line, and the title. The path opens the file and does
not toggle the row. A row opens to the detail and the suggestion. The last line has
the files, the line counts, the commands run, and which `.pr_agent.toml` applied, and
opens to the commands. All of it is plain text. A result that does not have the
report's shape stays a `delegate` row. The card shares its header and rows with
`FeedbackMessage` through `components/ui/ItemCard`.

A call that is still `pending` approval and `not_started`, while the session
phase is idle, is the approval bar. It shows the same verb and target, then
**Reject** and **Approve**. A pending `web_search` keeps **Search** and **the
web** on that line, and puts the full query under it so a long query wraps
instead of clipping. A pending `web_fetch` keeps **Fetch** and the host on
that line, and puts the full URL under it the same way. A pending MCP call
keeps **Call** and `server / tool` on that line, puts the arguments under it,
and adds **Allow for this session** beside **Approve**. The labels and the
session list are in [mcp.md](../reach/mcp.md). Each approval bar has `--space-2` under it, the same
space as an edit or shell card, so parallel requests do not touch. A pending `edit_file` uses the same diff card as a
finished edit, built from `old_string` and `new_string`: that same path, the counts, the
first 4 lines, and the same 24-line cap. **Reject** and **Approve** sit on that
card. Approve posts `approve`. It uses `--accent` with dark text. Reject posts
`reject`. Either button lightens on hover. The phase
becomes **Thinking** until the resumed turn reports back. If that post fails,
the shell loads the assistant message again. A call that is still `pending`
and `not_started` keeps the bar and returns the phase to idle. A call that is
no longer waiting stays as the fetched row and keeps the thinking phase. A call that ran
without asking stays a result row: `pending` approval with `succeeded`
execution is not a prompt.

When the desktop window is not in front, that pause also posts one OS
notification: **Robi needs approval**, and the verb and target of the first
waiting call. A click focuses the window and selects the session. The bar is
still where the call is approved or rejected. The next `turn_started` clears
that notice so a later pause can post again. A failed turn posts **Robi**
with the failure message the same way, and the in-app notice keeps that
message either way. The browser shell does not post one.

## Paths and the editor

**Which editor.** `GET /api/v1/editors` says what Robi found and what a click
opens with (`state/editorStore.ts`, loaded once and again after a settings
change). The `editor` setting picks one; unset is Auto, the first editor found
in the order Zed, Cursor, VS Code, then the system app. Settings → General →
**Editor** is a choice menu of **Auto (Zed)**, every known editor (one that was
not found says so), **System default**, and **Custom command**, which shows the
`file_open_command` field. **Rescan** looks for editors again.

**Which root.** Every open sends the session. The API resolves the path in that
session's worktree while it is on disk, and in the workspace root once the tree
is merged, removed, or missing, so a link never opens a copy the agent did not
edit and never fails for a tree that is gone.

**Paths in replies.** `remarkPathLinks` (`features/editor/pathLinks.ts`) marks
path-like text and inline code in an assistant reply: a token starting with
`./`, `../`, or `/`, one with a `/` between two name characters, or a bare file
name with an extension. `:12`, `:12:4`, `:12-20`, and `#L12` give the line.
Code blocks, links, URLs, and emails are left alone. A marked path is plain text
until `POST /api/v1/workspaces/{id}/paths/resolve` says it is a file or a
directory in the session's root; only then is it an `--accent` link. Paths are
checked as written, against the root, with no search by name. Links rendered
within 30 ms share one request per session, at most 200 paths each, and the
answers are cached; a `missing` answer is asked again after 15 seconds, since
the agent may create the file. The newest reply of a running turn is not linked
until the turn ends, so the text does not shift as it streams. A relative
markdown link to something other than a `.md` page is treated the same way.

A click on a link opens it in the resolved editor at its line, except a
markdown file (`.md`, `.markdown`), which opens in the preview. A link in a
reply has no menu and keeps the browser's own right-click. A failure goes to
the shell's error notices.

The edit card's file name has the path menu: a chevron after the name, faint
until the row is hovered or focused, or a right-click on the name. It lists
**Open in** each other detected editor (and the resolved one, for a markdown
file), **Reveal in Finder**, **Peek** for any other file, and **Copy path**.

**The preview** (`features/editor/FilePreview.tsx`) is one Kobalte dialog,
mounted once in the chat shell and opened through `showPreview`. It reads the
file from `GET /api/v1/workspaces/{id}/file` with the session, so it shows the
same copy the editor would open. A markdown file is rendered in the
transcript's document style, in a centred column, and scrolled to the block
holding the line when one was given; a relative link to another markdown file
opens that file in the same dialog. Any other file is monospace text. The header
holds the path, **Open in Zed** (named for the resolved editor), which opens the
path at the same line and shows a failure under the header, and **Close**.

## Mermaid diagrams

A fenced ` ```mermaid ` block renders as a diagram, not as source, everywhere
assistant Markdown is shown: an assistant message in the transcript, a plan
page body, and the markdown file preview in the review file inspector. One
renderer, `AssistantMarkdown`, backs all three, so the fence behaves
identically in each. The file inspector's Diff, Current, and Previous views
still show the raw file lines.

The diagram is drawn client-side, and the `mermaid` package is dynamically
imported, so it loads only the first time a fence renders and never sits in
the main bundle. While the render is in flight the fence shows as an ordinary
code block; when the SVG is ready it replaces the source in a centered,
horizontally scrollable surface (see
[visual-style.md](visual-style.md#mermaid-diagrams)). Mermaid writes
`width="100%"` and no height. WebKit then paints the SVG at its 150px default
and clips the rest, which cuts a sequence diagram off under the participant
boxes. The renderer copies the viewBox width and height onto the root so the
diagram keeps its aspect ratio, and the stylesheet still shrinks it to the
column. A source mermaid cannot
parse keeps the code fence. Mermaid's own error diagram is suppressed, so a
bad diagram does not paint a wide error into the page; the failure is logged.

The theme is the same dark token set as the shell, mapped to mermaid's
`themeVariables`, so diagrams do not fall back to its default palette. The
look is `classic`. Mermaid's default `neo` look adds a light gray drop shadow
that reads as a second fill on the dark shell, worst when a box contains a box.
`securityLevel` stays `strict`: the source is model output, so mermaid keeps
its sanitization.

Both fenced `flowchart` blocks and `sequenceDiagram` blocks use that theme. A
sequence diagram reads its own variable groups — `actor*` for the participant
boxes and lifelines, `signal*` for messages, `note*` for notes, and `labelBox*`
/ `activation*` for the loop/alt frames and the bars inside them — so those are
set explicitly rather than left to mermaid's light defaults. A semicolon ends
a sequence statement, so a semicolon inside a note or message (for example
`unknown;<br/>`) makes the rest of the line fail to parse and the fence stay
on screen as source. A semicolon that begins the next statement is kept. One
that sits in the prose is drawn as a fullwidth semicolon, which is not a
statement break. An actor id that is a sequence keyword is quoted before
render. `Loop` is one of those: the lexer matches `loop` without regard to
case, so `API->>Loop` is read as the start of a loop and the diagram stays
source. The alias after `as` and the message after `:` are unchanged.

Diagram text is the shell's UI sans at 14px, matching the fenced code block it
replaces. The font comes from the top-level `fontFamily` key rather than a
theme variable: sequence diagrams read their own `actorFontFamily` /
`noteFontFamily` / `messageFontFamily`, and mermaid fills those in from the
top-level value.

## Activity and the composer

While the phase is not `idle`, the transcript shows a muted line, **Thinking**
or **Responding**, then **for Ns** counted from the latest message, with
dots that step `.`, `..`, `...` beside it. The count waits until one second
has passed. Reduced motion shows `...` and does not step. That line is the
busy signal.

The ring at the right of that row is the context meter. It is a button.
The arc is the share of the model's context window the next request would
use. The latest assistant `usage.input` is the prompt size through the
request that reported it. Each report is cumulative, so the meter does not
sum them. Characters of that message, every later message, the unstored
echo, and the composer draft, divided by four, estimate what the provider
has not counted yet. The track is `--ink-faint` and the arc is `--ink-muted`.
An empty chat, or a turn that has not reported usage, leaves
the arc empty. A model with no advertised window leaves it empty too.
Clicking the ring opens a popover: used against the window and the percent,
the last turn's input, output, and cached tokens, and the uncounted
estimate when it is not zero. **Compact** in that popover runs the manual
rewrite in [context-management.md](../workspace/context-management.md). It is
disabled while a turn runs or a compact is in flight; while the request is out
the label reads **Compacting…**. Cached is omitted when it is zero. The ring
holds its fill while a turn runs.

A compaction summary is a `user` message the API flags `compaction: true`. The
transcript does not draw it as a user bubble; it paints a **Context compacted**
divider — a hairline rule with the label between it — on that row instead. The
summary text is not shown. The rows it replaced are gone, so a client that
receives `robi.agent.v1.transcript_compacted` refetches the message list.

## Worktree status

When the session has a worktree, the window bar shows a branch icon and the
branch name at its right, left of the overflow. The name is muted while the tree
is made or waits for approval, `--ink` when it is ready, and `--danger` when its
setup failed. A session in the workspace root shows nothing there. After the
tree is removed or merged, the branch stays in `--ink-faint`, and its tooltip is
the row's message, such as `merged into main at 4f1c2ab`, or "Worktree removed;
sending another message recreates it" when there is none.

The branch, with a chevron after it that turns over while open, is the trigger of the **environment menu**, a Kobalte dropdown. It
is the short version: the state, the branch with a clipboard button that copies
it and shows a check for a moment without closing the menu, and, read from
`GET /chat_sessions/{id}/worktree` on each open, the change counts on one line,
`2 commits · 1 uncommitted`. A stored message (a failure, or a skipped
step) follows in muted text. Below a rule, **More details**, with a chevron at its
right edge, opens the
environment panel. While the tree is `ready` and no merge runs come **Merge into branch…**,
which opens the merge dialog, and **Git**, a submenu that opens on hover (as
the editor submenu does) to keep the menu short. It holds **Commit (n)** (off,
in `--ink-faint` with no hover and a "Nothing to commit" tooltip, when nothing
is uncommitted), **Squash** once the branch has two commits, **Undo
squash** while `undo_available`, **Sync with base**, **Change base…**, and **Rename branch**
unless the branch existed before the session. Below a rule come **Push (n)…**,
off with a tooltip ("Commit first", "Up to date with origin", or no remote), and
while no pull request is open, **Open pull request…** and **Link pull
request…**, off with the reason and the `gh` command that fixes it when `gh`
cannot reach the host. The submenu reads `GET …/change_request` on each open.
While the menu's reads are in flight, **Changes** shows a spinner and
"Reading…", and the Git submenu opens with a "Reading the branch…" row above
its items. **Undo squash** and **Sync with base** run behind the closed menu:
the chip swaps its branch icon for a spinner, with "Syncing with the base…" or
"Undoing the squash…" as its tooltip, until they answer.

**Push…** opens `PushDialog`, which reads `GET …/change_request` itself (a
spinner and "Reading the remote…" until it lands), names the branch, the
remote, and how many commits are ahead, and turns **Push** off with the reason
when the tree is dirty, the branch is up to date, or there is no remote. While
no pull request is open and the forge can open one, it offers **Then open a
pull request**. A push refused as not a fast-forward closes it and opens
`ForcePushDialog`, which warns that commits only on the remote will be lost and
sends nothing until **Force push**; the choice carries over, so a forced push
also goes on to the pull request dialog, which starts from the status the push
returned.
**Open pull request…** opens `ChangeRequestDialog`: title and description from
the model's draft unless the user has typed, **Into**, and **Open as a draft**;
**Link** takes a URL or number. The last row opens the tree.

Beside the branch chip, `PullRequestChip` shows `#123 Open` once the session has
a pull request, with a badge for the count of new review items. Its first read
for a session is `POST …/change_request/refresh`; later reads follow
`robi.session.v1.change_request` frames. It is a menu like the branch chip's:
the title, `branch into target`, then **Feedback** (open or draft only, with
`n new`), **Open in GitHub**, and, once merged, **Clean up**, which removes the
tree. A closed one is dimmed.

**Feedback** opens `FeedbackPanel`: a sheet from the right edge with new items
grouped by file, then the conversation, then checks. Review comments (threads
and reviews) start ticked; conversation comments and checks do not. Each item
shows its author, kind, lines, diff hunk, and text, with **Open**, **Quote**
(appends it to the composer as a quote and closes the sheet), and **Dismiss**.
A long text (more than 8 lines, or more than about 720 characters) folds to its
first 8 lines with **Show more** and **Show less** (`ClampedText` in
`src/components/ui/`); the whole text stays in the page, and Quote and Address
selected always send all of it. Handled, resolved, and outdated items sit under **Earlier**. The footer has
**Commit and push…** (`CommitDialog`, then a push; **Push** when nothing is
uncommitted) and **Address selected (n)**.

The sheet answers at once. It keeps, per session, the last view read and the
ticks: a reopen draws both at once while it reads the forge again behind it,
and that read keeps the user's ticks, ticking only review comments new since.
A session with nothing kept shows nothing until its own read. The chip keeps
the last status read per session (`changeRequests.status` in
`src/state/changeRequestStore.ts`), so a switch back draws the chat's pull
request at once while the fresh read runs behind it. A session never read
shows no chip until its own read, so nothing of another chat shows, and a
switch closes the menu and the sheet.
**Dismiss** moves the item under **Earlier** before the request returns and
puts it back with the error if refused. **Address selected** closes the sheet
and shows a status note straight away; the send runs behind it, and a refusal
shows as an error notice. Sends and dismisses in flight are held per session,
so a reopen draws them done, and the chip's badge counts them down. The delete dialog adds "The pull
request #123 stays open." while one is open. See
[change-requests.md](../workspace/change-requests.md).

Every git dialog shows a spinner (`Busy` in `src/components/ui/Spinner.tsx`)
while it reads and on its primary button while it works: **Committing…**,
**Squashing…**, **Pushing…**, **Force pushing…**, **Opening…**, **Linking…**,
**Rebasing…**, **Renaming…**, and **Merging…**. The model drafts in the commit
and pull request dialogs show a spinner and "drafting…" beside the field's
label.

The next-step checkboxes chain one dialog into the next: **Then push the
branch** on Commit and on Squash opens `PushDialog` once the commit lands, and
**Then open a pull request** on Push opens `ChangeRequestDialog` once the push
lands. Each remembers its last value on this machine, in `localStorage` under
`robi.nextStep.commit.push`, `robi.nextStep.squash.push`, and
`robi.nextStep.push.openRequest` (`src/features/worktrees/nextStep.ts`), and
starts off. The feedback panel's **Commit and push…** pushes on its own, so its
commit dialog has no checkbox.

**Commit** and **Squash** open `CommitDialog`, mounted while open. Commit lists
the uncommitted files with checkboxes and statuses, the `+/-` totals, and, in
`single` style once the branch has a commit, a note that the commit folds into
it. Squash lists the commits as `<sha7> <subject>` and offers **Include n
uncommitted files** and **Use the original commit's message**, which keeps
the oldest commit's full message, hides the message field, and skips the draft;
turning it off brings the field back with what the user typed, or a draft. It
starts off and is remembered in `localStorage` under `robi.squash.keepMessage`.
The message field starts with the last commit's message when folding, then takes the model draft when it arrives unless the user has
typed; **Draft again** asks for another. A hook line names the hooks that will
run. A `hooks_need_approval` answer swaps the footer for **Commit without
hooks** and **Approve and commit**; a `refused` one shows the output with
**Commit without hooks**, **Try again**, and **Ask the agent to fix**. **Undo
squash** and **Sync with base** act at once and read the session row again; a
sync conflict appears as the merge card, titled **Sync conflict**, and opens
the conflict panel, with **Keep the base's**. **Change base…** opens `ChangeBaseDialog`: one field, starting on
the main checkout's branch with the local branches as suggestions, a line naming
the current base, and **Rebase onto it**, which calls `POST …/worktree/base`. A
refusal shows in the dialog; a conflict closes it, shows the merge card, and
opens the conflict panel. That row is split: **Open in Zed**
(named for the resolved editor) opens the session's folder, and a chevron at its
right edge opens, on hover, a submenu with the other detected editors and
**Reveal in Finder**. The menu has no worktrees-list item; the sidebar's
**Worktrees** row is that entry. A removed or merged tree has no counts and no
**Merge into branch…**; its open items open the main checkout, because the tree is gone.

The **environment panel** (`EnvironmentPanel`) is a Kobalte dialog drawn as a
sheet from the right edge, full height, sliding in unless reduced motion is on.
The window bar owns it, so the chip's **More details** and a click on the sandbox
chip open the same one, for a session with a worktree or without. It lists the
sandbox first, with a muted line saying where the value came from, as the sandbox
chip's tooltip does. Then, for a worktree session, the branch, the path on disk
(while a tree is on disk), the base as `<base ref> @ <short sha>`, the change
counts, and the setup log path once a log exists, then the stored message. A
session in the workspace root shows **Worktree** `None` instead, with the row's
reason or "This chat works in the workspace root." Every row but the counts has a clipboard button;
the base's copies the full SHA. It is mounted while open, so each open reads the
counts again. Escape, the close button, or a click outside closes it. A
session in the workspace root has no menu, so the bar shows a `CodeBracket`
button after **No worktree** that opens the workspace root the same way.

Above the composer:

- When setup waits for approval, a card lists the host and sandbox commands and
  `include`, with **Skip for this session** and **Approve**.
- When setup failed, a card shows the phase, the stored message in a code block,
  the log path with **Copy path**, and **Continue without setup** and **Retry**.
  Continue is left out when the tree was never made.
- When a ready tree skipped a step or was made again, that note in faint text.
  A session in the workspace root shows nothing here: the window bar says
  **No worktree** in place of the branch chip, with the reason as its tooltip.
- While a merge runs (`merge_target` is set), a merge card. It reads the
  status from `GET .../worktree/merge?target=<merge_target>` and again on each
  `robi.session.v1.updated` frame for the session. Refusals show in `--danger`
  under the buttons.
  - `conflicted`: a short card, **Merge conflict** (or **Sync conflict**) with
    `· commit 2 of 5` during a rebase, `n files conflict merging into main`,
    and **Abort**, **Continue**, and **Solve conflict…**, which opens the
    conflict panel. The work happens in the panel (`ConflictPanel`), a sheet
    from the right edge like the environment and feedback panels:
    - the title in `--warn`, the step (`Commit 2 of 5`), and what stopped
      where;
    - **Files**, with `n of m resolved` and a bar. Each conflicting file has a
      `--warn` dot, its path (a click opens it in the editor), and **Keep the
      session's** and **Keep the target's** (**Keep the base's** for a sync). A
      file kept by side stays in the list, checked and dimmed, until the rebase
      stops on a later commit, which starts a new count. With two or more left,
      **For all n** keeps one side for each in turn;
    - **Resolve by hand**: the tree path with **Copy path** and **Open in Zed**;
    - **Ask the agent to resolve**, which posts `.../merge/ask` and then says
      to press **Continue** once the agent's turn ends;
    - a footer with **Abort** and **Continue**.

    Each button shows a spinner and its verb while it runs (**Keeping…**,
    **Continuing…**, **Aborting…**, **Asking…**). The card owns the status
    and the actions; the panel draws them, so both stay in step. A merge from
    the merge dialog, **Sync with base**, or **Change base…** that stops on a
    conflict opens the panel at once. It closes when the status is no longer
    `conflicted`, and on a switch to another chat. The card records the latest
    status per session in `worktrees.merges`, which the branch chip reads: while
    the row has a `merge_target` and that status is `conflicted`, the chip
    shows a `--warn` dot after the branch name and the menu leads with **Solve
    conflict**, marked the same way, which reopens the panel.
  - `check_failed`: the check output in a code block, with **Abort**, **Land
    anyway**, **Continue**, and **Ask the agent to fix**.
  - `host_blocked`: the reason and the main checkout's files, with **Abort**
    and **Continue**.
  - `integrated`: **Ready to land on main**, with **Abort** and **Continue**.

  When an action from the card lands the merge, the card shows the target and
  short commit, the push command when the target has no upstream, and
  **Dismiss**.

While the tree is made, the transcript ends with a setup card after the held
instruction: a spinner, **Running worktree setup** and the phase, the time in
that phase at the right, and under it `$ <command>` with `(1/2)` when the phase
runs more than one. The command comes from the last `robi.session.v1.worktree`
frame; a frame from an earlier phase is not shown. The card goes when the row
leaves `preparing`.

A send answered with `held` reads the transcript back at once, since the server
stored the message before it answered; the echo goes when the stored copy is
there. The phase stays as it was: no turn runs until the tree is ready.

Unsent text stays with the chat it was typed in. Switching sessions, or moving between the greeting card and the bottom field, restores that chat's draft. A successful send clears it. The new-chat draft is its own slot until the first send creates a row.

`Cmd+Shift+K` on a Mac, `Ctrl+Shift+K` elsewhere, asks before it empties the
field. The confirm says **Clear composer**, names what goes — the text, plus the
attachments when there are any — and says it cannot be undone. **Cancel**,
Escape, and an outside click leave the text and the attachments alone.
**Clear** empties the field, that chat's draft, and every attachment, then puts
the caret back in the field. A composer with no text and no attachments ignores
the chord. The listener sits on the mounted composer, so the shortcut does
nothing while no chat is on screen, and a chord pressed inside an open dialog
belongs to that dialog.

The textarea stays editable while a turn runs and while a send is in flight.
Enter does not submit during session load, while a stop has not returned, or
while a send has not returned. Until that send returns, the send slot is a
spinner when the phase is `idle`. After it returns and the phase is not
`idle`, the control is **Stop** while the field is empty, and the return mark
when there is text or an attachment to send. Sending then posts the
instruction. The runtime cancels the in-flight turn and runs this one next.
A transcript read already in flight does not clear that phase: the read
started before the local running mark. **Stop** is a filled circle with a
rounded square cut out, in the same slot as the return mark. Stop posts
`POST /chat_sessions/{id}/stop` and stays in that slot until the call returns,
which is after the actor has exited.
Another session can still be running; the lock follows the session on screen.
Selecting it again refetches, and `has_pending_agent` restores the phase when
the actor is still running.

The sidebar can be collapsed from the switch beside the macOS window buttons;
back and forward sit in the same strip row, so history survives a collapse. A
collapsed column takes its workspace, New chat, Search, and Settings with it, and
the transcript spans the window; the switch stays put and reopens it.

The sidebar lists the workspace's sessions newest first, five at a time behind
a **Show more** button that adds ten each click. The open session is always in
that window. It shows nothing past five while the draft is selected. The
**Search** row above it opens a dialog with a search field and every session;
with the field empty it lists the recents, and picking a row selects that session
and closes the dialog. The title in the bar is plain text, not a menu.

A session whose agent is still running shows a grayscale spinner on its row
in the sidebar. That is the phase when it is not `idle`, `has_pending_agent`
when the list was loaded with the actor already running, or `turn_display` of
`pending`. Leaving that chat does not drop the spinner. `turn_finished` for
that session still arrives on the open stream and clears the running mark,
without refetching its transcript. `turn_started` sets the mark the same way.
A `robi.session.v1.updated` frame that carries `turn_display` applies that
value to the row, then refetches the session. The actor publishes that frame
after it has gone idle, so the refetch does not report the actor as running.
`awaiting_approval` shows a filled `--accent` dot in the spinner's slot, with
an accessible name that the session is waiting on approval. A fetch that
started before that frame does not put the spinner back. `failed` is returned
and not painted. Message frames for a session that is not on screen
are not applied, so the row does not update on each token. A session refetch
replaces the row when the title, mode, model, grants, running flag, or
`turn_display` change. Reduced motion keeps the ring still.

Mode and the model menu are quiet dropdowns on the left of that row, and
inside the welcome card. The context meter sits on the right of an open
session's row. The welcome card does not show it. Mode is `ask`,
`plan`, or `agent`. The selected mode, and each row in its menu, uses that
mode's color: ask is `--mode-ask`, plan is `--mode-plan`, and agent stays
`--ink-muted`. The model menu's label is the model and effort in effect,
such as `Grok 4.7 Low`. An OpenCode Go model is prefixed `OCG - `, such as
`OCG - Grok 4.7 Low`, so it stays distinct from the same name on another
provider. The same prefix appears in the model menus on General.
Opening it shows a Model row and an Effort row, and
each opens its own list. Model and effort show the value in effect for that
mode: the session override when one is stored, otherwise that mode's
setting, then the fallback setting. **Use default** clears that mode's
session key. A saved session writes the choice with
`PATCH`. A draft keeps it in the client until the first send, which stores
it on `POST /chat_sessions` before the instruction. The dropdowns stay
usable while a turn is running. The actor already built keeps its mode,
model, and tools; the next one reads the new choice. The catalog comes from
`GET /api/v1/models`, and each model includes `context_window`. Settings
hold the fallback model and effort, and an optional model and effort per
mode. The mode rules are in [agent-modes.md](../core/agent-modes.md).

Attached images sit as 32px thumbnails in a row at the top left of the field,
above the text. Text files sit in that same row as `filename (1-10)` chips. The
chip is the same `AttachmentChip` the transcript and the pending echo use.
Hovering a thumbnail shows its remove control; a chip carries its own remove
control. The paperclip accepts PNG, JPEG, WebP, and GIF, plus common source and
text extensions. Pasting those files, or dropping them on the field, adds them
the same way. A screenshot paste with no filename is named `pasted.png`. A
message holds at most eight attachments. A text file larger than 64 KB, one that
contains a NUL byte, or one that would push the attachments past 256 KB in
total, stays in the field and the composer reports why. On send, an image still
travels as a multipart file part; a text file travels in the request's `files`
array as a `FileAttachment`. The paperclip sits in the control row beside the
context meter. A chip can also arrive without a picker: the docs viewer's
line attach hands the composer a ranged `FileAttachment` through a keyed request
queue, which the composer drains into the same list and then focuses the field.
The two paths share `appendAttachments`, so the caps above apply to both. See
[file-attachments.md](file-attachments.md) for the attachment model.

A sent message shows images as a row of 32px thumbnails above the message
text. Each thumbnail loads from
`GET /api/v1/chat_sessions/{id}/images/{image_id}` on the API origin. In the
desktop app that origin is `http://127.0.0.1:<port>`, not the webview, so the
`src` is absolute. A sent message's text attachments show as chips above the
text, from the message's `files` metadata. The message before it is stored shows
the same chips through the pending echo.

In the desktop app the paperclip opens the OS file dialog, so a picked file
carries an absolute path and the server can mark it in-workspace or outside. In a
browser the `<input>` yields only a name, so a picked file is treated as outside.
The chip's tooltip names the workspace path, or says the file came from outside
the workspace. See [file-attachments.md](file-attachments.md).

## Worktrees dialog

A **Worktrees** row sits in the sidebar between **Search** and **Workspaces**
when `GET /workspaces/{id}/worktrees` says `enabled`. It has the branch icon and
`used/max` at the right edge in `--ink-muted`, or `--warn` at the cap. The list
is read when the workspace changes and when any session's worktree state
changes. A session row whose worktree holds a tree shows a small branch mark
after the title, `--ink-faint` once removed, and the branch is in the row's
tooltip.

The row and **Manage worktrees** under a send
refused for the cap (any error naming `worktree_max_per_workspace`) open one
Kobalte dialog. Its header reads `5 of 8 worktrees · Idle trees are removed
after 14 days`, or `Idle trees are kept` when `worktree_idle_days` is `0`. Each
row has the title (or `Untitled · <short id>`), the branch, the state with
`idle 3 days` and `removed in 2 days`, and `+3 commits · 4 uncommitted · 12
behind main`. Tags mark a **Missing** directory, a merge or rebase in progress,
and a running merge. Removed and merged rows show their message. Actions are
**Open session**, **Merge into branch…** for a ready tree on disk, and **Remove…** for a
tree that is not already removed or merged. Leftover directories follow with
**Remove**. While open, each `robi.session.v1.updated` frame reads the list
again, after a short pause.

**Remove…** asks first: "The chat and branch `<branch>` are kept. 4 uncommitted
files are saved and restored when you send again." **Remove worktree** posts
`.../worktree/remove`; a refusal, such as a running turn, stays in the dialog.

## Merge dialog

The dialog has two sections, **Commit changes** and **Merge**, each a bordered
box with its header. Only one is open at a time. When the tree has uncommitted
files, **Commit changes** is open and **Merge** shows only its header, in
`--ink-faint`, with "Commit the changes first". When the tree is clean,
**Commit changes** shows only its header, faint, with "Nothing to commit", and
**Merge** is open. A collapsed section has `aria-disabled="true"`.

**Commit changes** lists the uncommitted files, a message field that starts at
the preview's message, and **Commit**, which posts `.../worktree/commit` and
previews again. The header names the count.

**Merge** starts with **Target branch**: a text field with the local branches
as suggestions, each labelled with where it is checked out, and it takes any
name. It starts at the preview's target, the host's branch. Typing previews
again 300 ms after the last key. The line under it reads `main · checked out in
the main checkout`, `release/1.4 · exists, not checked out`, `feature/ENG-123 ·
new branch`, or the refusal in `--danger`. A new name adds a **Start from** row:
the host's branch or the session's base label. Then come the conflicts the
preview expects, the main checkout's uncommitted files as a warning, the
message (hidden for rebase), and **Remove the worktree when done**, checked.

**Start from** is one row: a bold label in a fixed column, then the radios, as a
`radiogroup` named by the label.

The footer has **Cancel** and a split merge button. Its main half reads the
strategy: **Rebase and merge**, **Create a merge commit**, or **Squash and
merge**. The chevron on its right opens a menu of the three, each with a line
saying what happens to the branch's commits on the target, and a check on the
current one. Picking one changes the button and stores the choice under
`robi.mergeStrategy` in `localStorage`. The stored choice wins over the
preview's strategy, which is `worktree_merge_strategy` (rebase unless changed);
an unknown stored value is ignored. The main half is off while the tree has
uncommitted files, the preview is stale, the target is refused or empty,
merging is unavailable, or a merge already runs. The chevron is off only while
a merge request is in flight.

A `merged` answer replaces the form with the target, the short commit, whether
the tree was removed, and the push command with **Copy**. Robi does not push.
Any other answer closes the dialog, and the merge card above the composer takes
over.
