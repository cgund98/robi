# Robi

A desktop coding assistant: a Rust agent loop against a local workspace, in a
Tauri window.

[![Docs](https://img.shields.io/badge/docs-cgund98.github.io%2Frobi-blue)](https://cgund98.github.io/robi/)

![Robi summarizing this repository](assets/summarize-repo.png)

Robi reads and edits a workspace, runs commands in a sandbox, and delegates work
to subagents. A Rust core runs the agent loop with no I/O; everything that
touches a file or a socket is implemented behind a trait in a separate crate. It
keeps credentials in `~/.robi`, and pauses for approval before it edits a
protected path or widens the sandbox. If the sandbox cannot be applied, the
command does not run.

## Why Robi

Robi is built to stay small. Like [Pi](https://github.com/badlogic/pi-mono) and
[OpenCode](https://opencode.ai), it gives the model a short list of tools and
lets a shell do the rest. There is no `read_file` or `edit_file`: the model reads
with `cat` and `sed`, searches with `grep` and `rg`, writes with a quoted
heredoc, and checks its work with `git diff`. Every tool the harness leaves out
is one less schema in the prompt and one less way to pick the wrong tool.

- **Simplicity.** Seven built-in tools: `shell`, `retrieve`, `grant`, `skill`,
  `delegate`, `web_search`, and `web_fetch`. MCP servers and skills add more
  when a project needs them.
- **Productivity.** The shell already knows how to read, search, build, and
  test a repository, so the model spends its turns on the task rather than on
  tool plumbing. Long command output is folded, and `retrieve` reads it back
  only when the model needs it.
- **Transparency.** Each tool call shows the exact command and its output. An
  approval shows the arguments it is asking about. Changes land in your working
  tree, so you review them with git, the same way you review anyone else's.
- **Safe, hands-off execution.** Every command runs sandboxed, so the agent can
  build and test without an approval on each step. Choose the sandbox that fits
  the work: the OS sandbox (Seatbelt or bubblewrap), a container, or a microVM
  with its own Docker. Hide your own secret files, and tune each workspace with a
  [`.robi/sandbox.toml`](https://cgund98.github.io/robi/reference/sandbox-toml.html).

Minimal does not mean bare. Robi builds in the features a shell cannot provide
safely on its own, and picks one way to do each: a sandbox around every
command, approval when a call reaches past it, and credentials that never reach
the model.

## Quickstart

Robi needs a Rust toolchain, Node.js with [pnpm](https://pnpm.io/), and a
provider credential.

```bash
make api          # the local API on 127.0.0.1:1431
pnpm tauri dev    # the desktop app
```

Put the provider key in `~/.robi/secrets.toml`:

```toml
opencode_go_api_key = "sk-..."
```

`pnpm dev` serves the web UI alone in a browser; run the API alongside it either
way. See the [Quickstart](https://cgund98.github.io/robi/guides/quickstart.html)
for the full walkthrough.

There is also a terminal app:

```bash
cargo run -p robi --features tui --bin robi
```

It is published with every release as a tarball; see
[the terminal app](https://cgund98.github.io/robi/guides/terminal.html).

## Highlights

- **Sandboxed shell** — commands run under Seatbelt on macOS and bubblewrap on
  Linux by default, or in a container or microVM. If the sandbox cannot be
  applied, the command is refused.
- **Approval per call** — a protected path, an `unsandboxed` command, or a fetch
  to a new host pauses for one approval. The bar shows the exact arguments, not a
  summary.
- **Secrets stay in `~/.robi`** — credentials are read by the host process and
  never reach the model, a tool argument, or a log line.
- **Review with git** — Robi keeps no edit journal of its own. `git diff` is the
  review and git is the undo; see
  [Reviewing changes with git](https://cgund98.github.io/robi/guides/code-review.html).
- **Subagents** — `delegate` hands a bounded task to a child and returns only its
  answer, so the parent's context stays clean.
- **Extensible** — tools from any [MCP](https://cgund98.github.io/robi/concepts/mcp.html)
  server become tools the assistant can call, and skills packaged as markdown
  load on demand.

## Documentation

The full documentation is at **[cgund98.github.io/robi](https://cgund98.github.io/robi/)**.

- **Guides** — task-focused pages, starting with the
  [Quickstart](https://cgund98.github.io/robi/guides/quickstart.html).
- **Concepts** — why Robi behaves the way it does, such as
  [How Robi works](https://cgund98.github.io/robi/concepts/how-robi-works.html)
  and [Approvals](https://cgund98.github.io/robi/concepts/approvals.html).
- **Reference** — the [configuration](https://cgund98.github.io/robi/reference/configuration.html),
  [tools](https://cgund98.github.io/robi/reference/tools.html),
  [file locations](https://cgund98.github.io/robi/reference/file-locations.html),
  and [HTTP API](https://cgund98.github.io/robi/reference/http-api.html).

The pages are markdown under [`docs/src/`](docs/src/index.md). Run `make docs-serve`
to read them locally, or `make docs` to build the site.

## Development

Run Robi from a clone:

```bash
git clone https://github.com/cgund98/robi
cd robi
make api
pnpm tauri dev
```

Run `make test` for the Rust workspace test suite and `make lint` to check
formatting, lints, and the documentation links. Merging a release pull request
tags the app and attaches an unsigned Apple Silicon disk image to the GitHub
release. The crate layout and the conventions are in [`AGENTS.md`](AGENTS.md).

## License

MIT License. See [LICENSE](LICENSE).
