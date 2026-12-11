# Sandboxing

Every `shell` command runs in a sandbox unless the user approves it to run on the
host. This page is the design of the sandbox as a whole: what it is for, what every
mechanism enforces, how the settings and the workspace file shape it, and where the
code lives. Each mechanism has its own page for how it draws those boundaries:

| Page | Covers |
|---|---|
| [OS sandbox](os-sandbox.md) | `os`, the default: Seatbelt on macOS, bubblewrap on Linux |
| [Container sandbox](container-sandbox.md) | `container`: a long-lived container per session over the Docker API |
| [MicroVM sandbox](microvm-sandbox.md) | `microvm`: a libkrun virtual machine per session, with its own Docker daemon |
| [Shell tool](shell-tool.md) | The tool contract: `ShellAccess`, arguments, approval, live output |
| [Path rules and grants](path-rules.md) | Session grants and the read tools' `PathFilter`, which share the allow and deny lists |
| [sandbox.toml](../../reference/sandbox-toml.md) | Every field of the workspace file, for users |

The code is in `crates/robi/src/agent/sandbox/`.

## Problem

The model has to run builds and tests. A command is the one tool that can `cat` a
file the read tools refused, write outside the workspace, or reach the network.
Checking the command string cannot stop that; only an OS-level boundary can. The
boundary also has to be cheap enough that `git status` and `npm test` run without
an approval card, or the user learns to approve without reading.

No one boundary suits every user. Seatbelt and bubblewrap are free and fast but
use the host's toolchain. A container has its own toolchain and a smaller host
surface, at the cost of a daemon and a large image. An agent that validates with
`docker compose` needs root, which only a virtual machine can give it safely.

## Decision

The sandbox is built in two steps. The shell computes one `Profile` for the call
from the session, the settings, and the workspace file. A **mechanism** then turns
that profile into a boundary. Every mechanism reads the same profile, so a grant, a
deny, or a floor file means the same thing under each, and only how it is enforced
differs.

### Mechanisms

| `sandbox_mechanism` | Linux | macOS | Who draws the boundary |
|---|---|---|---|
| `os`, the default | `bwrap` | `sandbox-exec` with a Seatbelt policy | The kernel, from an argv the host builds |
| `container` | Container over the Docker API (`runc`, or gVisor's `runsc`) | The same, inside the daemon's Linux VM | Docker's mount table; the command runs as the host UID with no capabilities |
| `microvm` | libkrun on KVM | libkrun on Hypervisor.framework, Apple silicon | The host's share table and network policy; the agent is root in the guest |

There is no fallback. When the chosen mechanism cannot be applied, the call is
refused with the reason and the setting to change; the command never runs on the
host instead. `unsandboxed: true` is the one way out, it is the same under every
mechanism, and it always needs approval.

A session keeps one mechanism. The first sandboxed command stores the mechanism it
ran under on the session row, and from then on neither the setting nor the
workspace file moves it: a container's installed packages or a VM's disks belong
to one mechanism. A session created with an override stores it at create.

### Choosing a mechanism

Set `sandbox_mechanism` once:

```sh
$ curl -X PUT http://127.0.0.1:1431/api/v1/settings/sandbox_mechanism \
    -H 'content-type: application/json' -d '{"value":"container"}'
```

The setting is global. A workspace can declare its own `mechanism` in
`.robi/sandbox.toml`, which applies only after the user approves it (see
[Choosing the mechanism per workspace](#choosing-the-mechanism-per-workspace)).
The rest of the workspace file tunes the container or VM (image, limits,
services, environment) for a machine that already runs one.

`container` and `microvm` differ in who draws the boundaries. In the container
the commands run as the host UID with no capabilities and Docker builds the mount
table, so the harness can mask a floor file or deny a path. In the microVM the agent is root, so only the host's share
table, network policy, environment, and disks hold, and a session that needs a mask
is refused instead. It runs worktree sessions only, and `services` and
`service_network` do not apply to it: the service runs in the guest. See
[microvm-sandbox.md](microvm-sandbox.md).

### The profile

`Profile` (`profile.rs`) is the whole description of one call's sandbox:

| Field | Meaning |
|---|---|
| `sandboxed` | False for an approved `unsandboxed` call, which runs on the host |
| `write`, `workspace` | The session root, read-write in Agent mode and read-only in Ask and Plan |
| `workspace_floor` | Whether the floor applies inside the workspace. False in a session's own worktree |
| `temp_dir` | A private temp directory for this call |
| `network` | `deny` or `unrestricted` |
| `env` | The environment the command gets |
| `toolchain_reads` | Home toolchain trees the `os` mechanism opens read-only |
| `wide_reads`, `wide_writes` | Grants: session allows, `read_paths` and `write_paths`, and, under `os` only, `path_allow_*`, `path_entries`, and approved `[paths]` |
| `protected_*_files`, `protected_*_dirs` | Grants that name a floor file or a credential directory, which open it |
| `extra_writes` | Writable even in a read-only profile: Plan mode's `.robi/plans` |
| `deny_reads`, `deny_writes` | Session denies, literal `path_deny` paths, and literal `[files].hide` entries |
| `hide_patterns` | `path_deny` patterns and `[files].hide` globs, added to the floor |

The order of precedence is the same under every mechanism: the workspace and
grants open, then the floor and the credential directories close, then a grant
that names a hidden path opens it again, and a deny wins over everything. `.git`
is read-only unless a call's approved `write_paths` names it.

The container and the microVM are **isolated**. The path settings
(`path_allow_read`, `path_allow_write`, `path_entries`, and `[paths]`) are left
out of their profile entirely: they exist to open host toolchains and caches to
the OS sandbox, and an image brings its own. The shell decides this from the
session's mechanism before it builds the profile (`host_paths` in
`ToolContext::append_configured_allows`). Then `Profile::without_outside_grants`
drops every other grant outside the session's tree, so nothing else on the host is
mounted. Denies, `path_deny`, and `[files]` apply under every mechanism. Those sessions get no `grant` tool and no
`read_paths` or `write_paths` arguments.

### The floor

The floor is the set of secret-looking files no sandboxed command and no read tool
sees, whatever the mechanism. Case is folded. The path is canonical after symlink
resolution.

- `.env` and `.env.*`
- `*.pem` and `*.key`
- `id_rsa` and `id_ed25519`
- `credentials.json` and `secrets.json`
- `~/.ssh`, `~/.aws`, `~/.kube`, `~/.gnupg`, `~/Library/Keychains`, and `~/.robi`

`.gitignore` says what git tracks. It is not copied into the floor.

The user adds their own names with the pattern lines of the `path_deny` setting,
one glob per line, and a workspace with `[files].hide` entries that contain `*` or
`?`. Both join the floor wherever it applies: Seatbelt, the bubblewrap, container, and microVM
mask walk (`masks::floor_files`), and the read tools' `PathFilter`. The syntax
is in `domain/settings/hide.rs`:

| Pattern | Hides |
|---|---|
| `application.properties`, `*.secret` | that file or directory name, in any directory of the workspace or a grant |
| `config/prod.yml`, `config/*/db.yml` | that path, from the workspace root |
| `secrets/`, `config/local/**` | a directory and everything under it. A bare `secrets/` is that name anywhere in the workspace |

`*` stays inside one path segment, `?` is one character, and `**` as a whole
segment is any number of them. Letters match either case. `[`, `{`, `!`, an
absolute path, `~`, and `..` are refused. A pattern that hides a directory's
contents is always anchored to the workspace, so a parent directory of the
workspace whose name matches cannot hide the tree. A grant opens a matching path
as it opens `.env`: `read_paths`, a session allow, or `[files].allow_read`.
Opening a hidden directory by name opens what is under it.

A session in its own worktree has no floor inside that tree, built-in names or
patterns: every file in it is tracked or was put there on purpose. The credential
directories stay hidden. The worktree setup sandbox hides the floor and the
`path_deny` patterns in the main checkout it reads, and the setup log names tracked
files in the tree they match. See
[Protected files](../workspace/worktrees.md#protected-files).

A `path_deny` line that starts with `/` or `~/` is a literal path, not a pattern.
It joins the profile's `deny_reads` and `deny_writes`, like a session deny, in every
session, a worktree included, through `ToolContext::append_configured_allows`. A
deny wins over a grant under every mechanism.

Each mechanism enforces the floor its own way: regexes in the Seatbelt policy,
`/dev/null` binds from the `masks::floor_files` walk under bubblewrap and the
container, and a refusal under the microVM, which cannot hide a file inside a share.

### Network

`deny` is the default, including DNS. `network: "unrestricted"` keeps the
filesystem profile and needs approval. Any other value is an error. A host
allowlist through a loopback proxy is a later mode on this profile. The
first shell does not start that proxy.

How each mechanism applies it:

| Mechanism | Default | Approved `network: "unrestricted"` | `sandbox_network = "off"` |
|---|---|---|---|
| `os` | Seatbelt denies the network; bubblewrap unshares the network namespace | That call only | No effect |
| `container` | `network_mode: none`, loopback only | The container joins `robi-egress` for that call | The default bridge, for every call |
| `microvm` | No network device | Open for the rest of the session | Open for every call |

`sandbox_network` is global only, so a workspace file cannot open its own network.
A container workspace that declares `services` joins that one Docker network for
the session; see [Reaching a dev database](container-sandbox.md#reaching-a-dev-database).

### Environment

The child does not inherit the parent environment. These names are never
copied: `DYLD_*`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, and any name containing
`KEY`, `TOKEN`, `SECRET`, `PASSWORD`, or `CREDENTIAL`.

The rest of the environment is the mechanism's. The `os` sandbox sets `HOME` to
the real home directory, whose tree it still denies, and builds `PATH` from the
host's (see [OS sandbox](os-sandbox.md#environment)). The container and the
microVM set their own `HOME`, use their image's `PATH`, and add the workspace's
`[env]` (see [Container sandbox](container-sandbox.md#environment) and
[MicroVM sandbox](microvm-sandbox.md#environment)).

An approved unsandboxed command runs on the host with the parent environment,
minus the secret names above.

Its `PATH` is the user's: Robi never rewrites
it, only appends (`sandbox::host_path`). The base is this process's `PATH`,
unchanged, including relative entries and directories inside the workspace or
home. Then come the login shell's entries it lacks (`$SHELL -ilc`, read once
per process, as for MCP children), because Robi started from Finder or a
desktop entry has only the minimal system `PATH`, and a Homebrew tool would not
resolve. Then come the directories from `path_entries` and the approved
`[paths].entries` that exist. The filesystem and network profile are not
applied. Credential files are then reachable because the user approved that
call. Secret names are still dropped.

## Settings and the workspace file

Sandbox settings come in two layers: global keys in `~/.robi/config.toml`, listed
in [Configuration](../../reference/configuration.md), and a workspace's
`<workspace>/.robi/sandbox.toml`, listed field by field in
[sandbox.toml](../../reference/sandbox-toml.md). The workspace file is typed TOML,
not flat keys, because a user writes it by hand and commits it. A field it sets
replaces its global key for that workspace and nothing else; a table such as
`[paths]` adds to its global keys. `deny_unknown_fields` in
`container::config` makes a typo refuse every sandboxed command instead of doing
nothing.

The file is read by four modules, each owning its part:

| Part | Module | Mechanisms |
|---|---|---|
| `mechanism` | `project_mechanism.rs`, through `session_mechanism.rs` | Chooses one |
| `image`, `runtime`, `memory_mb`, `cpus`, `pids_limit`, `services`, `service_network`, `[env]`, `[microvm]` | `container/config.rs` | `container` and `microvm` |
| `[files]`, `[paths]` | `project_files.rs` | All |
| `[worktrees]` | `agent/worktree/config.rs` | All |

### Layering and approval

Every global key is in the whitelist in
`domain/settings/keys.rs`; the values are strings there, so they reuse
`SettingsService`, `parse_bounded`, and the `on`/`off`-style validator that
`provider_*` already uses. `sandbox_mechanism` and `sandbox_project_files` take
the same two-value check as `web_search_approval`.

The workspace file is read through `agent::blocking::call` and cached against the
file's modification time, so a settings read does not touch the disk on every
`exec`.

A project file is written by whoever wrote the repository, so it is gated: until
`sandbox_project_files` is `on`, none of it takes effect. The gate is not
ceremony: `image` names a container the harness will pull and run, and `services`
joins a Docker network. The parts that widen the sandbox (`mechanism`, and the
`[files]` and `[paths]` allow lists) need a second, per-value approval on top; see
below. `[worktrees]` is the exception: it is read whatever the switch says, and
its own setup card approves it (see [Worktrees](../workspace/worktrees.md#the-approval)).

`mechanism` needs more than the switch. It decides whether a repository's commands
run in a container, a VM, or on the host, so a declaration that differs from the
user's `sandbox_mechanism` also waits for an approval card, like the `[files]` allow
lists. See [Choosing the mechanism per workspace](#choosing-the-mechanism-per-workspace).

Resolution happens once per session, in this order:

```text
the session's stored mechanism
  else global settings  <  workspace sandbox.toml (when sandbox_project_files is on)
```

The stored value is the `sandbox_mechanism` column on the session row. A session
created with an override has it from the start; a Default session stores it at its
first sandboxed command, before that command's sandbox starts. The write is a
compare-and-set, so two subagents making their first call at once agree on one
value instead of splitting a session across two mechanisms. Either way it is fixed
after that, so editing `sandbox_mechanism` or the workspace file never moves a
running session to another sandbox and loses the running container or VM with it.

One consequence of storing before the start: a first command that fails its
preflight still pins the session to that mechanism, and a retry fails the same way
rather than falling back to the setting. The refusal says so and points at a new
session, which is the way out. See
[Choosing the mechanism per workspace](#choosing-the-mechanism-per-workspace).

### Opening protected files

A protected file can be opened by a session grant, by `write_paths` or
`read_paths` on one call, by the global `path_allow_read` and `path_allow_write`
settings, which take a path per machine rather than per project, or by the
workspace's `[files]` table. The code is in `project_files.rs`. `[files]` applies
under every mechanism; `container::config` accepts the table and leaves it to
`project_files`.

The floor hides every `.env.*` file, so `.env.local` is masked and so is
`.env.example`, the template a project commits for contributors. That holds in
the workspace root; a session in its own worktree has no workspace floor (see
[Protected files](../workspace/worktrees.md#protected-files)). A `[files]`
table in `sandbox.toml` lets a project name the floor files its sandboxed
commands may see:

```toml
# <workspace>/.robi/sandbox.toml
[files]
allow_read = [".env.example", "apps/web/.env.local"]
allow_write = [".env.local"]
hide = ["fixtures/customers.sql", "*.dump", "config/**/prod.yml"]
```

| Field | Effect | Gate |
|---|---|---|
| `allow_read` | The file is mounted with its real contents, read-only | `sandbox_project_files` on, then a one-time approval of the list |
| `allow_write` | The file is mounted read-write | Same as `allow_read` |
| `hide` | The file is masked like a floor file, even though its name is not on the floor | `sandbox_project_files` on |

An `allow_read` or `allow_write` entry is a path relative to the workspace root,
matched literally. There are no globs: `**/.env.local` would open every app's
secrets in a monorepo from one line, and a list makes the reader name each one.
A path ending in `/` names a directory and covers the files under it. A leading
`./` is ignored.

A `hide` entry is the same literal path, hidden in every session, a session's
own worktree included. A `hide` entry with `*` or `?` is instead a hide pattern,
with the syntax of the `path_deny` setting's pattern lines (see
[the floor](#the-floor)): it joins the floor, so it matches files
that do not exist yet and does not apply inside a session's own worktree.
Hiding only narrows, so neither form needs approval or changes the digest.

An entry whose path does not exist is skipped: there is nothing to open or to
hide. It stays part of the approved list, so creating the file later does not
ask again. The table cannot create a floor file; the agent asks for
`write_paths` for that, as before.

Every entry is resolved on the host, after symlink resolution, and refused
when it lands outside the workspace. A repository can therefore open
`apps/web/.env.local` but not `~/.aws/credentials`, and a symlink named
`.env.local` that points at `~/.ssh/id_ed25519` is refused, not followed. The
credential directories (`~/.ssh`, `~/.aws`, `~/.kube`, `~/.gnupg`,
`~/Library/Keychains`, `~/.robi`) are outside every workspace, so no entry
can reach them. `.git` cannot be opened for write from this table; an
`allow_write` entry under `.git`, or one whose symlink lands there, is refused.
A refused entry refuses every sandboxed `shell` call in the workspace, with the
entry named, until the file is fixed. The read tools ignore the table instead
and log why.

The entries become workspace allow rules and join the configured allows in
`ToolContext::append_configured_allows`, beside `path_allow_read` and
`path_allow_write`. That one list feeds both the sandbox profile and the read
tools' `PathFilter`, so an opened file is visible to `shell` and `read_file`
alike, and under every mechanism: Seatbelt, bubblewrap, and the container all
build from the same `Profile`. `masks::floor_files` already skips a path that
`protected_read_files` or `protected_write_files` names, so an opened file is
never masked. Literal `hide` entries join the deny lists on the same call, for
both read and write; `hide` patterns join the profile's `hide_patterns`, beside
the pattern lines of the `path_deny` setting.

The file is read on every call, through `agent::blocking::call`, so an edit
applies to the next command.

#### Why the allow lists need their own approval

`hide` narrows the sandbox, so `sandbox_project_files` is enough. The two
allow lists widen it, and the file that widens it was written by whoever wrote
the repository. `.env.local` is normally gitignored and holds the user's own
keys. A cloned repository that commits `allow_read = [".env.local"]` would
hand those keys to the model, which can echo them into the transcript or send
them out on the next approved egress call.

So the allow lists take a second step. While the list is unapproved, every
`shell` call asks, and its card names each path and its mode. The text comes
from `Tool::approval_reason`, which the loop stores on the call as
`approval_reason` before the card is drawn; the web card and the terminal card
both show it above the command while the call waits:

```text
This workspace's .robi/sandbox.toml widens the sandbox:
It opens files the sandbox normally hides:
  read        .env.example
  read        apps/web/.env.local
  read/write  .env.local
```

Approving runs the command with the files open, and records a SHA-256 of the
canonical workspace path and the sorted entry list in `sandbox_file_grants`.
Later calls with the same list do not ask. An edit that adds, removes, or
changes the mode of an entry changes the hash and asks again. Rejecting the
card rejects that call like any other; the next call asks again. `hide`
applies either way.

The run checks what was approved. `ToolRun::approval_reason` carries the text
the card showed, and the shell records the grant only when that text matches
the list as it is when the command starts. If an earlier call in the same turn
edited `sandbox.toml`, the approval does not cover the new list: the command
runs with those files masked, and the next call asks.

`sandbox_file_grants` is a space-separated list of digests in
`~/.robi/config.toml`. It is not a known setting, so the HTTP settings routes
refuse it, and a sandboxed command with approved egress cannot approve its own
list through the local API. Delete a digest, or the key, to ask again.

A card can hold more than one reason: a pending `mechanism`, the `[files]` list,
and the microVM's "network stays open" note. The shell records each pending grant
whose reason appears in the text the card showed, so approving one card approves
everything on it. (Before 2026-12-09 the `[files]` grant needed the card text to
equal its reason exactly, so a card that also carried the microVM network note
never recorded the grant.)

### Adding paths per workspace

The global `path_allow_read`, `path_allow_write`, and `path_entries` settings
apply to every workspace. A project that needs more names them in a `[paths]`
table:

```toml
# <workspace>/.robi/sandbox.toml
[paths]
allow_read  = ["~/.m2/repository", "../shared-protos"]
allow_write = ["~/.cache/my-tool"]
entries     = ["tools/bin", "~/.sdkman/candidates/java/current/bin"]
```

| Field | Adds to | Effect |
|---|---|---|
| `allow_read` | `path_allow_read` | Readable by sandboxed commands and the read tools |
| `allow_write` | `path_allow_write` | Writable too |
| `entries` | `path_entries` | Appended to `PATH` after `path_entries`, and readable |

Values are read like the settings they add to: `~/` is the home directory, an
absolute path is used as given, and a relative one is from the workspace root.
Unlike `[files]`, a value may point outside the workspace; that is what the
global keys are for. The table only adds: it cannot remove a global value. Like
the global keys, it applies only under `os`; a container or microVM session
ignores it. Approval is still per workspace, so the card asks about the table in
any session, and one approval covers every later session in the workspace. An MCP stdio child keeps only the global `path_entries`: it is not
started for one workspace's command, and has no card to approve the table on.

Every entry widens the sandbox, so the table takes the same two steps as the
`[files]` allow lists: `sandbox_project_files` must be `on`, and the user
approves the list on a `shell` card, which names each entry:

```text
This workspace's .robi/sandbox.toml widens the sandbox:
It adds paths to the sandbox:
  read        ~/.m2/repository
  read/write  ~/.cache/my-tool
  PATH        tools/bin
```

The approval is the same `sandbox_file_grants` digest, with one line per
`[paths]` entry (`path-read`, `path-write`, `path-entry`) beside the `[files]`
lines. Those lines exist only when the table has entries, so a digest approved
for a `[files]`-only list still matches. An empty or multi-line value refuses
every sandboxed call, as a refused `[files]` entry does. The code is in
`project_files.rs` (`PathsTable`) and `ToolContext::append_configured_allows`
and `ToolContext::path_entries`.

### Choosing the mechanism per workspace

```toml
# <workspace>/.robi/sandbox.toml
mechanism = "microvm"   # os, container, or microvm
```

`sandbox::project_mechanism` reads the key from the workspace root's file, never
from a session's worktree, whose copy the agent can edit. It applies only when:

1. `sandbox_project_files` is `on`; and
2. the value equals `sandbox_mechanism`, or the user approved it on a `shell`
   card:

```text
This workspace's .robi/sandbox.toml sets mechanism = "os": sandboxed commands would
run on this machine under Seatbelt or bubblewrap, outside any container or VM,
instead of under your sandbox_mechanism, "microvm".
```

Approving records a SHA-256 of the canonical workspace path and the value in
`sandbox_mechanism_grants`, which, like `sandbox_file_grants`, is not a known
setting and is written only by the shell. The approving call already runs under
the new mechanism. A different value asks again. A grant is for the value, not
the pair: changing `sandbox_mechanism` later does not ask again.

A session created with an override skips this whole section: it stores the user's
choice at create and never reads the file's `mechanism`, and no card is shown for
it. The other `sandbox.toml` keys still apply as they do for any session.

Until the card is approved, every sandboxed call asks, and any that run use the
user's `sandbox_mechanism`. An unknown value (`mechanism = "vm"`) refuses every
sandboxed call with the reason, as an invalid `[files]` table does; it never
falls back to `os`. A downgrade is asked about the same way as an upgrade:
the order of the mechanisms is not a strict ranking (only `microvm` runs
Docker, only `os` works without a daemon or a VM), so the user decides each
change.

Two readers use it, through one resolver, `agent::sandbox::session_mechanism`:

| Reader | Mechanism used |
|---|---|
| `shell` dispatch | the stored value; otherwise the approved declaration, else the global one, and the call stores what it ran under |
| Worktree `[worktrees.sandbox]` setup | the same. An unapproved declaration goes on the setup card, and approving it records the grant and stores the declared value before setup runs, so setup and the first turn share one sandbox |
| The system prompt's `/workspace` wording (`model_source.rs`) | the stored value; otherwise `intended()`, the declaration whether approved or not, because a sandboxed call cannot run until its card is answered |

`model_source.rs` no longer reads `sandbox.toml` itself. `chat_runtime` passes the
session's mechanism with the tools and the workspace, so the prompt and the
dispatch cannot disagree.

The card is shown only before a value is stored. Once it is, `shell` never asks
about `mechanism` again, and a refusal that would tell the user to change
`sandbox_mechanism` instead says that the setting no longer applies and a new
session is needed. `PATCH /chat_sessions/{id}` does not accept the field: the
sandbox's disk, caches, and egress grant belong to one mechanism, so a different
one means a new session.

`microvm` also needs the session's own worktree, because it refuses a session in
the main checkout. The front ends tie the two together: choosing MicroVM turns the
new-chat worktree switch on and locks it, and a draft with the VM and no tree
cannot be sent. `POST /chat_sessions` refuses `sandbox_mechanism: "microvm"`
without `worktree: true` with a `400`, so no client can create a session that
could never run a command.

`config::resolve` accepts the key so that `deny_unknown_fields` passes, and never
applies it: `Config::mechanism` is set from the dispatch's choice in
`launch_container` and `launch_microvm`.

The read tools apply the allow lists only once a `shell` approval has recorded
the grant. A subagent's `shell` cannot ask, so it is refused while the list is
unapproved, and the parent agent runs the command instead.

This is the per-file acknowledgement the gate above lists as a later
refinement, built only for the entries that widen the sandbox.

#### What the model is told

When a denial in stderr names a path whose file name is on the floor,
`blocked_hint` names the table after its usual retry advice, so the model can
tell the user which line to add instead of asking for `unsandboxed: true`. The
path is made relative to the workspace, or to `/workspace` in the container:

```text
.env.local is hidden by the sandbox floor. To open it for this workspace, ask
the user to add it to [files].allow_read in .robi/sandbox.toml.
```

### The settings screen

**Settings → Sandbox** is a tab in `src/features/settings/SandboxSettings.tsx`,
registered in `SettingsLayout.tsx` (`ITEMS`) and routed at `/settings/sandbox` in
`src/app/SolidApp.tsx`. It reads and writes the sandbox keys through the generic
`/api/v1/settings` routes, so there is no sandbox-specific endpoint and no DTO:
`SETTING_KEYS` in `src/api/settings.ts` names them and `getSettings` loads them
all in one request.

The sandbox sections, in the order a user meets the decision (the tab also holds
Paths and Worktrees):

| Section | Control | Keys |
|---|---|---|
| Mechanism | segmented `OS` / `Container` / `MicroVM` | `sandbox_mechanism` |
| Container | image and runtime text fields, memory, CPU, and process-limit number fields | `sandbox_image`, `sandbox_runtime`, `sandbox_memory_mb`, `sandbox_cpus`, `sandbox_pids_limit` |
| MicroVM | image text field | `sandbox_microvm_image` |
| Network | segmented `Sandboxed` / `Open` | `sandbox_network` |
| Project files | switch | `sandbox_project_files` |

The container fields stay editable when the mechanism is `OS`, so a user can
stage a configuration before switching. A segmented control and the switch write
on click and revert if the write fails; a text or number field writes on blur, and
an empty or unchanged value restores what is stored rather than clearing the key,
because the service refuses an empty value for all five.

The tab does not yet show which layer a value came from. A workspace file's
pending values, and the resolved value per layer, are still a follow-up.

## Module layout

| File | Role |
|---|---|
| `sandbox/mod.rs` | `Launch`, `launch`, and the dispatch to a mechanism |
| `sandbox/profile.rs` | `Profile`, path classification, and hide-pattern matching |
| `sandbox/launch.rs` | Running a host or `os` command: process group, timeout, output caps |
| `sandbox/env.rs` | The built environment, the secret filter, `host_path`, and `login_path` |
| `sandbox/masks.rs` | What a mount-based sandbox hides: the floor walk and credential directories, shared by bubblewrap, the container, and the microVM's checks |
| `sandbox/seatbelt.rs`, `sandbox/bwrap.rs` | The `os` mechanism. See [OS sandbox](os-sandbox.md) |
| `sandbox/container/` | The `container` mechanism. See [Container sandbox](container-sandbox.md#module-layout) |
| `sandbox/microvm/` | The `microvm` mechanism. See [MicroVM sandbox](microvm-sandbox.md) |
| `sandbox/project_files.rs` | `[files]` and `[paths]`: validation and the approval digest |
| `sandbox/project_mechanism.rs`, `sandbox/session_mechanism.rs` | The workspace's `mechanism`, its approval, and the one resolver every reader uses |
| `sandbox/tap.rs` | Live output for the shell card |
| `domain/settings/hide.rs` | The `path_deny` line parser and the hide-pattern syntax |

## Dispatch

`launch` takes one `Launch` request: the profile, the command, the cancel token
and timeout, the session, the mechanism, the settings store, whether project
files are trusted, the container and microVM registries, the workspace root, and
the live-output tap. An unsandboxed profile runs `/bin/sh -c` on the host;
otherwise the mechanism decides the branch:

```rust
match request.mechanism {
    Mechanism::Os => launch_os(profile, command, cancel, timeout, tap).await,
    // Isolated: a grant outside the tree is dropped, never mounted.
    Mechanism::Container => {
        let isolated = profile.without_outside_grants();
        launch_container(Launch { profile: &isolated, ..request }).await
    }
    Mechanism::MicroVm => {
        let isolated = profile.without_outside_grants();
        launch_microvm(Launch { profile: &isolated, ..request }).await
    }
}
```

The `os` branch builds an argv and runs it through `launch::run_command`. The other
two keep one sandbox per session in a process-wide registry, so a container or VM
survives the per-turn rebuild of the tool registry.

## Rejected alternatives

- **One mechanism for everyone.** Seatbelt and bubblewrap need no daemon; the
  container and the VM need Docker or a hypervisor. Requiring either would make a
  working machine depend on it for every `shell` call. The mechanism is a setting,
  and `os` stays the default.
- **Retrying a refused call under another mechanism or on the host.** That is the
  bypass the sandbox exists to prevent. A refusal names the setting instead.
- **A workspace file that applies without the user.** The repository would decide
  whether its own code is sandboxed, and what it can read. `sandbox_project_files`
  gates the file, and every part that widens the sandbox needs its own approval.
- **One flat settings file with no workspace layer.** A team that needs 16 GB for
  one repository would edit the global `config.toml` per project, or pass
  `unsandboxed`. The workspace file is the narrower tool.
- **A per-workspace network toggle.** The switch is global, so a repository
  cannot open its own network.
- **An approval card on every command when the network is open.** There is
  nothing left to grant, so the card would only train the user to approve
  without reading.

## Failure modes

- `sandbox.toml` does not parse, has an unknown key, or sets a field outside its
  range: every sandboxed call is refused with the reason, and the command does not
  run. A project file that breaks the build is loud, not silently ignored.
- `sandbox_project_files` is off: the file has no effect, except `[worktrees]`.
- A `[files]` entry resolves outside the workspace, is absolute, is a glob in an
  allow list, or is an `allow_write` entry under `.git`, or a `[paths]` value is
  empty or spans lines: every sandboxed call is refused, naming the entry.
- The allow lists or `mechanism` changed and the user rejected the card: that call
  is rejected, nothing is opened, and the next call asks again.
- The chosen mechanism cannot be applied: the call is refused. Each mechanism's
  page lists its own causes.

## Follow-ups

- **A resolved-value view.** **Settings → Sandbox** shows what is stored, not
  what will apply. A form that shows the value each layer contributes (the
  default, the global key, and the workspace file), and the file's pending values
  before approval, would make the layering visible. It needs a read route that
  returns the resolved values, which does not exist yet.
