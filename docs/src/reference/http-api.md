# HTTP API

The local API is an Axum server. `bootstrap` wires the SQLite adapters, the
provider clients, and the agent runtime. The desktop app serves that router in
the Tauri process. `robi-api` serves the same router for a browser UI and for
headless use.

The desktop app binds `127.0.0.1:1431`, then the next ports through `1450` when
`1431` is taken, and tells the webview the bound origin. `robi-api` does the
same unless `ROBI_BIND` is set, in which case that loopback address is used
exactly and startup fails if it is taken. The browser UI reaches the API through
the Vite proxy on `1431`, so leave `1431` free when you use `pnpm dev` or
`ROBI_EXTERNAL_API=1`.

Responses include CORS for `http://localhost:1430`, `http://127.0.0.1:1430`,
`http://tauri.localhost`, `https://tauri.localhost`, and `tauri://localhost`
(the macOS and Linux packaged window). Other origins are refused.

All routes live under `/api/v1`. The request and response bodies are described by
the OpenAPI document at `openapi/openapi.json`, which is served alongside a
Swagger UI at `/docs`. Every error has one shape: `{"error": "..."}`, with a
status of 400, 404, 409, or 500. A response outside 2xx is logged at warning. A
handler that takes 2 seconds or longer is logged at warning with its duration.

## Health

| Method | Path | Returns |
|---|---|---|
| `GET` | `/api/v1/health` | `200 "Ok"`. The shell polls this every 5 seconds and treats a non-200 or a wait past 3 seconds as unreachable. |

## Workspaces

| Method | Path | Returns |
|---|---|---|
| `POST` | `/api/v1/workspaces` | `201` when the root is new, `200` when already stored. |
| `GET` | `/api/v1/workspaces` | Every workspace. |
| `GET` | `/api/v1/workspaces/{id}` | One workspace. |
| `DELETE` | `/api/v1/workspaces/{id}` | `204`. |
| `GET` | `/api/v1/workspaces/{id}/skills` | The user-invocable skills for the workspace. |
| `GET` | `/api/v1/workspaces/{id}/sandbox` | `{"global", "declared", "granted", "intended", "error"}`: the `sandbox_mechanism` setting, the workspace file's `mechanism` when `sandbox_project_files` is on, whether that declaration is approved, the mechanism a new chat would run under, and why the file could not be read. The new-chat sandbox menu labels **Default** with `intended`. |
| `GET` | `/api/v1/workspaces/{id}/worktrees` | Every session worktree in the workspace with its counts and idle date, `used` and `max`, `idle_days`, the main checkout's branch, and leftover directories under `.robi/worktrees`. |
| `DELETE` | `/api/v1/workspaces/{id}/worktrees/orphans/{name}` | `204`. Removes one leftover directory and git's record of it. |
| `GET` | `/api/v1/workspaces/{id}/mcp` | Configured MCP servers and their status. |
| `POST` | `/api/v1/workspaces/{id}/mcp` | Start this workspace's MCP servers and close every other workspace's. |
| `GET` | `/api/v1/workspaces/{id}/mcp/config` | The user and project MCP config text. |
| `PUT` | `/api/v1/workspaces/{id}/mcp/trust` | Trust the project MCP file's current bytes. `400` when there is no project file. Answers with the config. |
| `DELETE` | `/api/v1/workspaces/{id}/mcp/trust` | Clear the stored hash, so the project servers stay off. Answers with the config. |
| `POST` | `/api/v1/workspaces/{id}/open` | Body `{"path?", "line?", "session_id?", "editor?"}`. Opens the path in the editor `editor` names, or in the `editor` setting's choice. A blank or absent path opens the root as a folder. With `session_id`, the root is that session's worktree while it is on disk, and the workspace root once it is merged, removed, or missing. `204` when the editor exits 0 or is still running after 10 seconds. `400` when the path leaves the root, the editor is not installed, `custom` has no `file_open_command`, or the program fails inside that window. `404` when the session is in another workspace. |
| `POST` | `/api/v1/workspaces/{id}/reveal` | Body `{"path?", "session_id?"}`. Shows the path in Finder (`open -R`), or opens its folder with `xdg-open` on Linux. `204`. |
| `POST` | `/api/v1/workspaces/{id}/paths/resolve` | Body `{"paths", "session_id?"}`, at most 200 paths. `{"paths": [{"path", "kind"}]}` in request order, `kind` one of `file`, `dir`, `missing`. A `~` path, a path that leaves the root, and the root itself are `missing`. More than 200 is `400`. |
| `GET` | `/api/v1/workspaces/{id}/file` | `{"path","content"}`. UTF-8 text of that file, at most 1 MiB. Query `path`, and `session_id` to read from that session's root. A directory, a larger file, or a non-UTF-8 file is `400`. A missing file is `404`. |

## Editors

| Method | Path | Returns |
|---|---|---|
| `GET` | `/api/v1/editors` | `{"known", "detected", "configured?", "resolved"}`. `known` lists every editor Robi can drive, `detected` the ones found on this machine, both in Auto order. `resolved` is what a click opens with now. Detection runs once per process; `?refresh=true` runs it again. |

## Chat sessions

| Method | Path | Returns |
|---|---|---|
| `POST` | `/api/v1/chat_sessions` | `201` and the new session. `{"worktree": true}` gives it its own tree; omitted or `false` keeps to the workspace root. `{"branch": "ENG-123"}` with `"worktree": true` names the tree's branch, used as typed; an existing local or remote branch is checked out instead of made. A name git refuses, or one that does not match `worktree_branch_pattern`, is `400`; one another session owns, or that is checked out, is `409`; `branch` without `"worktree": true` is `400`. Nothing is created when it is refused. `{"sandbox_mechanism": "os" \| "container" \| "microvm"}` fixes the session's sandbox and skips the workspace file's `mechanism`; omitted or `"default"` lets the first sandboxed command decide. Any other value is `400`, never a fallback. `"microvm"` without `"worktree": true` is `400`: a microVM session runs only in its own worktree. |
| `GET` | `/api/v1/chat_sessions` | Sessions, optionally filtered by `workspace_id`. |
| `GET` | `/api/v1/chat_sessions/{id}` | One session. Includes `has_pending_agent`, `turn_display`, and `sandbox: {"mechanism", "source"}`. `mechanism` is null until a Default session runs a sandboxed command; `source` is `default` or `override`. The sandbox cannot be changed after create, and `PATCH` ignores the field. |
| `PATCH` | `/api/v1/chat_sessions/{id}` | Update title, mode, model config, or grants. |
| `DELETE` | `/api/v1/chat_sessions/{id}` | `202` `{"session_id", "job": "delete"}`. The session reads `"deleting": true` while its turn is stopped, its worktree and sandbox are removed, and its data is deleted in the background. `robi.session.v1.deleted` says it is gone. `409` when another process holds the session. |
| `GET` | `/api/v1/chat_sessions/{id}/worktree` | The worktree record, whether its setup is approved, its change counts, the setup commands, the stored `message`, and `log_path`. `404` when the session has none. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree` | `{"action": "approve" \| "skip" \| "retry" \| "continue_without_setup"}`. Returns once the decision is stored; setup it starts runs in the background, and the held instruction runs when the tree is ready. |
| `GET` | `/api/v1/chat_sessions/{id}/worktree/commit` | What the commit and squash dialogs show: `files` (`path`, `status`), `insertions`, `deletions`, `commit_style`, `commits` beyond the squash point (`sha`, `subject`, oldest first), `head_message`, `first_message` (the oldest commit's full message, null with no commit or an empty one), `hooks`, `hooks_approved`, `undo_available`, and `blocked` when a merge, sync, or git operation is in the way. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/commit` | `{"message", "paths"?, "amend"?, "hooks"?, "approve_hooks"?}`. Commits the paths, or every change. `amend` absent lets `commit_style` decide. `hooks` is `run` or `skip`; absent is `skip`. Returns `{"status", "commit", "hooks", "output", "worktree"}`: `committed`, `hooks_need_approval` (nothing ran; send again with `approve_hooks: true`), or `refused` with git's and the hook's output. `400` for an empty message or a path with no change; `409` while a turn, merge, or sync runs, or with nothing to commit. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/commit/draft` | `{"kind": "commit" \| "squash", "paths"?, "amend"?, "include_uncommitted"?}`. `{"message"}` from the default model. Nothing is written to the chat. `409` when there is nothing to describe or no draft came in 45 seconds. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/commit/ask` | `202`. Sends the last hook refusal's output to the session as a user message. `409` when none failed or a turn runs. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/squash` | `{"message", "include_uncommitted"?, "hooks"?, "approve_hooks"?}`. Squashes the branch's commits into one; `hooks` absent is `run`. Same answer as commit. `409` with fewer than two commits (or one and nothing uncommitted to fold in). |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/squash/undo` | The worktree detail, with the branch back on its tip from before the last squash or amend. `409` when there is nothing to undo or the branch has moved since. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/base` | `{"base"}`: a local branch, or a remote one such as `origin/main`. Makes it the branch's base and rebases only the commits after the old base onto it, fetching a remote branch first. The same merge status as `sync`. `400` when empty; `409` when it is not a branch here, with uncommitted work, a merge running, or a failed fetch. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/sync` | Fetches the base and rebases the branch onto it. A merge status: `synced` (`target` is the base, `already` when nothing moved) or `conflicted`, continued with the merge routes. `409` with uncommitted work, a merge running, or a failed fetch. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/branch` | `{"name"}`. Renames the session's branch to that name and returns the worktree detail. `400` for a name git or the branch pattern refuses. `409` unless the tree is `ready` and idle with no merge open, when the branch has an upstream or existed before the session, or when the name is a local branch, another session's, or checked out. |
| `GET` | `/api/v1/chat_sessions/{id}/change_request` | Where the branch stands and its pull request: `branch`, `remote`, `forge` (`github`, or null when `gh` cannot reach the remote's host), `noun`, `host`, `project`, `unavailable` and `unavailable_fix` (why the pull request actions are off and the command that fixes it), `pushed`, `ahead`, `uncommitted`, `default_target`, `draft_default`, `change_request` (the latest, open or not), and `feedback_new` (new review items as last read, or null before a read). Reads no forge state. `409` without a ready tree. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/push` | `{"force"?}`. Pushes the branch with git's own credentials. `{"pushed", "needs_force", "message", "status"}`: a rejection as not a fast-forward is `needs_force: true` with git's words; ask the user, then send `force: true`, which uses `--force-with-lease --force-if-includes`. `409` with uncommitted work, a turn or merge running, no remote, a refused lease, or another git failure. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request` | `{"title", "body"?, "target"?, "draft"?}`. Pushes when the remote is behind, then links the branch's open pull request or opens one. The stored request. `400` without a title; `409` when one is already open, `gh` is not signed in, the remote is not on GitHub, the push needs force, or GitHub refused. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/draft` | `{"title", "body", "target"}` from the default model, filling the repository's template. Nothing is sent. `409` with no commits beyond the base or no draft in 60 seconds. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/link` | `{"reference"}`: a URL, `#123`, or `123`. The stored request. `400` for another repository or branch; `404` when GitHub has no such pull request. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/refresh` | Asks the forge for the stored request's state, or links an open one the pushed branch has. The status, as `GET`. |
| `GET` | `/api/v1/chat_sessions/{id}/change_request/feedback` | The open pull request's review threads, comments, reviews, and failing checks: `{"number", "title", "url", "items", "new_count"}`. Each item has `id`, `kind` (`review_thread`, `comment`, `review`, `check`), `author`, `body`, `path`, `start_line`, `line`, `diff_hunk`, `resolved`, `outdated`, `check_name`, `check_status`, `has_log`, `url`, `updated_at`, `disposition` (`sent`, `dismissed`, or null), and `new`. `409` with no open pull request or when `gh` cannot reach the host. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/feedback/send` | `{"ids"}`. Sends the items to the agent as one user message, quoted and framed as requests to evaluate, with a log excerpt for each GitHub Actions check, then marks them `sent`. The feedback, as `GET`. `400` with no ids; `409` while a turn runs or when an item is gone. |
| `POST` | `/api/v1/chat_sessions/{id}/change_request/feedback/dismiss` | `{"ids"}`. Marks the items `dismissed` until they change on the forge. The feedback, as `GET`. |
| `POST` | `/api/v1/chat_sessions/{id}/worktree/remove` | `202` `{"session_id", "job": "remove"}`. Takes the tree off disk in the background, keeping the chat and the branch; the worktree reads `removing` until it is done. `409` while a turn is running, the tree is being built, or a merge is open. |

## Messages and turns

| Method | Path | Returns |
|---|---|---|
| `GET` | `/api/v1/chat_sessions/{id}/messages` | The transcript, in order. |
| `POST` | `/api/v1/chat_sessions/{id}/messages` | `202` `{"status":"accepted"}`. A paused turn rejects the pending calls, then runs this instruction. `202` `{"status":"held"}` when the session's worktree is not ready: the instruction waits, a later send replaces it, and it runs once the tree is made. |
| `GET` | `/api/v1/chat_sessions/{id}/messages/{message_id}` | One message. |
| `POST` | `/api/v1/chat_sessions/{id}/tool_calls/{call_id}` | `202`; settle one paused call. `409` when the actor is running. |
| `POST` | `/api/v1/chat_sessions/{id}/stop` | `202` `{"status":"stopped"}`; cancel the running turn. |
| `POST` | `/api/v1/chat_sessions/{id}/compact` | `202` `{"status":"compacting"}`; summarize the older prefix. `409` when the actor is running, the turn is awaiting approval, or nothing is compactable. |
| `GET` | `/api/v1/chat_sessions/{id}/tool_originals/{original_id}` | A stored original (shell or MCP) of a compressed result. |

Sending a message is asynchronous: the route accepts the turn and returns `202`,
then the result arrives on the event stream. If the transcript is paused on
approval, that same submit rejects the waiting calls and then runs the new
instruction. See the [approval invariant](../design/core/agent-loop.md).

A send that reaches a session with no title also starts a naming task, which
answers on the event stream as `robi.session.v1.updated` carrying `title`. The
`202` does not wait for it. [chat-runtime.md](../design/shell/chat-runtime.md)
specifies the call.

## Review

Not served. Review happens in an IDE or with `git diff`. The inline file peek
on a tool call card reads `GET /workspaces/{id}/file`, so it shows the current
text with no diff.

## Settings and models

| Method | Path | Returns |
|---|---|---|
| `GET` | `/api/v1/settings?key=` | `200` array, one entry per repeated `key`, in request order. Secret values are omitted. |
| `GET` | `/api/v1/settings/{key}` | `200`; secret values are omitted. |
| `PUT` | `/api/v1/settings/{key}` | `204`. |
| `DELETE` | `/api/v1/settings/{key}` | `204`. |
| `GET` | `/api/v1/models` | The vendored model catalog (`id`, `display_name`, `context_window`). |

## Event stream

`GET /api/v1/events/stream` is a Server-Sent Events stream with
`Content-Type: text/event-stream`. It carries every state change in the process;
the shell holds one connection and updates from it.

**Query parameters.** Both optional:

- `session_id` — a UUID; limit the stream to one session. The shell does not send this.
- `workspace_id` — a UUID. Every session frame is delivered. Index and MCP frames are limited to this workspace. The shell sends the open workspace.
- `event_types` — repeat the parameter to select event types.

**Frame shape.** Each frame is:

```
id: <cloudevents id>
event: <cloudevents type>
data: <full envelope JSON>
```

The envelope is CloudEvents 1.0: `specversion` is `"1.0"`, `id` is a UUIDv7,
`source` is `robi/agent`, `subject` is the session id, `time` is RFC 3339 UTC,
and `data` is the payload. A keep-alive comment is sent every 15 seconds.

**Event types.** A `type` names its `source`:

| Type | Meaning |
|---|---|
| `robi.agent.v1.turn_started` | A turn began. |
| `robi.agent.v1.message_added` | A message was appended. |
| `robi.agent.v1.message_updated` | A message changed. |
| `robi.agent.v1.message_delta` | A streaming text or reasoning delta. |
| `robi.agent.v1.tool_call_updated` | A tool call changed state. |
| `robi.agent.v1.awaiting_approval` | A turn paused for a decision. |
| `robi.agent.v1.turn_finished` | A turn ended, with an outcome. |
| `robi.session.v1.created` | A session was created. |
| `robi.session.v1.updated` | A session's metadata changed. |
| `robi.session.v1.deleted` | A session was deleted. Carries `warnings` and `kept_branch`. |
| `robi.session.v1.cleanup` | A step of a background delete or worktree removal. |
| `robi.session.v1.change_request` | A session's pull request was opened, linked, pushed to, or changed state, or its count of new review feedback changed. |
| `robi.app.v1.error` | A process-level error. |

A `session_id` filter still delivers session lifecycle events and `app.error`.
The shell subscribes with `workspace_id` and leaves transcript fetches to the
session on screen. Opening the stream resolves the workspace and publishes one
MCP status cue; it starts no index scan. A turn outcome in `data` is one
of `complete`, `paused`, `cancelled`, or `failed`.

The bus fans out per subscriber with a bounded queue of 1024. On overflow a
queued `message_delta` is dropped first, and otherwise the oldest event, so a
slow reader loses deltas rather than stalling the server. The front end
reconnects with exponential backoff.

## Where this is specified

The event envelope, the fan-out, and the shell's subscription are in
[Events and SSE](../design/shell/events-sse.md). The session lifecycle and the
error shape are in [Persistence](../design/persistence/persistence.md). The route
list is generated from the code into `openapi/openapi.json` by
`make openapi-spec`.
