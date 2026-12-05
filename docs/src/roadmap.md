# Robi Roadmap

Robi is a desktop coding assistant: a Rust core that runs an agent loop against a
local workspace, and a Solid front end that renders the conversation.

This page is the plan of record: what has shipped, what is left, and which
decisions are still open. Each milestone links to the design doc that says how
it works. Read this page first, then the design doc for the area you are about
to change.

Robi's behavior is modelled on two Go projects, `gopi` (a terminal coding agent)
and `gogent` (its provider and loop library). Neither is a dependency. Their
semantics were the spec for the loop, the tool set, the modes, and the approval
model; the code is a rewrite.

## Milestones

| # | Milestone | State | Design docs |
|---|---|---|---|
| M0 | Core agent loop | Shipped | [agent-loop.md](design/core/agent-loop.md) |
| M1 | Providers and streaming | Shipped | [providers-streaming.md](design/providers/providers-streaming.md) |
| M2 | Desktop shell and chat | Shipped | [chat-ui.md](design/shell/chat-ui.md), [chat-runtime.md](design/shell/chat-runtime.md), [events-sse.md](design/shell/events-sse.md), [persistence.md](design/persistence/persistence.md), [visual-style.md](design/shell/visual-style.md) |
| M3 | Read tools, approval, compaction | Shipped. The read tools are off by default since S1 | [read-tools.md](design/tools/read-tools.md), [context-management.md](design/workspace/context-management.md), [instructions.md](design/core/instructions.md) |
| M4 | Editing and the sandboxed shell | Shipped. The edit tools are off by default since S1 | [shell-tool.md](design/tools/shell-tool.md), [container-sandbox.md](design/tools/container-sandbox.md) |
| M5 | Modes and subagents | Shipped | [agent-modes.md](design/core/agent-modes.md), [subagents.md](design/core/subagents.md) |
| M6 | Code review | Shipped, then turned off in M11 (S2) | [feature-switches.md](design/core/feature-switches.md) |
| M7 | Code intelligence | Shipped, then deleted in M11 (S3, S4) | — |
| M8 | Reach: MCP, skills, web tools | Shipped | [mcp.md](design/reach/mcp.md), [skills.md](design/reach/skills.md), [web-tools.md](design/tools/web-tools.md) |
| M9 | Tool output compression | Shell and MCP output shipped; JSON and search hits are not built | [shell-output.md](design/compression/shell-output.md), [mcp-output.md](design/compression/mcp-output.md) |
| M10 | Docs view | Shipped, then turned off in M11 (S5) | [feature-switches.md](design/core/feature-switches.md) |
| M11 | Streamlining | Shipped: all nine workstreams | [streamlining.md](streamlining.md) |

The terminal front end is a surface, not a milestone:
[tui.md](design/shell/tui.md) and
[parallel-front-ends.md](design/shell/parallel-front-ends.md).

## What remains

Delete a row when that piece ships, and update the design doc that owns it.

| Milestone | Piece | State |
|---|---|---|
| M3 | Permission and grant design page | Behavior exists in code and in [read-tools.md](design/tools/read-tools.md) and [shell-tool.md](design/tools/shell-tool.md). No page of its own yet. |
| M3 | Price display | Deferred. |
| M8 | MCP sampling, elicitation, OAuth, resources, and prompts | Waiting, per [mcp.md](design/reach/mcp.md). |
| M8 | A trust decision before reading a project `AGENTS.md` | Later. |
| M9 | Built-in JSON and search-hit compression | Not built, and no design page yet. D12 is settled for shell output. |
| M9 | Learned line model for shell output (phase 4) | Not in the first cut. Feature-gated and last (D11). |
| M9 | Context meter showing tokens saved | Required by the M9 exit criteria. The meter shows usage only. |

M6 and M10 have no open rows. Their surfaces are off, and restoring one is a
decision, not remaining work.

## M7 — Code intelligence (deleted)

M7 shipped an LSP client with five read-only tools (`diagnostics`,
`definition`, `references`, `hover`, `workspace_symbol`) and a semantic index:
tree-sitter chunks embedded on device with `nomic-embed-text-v1.5` and stored in
`sqlite-vec` plus FTS5. M11 deleted both, along with `read_code` and the
grammars. Agents rarely called the tools, and verification through the shell
(`cargo check`, `tsc`, the project's tests) is available and more honest than a
diagnostics snapshot. A return starts from a new decision; no flag restores it.

## M9 — Tool output compression

**Goal** — a large tool result reaches the model as a smaller, faithful view of
itself, and the original stays on disk so the model can read it back. The user
still sees the full output.

[Headroom](https://github.com/headroomlabs-ai/headroom) is the behavioral
reference: it routes each payload by content type, caches the original locally,
and gives the model a retrieve tool. Reported savings are large on JSON arrays
and logs, and near zero on source and grep hits that are already dense. Robi
compresses a result once, in-process, when the tool returns it. Headroom stays
a reference, not a dependency. A proxy in front of the provider would rewrite
the outgoing request, including history the transcript already stored, and that
rewrite is what busts a provider's prompt-cache prefix.

Compaction ([context-management.md](design/workspace/context-management.md)) rewrites older turns when the window fills. This milestone runs earlier,
on a single result, before that result is appended. A tool's own bound, and the
256 KiB core backstop, discard a tail and say where to continue. Compression
keeps a smaller view of the same bytes and a way back to them. A result under
the size gate is stored unchanged.

### F9.1 The boundary

Compression sits after `Tool::execute` and after the tool's own truncation,
and before the result is appended. The original a retrieve call can return is
the bounded result the tool reported, including its truncation notice. It is
not the unbounded stream the tool chose to drop. Order:

1. The tool bounds its result and reports where to continue.
2. The compressor shrinks that result, if it is large enough and of a shape it
   knows, and stores the pre-compression bytes with the session.
3. The core's `max_tool_result_bytes` backstop still applies to whatever the
   compressor returned.

One pipeline covers every tool, MCP tools included. A tool
does not grow its own crusher.

The loop stays free of I/O. `robi-core` calls a compressor trait and records
that a result was compressed, plus the id of its original. The implementation
and the original store live in `crates/robi`. Tests keep a pass-through
compressor, so `cargo test -p robi-core` still touches no file. Originals share
the session's lifetime: deleting the session deletes them. Redaction runs
first, so the stored original is the scrubbed result.

A compressor that saves nothing, or that fails, returns the original. A
compression error never fails the turn.

### F9.2 Content-routed compressors

Detect the shape and pick a compressor. The default path is deterministic and
makes no model call.

| Content | What the model keeps |
|---|---|
| JSON arrays and objects | The schema, a sample of rows, and counts or aggregates for the rest |
| Logs and shell output | The head, the tail, and collapsed repeated lines. The phases, the store, and the decision to keep a learned model last are in [shell-output.md](design/compression/shell-output.md) |
| MCP tool results | A JSON array or object keeps a sample, key types, and counts. Other text uses the shell line pass. The row is `kind: "mcp"`. See [mcp-output.md](design/compression/mcp-output.md) |
| Search hits | Paths, line numbers, and a capped set of matching lines |
| Source, short text, errors | The original. These are already dense, and a crushed file is how an agent edits the wrong lines. |

The compressed body says that it was compressed, how big the original was, and
the id the retrieve tool takes. A silent crush has the same failure mode as a
silent truncate.

- **Open decisions** — (D11) a local learned text model, in the style of
  Headroom's Kompress fallback, versus staying on structural compressors. For
  shell output that choice is phased in
  [shell-output.md](design/compression/shell-output.md): structural passes ship first, and
  the learned model is last, feature-gated, and outside `robi-core`. Still
  open for the other shapes: which results always pass through because the
  model must quote them exactly (edit failures, diagnostics, plan text), and
  the size gate below which a result is stored byte-identical. Shell's gate
  is 4 KiB per stream, in that page.

### F9.3 Retrieval

The compressed text is what the next model turn sees. The original is stored
with the session, keyed so a restart can still fetch it. A `retrieve` tool
returns that original, or a slice of it, when the compressed view is not
enough.

The tool card renders the original. The context meter shows tokens saved
on the turn as well as tokens used. A compression the user cannot see will be
turned off the first time it hides a bug.

- **Open decision** — (D12) whether the transcript itself stores only the
  compressed form, with the original in the session store, or stores both and
  lets the provider request select the compressed form. Shell output is
  settled in [shell-output.md](design/compression/shell-output.md): the transcript stores
  the compressed view, and the session blob file holds the bounded streams. The
  same question is still open for JSON and search hits. M0's rule is that the
  transcript is the only state the loop needs to resume. Retrieval has to
  survive a restart without breaking that rule, and without rewriting earlier
  turns: stable prefixes stay byte-stable so a provider prompt cache survives.

**Exit criteria for M9** — a large JSON or log result is what the model reads
in compressed form; the model can retrieve the original after a restart; a
short result and a pass-through shape are byte-identical; a compressor failure
passes the original through; the tool card shows the full output; the meter
shows the saving.

**Design docs** — shell and log output is
[shell-output.md](design/compression/shell-output.md), and MCP results are
[mcp-output.md](design/compression/mcp-output.md). JSON from built-in tools,
search hits, and the other pass-through shapes have no page yet.

## Cross-cutting concerns

These are not milestones. They apply to every one, and the first two apply from M0.

| Concern | Position |
|---|---|
| **Tool definitions are the prompt** | Schema descriptions are the main lever on tool-calling quality. Treat a tool's `description` as reviewed product copy, not a comment. |
| **Fail closed** | Any path that cannot decide returns an error into the transcript. Never a best guess, never a silent prompt from inside a subagent. |
| **Cancellation is a state, not an exception** | Every turn must be resumable or resolvable after a stop. No half-written transcripts. |
| **Redaction** | Secret values and token shapes are scrubbed from tool arguments, results, and logs before they reach the model or an audit file. |
| **Context budget** | Every tool result declares its size and truncation point, and the core holds a 256 KiB backstop on any single result. Nothing grows unbounded. M9 compresses a large result in place; the backstop still applies to what remains. |
| **Untrusted input** | File contents, search results, web pages, and MCP responses are data. A prompt-injection attempt in a read file must not be able to trigger a write. |
| **Path confinement** | One workspace root per session, re-checked after symlink resolution, on every access. |
| **Audit log** | Every approved side effect, recorded with its arguments. |

---

## Decisions

| # | Decision | State |
|---|---|---|
| D1 | UI event delivery | Settled: HTTP SSE on the local API, CloudEvents envelope, in-process fan-out. See [events-sse.md](design/shell/events-sse.md) |
| D2 | Delta serialization and IPC encoding | Open |
| D3 | In-process loop vs. sidecar | Settled: the API runs in the Tauri process. `robi-api` remains for headless use and `pnpm dev`. `ROBI_EXTERNAL_API=1` points `pnpm tauri dev` at that separate process |
| D4 | Persistence | Settled: one SQLite file and migrations. See [persistence.md](design/persistence/persistence.md) |
| D5 | Editing: search-and-replace vs. diff | Settled: exact search-and-replace. The edit tools are now behind `edit-tools` |
| D6–D8 | Embeddings, vector store, LSP client | Settled, then made moot when M11 deleted M7 |
| D9 | Sandbox mechanism per platform | Settled: Seatbelt on macOS, bubblewrap on Linux, no Windows sandbox; a gVisor container is the alternative. A sandboxed call is refused when the mechanism is missing. See [shell-tool.md](design/tools/shell-tool.md). The "D9" in `providers-streaming.md` is a different decision |
| D10 | MCP | Settled: an M8 host in `crates/robi`, no change to the loop. See [mcp.md](design/reach/mcp.md) |
| D11 | Learned text compression vs. structural compressors only | Open outside shell output |
| D12 | Where a compressed result and its original live | Settled for shell output; open for JSON and search hits |

## Design docs

Write a design doc immediately before building the feature that needs it, and
list it in `SUMMARY.md`. Every design doc states the problem, the decision, the
rejected alternatives with reasons, the interfaces, and the failure modes. A doc
that only describes the chosen design is a summary, not a design doc.

Pages that are still to be written:

| Doc | Covers | Status |
|---|---|---|
| `design/core/architecture.md` | Crate layout, process model, command IPC. `AGENTS.md` covers this today | needed |
| `design/workspace/permissions.md` | Approval, policy floor, grants, protected paths | needed |
| `design/compression/tool-output-compression.md` | D11 and D12 for built-in JSON and search hits | later |

## Non-goals

Stated so they do not creep back in:

- **Not** a code editor. Robi reads, edits, and reviews; the user edits in their
  own editor. No buffer management, no keybindings, no tabs of open files.
- **Not** a terminal emulator. Shell runs as a tool, not a pane.
- **Not** multi-user. No accounts and no shared workspaces. A process may listen
  on loopback for this machine; that is not a multi-user server.
- **Not** an autonomous background agent. Every turn starts from a user message,
  and every side effect is approved or explicitly granted.
