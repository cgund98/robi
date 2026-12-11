# Path rules and grants

The shell reads, searches, and edits the workspace. This page covers the session
path filter and `grant`, which the shell sandbox enforces on every command.
`retrieve` is in [shell-output.md](../compression/shell-output.md).

| Topic | Where it belongs |
|---|---|
| The sandbox that enforces these rules | [sandbox.md](sandbox.md) |
| Compaction when a read fills the window | [context-management.md](../workspace/context-management.md) |
| How the actor is built | [chat-runtime.md](../shell/chat-runtime.md) |
| The session row the lists are stored on | [persistence.md](../persistence/persistence.md) |

## Problem

A read has to stay inside the workspace. Secret files and `.git` should be left
out unless the session says otherwise. Those exceptions differ per chat, so
they belong on the session row.

## Decision

Every path is resolved, then checked against a `PathFilter` compiled from that
session's rules. `grant` lives in `crates/robi/src/agent/tools/grant.rs`. It is exclusive and
always needs approval. It appends one allow for the refused path, `read` or
`write`, including a path outside the workspace such as `../gopi`. A directory
pattern matches that directory and its children. The workspace root is `^.*$`,
which loses to any deny that names literals. The outside-workspace deny is
`^\.\.(/|$)`, so `../gopi` reaches further and a sibling stays denied.

A container or microVM session is not offered `grant`, and its sandbox drops
every grant outside the session's tree; see
[container-sandbox.md](container-sandbox.md).

The filter is four lists of Rust regexes, matched against the
workspace-relative path (`/` separators, no leading slash):

| List | Effect |
|---|---|
| `deny_read` | A matching read deny. Loses to a more specific read allow |
| `allow_read` | A matching read allow. Outranks a deny that reaches less far, or the same point with fewer literals |
| `deny_write` | A matching write deny. Loses to a more specific write allow |
| `allow_write` | A matching write allow. Ranked the same way as `allow_read` |

When several patterns match one path, the match that ends furthest into
the path wins. If two matches end on the same byte, the pattern with more
literal characters wins. Wildcards, anchors, and groups do not add to that
count. A deny wins a remaining tie. Allowing `gopi` leaves `gopi/.git`
denied, because the `.git` rule reaches further. Allowing `gopi/.git`
reaches the same point and names more of the path, so that directory and
its children are readable. A wildcard such as `^src/.*$` does not outrank
the literal `.env` deny. An empty allow list means there are no exceptions.
A write allow that beats a write deny also permits the read. An open write
with no matching write deny does not. `allows_read` and `allows_write`
are the methods the shell sandbox calls.

The built-in deny patterns live in source and are always applied. Create
stores `[]` for all four lists. A stored list is appended after that built-in
list. Allow lists have no stored built-in patterns. `path_allow_read` and
`path_allow_write` in `~/.robi/config.toml` are newline-separated paths.
The factory gives each new agent the settings store, and the filter reads
those two keys from it on every call. `path_entries` is appended to the
read allow list the same way. Once the user approves it, the workspace's
`[paths]` table in `.robi/sandbox.toml` adds to all three: `allow_read`,
`allow_write`, and `entries`, read the same way with relative paths from the
workspace root. All of these are for the OS sandbox: a container or microVM
session's shell leaves them out of its profile (see
[Adding paths per workspace](sandbox.md#adding-paths-per-workspace)). A line starting with `~/` expands to
the home directory. Each path is appended to that session's allow list: a
file is an exact allow, and any other path is that directory and its
children. Both deny lists start from:

- `^\.\.(/|$)` — a workspace-relative path that starts with `..`
- `(^|/)\.git(/|$)`
- `(^|/)\.env$` and `(^|/)\.env\.[^/]+$`
- `(^|/)[^/]+\.(pem|key)$`
- `(^|/)id_rsa$` and `(^|/)id_ed25519$`
- `(^|/)credentials\.json$` and `(^|/)secrets\.json$`

After those come the literal path lines of `path_deny` (a line starting with `/`
or `~/`), turned into a rule the way `path_allow_read` turns a path into an
allow, and appended in every session. Then come the user's hide patterns: each
other line of `path_deny`, then
each `[files].hide` glob of the workspace, as `HidePattern::relative_regex`
(`(^|/)[^/]*\.[Ss][Ee][Cc][Rr][Ee][Tt]$` for `*.secret`). `ToolContext::filter`
appends them to both deny lists on every call. See
[the floor](sandbox.md#the-floor) for the pattern syntax.

A session in its own worktree starts from the first two only
(`PathRules::with_worktree_defaults`), and gets no hide patterns, though it
keeps `path_deny`'s literal paths; see
[Protected files](../workspace/worktrees.md#protected-files).

`PATCH` replaces the stored addition. Clearing a deny list leaves the
built-in patterns in place. A more specific allow still overrides a built-in
deny. A pattern that does not compile is `400` and is not stored.

`Tool::execute` does not receive a session id, and the trait stays as the loop
fixed it. The actor builds a registry whose tools close over the session.
Each call reloads the lists, so a `PATCH` applies on the next tool call.
The same registry is what `ModelSource::model` offers the provider.
`grant` always needs approval. After it saves an allow such as `../gopi`,
later calls may read that tree. A more specific deny, such as `.git`, still
wins.

### Path arguments

Every path argument goes through `workspace::resolve_path` before a tool
uses it.

1. A leading `~` or `~/` expands to `$HOME`. `~otheruser` is not expanded.
   It is a relative path whose first component is the literal `~otheruser`.
2. A relative argument, including `./` and `../`, joins the workspace root.
3. An absolute argument is used as given.
4. `.`, `..`, and symlinks are resolved. A path outside the canonical
   workspace root is kept. Its relative form starts with `..`, which the
   built-in deny matches until a more specific allow does.

A search pattern or a glob is not a path and is not expanded. The shell uses
the same helper for its working directory and path arguments.

## Rejected alternatives

- **One allow list for both directions.** A path that may be read is not
  the same decision as a path that may be written. The shell's read-only and
  read-write sandboxes need the split.
- **An immutable deny floor under the session lists.** The lists are the
  policy the user edits. A floor that survives `PATCH` would make "saved
  and modified" mean something else. Approval for protected paths is a
  later gate, not a second copy of these lists.

## Failure modes

- A path outside the workspace, including one reached through a symlink, is
  denied until a grant allow matches it. The relative form starts with `..`.
- `$HOME` unset makes a `~/` argument fail before the command runs.
- A stored list that no longer compiles (a row written by something other
  than `PATCH`) fails the tool call. `PATCH` is what keeps new lists valid.
