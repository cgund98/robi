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
| `GET` | `/api/v1/workspaces/{id}/worktrees` | Every session worktree in the workspace with its counts and idle date, `used` and `max`, `idle_days`, the main checkout's branch, and leftover directories under `.robi/worktrees`. |
| `DELETE` | `/api/v1/workspaces/{id}/worktrees/orphans/{name}` | `204`. Removes one leftover directory and git's record of it. |
