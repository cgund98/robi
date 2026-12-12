# OS sandbox

The `os` mechanism, the default, runs a sandboxed `shell` command on the host
under the operating system's own sandbox: Seatbelt (`sandbox-exec`) on macOS and
bubblewrap (`bwrap`) on Linux. It needs no daemon and no image, and it uses the
host's toolchain. The code is `seatbelt.rs` and `bwrap.rs` in
`crates/robi/src/agent/sandbox/`.

What every mechanism enforces (the floor, the network rule, the built environment,
and the workspace file) is in [Sandboxing](sandbox.md). This page is how Seatbelt
and bubblewrap draw it. The tool contract is in [shell-tool.md](shell-tool.md).

## Platform

| OS | Mechanism | When it cannot be applied |
|---|---|---|
| macOS | `/usr/bin/sandbox-exec -p` with a generated Seatbelt profile | The sandboxed call is refused |
| Linux | `bwrap`. Landlock does not hide a directory or drop the network namespace, so it is not a second layer | The sandboxed call is refused when `bwrap` is missing |
| Windows | No sandbox in this design | A sandboxed call is refused. `unsandboxed: true` still runs after approval |

The container and microVM mechanisms run on both Linux and macOS; see
[Sandboxing](sandbox.md#mechanisms).

## Filesystem

Seatbelt is last-match-wins, and the bubblewrap mounts follow the same
order: a later rule beats an earlier one. A directory grant is applied, then
the floor is applied again, so the grant cannot open an `.env` inside it.
Bubblewrap gets its floor from `masks::floor_files`, which walks the workspace
and every directory granted outside it, and also hides each credential
directory below (`~/.ssh` and the rest) that lies inside the workspace or a
grant. A grant of `~` therefore does not open `~/.ssh` under either mechanism.

Reads start allowed on `/`. Then these trees are denied: `$HOME`, `/Users`,
`/private`, `/var`, `/tmp`, and `/Volumes`. Then these are allowed again:

- The canonical workspace, for read and write.
- A private temp directory created for that command, for read and write.
  Shared `/tmp` stays denied, so the command cannot rendezvous with an
  unsandboxed process through a temp file. Each ancestor of an allowed path,
  including `/private` and `/Users`, allows metadata reads so `realpath` can
  walk to that path. Those ancestors are not readable as files.
- `/private/var/select` and `/var/select`, so `/bin/sh` can read its locale
  file and `xcode-select` can read the `developer_dir` symlink. `/var` and
  `/tmp` themselves may be read as symlinks, so those paths resolve. Their
  other children stay denied. `/var/select` holds only those symlinks.
- The system CA bundle, which the `*.pem` floor would otherwise hide.
- `/dev/null`, for read and write.
- These home trees, read-only, when the directory exists. Each mount is the
  canonical absolute path, after symlink and firmlink resolution, and the
  home deny uses that same resolved home:
  `~/.cargo/bin`, `~/.rustup`, `~/.local/bin`, `~/.pyenv`,
  `~/.local/share/uv`, `~/go/bin`, `~/sdk/go`, `~/.nvm`, `~/.volta`,
  `~/.fnm`, `~/.local/share/fnm`, `~/.bun`, `~/.local/share/pnpm`, and
  `~/Library/pnpm`.
- Session `allow_read` grants that resolve outside the workspace. A write
  grant does not become a shell write root.
- `path_allow_read` and `path_allow_write` from general settings, read from
  the settings store when the profile is built. A line starting with `~/`
  is the home directory, resolved to an absolute path. Read paths open for
  read. Write paths open for read and write. A session write grant still
  does not.

Writes are the workspace and the private temp directory, and the workspace is
read-only for a `ReadOnly` instance. `write_paths` adds paths for that call
only, after approval, and the command stays sandboxed. A read-only instance does
not offer `write_paths` at all. `Profile::extra_writes` adds a read-write root
that is not the workspace: today the only user is Plan mode's `.robi/plans`.

Inside the workspace, `.git` stays readable and write-denied. `git status`
works. A commit, an index update, or any other write under `.git` does not,
until the user approves that call. Approving `write_paths` that names `.git`
or a path inside it opens that path for the command. Approving a write of
the rest of the workspace does not. File tools already ask before they
change a path the filter denies, and `.git` is one of those denies. The
shell is wider than the read tools, which omit `.git` from the transcript.

A linked worktree's `.git` is a file that points into the main checkout's `.git`,
which is outside the workspace. `git_common_dir` in `profile.rs` finds that
directory and the profile opens it for reading, so `git status`, `log`, and `diff`
work in a session's own worktree. It is write-denied like `.git` itself, and an
approved `write_paths` that names it opens it the same way. The pointer is a file in
the project, so it is checked before it is trusted: it must name an entry under a
repository's `worktrees/`, and that entry must point back at this tree. A pointer
that fails opens nothing.

A [code review](../core/subagents.md#review) always runs here, read-only, whatever
mechanism the session uses.

The floor (secret-looking files and the user's `path_deny` patterns) is the same
for every mechanism and is described in [Sandboxing](sandbox.md#the-floor). Under
Seatbelt it is a set of regexes, `floor_regexes` in `seatbelt.rs`: the built-in
names, then each hide pattern's `HidePattern::seatbelt_regexes`. Anchored patterns
are dropped in a session's own worktree, where `workspace_floor` is false. The
floor deny is emitted after the workspace and grant allows; protected-file grants
come last, so they win. A protected directory grant is followed by `reclose`, the
floor without the patterns that hide a whole directory, so opening a hidden
directory by name opens what is under it. Under bubblewrap the floor is a
read-only `/dev/null` bind per file and an empty tmpfs per hidden directory, from
`masks::floor_files`.


## Network

Seatbelt emits `(deny network*)`, and adds `(allow network*)` only for an
unrestricted call, so a `deny` profile fails every socket, DNS included. bubblewrap passes `--unshare-net`, which leaves
the command a network namespace with loopback only. An approved
`network: "unrestricted"` call drops the deny for that call. `sandbox_network`
does not apply to this mechanism.

## Environment

The environment is built, never inherited, with the secret filter described in
[Sandboxing](sandbox.md#environment).

A sandboxed command has `HOME` set to the real home directory so programs
can resolve `os.homedir()`. The filesystem profile still denies that tree.
A CLI that reads login state from the home directory cannot see it unless a
read allow covers the path. `unsandboxed: true` is how that command runs
with the home directory readable.

A sandboxed command's `PATH` is built for the call:

- These prefixes, when the directory exists: `/usr/bin`, `/bin`,
  `/usr/sbin`, `/sbin`, `/usr/local/bin`, `/opt/homebrew/bin`.
- Entries from the parent `PATH` whose canonical path is outside `$HOME`
  and outside the workspace, plus entries under the toolchain trees above.
  `.`, a relative entry, and anything else inside the workspace or home are
  dropped, so a repo cannot place its own `ls` first.
- `~/.cargo/bin`, `~/.local/bin`, `~/go/bin`, and `~/.pyenv/shims` when they
  exist, so those bins are present even when the parent `PATH` omitted them.
  Versioned Node, fnm, Volta, Bun, and pnpm bins stay on `PATH` only when
  the parent process already listed them, and only because their tree is a
  read root.
- Directories from `path_entries`, then the workspace's approved
  `[paths].entries`, when they exist. A line starting with
  `~/` is the home directory; a relative `[paths]` entry is from the
  workspace root. Each one is also a read allow, so the sandbox
  can open it. Each executable in those directories is reached through a
  wrapper in the private temp directory. The wrapper runs the binary with
  its absolute path as the command name, so a packaged program that opens
  its own file finds that path instead of a name in the workspace.

Also set:

- `TMPDIR`, `TMP`, and `TEMP` to the private temp directory.
- `HOME`, `USER`, and `LOGNAME`. `HOME` is the real home directory. The
  profile still denies that tree except for the toolchain roots and the
  read allows.
- `CARGO_HOME` and `RUSTUP_HOME` when those trees were opened.
- `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` are `/dev/null`, so Git does
  not open `~/.gitconfig` or the system config. An unsandboxed command does
  not set these, and Git reads the user's files.
- The parent `LANG` when it matches a locale token. Otherwise `C.UTF-8`.

## Rejected alternatives

- **A fixed `PATH` of system directories only.** It misses `cargo`, `rustup`,
  and `~/.local/bin`. The constructed `PATH` adds those roots and still drops a
  workspace entry.
- **Leaving the rest of `$HOME` readable.** Some sandboxes read most of the home
  directory and deny a list. A missed credential directory is then readable. Robi
  denies the home directory and re-allows the workspace and a short toolchain
  list.
- **Shared `/tmp` as a write root.** Another process can plant a file there for
  the command to run. The command gets a private temp directory.
- **Bubblewrap plus Landlock.** Landlock does not hide a path or remove the
  network namespace. `bwrap` is the Linux mechanism.
- **A Windows sandbox in this design.** There is no Seatbelt equivalent to ship
  here. A sandboxed call is refused. An approved unsandboxed call is the path
  that still runs.

## Failure modes

- On a platform with no sandbox, or when `sandbox-exec` or `bwrap` is missing or
  fails to start, a sandboxed call is refused. It is not run outside the profile.
- A path rule on the session that the policy cannot order is
  `path rule cannot be enforced by the sandbox`, and the command does not run.
- A workspace too large for the floor walk under bubblewrap refuses the command
  with `the workspace is too large to hide secret files`.
