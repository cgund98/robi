# Robi documentation

Robi is a desktop coding assistant: a Rust core that runs an agent loop against a
local workspace, and a Solid front end that renders the conversation. It also
runs in a terminal.

## What Robi values

Robi aims to be as small as a useful coding assistant can be. It takes after
[Pi](https://github.com/badlogic/pi-mono) and [OpenCode](https://opencode.ai):
a short list of core tools, with a shell doing the reading, searching, and
editing. The model uses `cat`, `grep`, a quoted heredoc, and `git diff`, the same
commands you would.

- **Simplicity.** Seven built-in tools. The [tools reference](reference/tools.md)
  lists them, and the shell forms the model is taught for each job.
- **Productivity.** The shell can already build and test the project, so there is
  no separate tool to learn for each step. Long output is folded and read back
  on demand.
- **Transparency.** A tool call shows its exact command and output, an approval
  shows the arguments it asks about, and changes are reviewed with git
  ([Reviewing changes with git](guides/code-review.md)).
- **Safe, hands-off execution.** Every command runs sandboxed, so the agent can
  build and test without an approval on each step. Choose the
  [sandbox](design/tools/sandbox.md) that fits the work: the OS sandbox (Seatbelt
  or bubblewrap), a container, or a microVM with its own Docker. Hide your own
  secret files with `path_deny`, and tune each workspace with a
  [`.robi/sandbox.toml`](reference/sandbox-toml.md).

Where a shell is not safe on its own, Robi is opinionated. Every command runs in
a sandbox, and a call that reaches outside it waits for your
[approval](concepts/approvals.md). Credentials stay in `~/.robi` and never reach
the model. [How Robi works](concepts/how-robi-works.md) walks through the rest.

New here? Start with the [Quickstart](guides/quickstart.md).

The book has four parts, listed in the sidebar. **Guides** walk you through a
task. **Concepts** explain why Robi behaves the way it does. **Reference** lists
exact keys, names, paths, and routes. **Project internals** are for
contributors: the [roadmap](roadmap.md) and one design doc per subsystem, each
stating the problem, the decision, the rejected alternatives, and the failure
modes.
