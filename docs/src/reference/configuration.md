# Configuration

Robi reads two files from its home directory, `~/.robi/`:

- `config.toml` — ordinary settings. Created on first read.
- `secrets.toml` — credentials. Must be mode `0600`; a file that group or world
  can read is refused.

The app reads and writes both files for you through **Settings**; editing them
by hand is only needed for headless or manual setups. See
[Quickstart](../guides/quickstart.md) for the in-app flow.

Both are plain TOML. The key is a string and the value is a string, for example:

```toml
# ~/.robi/config.toml
model = "ocg_glm-5.3"
reasoning_effort = "medium"
max_iterations = "50"
subagent_max_iterations = "50"
subagent_timeout_seconds = "120"
tool_timeout_seconds = "120"
path_allow_read = """
~/pnpm
"""
path_allow_write = """
~/pnpm
"""
path_entries = """
~/pnpm
"""
path_deny = """
~/work/shared-credentials
*.secret
application.properties
"""
editor = "zed"
file_open_command = "zed {file_path}:{line}"
web_search_approval = "on"
web_fetch_approval = "on"
sandbox_mechanism = "os"
sandbox_image = "cgundlach13/robi-agent:0.1.0"
sandbox_microvm_image = "robi/agent-docker:1"
sandbox_runtime = "runsc"
sandbox_memory_mb = "4096"
sandbox_cpus = "2"
sandbox_pids_limit = "512"
sandbox_network = "on"
sandbox_project_files = "off"
```

```toml
# ~/.robi/secrets.toml
opencode_go_api_key = "sk-..."
anthropic_api_key = "sk-ant-..."
deepseek_api_key = "sk-..."
brave_search_api_key = "..."
```

The same keys are readable and writable over HTTP at `/api/v1/settings/{key}`,
and from the terminal app's settings surface (`Ctrl-,` or `/settings`). The terminal
shows the GUI's six pages — General, Model providers, Permissions, Sandbox, MCP,
Audit log — and writes one key per `Enter`. A secret is never read back: the
surface shows `••••••••` once one is stored, and an empty field leaves it alone.
An empty field on any other key removes it, so the default takes over again.
`GET /api/v1/settings?key=` reads several keys in one request; repeat `key`
for each one. Secret values are never returned by either route.

## Settings keys

An empty required-shape value (`model_ask`, `reasoning_effort`) inherits from the
key it points at. The default is written to the file on the first read, so the
files and later reads always agree.

| Key | Secret | Default | Notes |
|---|---|---|---|
| `opencode_go_api_key` | yes | none | Bearer credential for OpenCode Go models (`ocg_` prefix). |
| `anthropic_api_key` | yes | none | `x-api-key` credential for Anthropic models (`ant_` prefix). |
| `deepseek_api_key` | yes | none | Bearer credential for DeepSeek models (`dsk_` prefix). |
| `provider_opencode_go` | no | `on` | `off` hides OpenCode Go models from the picker and refuses a turn that needs one. |
| `provider_anthropic` | no | `on` | `off` hides Anthropic models from the picker and refuses a turn that needs one. |
| `provider_deepseek` | no | `on` | `off` hides DeepSeek models from the picker and refuses a turn that needs one. |
| `brave_search_api_key` | yes | none | Brave Search token for `web_search`. |
| `model` | no | `ocg_glm-5.3` | Default model id. The `ocg_`/`ant_`/`dsk_` prefix selects the provider. |
| `model_ask` | no | none | Model for ask mode. Empty inherits `model`. |
| `model_plan` | no | none | Model for plan mode. Empty inherits `model`. |
| `model_agent` | no | none | Model for agent mode. Empty inherits `model`. |
| `reasoning_effort` | no | none | `low`, `medium`, or `high`. Unset uses the provider default. |
| `reasoning_effort_ask` | no | none | Effort for ask mode. Empty inherits `reasoning_effort`. |
| `reasoning_effort_plan` | no | none | Effort for plan mode. Empty inherits `reasoning_effort`. |
| `reasoning_effort_agent` | no | none | Effort for agent mode. Empty inherits `reasoning_effort`. |
| `model_review` | no | none | Model for a code review. Empty inherits `model`. |
| `reasoning_effort_review` | no | none | Effort for a code review. Empty inherits `reasoning_effort`. |
| `base_url` | no | none | Base URL for OpenCode Go and Anthropic. Unset uses that provider's default. |
| `deepseek_base_url` | no | none | Base URL for DeepSeek. Unset uses `https://api.deepseek.com`. |
| `system_prompt` | no | none | Extra system-prompt text. Unset adds no block. |
| `max_iterations` | no | `50` | Model turns in one primary-agent run. A whole number from 1 to 500. Read when the session actor starts. |
| `subagent_max_iterations` | no | `50` | Model turns in one `delegate` child. A whole number from 1 to 500. Read when `delegate` starts that child. |
| `subagent_timeout_seconds` | no | `120` | Seconds before an explore or general child is stopped. A whole number from 1 to 3600. A code review gets this or 600, whichever is longer. Read when `delegate` starts that child. |
| `tool_timeout_seconds` | no | `120` | Seconds before a `shell` command is killed. A whole number from 1 to 3600. Read when that command starts. |
| `path_allow_read` | no | none | Newline-separated paths appended to every session's read allow list under the `os` sandbox; container and microVM sessions ignore it. A line starting with `~/` is that user's home directory. Read from the store each time a tool builds the path filter or the shell profile. |
| `path_allow_write` | no | none | Newline-separated paths appended to every session's write allow list under the `os` sandbox; container and microVM sessions ignore it. A line starting with `~/` is that user's home directory. Read from the store each time a tool builds the path filter or the shell profile. |
| `path_entries` | no | none | Newline-separated directories appended to the `os` sandbox's `PATH`, an unsandboxed command's `PATH`, and an MCP stdio child's `PATH`. Each directory is also appended to the read allow list. Container and microVM sessions ignore it: the image sets their `PATH`. A line starting with `~/` is that user's home directory. Read from the store each time a shell or an MCP stdio child builds its environment. A workspace's approved `[paths]` table adds to this key and the two above. |
| `path_deny` | no | none | Newline-separated paths and patterns no session may read or write, in every workspace and under every mechanism, sandbox and read tools alike. A line starting with `/` or `~/` is that file or directory, denied like a session deny in every session, a worktree included; it is literal, so `*` there is `400`. Any other line is a pattern added to the sandbox's secret-file floor: `application.properties` or `*.secret` is that name in any directory, `config/prod.yml` is that path from the workspace root, `secrets/` or `config/local/**` hides a directory and everything under it (`*`, `?`, and `**` only; letters match either case); a session in its own worktree does not get patterns inside its tree. A bad line is `400`. A grant opens a denied pattern match as it opens `.env`. A literal path inside a microVM session's tree refuses that session's commands, as a session deny there does. On the Sandbox settings page in both front ends. |
| `editor` | no | none | The editor a clicked path opens in: `zed`, `cursor`, `vscode`, `vscode-insiders`, `system` (the operating system's app for the file), or `custom` (runs `file_open_command`). Absent is Auto: `custom` when `file_open_command` is set, else the first editor found on this machine in the order Zed, Cursor, VS Code, VS Code Insiders, else `system`. Any other value is refused. Read on every open. |
| `file_open_command` | no | none | The command `custom` runs. One line. `{file_path}` is the absolute path and `{line}` is the 1-based line. A click with no line drops `{line}` and a colon before it. A folder is passed as `{file_path}` with no line. The line is split on whitespace into arguments; double quotes group one argument. It is not a shell command. Robi waits up to 10 seconds. A program still running then has started. A failure to start, or a non-zero exit inside that window, is shown where the click was. |
| `web_search_approval` | no | `on` | `on` asks before every `web_search`. `off` runs the search without a card. Read when the session actor starts. |
| `web_fetch_approval` | no | `on` | `on` asks the first time a host is fetched in the session. `off` fetches without a card. Read when the session actor starts. |
| `sandbox_mechanism` | no | `os` | `os` runs commands under Seatbelt on macOS or bubblewrap on Linux. `container` runs them in a gVisor container over the Docker API. `microvm` runs each session in a libkrun virtual machine with its own Docker daemon. It needs Apple silicon or Linux with `/dev/kvm`, the runtime from `make microvm-runtime`, and a worktree session. It refuses a root session, a deny rule or a floor file inside a shared directory, a git remote with credentials in its URL, and `services`. Applies to a session that has no mechanism stored yet; the first sandboxed command stores the value it ran under, and from then on the chat keeps it. New chats start here, and so do chats that have not run a sandboxed command. |
| `sandbox_image` | no | `cgundlach13/robi-agent:0.1.0` | Image the container starts from, as `repo/name[:tag]`. Whitespace and a leading `-` are refused. Read when the container is created and re-resolved on every command. The microVM never boots it. |
| `sandbox_microvm_image` | no | `robi/agent-docker:1` | Registry image the microVM boots, as `repo/name[:tag]`. It must run Docker (see [What a custom image must contain](../design/tools/microvm-sandbox.md#what-a-custom-image-must-contain)). Whitespace, a leading `-`, and anything that names a host path (`/`, `~`, `./`, `../`, a drive letter) are refused: a local archive is named per workspace with `image_archive` in `[microvm]`. Read before every `shell` command; a change reboots the session's VM. |
| `sandbox_runtime` | no | `runc` | A runtime name in the daemon's runtime map, up to 64 characters of `[A-Za-z0-9_.-]`. |
| `sandbox_memory_mb` | no | `4096` | Container memory limit in MiB, a whole number from 512 to 65536. |
| `sandbox_cpus` | no | `2` | Container CPU limit in whole CPUs, from 1 to the machine's CPU count. |
| `sandbox_pids_limit` | no | `512` | Most processes the container may run at once, a whole number from 64 to 8192. |
| `sandbox_network` | no | `on` | `on` keeps the container's network sandboxed: no interface unless a single command is approved for egress, or the workspace joins a service network. `off` gives every sandboxed command full outbound networking through the daemon's NAT, and no approval card appears for egress because there is nothing left to grant. Global only: a workspace file cannot change it. |
| `sandbox_project_files` | no | `off` | `on` lets a workspace's `.robi/sandbox.toml` narrow the sandbox values above, and name services and `[env]` entries that have no global key. `off` ignores the file. The file's `mechanism` (`os`, `container`, or `microvm`) replaces `sandbox_mechanism` once the user approves it on a `shell` card, or on the worktree setup card when that comes first; a different value asks again. It applies only to sessions with nothing stored, so a chat that has already run a sandboxed command keeps its own value. With `on`, the file's `[files]` table can also open named floor files such as `.env.local` under every mechanism, once the user approves that list on a `shell` card, and hide others, by path or by a `*`/`?` pattern like `path_deny`. Its `[paths]` table adds `allow_read`, `allow_write`, and `entries` to `path_allow_read`, `path_allow_write`, and `path_entries` for that workspace, once approved the same way. Every field of the file is in [sandbox.toml](sandbox-toml.md). |
| `worktree_branch_prefix` | no | `robi/` | Branch prefix for a session's worktree. The workspace table's `branch_prefix` wins, then this. May contain `/`; must pass `git check-ref-format --branch` once a name is appended. Not applied to a name the user types. |
| `worktree_branch_pattern` | no | empty | A regular expression a branch name typed for a worktree must match in full, such as `(ENG\|OPS)-\d+`. Checked at create and on rename. Empty means no check. The workspace table's `branch_pattern` wins, and `""` there turns it off for that repository. A pattern that does not compile is refused. On the Sandbox settings page under Worktrees, in both front ends; clearing the field removes the key. |
| `worktree_max_per_workspace` | no | `8` | Live worktrees one workspace may hold, 1 to 64. Removed and merged trees do not count. Over it the submit is refused, naming the least recently used session that has one and pointing at the worktrees list. Not on either settings page; edit `config.toml`. |
| `worktree_idle_days` | no | `14` | Days a tree may sit idle before the idle job removes it, keeping its chat and saving uncommitted work. 0 to 365; `0` keeps idle trees. |
| `worktree_merge_strategy` | no | `rebase` | The strategy the merge dialog starts on: `merge`, `squash`, or `rebase`. |
| `worktree_commit_style` | no | `stack` | `stack` makes a new commit each time and squashes on demand; `single` folds each commit into the branch's one commit. The workspace table's `commit_style` wins. On the Sandbox settings page in both front ends. |
| `commit_coauthor_trailer` | no | `off` | `on` adds `Co-authored-by: Robi <noreply@robi.invalid>` to commits made from the commit and squash dialogs and `/commit`, `/squash`. On the Sandbox settings page in both front ends. |
| `change_request_draft_default` | no | `off` | `on` starts the Open pull request dialog, and `/pr`, on a draft. |
| `change_request_ticket_url` | no | empty | A URL with `{key}` where a ticket key goes, such as `https://linear.app/acme/issue/{key}`. A drafted pull request links the key at the start of the branch name. A value without `{key}` is `400`. |
| `change_request_poll_seconds` | no | `300` | Seconds between checks of open pull requests in chats used in the last day: 0 (off), or 30 to 3600. Applies on the next tick. There is no token setting: the GitHub token comes from `gh auth token`. |
| `worktree_host_setup` | no | `on` | `off` refuses every `[worktrees.host]` section on this machine and never runs its teardown. `on` lets the approval card ask, which is the only thing that ever lets repository code run outside the sandbox. |

The container keys are read only when `sandbox_mechanism` is `container` or `microvm`
(the VM uses `sandbox_memory_mb` and `sandbox_cpus`; `sandbox_image`,
`sandbox_runtime`, and `sandbox_pids_limit` do not apply to it); they are otherwise
stored and unused. The VM's image is `sandbox_microvm_image`, or the `[microvm]`
table of `.robi/sandbox.toml`:

```toml
[microvm]
image = "ghcr.io/acme/agent-docker:3"     # a registry reference, or
# image_archive = ".robi/images/agent.tar" # a `docker save` or OCI archive
```

Set one of the two. A relative `image_archive` is joined to the workspace root; an
absolute one is allowed, `~` is not. Robi imports the archive into the microVM's own
image cache and imports it again when the file's contents change. The table is checked
under every mechanism and used only by `microvm`. See
[The image](../design/tools/microvm-sandbox.md#the-image). Under `microvm`,
`sandbox_network = "off"` opens `public` for every call, and the host, private
ranges, and cloud metadata stay unreachable either way. The **Settings → Sandbox** screen writes all nine.

`config.toml` may also hold `worktree_setup_grants`: the `[worktrees]` setup digests
the user approved, space separated. The worktree route writes it, never the settings
API. Remove a digest, or the key, to be asked again. See
[Worktrees](../design/workspace/worktrees.md).

`config.toml` may also hold `sandbox_file_grants`: the `[files]` allow lists the
user approved, as space-separated SHA-256 digests of the workspace path and its
entries. The `shell` tool writes it. It is not on the list above, so the HTTP
routes cannot read or write it. Remove a digest, or the key, to be asked again.
See [Opening protected files](../design/tools/sandbox.md#opening-protected-files).

`config.toml` may also hold `sandbox_mechanism_grants`: the workspace `mechanism`
values the user approved, as space-separated SHA-256 digests of the workspace path
and the value. The `shell` tool writes it, and the HTTP routes cannot read or write
it. Remove a digest, or the key, to be asked again. See
[Choosing the mechanism per workspace](../design/tools/sandbox.md#choosing-the-mechanism-per-workspace).

Any key not on this list is refused. `lsp` is gone with the language-server
tools: writing it returns `unknown setting: lsp`. MCP reads
`~/.robi/secrets.toml` for a value named by a server's `{"secret": "<name>"}`
field; that name is not part of this whitelist.

## Environment variables

Set by the user or the shell, not by a settings file.

| Variable | Default | Effect |
|---|---|---|
| `ROBI_DATABASE_URL` | `sqlite://robi.db?mode=rwc` for `robi-api`. The packaged app uses `robi.db` in the app data directory. `pnpm tauri dev` uses `dev/robi.db` there | The session database. |
| `ROBI_BIND` | `127.0.0.1:1431`, then the next free port through `1450` | Listen address. Must be loopback when set. When unset, a taken `1431` falls through to the next port. When set, that address is used exactly. |
| `ROBI_EXTERNAL_API` | unset | Set to `1` with `pnpm tauri dev` to skip the in-process API and use `make dev-api` through the Vite proxy. Ignored in a packaged build. |
| `HOME` | — | Resolves the `~/.robi` directory. Required. |

`robi-api`, the desktop process, and the terminal front end honor `RUST_LOG` for
tracing output (default `robi=info`). Each start writes a new file under
`~/.robi/logs/` named `robi-api-<timestamp>.log`. A dev build, including
`pnpm tauri dev` and `robi-api` built for debug, uses `robi-dev-<timestamp>.log`
instead. The terminal front end always uses `tui-<timestamp>.log`, and each
prefix is pruned on its own. An existing file is never truncated. Debug builds
also print the same events to stderr. A failure starting the in-process API, and
any panic, is appended to that file and flushed before the process exits. The
background logger does not flush when the process aborts.

On startup the process keeps the new file and the newest older log, then
deletes the rest when a file is older than 7 days or when more than 8 files
would remain. The newest older log is kept either way, so the previous run is
still on disk after one reopen. A later start is what drops it. Secret values
are not written to these files.

MCP servers log separately, one file per connection under
`~/.robi/logs/mcp/<server_id>/` and mode `0600`. Each line is a JSON-RPC message
in either direction, one line of the child's stderr, or a lifecycle note. The
same seven-day and eight-file policy applies, and a server taken out of the
config has its directory pruned on the next start. Header and env values are
never written. See [MCP servers](../guides/mcp-servers.md).

An MCP stdio child resolves its `command` on the user's login-shell `PATH`
(`$SHELL -ilc`, falling back to this process's `PATH`) with `path_entries`
appended. That is what lets `uvx` and `npm` resolve when Robi is launched from
Finder, where the process `PATH` is the minimal system one.

An approved unsandboxed `shell` command, and a worktree `[worktrees.host]` step,
keep this process's `PATH` as it is and append to it: first each login-shell entry
it lacks, then `path_entries` and the workspace's approved `[paths].entries`. A
tool installed with Homebrew resolves on the host whether Robi started from a
terminal or from Finder. A sandboxed command still gets its own constructed `PATH`.

The standalone example (`cargo run -p robi --example simple`) reads `ROBI_MODEL`,
`ROBI_BASE_URL`, `ROBI_EFFORT`, and `OPENCODE_GO_API_KEY`; those are example-only
and are not read by the API.

## Where this is specified

The store choice, the file modes, and the settings port are in
[Persistence](../design/persistence/persistence.md). The provider keys and the
base URL are in
[Providers and streaming](../design/providers/providers-streaming.md).
