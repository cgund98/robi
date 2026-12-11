# sandbox.toml

`<workspace>/.robi/sandbox.toml` is a workspace's own sandbox configuration. You
write it by hand and usually commit it, so everyone who opens the repository gets
the same sandbox. Every field is optional. A field you leave out keeps the global
setting from `~/.robi/config.toml` (see [Configuration](configuration.md)), or the
built-in default.

How the sandbox works, and what each mechanism enforces, is in
[Sandboxing](../design/tools/sandbox.md).

## Example

```toml
# <workspace>/.robi/sandbox.toml

# The sandbox this workspace's commands run in. Applies once you approve it.
mechanism = "container"

# Container limits. Each replaces its global setting for this workspace.
image = "cgundlach13/robi-agent:0.1.0"
runtime = "runsc"
memory_mb = 8192
cpus = 4
pids_limit = 1024

# A database the container reaches by name on a Docker network.
services = ["postgres:5432"]
service_network = "myproj_default"

[env]
DATABASE_URL = "postgres://app@postgres:5432/app"

# Secret-looking files the sandbox normally hides, opened for this workspace,
# and more files to hide.
[files]
allow_read = [".env.example", "apps/web/.env.local"]
allow_write = [".env.local"]
hide = ["fixtures/customers.sql", "*.dump"]

# Paths outside the workspace this project needs, added to the global path settings.
[paths]
allow_read = ["~/.m2/repository", "../shared-protos"]
allow_write = ["~/.cache/my-tool"]
entries = ["tools/bin"]

# The image the microVM boots: one of image or image_archive.
[microvm]
image_archive = ".robi/images/agent.tar"

# How a session's own worktree is made, set up, and merged.
[worktrees]
include = ["config/dev.toml"]
base = "origin/main"
pass_env = ["NPM_TOKEN"]

[worktrees.host]
setup = ["cp \"$ROBI_ROOT_PATH/.env\" .env"]
teardown = ["docker compose -p \"robi-$ROBI_SESSION_SHORT\" down -v"]

[worktrees.sandbox]
setup = ["pnpm install --frozen-lockfile"]

[worktrees.merge]
check = ["pnpm test"]
network = "deny"
```

## When the file applies

Whoever wrote the repository wrote this file, so most of it does nothing until
you allow it. There are three gates:

| Gate | What it covers |
|---|---|
| `sandbox_project_files = "on"` in `~/.robi/config.toml` | Everything except `[worktrees]`. With it `off`, the default, the file is ignored |
| A one-time approval on a `shell` card | `mechanism` when it differs from your `sandbox_mechanism`, and the `[files]` and `[paths]` allow lists. The card names each value; any change asks again |
| A one-time approval on the worktree setup card | `[worktrees]` `include`, `pass_env`, and every command. Read whatever `sandbox_project_files` says |

Values that only narrow the sandbox, such as `[files].hide`, apply as soon as
`sandbox_project_files` is on. Approvals are stored as digests in
`~/.robi/config.toml` (`sandbox_file_grants`, `sandbox_mechanism_grants`).
Delete a digest to be asked again.

The file is strict. An unknown key, a value of the wrong type, or a value out of
range refuses every sandboxed command in the workspace, with the reason, until
you fix it. A typo never quietly does nothing.

The file is read again before each command, so an edit applies to the next one.
A session in its own worktree reads `mechanism`, the container fields, and
`[worktrees]` from the main checkout's copy, so an agent cannot change its own
sandbox by editing the file in its tree. It reads `[files]` and `[paths]` from
its tree, and they still need your approval there.

## Top-level fields

| Field | Global setting | Default | Accepts | Applies under |
|---|---|---|---|---|
| `mechanism` | `sandbox_mechanism` | `os` | `os`, `container`, or `microvm` | Sessions that have not run a sandboxed command yet. A session keeps the mechanism of its first sandboxed command |
| `image` | `sandbox_image` | `cgundlach13/robi-agent:0.1.0` | `repo/name[:tag]` | `container` |
| `runtime` | `sandbox_runtime` | `runc` | A runtime registered with the Docker daemon, such as `runsc` for gVisor | `container` |
| `memory_mb` | `sandbox_memory_mb` | `4096` | 512 to 65536 | `container`, `microvm` |
| `cpus` | `sandbox_cpus` | `2` | 1 to the machine's CPU count | `container`, `microvm` |
| `pids_limit` | `sandbox_pids_limit` | `512` | 64 to 8192 | `container` |
| `services` | none | `[]` | `"name:port"` entries | `container`. Refused under `microvm` |
| `service_network` | none | none | An existing Docker network. Required when `services` is set | `container`. Refused under `microvm` |

`mechanism = "microvm"` needs a session in its own worktree. See
[MicroVM sandbox](../design/tools/microvm-sandbox.md#which-sessions-can-use-it).

`services` lets the container reach a service, such as a database, running on
another Docker network. The container joins `service_network` for the session,
and each service's address is set in the environment, such as `DATABASE_URL` and
`POSTGRES_HOST`. See
[Reaching a dev database](../design/tools/container-sandbox.md#reaching-a-dev-database).

The network itself has no field here. `sandbox_network` is a global setting
only, so a repository cannot open its own network.

## `[env]`

```toml
[env]
DATABASE_URL = "postgres://app@postgres:5432/app"
RUST_LOG = "debug"
```

Variables set for every command, as `NAME = "value"`. They override the address
variables `services` sets. A name that looks like a secret (containing `KEY`,
`TOKEN`, `SECRET`, `PASSWORD`, or `CREDENTIAL`) is dropped. Applies under
`container` and `microvm`; the `os` sandbox builds its environment from the host.

## `[files]`

```toml
[files]
allow_read = [".env.example", "apps/web/.env.local"]
allow_write = [".env.local"]
hide = ["fixtures/customers.sql", "*.dump", "config/**/prod.yml"]
```

The sandbox hides secret-looking files from commands and the read tools: `.env`,
`.env.*`, `*.pem`, `*.key`, `id_rsa`, `id_ed25519`, `credentials.json`,
`secrets.json`, and your own `path_deny` patterns. This table opens some of them
for this workspace, and hides more. It applies under every mechanism.

| Field | Effect | Needs |
|---|---|---|
| `allow_read` | Readable, with its real contents | Your approval of the list |
| `allow_write` | Readable and writable | Your approval of the list |
| `hide` | Hidden like a secret file | Nothing beyond `sandbox_project_files` |

An `allow_read` or `allow_write` entry is a path relative to the workspace root,
matched literally: no globs. A path ending in `/` covers the directory. Each
entry is resolved through symlinks and refused when it lands outside the
workspace, and `allow_write` cannot name anything under `.git`. An entry whose
file does not exist yet is skipped, and stays approved for when it does.

A `hide` entry is a literal path in the same form, hidden in every session. An
entry containing `*` or `?` is instead a pattern with the same syntax as the
pattern lines of `path_deny`: `*.dump` matches in any directory, `config/**/prod.yml`
matches from the workspace root. A pattern, like the built-in secret files, does
not apply inside a session's own worktree.

Inside a session's own worktree nothing is hidden by name, so the allow lists only
matter for sessions in the main checkout.

## `[paths]`

```toml
[paths]
allow_read = ["~/.m2/repository", "../shared-protos"]
allow_write = ["~/.cache/my-tool"]
entries = ["tools/bin", "~/.sdkman/candidates/java/current/bin"]
```

Adds to the global path settings for this workspace. Every entry widens the
sandbox, so the table applies only after you approve it on a `shell` card. Like
the global settings, it is for the `os` sandbox only: a container or microVM
session ignores it, because those paths name tools and caches on your machine and
the image brings its own. The card still lists the table in any session, since one
approval covers the whole workspace.

| Field | Adds to | Effect |
|---|---|---|
| `allow_read` | `path_allow_read` | Readable by commands and the read tools |
| `allow_write` | `path_allow_write` | Readable and writable |
| `entries` | `path_entries` | Appended to `PATH`, after the global entries, and readable |

`~/` is your home directory, an absolute path is used as written, and a relative
path is from the workspace root. Unlike `[files]`, a value may point outside the
workspace. The table only adds; it cannot remove a global value. An empty or
multi-line value refuses every sandboxed command until fixed.

`entries` also apply to an approved unsandboxed command. They do not apply to MCP
servers, which use only the global `path_entries`.

## `[microvm]`

```toml
[microvm]
image = "registry.example.com/team/agent-docker:3"
# or
image_archive = ".robi/images/agent.tar"
```

The image the microVM boots, replacing `sandbox_microvm_image`. Set one field,
not both. It is checked under every mechanism, so a mistake is caught before you
switch, and used only by `microvm`.

| Field | Accepts |
|---|---|
| `image` | A registry reference, `repo/name[:tag]`. Never a host path |
| `image_archive` | A `docker save` or OCI-layout archive. Relative to the workspace root, or absolute; `~` is not expanded. Not inside `~/.ssh`, `~/.robi`, or another credential directory |

The image must run Docker. See
[What a custom image must contain](../design/tools/microvm-sandbox.md#what-a-custom-image-must-contain)
and the [Your own microVM image](../guides/microvm-image.md) guide.

## `[worktrees]`

```toml
[worktrees]
include = ["config/dev.toml"]
branch_prefix = "robi/"
branch_pattern = "(ENG|OPS)-\\d+"
commit_style = "stack"
base = "origin/main"
pass_env = ["NPM_TOKEN"]

[worktrees.host]
setup = ["cp \"$ROBI_ROOT_PATH/.env\" .env"]
teardown = ["docker compose -p \"robi-$ROBI_SESSION_SHORT\" down -v"]
timeout_seconds = 300

[worktrees.sandbox]
setup = ["pnpm install --frozen-lockfile"]
network = "unrestricted"
timeout_seconds = 900

[worktrees.merge]
check = ["pnpm test"]
network = "deny"
timeout_seconds = 900
```

How Robi makes, sets up, and merges a session's own worktree. Read whether or not
`sandbox_project_files` is on; `include`, `pass_env`, and the commands need your
approval on the setup card instead.

| Field | Default | Meaning |
|---|---|---|
| `include` | `[]` | Ignored or untracked files copied from the main checkout into the new tree before any setup runs. Literal relative paths; nothing outside the workspace or under `.git` |
| `branch_prefix` | `worktree_branch_prefix` | Prefix for generated branch names |
| `branch_pattern` | `worktree_branch_pattern` | A regular expression a typed branch name must match in full. `""` turns the check off |
| `commit_style` | `worktree_commit_style` | `stack` or `single` |
| `base` | `HEAD` | The ref the branch starts from |
| `pass_env` | `[]` | Names of your environment variables passed to both setups even though they look like secrets. Names only |
| `host.setup` | none | Commands run on your machine, as you, outside every sandbox, after the tree is made |
| `host.teardown` | none | Commands run on your machine when the tree is removed |
| `host.timeout_seconds` | `300` | Seconds before a host command is stopped, 10 to 3600 |
| `sandbox.setup` | none | Commands run in the session's sandbox after the host setup |
| `sandbox.network` | `unrestricted` | `unrestricted` or `deny` |
| `sandbox.timeout_seconds` | `600` | Seconds before the sandbox setup is stopped, 30 to 3600 |
| `merge.check` | none | Commands run in the session's sandbox before a merge lands. A failure stops the merge |
| `merge.network` | `unrestricted` | `unrestricted` or `deny` |
| `merge.timeout_seconds` | `600` | Seconds before the check is stopped, 30 to 3600 |

A command field is either a list of shell commands, run in order with `/bin/sh -c`
until one fails, or one string naming a script relative to the workspace root.
Setups receive `ROBI_ROOT_PATH`, `ROBI_WORKTREE_PATH`, `ROBI_BRANCH`,
`ROBI_SESSION_ID`, and `ROBI_SESSION_SHORT`. `worktree_host_setup = "off"` in
your global settings refuses every `[worktrees.host]` section. The full behaviour
is in [Worktrees](../design/workspace/worktrees.md).
