# Summary

- [Introduction](index.md)

# Guides

- [Quickstart](guides/quickstart.md)
- [The terminal app](guides/terminal.md)
- [Using an editor](guides/editor.md)
- [Reviewing changes with git](guides/code-review.md)
- [MCP servers](guides/mcp-servers.md)
- [Session worktrees](guides/worktrees.md)
- [Your own microVM image](guides/microvm-image.md)
- [Releases](guides/releases.md)

# Concepts

- [How Robi works](concepts/how-robi-works.md)
- [Approvals](concepts/approvals.md)
- [Sessions and persistence](concepts/sessions-and-persistence.md)
- [Skills](concepts/skills.md)
- [Subagents](concepts/subagents.md)

# Reference

- [Tools](reference/tools.md)
- [Configuration](reference/configuration.md)
- [sandbox.toml](reference/sandbox-toml.md)
- [File locations](reference/file-locations.md)
- [HTTP API](reference/http-api.md)
- [State specs](reference/state-specs.md)

# Project internals

- [Roadmap](roadmap.md)
- [Design docs]()
    - [Core]()
        - [The agent loop](design/core/agent-loop.md)
        - [Agent modes](design/core/agent-modes.md)
        - [Instructions](design/core/instructions.md)
        - [Subagents](design/core/subagents.md)
    - [Providers]()
        - [Providers and streaming](design/providers/providers-streaming.md)
    - [Shell]()
        - [Frontend layout](design/shell/frontend-layout.md)
        - [Visual style](design/shell/visual-style.md)
        - [Chat UI](design/shell/chat-ui.md)
        - [Chat runtime](design/shell/chat-runtime.md)
        - [Events and SSE](design/shell/events-sse.md)
        - [File attachments](design/shell/file-attachments.md)
        - [Terminal shell](design/shell/tui.md)
        - [Parallel front ends](design/shell/parallel-front-ends.md)
    - [Persistence]()
        - [Persistence](design/persistence/persistence.md)
    - [Tools]()
        - [Path rules and grants](design/tools/path-rules.md)
        - [Shell tool](design/tools/shell-tool.md)
        - [Sandboxing](design/tools/sandbox.md)
            - [OS sandbox](design/tools/os-sandbox.md)
            - [Container sandbox](design/tools/container-sandbox.md)
            - [MicroVM sandbox](design/tools/microvm-sandbox.md)
        - [Web tools](design/tools/web-tools.md)
    - [Workspace]()
        - [Context and compaction](design/workspace/context-management.md)
        - [Worktrees](design/workspace/worktrees.md)
        - [Push and pull requests](design/workspace/change-requests.md)
    - [Reach]()
        - [MCP](design/reach/mcp.md)
        - [Skills](design/reach/skills.md)
    - [Compression]()
        - [Shell output](design/compression/shell-output.md)
        - [MCP output](design/compression/mcp-output.md)
