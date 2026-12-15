# Instructions

This page defines the system prompt sent with every model request. Rendering
lives in `robi-core::prompt`. The sources that fill those blocks live in
`crates/robi/src/agent/prompt/`. The adapter still injects the finished string, as
[providers-streaming.md](../providers/providers-streaming.md) describes.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| How the request prepends the string | [providers-streaming.md](../providers/providers-streaming.md) |
| Which tools exist | [reference/tools.md](../../reference/tools.md) |
| Skills | [skills.md](../reach/skills.md) |
| A trust decision before reading a project file | Not built; see the [roadmap](../../roadmap.md#what-remains) |
| Mode prefixes | [agent-modes.md](agent-modes.md) |

## Problem

The transcript has no system role, so the model only learns what Robi is, which
tools this session registered, and which project rules apply if something else
says so. That text has several owners: the binary, the user, and the workspace.
A later owner is more specific, and a missing file must not block a turn.

## Decision

`PromptAssembler` holds an ordered list of `PromptSource` values. Each source
returns one block or nothing. `render` joins the blocks that have text. The
default chain, built by `session_sections` when a session actor starts, is:

1. **Built-in.** Identity, rules, an `<access>` section, and one line per
   registered tool (`name` and `description`). The access section tells the
   model how allow and deny rules rank, to call `grant` when a tool refuses a
   path, and how `shell` stays inside the sandbox unless the user approves a
   wider call. When `delegate` is in the registry, the rules tell the model to
   use `delegate` with mode `explore` for a search that spans more than a
   couple of files. When `rg` is on the host `PATH`, one rule says to prefer it
   to `grep` and to fall back to `grep` when it is missing, which a container
   image may be. When the mechanism is `container`, one rule says every command
   starts in `/workspace` and forbids a `cd` there, and the `<cwd>` block is
   dropped because the host path it names is not mounted at that path. An empty
   registry says that no tools are registered.
2. **User setting.** The `system_prompt` settings key, when it is non-empty,
   wrapped in `<user_prompt>`.
3. **`~/.robi/system.md`.** The same tag, when the file exists.
4. **`~/.robi/AGENTS.md`.** Wrapped in `<user_agents>`.
5. **Project chain.** From the git root down to the workspace, root first, in
   `<project_agents>`. `AGENTS.override.md` in a directory replaces `AGENTS.md`
   in that directory only. `fallback_files` on `ProjectAgents` adds extra names
   beside those two. The default chain passes an empty list.
6. **Working directory.** The workspace root, in `<cwd>`.
7. **Skills.** Name and description of each skill the model may load, in
   `<skills>`. The block is omitted when that list is empty. See
   [skills.md](../reach/skills.md).
8. **Mode.** The active mode, in `<mode>`. See
   [agent-modes.md](agent-modes.md).

A review child has its own, shorter chain: the reviewer's rules, the same project
chain, then `<project_review_instructions>` from `.pr_agent.toml`. See
[subagents.md](subagents.md#review).

There is no plan-checklist source. The plan and its `TODO.md` are files
in the workspace the shell reads, so nothing is injected from a stored path. See
[agent-modes.md](agent-modes.md#plans).

A source is added with `PromptAssembler::source`. A new kind of instruction is
another type that implements `PromptSource`. It does not edit the built-in text.

Each file block is capped at 32 KiB. Over that, the tail is kept and prefixed
with `[earlier instructions truncated]`. The project chain is one block, so a
short budget drops the root file before the closest one.

`SettingsModelSource::model` receives the session tool registry, the
workspace root, and the active mode. It assembles this chain and stores it on
`ProviderSettings`, by section. What is sent is the pinned prompt below.

### The prompt is pinned

A conversation keeps the system prompt it started with. Editing it would change
the prefix of every earlier turn. That drops the provider's prompt cache, and the
newer Claude models refuse a signed thinking block whose prefix changed, which
fails the turn with a 400.

Each source has a name, and the assembled prompt is a list of named sections.
Before each model turn, the loop compares the sections as they are now with what
the transcript says the model was told, and records the difference in
`Message.prompt` on the last message, which nothing has answered yet:

| Record | When | What is sent |
|---|---|---|
| `pinned` | The first turn, a changed tool list, or the first turn after a compaction | These sections are the system prompt from here on |
| `changed` | A section's text changed, appeared, or went away | The pinned prompt, then a message after this one with the new text of those sections only |
| none | Nothing changed | The pinned prompt |

So a sync that moves the base, a renamed branch, a new pull request, or an edited
`AGENTS.md` reaches the model on the next turn and edits nothing already sent.

A changed tool list cannot be appended, because the tools are sent ahead of the
conversation. A switch between Plan and Agent is the common case. It starts a new
pin, and the adapter leaves out the thinking from before it. The messages, tool
calls, and results all stay. A session stored before pins existed is pinned on its
next turn the same way.

A pin names the transcript's first message. A compaction replaces that message, so
a pin that survives in the kept tail no longer counts.

A model whose prompt never changes, such as a subagent's, reports no sections and
gets no records. How each provider sends a change is in
[providers-streaming.md](../providers/providers-streaming.md).

Instruction text cannot add a tool or change a path rule. The built-in rules
say so, and the tools do not read the prompt to decide.

## Rejected alternatives

- **Rebuilding the system prompt for every turn.** This is what robi did. Any
  change between two turns failed the next one on a model that signs its thinking.
- **A column on `chat_sessions` for the pinned prompt.** The pin has to agree with
  the history it was made for, including after a compaction. On the message, the
  two are stored and dropped together.
- **A single string constant.** Adding `AGENTS.md` would mean editing the
  constant, and the tool list would drift from the registry.
- **Putting file reads in `robi-core`.** The core renders blocks. Opening
  `AGENTS.md` is I/O, so the sources stay in `crates/robi`.
- **Replacing the built-in prompt with the user file.** The tool list would
  disappear as soon as someone wrote a preamble.

## Failure modes

- A missing file is skipped.
- A file that cannot be read is skipped, and a warning is logged. The turn
  still starts.
- No workspace root skips the project chain, the working-directory block,
  and the plan checklist. Tests that build a model without a session take
  that path.
- A plan file that cannot be read, or whose frontmatter does not parse, skips
  the checklist. A warning is logged. The turn still starts.
- No home directory skips `~/.robi/system.md` and `~/.robi/AGENTS.md`.
