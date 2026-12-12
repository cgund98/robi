# Persistence

This page defines how Robi stores chat sessions and their messages, and how a
local HTTP API lists and edits chat sessions. Read it before writing code in
`crates/robi::{domain,adapters,web_api}`.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| The `MessageStore` trait, and emit-after-persist | [agent-loop.md](../core/agent-loop.md) |
| How a submitted instruction is serialized and interrupted | [chat-runtime.md](../shell/chat-runtime.md) |
| IPC between the loop and the desktop UI | [events-sse.md](../shell/events-sse.md) |
| Chat rendering | `docs/src/design/shell/chat-ui.md` |
| API keys and other settings | This page, under [Settings](#settings). They do not go in this database. A later `SettingsStore` can keep secrets in the OS keychain |
| Where the app's home directory lives | Settings use `~/.robi`. The database file stays on `ROBI_DATABASE_URL` |
| The title: naming it from the first message, and the fallback after a completed turn | [chat-runtime.md](../shell/chat-runtime.md). This page fixes that the title starts unset, and that a later write does not replace one already stored |
| The original a compressed result points at, the tool result payload, and image bytes | `~/.robi/sessions/<session_id>/blobs.redb`. [shell-output.md](../compression/shell-output.md) for a shell call. [mcp-output.md](../compression/mcp-output.md) for an MCP call. Deleting the session deletes the directory |

## Problem

A chat session has to survive a process restart, and the loop has to rebuild a
turn from the transcript alone. That transcript is a sequence of `Message`
values. The desktop shell also needs a list — title, workspace, last used —
and those fields are not methods on `MessageStore`.

The HTTP API and the loop share one database. They are different ports: the
API edits chat session metadata, and the loop appends chat messages through
`MessageStore`.

## Decision

One SQLite file, applied with `sqlx` migrations, behind three modules in
`crates/robi`. `robi-core` stays the loop. It gains no HTTP stack and no
database driver.

```mermaid
graph LR
  tauri[src-tauri]
  bin[robi-api]
  boot[bootstrap]
  web[web_api]
  domain[domain]
  adapters[adapters]
  core[robi-core]
  tauri --> boot
  bin --> boot
  boot --> web
  boot --> adapters
  web --> domain
  adapters --> domain
  domain --> core
  adapters --> core
```

- **`domain/`** holds the chat session model, `ChatSessionRepository`,
  `ChatSessionService`, the workspace model, `WorkspaceRepository`,
  `WorkspaceService`, `ChatMessageService`, `ChatRuntime`, `SettingsStore`,
  `SettingsService`, and `ServiceError`. It performs no I/O. It may use
  `SessionId`, `WorkspaceId`, and `Message` from `robi-core`. Canonicalizing a
  workspace root is I/O, so that call is a method on `WorkspaceRepository`.
- **`adapters/`** holds the pool, the migrations, `SqliteChatSessionRepository`,
  `SqliteWorkspaceRepository`, `SqliteMessageStore`, `SerializedChatRuntime`,
  and `TomlSettingsStore`.
- **`web_api/`** holds Axum routes, DTOs, and OpenAPI. A response outside 2xx is logged with its method, path, and status. `AppState` carries the
  workspace service, the chat session service, the chat message service, and
  the settings service. Handlers do not see the pool or an `Agent`.
  Blocking work — filesystem calls, synchronous SQLite, and directory walks —
  runs on Tokio's blocking pool via `spawn_blocking` (`agent::blocking::call`
  in the agent). A blocking call on an async worker stalls every other request
  on `robi-api`. New tools and routes follow the same rule.
- **`bootstrap`** (`crates/robi/src/bootstrap.rs`) is the composition root.
  It builds the factory the runtime uses, stores that factory on the runtime,
  and returns the router. `robi-api` and the Tauri process both call it.
  `export-openapi` prints the spec.

`ChatSessionRepository` is the metadata port. `SqliteMessageStore` is
`MessageStore` on the same pool. The trait keeps its two synchronous methods. Those two call `block_in_place` and `block_on` on the multi-thread
runtime. `message` is a keyed read of one row.

The process is single-user and binds a loopback address. There is no account
and no `user_id`.

### Schema

Migration `crates/robi/migrations/0001_chat_sessions.sql` creates workspaces,
chat sessions, chat messages, and file baselines. Three migrations follow it in
the same directory: `0002` adds `turn_display`, `0003` drops `plan_path`, and
`0004` adds `turn_settled`.
Tool originals and image bytes are not in this file. Their record shape is in
[shell-output.md](../compression/shell-output.md).
The four path-rule columns default to `[]`.
They store session additions. The built-in secret and `.git` patterns are
applied in code and are not written on the row.

`workspaces`:

| Column | Type | Notes |
|---|---|---|
| `id` | `TEXT PRIMARY KEY` | `WorkspaceId`, UUIDv7, minted in the adapter |
| `name` | `TEXT NOT NULL` | Final path component of `root`. The workspace dropdown shows this |
| `root` | `TEXT NOT NULL UNIQUE` | Canonical absolute directory. Opening the same directory again returns this row |
| `mcp_project_sha256` | `TEXT` | SHA-256 of `<workspace>/.robi/mcp.json` after the user enables that file. Null until then. See [mcp.md](../reach/mcp.md) |
| `created_at` | `TEXT NOT NULL` | RFC 3339 |

Index: `(created_at DESC, id DESC)`.

`chat_sessions`:

| Column | Type | Notes |
|---|---|---|
| `id` | `TEXT PRIMARY KEY` | `SessionId`, UUIDv7, minted in the adapter |
| `workspace_id` | `TEXT NOT NULL` | `WorkspaceId`. References `workspaces(id)` `ON DELETE CASCADE`. A chat session does not move workspaces |
| `title` | `TEXT` | Null until set. At most 200 characters. The model writes it from the first message the session receives, and the post-turn fallback writes it when that call failed or had no text |
| `path_allow_read` | `TEXT NOT NULL` | JSON array of regexes. `[]` on create. Appended to the empty built-in allow list. A more specific match lets that read through a deny |
| `path_allow_write` | `TEXT NOT NULL` | JSON array of regexes. `[]` on create. Appended to the empty built-in allow list. A more specific match lets that write through a deny |
| `path_deny_read` | `TEXT NOT NULL` | JSON array of regexes. `[]` on create. Appended after the built-in read denies |
| `path_deny_write` | `TEXT NOT NULL` | JSON array of regexes. `[]` on create. Appended after the built-in write denies |
| `allow_hosts` | `TEXT NOT NULL` | JSON array of hostnames. `[]` on create. `web_fetch` appends a host after the user approves that call. See [web-tools.md](../tools/web-tools.md) |
| `mcp_allows` | `TEXT NOT NULL` | JSON array of `{ "server", "tool" }`. `[]` on create. An MCP approval that allows the tool for this session appends one pair. See [mcp.md](../reach/mcp.md) |
| `mode` | `TEXT NOT NULL` | `ask`, `plan`, or `agent`. `agent` on create. Selects the tool registry and the prompt prefix |
| `model_config` | `TEXT NOT NULL` | JSON object. `{}` on create. Optional `agent`, `ask`, and `plan` objects, each with optional `model` and `reasoning_effort`. An absent key inherits that mode's setting, then the fallback setting, then the built-in model |
| `created_at` | `TEXT NOT NULL` | RFC 3339 |
| `updated_at` | `TEXT NOT NULL` | RFC 3339. Moves on a title change, a path-rule edit, a host-allow edit, or a model-config edit |
| `last_used_at` | `TEXT NOT NULL` | RFC 3339. Set at create. Moves when a chat message is appended. A title edit and an in-place transcript update leave it alone |
| `turn_display` | `TEXT NOT NULL` | `idle`, `pending`, `awaiting_approval`, or `failed`. A display summary, not a source of truth. `0` on create and written by the runtime; see below |
| `turn_settled` | `INTEGER NOT NULL` | `1` when `turn_display` is known to match the transcript. Stored by the same write as `turn_display`, from whether that display is `pending`. Scopes the startup repair |
| `sandbox_mechanism` | `TEXT` | `os`, `container`, or `microvm`. Null on a session created as Default that has not run a sandboxed command, and on every row written before `0009_session_sandbox.sql`. From the first sandboxed command it is fixed: the `sandbox_mechanism` setting and `sandbox.toml` `mechanism` no longer apply to that session. See [container-sandbox.md](../tools/container-sandbox.md) |
| `sandbox_mechanism_source` | `TEXT` | `default` or `override`. Null reads as `default`. `override` means the user chose the sandbox when the session was created, so the workspace file was skipped |
| `deleting_at` | `TEXT` | RFC 3339. Set when a delete is accepted, until the row goes. Null otherwise. A start that finds it runs the delete again. Added by `0010_session_deleting.sql` |
| `worktree_branch_source` | `TEXT NOT NULL` | `generated`, `user`, or `existing`: where the worktree's branch name came from, which decides whether robi may rename or delete it. `generated` on every row written before `0011_worktree_branch_source.sql`. See [worktrees.md](../workspace/worktrees.md#the-branch-name) |

#### change_requests

One row per pull request a session opened or linked, from
`0012_change_requests.sql`. See [change-requests.md](../workspace/change-requests.md).

| Column | Type | Notes |
|---|---|---|
| `id` | `TEXT PRIMARY KEY` | UUIDv7 |
| `session_id` | `TEXT NOT NULL` | References `chat_sessions(id)` `ON DELETE CASCADE`. The pull request stays open on the forge |
| `forge` | `TEXT NOT NULL` | `github` |
| `host` | `TEXT NOT NULL` | `github.com`, or an Enterprise host |
| `project` | `TEXT NOT NULL` | `owner/repo` |
| `remote` | `TEXT NOT NULL` | The git remote the branch was pushed to |
| `number` | `INTEGER NOT NULL` | The forge's number |
| `url` | `TEXT NOT NULL` | The web page |
| `source_branch`, `target_branch` | `TEXT NOT NULL` | As the forge reports them |
| `title` | `TEXT NOT NULL` | As the forge reports it |
| `state` | `TEXT NOT NULL` | `draft`, `open`, `merged`, or `closed` |
| `last_synced_at` | `TEXT` | RFC 3339. The last answer from the forge |
| `created_at`, `updated_at` | `TEXT NOT NULL` | RFC 3339 |

Indexes: a unique `(session_id)` where `state` is `draft` or `open`, so a session
has at most one open request, and `(session_id, created_at DESC)`.

#### change_request_feedback

What the user did with each review item, from
`0014_change_request_feedback.sql`. An item with no row, or with a row for an
older `updated_at`, counts as new. See
[change-requests.md](../workspace/change-requests.md#review-feedback).

| Column | Type | Notes |
|---|---|---|
| `change_request_id` | `TEXT NOT NULL` | References `change_requests(id)` `ON DELETE CASCADE` |
| `feedback_id` | `TEXT NOT NULL` | The forge item's id: a thread node id, `comment:<id>`, `review:<id>`, `check:<id>`, or `status:<context>` |
| `updated_at` | `TEXT NOT NULL` | The item's last change on the forge when it was handled |
| `disposition` | `TEXT NOT NULL` | `sent` or `dismissed` |
| `decided_at` | `TEXT NOT NULL` | RFC 3339 |

Primary key: `(change_request_id, feedback_id)`. Handling an item again replaces
its row.

Index: `(workspace_id, last_used_at DESC, id DESC)`.

`chat_messages` is the transcript. `SqliteMessageStore` reads and writes it.
`GET /chat_sessions/{id}/messages` reads it without taking the session actor:

| Column | Type | Notes |
|---|---|---|
| `id` | `TEXT PRIMARY KEY` | `MessageId` |
| `chat_session_id` | `TEXT NOT NULL` | References `chat_sessions(id)` `ON DELETE CASCADE` |
| `position` | `INTEGER NOT NULL` | Insertion order. UUIDv7 is not a total order within one millisecond |
| `body` | `TEXT NOT NULL` | `serde_json` of `robi_core::Message` without tool-call `result` payloads. Status, errors, and `original_id` stay here. The result is filled back from the session blob file on read |

Unique `(chat_session_id, position)`.

Compaction rewrites the transcript once, after its summary call has finished:
`MessageStore::replace_prefix` deletes the summarized prefix rows and inserts
the summary at `min(position) - 1` in a single transaction. A failure leaves the
transcript unchanged.

Image bytes, tool results, and tool originals are not SQLite rows. Each session
has `~/.robi/sessions/<session_id>/blobs.redb`. Tables inside that file:

| Table | Key | Value |
|---|---|---|
| `originals` | original id | tool call id, sha256, body, created_at |
| `originals_by_sha` | `{sha256}/{id}` | original id, so a 16-hex sha prefix still resolves |
| `results` | `{message_id}/{tool_call_id}` | the tool result JSON |
| `images` | image id | raw bytes |
| `image_types` | image id | media type |

The session file is also that session's image index. `images` and `image_types`
are keyed by image id inside `sessions/<id>/blobs.redb`, so `image id → session`
is answered by the file the bytes already sit in, and a read takes the session id
from its caller: `Message`'s `images` list, or the route's path.
`GET /chat_sessions/{id}/images/{image_id}` serves the bytes for the UI's message
bubbles, and an id belonging to another chat reads as missing. There is no DTO,
because the transcript's `images` list already carries the reference.

There used to be a shared `~/.robi/sessions/image-index.redb` holding that
mapping, because the read had no session id. It was the only `redb` file no
session owned, so no per-session lock covered it and two processes could collide
on it while either stored an image. Images attached before it was removed 404;
tool results in the same sessions are unaffected, because they are keyed inside
the session file.

`session_file_baselines` held the pre-edit body of each path a chat session had
written with the edit tools. Those tools are deleted, and migration `0005`
drops the table. Git is the undo.

Every connection sets the pragmas a local file needs: `journal_mode=WAL`
(skipped for in-memory databases, which refuse WAL), `synchronous=NORMAL`,
`foreign_keys=ON`, `temp_store=MEMORY`, `cache_size=-20000`,
`busy_timeout=10000`. `foreign_keys` is per connection; without it the cascade
does not run. A pool acquire timeout and a busy-lock timeout are logged on
their own: `sqlite pool acquire timed out` and `sqlite database lock timed out`.

Timestamps and ids are text. Queries use runtime `sqlx::query`, not the
compile-time macros.

### HTTP API

Base path `/api/v1`. One error body, `{ "error": "..." }`.

| Method | Path | Success | Failure |
|---|---|---|---|
| `GET` | `/health` | `200` `Ok` | |
| `GET` | `/workspaces` | `200` list | |
| `POST` | `/workspaces` | `201` when the root is new, `200` when that canonical directory is already stored | `400` if `root` is empty, missing, or not a directory |
| `GET` | `/workspaces/{id}` | `200` workspace | `404` if missing, `400` if `id` is not a UUID |
| `DELETE` | `/workspaces/{id}` | `204` | `404` if missing, `400` if `id` is not a UUID. Sessions and their messages go with it |
| `GET` | `/models` | `200` catalog | The tool-capable models, each `{ "id", "display_name", "context_window" }` |
| `POST` | `/chat_sessions` | `201` chat session | `400` if `workspace_id` is not a UUID, `title` is longer than 200 characters, `mode` is not `ask`, `plan`, or `agent`, `model` is unknown, `reasoning_effort` is not `low`, `medium`, or `high`, or `sandbox_mechanism` is not `default`, `os`, `container`, or `microvm`, or is `microvm` without `worktree: true`, or `branch` is set without `worktree: true` or is a name git or the branch pattern refuses. `409` if `branch` belongs to another session or is checked out. `404` if that workspace does not exist |
| `GET` | `/chat_sessions` | `200` list | `400` if `workspace_id` is present and not a UUID |
| `GET` | `/chat_sessions/{id}` | `200` chat session | `404` if missing, `400` if `id` is not a UUID |
| `PATCH` | `/chat_sessions/{id}` | `200` chat session | `404` if missing, `400` if `id` is not a UUID, `title` is invalid, a path pattern is not a regex, a host is empty or includes a scheme, port, or user info, `mode` is not `ask`, `plan`, or `agent`, `model` is unknown, or `reasoning_effort` is not `low`, `medium`, or `high` |
| `DELETE` | `/chat_sessions/{id}` | `202` | `404` if missing, `400` if `id` is not a UUID, `409` if another process holds the session. The delete runs in the background: see [worktrees.md](../workspace/worktrees.md#deleting-a-session) |

`POST /workspaces` body is `{ "root" }`. The adapter canonicalizes the path,
so a symlink and its target are one workspace. `name` is the last path
component. `GET /workspaces` orders by `created_at DESC, id DESC`.

`POST` body for a chat session is `{ "workspace_id", "title"?, "mode"?, "model_config"?, "worktree"?, "branch"?, "sandbox_mechanism"? }`. Omitted, null, and `""` are stored
as null. The model writes a title from the first message the session is sent,
and after a completed turn when that did not happen. Either write happens only
while the column is still null. A title passed on create is kept, and the model
does not replace it. Both calls are specified in
[chat-runtime.md](../shell/chat-runtime.md).
`mode` is `ask`, `plan`, or `agent`. Omitted stores `agent`.
`model_config` is `{ "agent"?, "ask"?, "plan"? }`. Each mode object is
`{ "model"?, "reasoning_effort"? }`. Omitted stores `{}`.
`model` must be a catalog id. `reasoning_effort` is `low`, `medium`, or `high`.
`worktree: false` stores a `root` worktree record before the first send, so the
session works in the workspace root even when `.robi/sandbox.toml` has a
`[worktrees]` table. `true` or omitted stores nothing and follows the table.
`PATCH` body is `{ "title"?, "path_allow_read"?, "path_allow_write"?, "path_deny_read"?, "path_deny_write"?, "allow_hosts"?, "mode"?, "model_config"? }`.
Each field is optional. An omitted field stays as stored. A present path list
replaces that list. A present `allow_hosts` replaces that list. Each entry is
a hostname with no scheme, port, or user info. Inside one mode object, an
omitted key stays, a string sets that override, and `null` clears it. An
omitted mode object stays. `updated_at` moves when any field is present.
`last_used_at` and `workspace_id` stay put. An empty body returns the session
unchanged. A body Axum cannot deserialize is rejected by Axum (422), which is
separate from a title, a pattern, or a host the service refuses. Path lists
and how tools match them are in [path-rules.md](../tools/path-rules.md). Host matching
is in [web-tools.md](../tools/web-tools.md).

`GET /chat_sessions` orders by `last_used_at DESC, id DESC`. An optional
`workspace_id` query parameter limits the list to one workspace. There is no
cursor. Startup keeps at most 50 sessions per workspace and deletes the rest,
least recently used first. A tie keeps the newer `id`. Messages, baselines,
tool originals, and plan files go with each deleted session.

DTOs use strings for ids and timestamps. The domain keeps `SessionId`,
`WorkspaceId`, and `DateTime<Utc>`. Every chat session response also carries
`has_pending_agent`. It is true while that session's actor is running, and it
is read from the runtime's in-memory slots. It is not a column. Every response
also carries `turn_display`: `idle`, `pending`, `awaiting_approval`, or
`failed`. That column is a display summary. `PATCH` cannot set it. The runtime
writes `pending` when a message or a tool decision is accepted, and writes
`idle`, `awaiting_approval`, or `failed` when the turn finishes. Startup
recomputes it from the transcript: a waiting tool call becomes
`awaiting_approval`, a stored `failed` stays when nothing is waiting, and a
leftover `pending` becomes `idle`.

That repair only reads sessions with `turn_settled = 0`. Every write to
`turn_display` stores both columns, so a finished turn settles its own row and a
turn in flight is the only thing that leaves one to repair. 0004 backfills
`turn_settled` from `turn_display` for the same reason: only a `pending` row
needed repair when the migration ran. The repair reads the transcript without
tool results, so it never opens a session's blob file.

### Chat messages and the runtime

| Method | Path | Success | Failure |
|---|---|---|---|
| `POST` | `/chat_sessions/{id}/messages` | `202` `{ "status": "accepted" }` | `400` if `id` is not a UUID or `instruction` is empty or whitespace, `404` if the chat session is missing |
| `GET` | `/chat_sessions/{id}/messages` | `200` transcript, in order | `404` if the chat session is missing, `400` if `id` is not a UUID |
| `GET` | `/chat_sessions/{id}/messages/{message_id}` | `200` one message | `404` if the chat session or the message is missing, `400` if either id is not a UUID |
| `POST` | `/chat_sessions/{id}/tool_calls/{call_id}` | `202` `{ "status": "accepted" }` | `400` if an id is not a UUID or `decision` is not `approve` or `reject`, `404` if the chat session is missing, `409` if the actor is running |
| `POST` | `/chat_sessions/{id}/stop` | `202` `{ "status": "stopped" }` | `400` if `id` is not a UUID, `404` if the chat session is missing |
| `POST` | `/chat_sessions/{id}/compact` | `202` `{ "status": "compacting" }` | `400` if `id` is not a UUID, `404` if the chat session is missing, `409` if the actor is running, the turn is awaiting approval, or nothing is compactable |

`POST` of a message body is `{ "instruction" }`. The handler returns once the
session actor has taken the instruction. `POST` of a tool call body is
`{ "decision": "approve" | "reject", "reason"?: string }`. `approve` runs the
call. `reject` refuses it; an empty reason becomes `rejected by the user`. The
actor then resumes the paused turn. `POST /chat_sessions/{id}/stop` cancels
the in-flight turn, drops any instruction that has not started, and returns
after that session's actor has exited. An idle session is the same `202`.
The actor, the factory, and the interrupt rules are in
[chat-runtime.md](../shell/chat-runtime.md).

`GET` of the list and `GET` of one message return each message's id, role,
content, tool calls, and tool-call id. When the provider reported tokens for
that turn, the message also includes `usage`: `{ "input", "output", "cached" }`.
`input` is that request's prompt size. The list calls `MessageStore::messages`.
The single-message read calls `MessageStore::message`, which loads that row
by id. Neither takes the actor lock. A message id that is absent from that
session is `404`.

`ServiceError` is `BadRequest`, `NotFound`, `Conflict`, or `Unknown`. The web
layer maps those to 400, 404, 409, and 500. A SQL failure, a failed settings
sync, or a provider error (including a failed image write) is logged with its
text and returned as `Unknown` with a fixed message, so the client never sees
driver text. Opening a workspace and creating a chat session are
logged at info with their ids. A successful settings write is logged at info
with the key and without the value.

### Settings

String settings live in memory and are read on every query. `~/.robi` is the
directory, from `HOME`. Non-secrets are `config.toml`. Secrets are
`secrets.toml`. Both are a flat table of strings. A missing file loads as
empty. The directory is created `0700`, and both files are written `0600`.
`secrets.toml` is refused when group or world can read it. A key that appears
in both files keeps the secrets copy.

`SettingsStore` is the port. `get` returns the in-memory value. `set` updates
that map, then rewrites both files, and restores the previous value when the
write fails. `TomlSettingsStore` is the first implementation. A later one can
keep secrets in the OS keychain without changing callers.

The API reads and writes only these keys. Each has a fixed secret flag. A key
that is not in this list is `400`.

| Key | Secret | Default |
|---|---|---|
| `opencode_go_api_key` | yes | None. A chat turn is `400` until this is set, when the model id carries the `ocg_` prefix |
| `anthropic_api_key` | yes | None. A chat turn is `400` until this is set, when the model id carries the `ant_` prefix |
| `deepseek_api_key` | yes | None. A chat turn is `400` until this is set, when the model id carries the `dsk_` prefix |
| `provider_opencode_go` | no | `on`, written on the first read when the key is absent. `off` leaves OpenCode Go models out of `GET /api/v1/models` and makes a turn that resolves an `ocg_` model `400` |
| `provider_anthropic` | no | `on`, written on the first read when the key is absent. `off` leaves Anthropic models out of `GET /api/v1/models` and makes a turn that resolves an `ant_` model `400` |
| `provider_deepseek` | no | `on`, written on the first read when the key is absent. `off` leaves DeepSeek models out of `GET /api/v1/models` and makes a turn that resolves a `dsk_` model `400` |
| `model` | no | `ocg_glm-5.3`, written on the first read when the key is absent. The `ocg_`/`ant_`/`dsk_` prefix selects the provider (see [providers-streaming.md](../providers/providers-streaming.md#a11--model-ids-carry-a-provider-prefix-the-prefix-resolves-the-provider)) |
| `reasoning_effort` | no | None. Optional `low`, `medium`, or `high`. Fallback when a mode has no effort |
| `model_ask`, `model_plan`, `model_agent` | no | None. Optional model id for that mode. Empty inherits `model` |
| `reasoning_effort_ask`, `reasoning_effort_plan`, `reasoning_effort_agent` | no | None. Optional effort for that mode. Empty inherits `reasoning_effort` |
| `model_review` | no | None. Optional model id for a [code review](../core/subagents.md#review). Empty inherits `model` |
| `reasoning_effort_review` | no | None. Optional effort for a code review. Empty inherits `reasoning_effort` |
| `base_url` | no | None. Optional base URL for OpenCode Go and Anthropic |
| `deepseek_base_url` | no | None. Optional DeepSeek base URL. Unset uses `https://api.deepseek.com` |
| `system_prompt` | no | None. Optional text added to the system prompt after the built-in block |
| `max_iterations` | no | `50`, written on the first read when the key is absent. Model turns in one primary-agent run, from 1 to 500. Read when the session actor starts |
| `subagent_max_iterations` | no | `50`, written on the first read when the key is absent. Model turns in one `delegate` child, from 1 to 500. Read when `delegate` starts that child |
| `subagent_timeout_seconds` | no | `120`, written on the first read when the key is absent. Seconds before an explore or general child is stopped, from 1 to 3600. A review gets this or 600, whichever is longer |
| `tool_timeout_seconds` | no | `120`, written on the first read when the key is absent. Seconds before a `shell` command is killed, from 1 to 3600 |
| `web_search_approval` | no | `on`, written on the first read when the key is absent. `off` lets `web_search` run without an approval card. See [web-tools.md](../tools/web-tools.md) |
| `web_fetch_approval` | no | `on`, written on the first read when the key is absent. `off` lets `web_fetch` run without an approval card. See [web-tools.md](../tools/web-tools.md) |
| `brave_search_api_key` | yes | None. `web_search` returns a tool error until this is set. See [web-tools.md](../tools/web-tools.md) |

A read of an absent key that has a default calls the same write as `PUT`: the
value is stored in memory and both files are rewritten, then the read returns
that value. A read of an absent key with no default returns `value: null` and
does not write a file. An empty value is rejected. `DELETE` removes a
non-secret key so the next read inherits. A secret key cannot be removed.

`SettingsModelSource` reads these keys when a session actor starts and passes
the result to `build_model`. A turn that is already running keeps its model.
The server starts without an API key: health and these routes work, and the
first chat turn fails until the key the resolved provider needs is set
(`opencode_go_api_key` for an `ocg_` model, `anthropic_api_key` for an `ant_` one, `deepseek_api_key` for a `dsk_` one).

| Method | Path | Success | Failure |
|---|---|---|---|
| `GET` | `/settings?key=` | `200` array of settings, one per repeated `key`, in request order | `400` if `key` is missing, empty, or not in the whitelist |
| `GET` | `/settings/{key}` | `200` setting | `400` if `key` is not in the whitelist |
| `PUT` | `/settings/{key}` | `204` | `400` if `key` is not in the whitelist, `value` is empty, or the secret flag does not match the key. `500` if the files could not be written |
| `DELETE` | `/settings/{key}` | `204` | `400` if `key` is not in the whitelist or the key is a secret. `500` if the files could not be written |

`PUT` body is `{ "value", "secret" }`. `GET` of a stored secret returns
`{ "key", "secret": true }` and omits `value`. `GET` of an unset key with no
default returns `{ "key", "secret", "value": null }`.

### Configuration

Read by `robi-api` and, for bind and the database URL, by the Tauri process.

| Variable | Default | Meaning |
|---|---|---|
| `ROBI_DATABASE_URL` | `sqlite://robi.db?mode=rwc` for `robi-api`. The packaged app uses `robi.db` in the app data directory when this is unset. `pnpm tauri dev` uses `dev/robi.db` there | sqlx SQLite URL |
| `ROBI_BIND` | `127.0.0.1:1431`, then the next free port through `1450` | Listen address. Must be loopback when set. `1430` stays with Vite. An explicit value is not scanned |
| `ROBI_EXTERNAL_API` | unset | `1` during `pnpm tauri dev` skips the in-process server. The webview uses the Vite proxy. A packaged build ignores it |

Provider credentials and model choices are [settings](#settings), not
environment variables. `examples/simple.rs` still reads `OPENCODE_GO_API_KEY`,
`ROBI_MODEL`, `ROBI_BASE_URL`, and `ROBI_EFFORT` for that one program.

`make api` runs the server. `make dev-api` restarts it when `crates/robi` or
`crates/robi-core` change, and needs `cargo-watch`. Swagger UI is at `/docs`.
`make openapi-spec` writes `openapi/openapi.json`. `cargo run -p robi --bin
export-openapi` prints the same document.

### Frontend client

The Solid shell talks to this API with **openapi-fetch** over types generated
from `openapi/openapi.json`. Every `fetch` aborts after 10 seconds. The event
stream is an `EventSource` and stays open.

| Piece | Location |
|---|---|
| Spec | `openapi/openapi.json` (`make openapi-spec`) |
| Generated types | `src/api/schema.d.ts` (`pnpm run generate:api`) |
| Client | `src/api/client.ts` |
| Session wrappers | `src/api/sessions.ts` |
| Workspace wrappers | `src/api/workspaces.ts` |

Web-only Vite (`pnpm dev` on `1430`) proxies `/api` to `127.0.0.1:1431`, so
`VITE_API_BASE_URL` stays empty in that mode. Run `robi-api` beside the UI.
`pnpm tauri dev` starts the API in-process and the webview asks the shell for
the bound origin before the first request. `ROBI_EXTERNAL_API=1` leaves that
origin empty, so the same Vite proxy is used. The router allows CORS from the
Vite origin and from `http://tauri.localhost`, `https://tauri.localhost`, and
`tauri://localhost`.

The shell shows one workspace at a time. The active id is
`localStorage` key `robi.activeWorkspaceId`. `/workspaces` is the list: search,
sort, create, and open. An empty list
opens that page instead of the chat. The workspace dropdown in the window bar
still switches the active workspace without leaving the chat, and its
**Manage workspaces…** item opens that page. Adding a workspace lives there, not
in the dropdown: **New workspace** opens the system folder dialog in the desktop
window, and asks for a path in a normal browser.
List and create of chat sessions use that active id. Switching workspaces
clears the open session and shows the draft composer for the newly selected
workspace. Null titles render as **New session**.

Loop events are not REST. The shell opens one `EventSource` on
`/api/v1/events/stream` through the same proxy. Envelope, fan-out, and reconnect
rules are in [events-sse.md](../shell/events-sse.md).

## Rejected alternatives

1. **JSON files, as gopi writes under `~/.gopi/`.** Rejected for the chat
   session store: a list query, a cascade delete, and a later index want one file with
   migrations. Token-usage history can share that file when it exists.
2. **A new crate for the HTTP stack.** Rejected for now. The modules are
   already shaped like a crate. Split when Tauri should stop compiling Axum
   and sqlx, or when build time says so.
3. **Chat session CRUD traits on `robi-core`.** Rejected. Core holds the four traits
   the loop calls. `ChatSessionRepository` is the API's port. `MessageStore` remains
   the loop's port over the same tables.
4. **Accounts, and a `user_id` column.** Rejected. One person, one machine.
5. **`CREATE TABLE IF NOT EXISTS` plus column backfill.** Rejected. The schema
   starts here, so a migration is the record of it.
6. **A normalized tool-call table.** Rejected for the transcript. The loop's
   `Message` value is already the document. A JSON `body` keeps approval and
   execution status in the one structure a restart reads back.
7. **Copying the first user message into the title.** Rejected. The model writes
   a short title from that message. The stored title stays null until its answer
   lands, or until create or a rename supplies one.
8. **Cursor pagination.** Rejected for this list. Add it if a workspace grows
   past what one response should carry.

## Failure modes

- A missing chat session is `404`. The message names the id and does not distinguish
  "never existed" from "deleted".
- A missing workspace is `404`. Creating a chat session for an unknown
  workspace is the same. Deleting a workspace removes its sessions and, because
  foreign keys are on, their messages. After the row is gone, derived files
  are removed: a legacy index directory under `~/.robi/index/<workspace_id>/`,
  if an older build left one. That removal is best effort: a
  failure is logged and the request still returns `204`.
- A workspace root that is empty, missing, or a file is `400` and is not written.
- A title over 200 characters is `400` and is not written. A missing title is
  null, not an empty string, so a later turn can tell that the model has not
  named the chat session yet.
- Delete removes the chat session and, because foreign keys are on, its chat
  messages.
- Deleting a session is a background job. It stops the running actor, removes
  the worktree, sandbox, and blobs, and deletes the row last, so a crash leaves
  a row marked `deleting_at` that the next start finishes. Blob removal is best
  effort: a failure is reported as a warning on `robi.session.v1.deleted` or
  logged, and the row is still deleted. Plan directories are **not**
  session data: they live in the workspace at `.robi/plans/<name>/`
  and outlive the session that wrote them.
- `last_used_at` does not move on rename. A title edit is not use.
- In-memory pools (tests) skip WAL. File pools set it. Shared-cache memory is
  how adapter tests share one database across pooled connections.
- The loop's `InMemoryStore` is what `robi-core` tests use. `robi-api` drives
  the loop through `SqliteMessageStore` on this database.
- An instruction submitted while a tool call is waiting on approval is `202`.
  Those calls are rejected, and the instruction is appended after the
  rejections.
- An empty or whitespace instruction is `400` and is not handed to the actor.

## Testing

- `WorkspaceService` tests use a fake `WorkspaceRepository`: create stores the
  directory name, a second open of the same canonical root does not insert,
  a missing path is rejected before insert, an empty root never canonicalizes,
  a duplicate insert returns the existing row, list order, delete of a
  missing id, and a fake `WorkspaceAssetCleaner` that runs for the deleted
  workspace, is skipped when the row is missing, and whose failure does not
  fail the delete.
- Workspace adapter tests use a shared-cache in-memory pool: canonical root round trip,
  one row for a repeated open and for a symlink to that directory, rejection
  of a missing path and of a file, list order, and delete cascading to
  `chat_sessions` and `chat_messages`.
- `ChatSessionService` tests use a fake `ChatSessionRepository`: create with and without
  a title, empty path lists on create, a path pattern that does not compile,
  missing get, list filter, missing update, a null title written once
  and not replaced, an empty or oversized generated title refused, delete, create against
  an unknown workspace, and a fake `SessionDataCleaner` that is called for the
  deleted session, skipped for a missing one, and whose failure does not fail
  the delete.
- Migration `0003` drops `plan_path`: a plan is a workspace file now, so a
  session no longer points at one. `FilesystemSessionData` wraps
  `SessionBlobs::remove_session`, which has its own tests over a throwaway blob
  root under the temp directory.
- `SqliteChatSessionRepository` tests use a shared-cache in-memory pool: round trip, list order,
  title update leaving `last_used_at` in place, empty path lists on create,
  a patch of one list leaving the others, a null title written once and
  not replaced, delete of a missing row,
  create when the workspace row is absent, and
  cascade from `chat_sessions` to `chat_messages`.
- `SqliteMessageStore` tests cover append order, update in place,
  `last_used_at` moving only on append, a single-message lookup, and a missing
  session.
- Runtime and instruction-service tests are in [chat-runtime.md](../shell/chat-runtime.md).
- Settings service tests reject a key outside the whitelist, an empty value,
  and a known key stored with the wrong secret flag. A read of an unset
  `model` writes `ocg_glm-5.3` through the store. A read of an unset key with no
  default returns an empty value and leaves the store unchanged. The TOML adapter tests round-trip both
  files, refuse a group-readable `secrets.toml`, and check that a failed write
  leaves the previous value in memory. `SettingsModelSource` tests check that
  a write between two builds is what the second build uses.
- `cargo test -p robi-core` does not link sqlx and does not open a socket.
