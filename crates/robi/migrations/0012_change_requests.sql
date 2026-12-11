-- One row per change request (a pull request on GitHub) a session opened or
-- linked. A session has at most one open request; closed and merged ones stay
-- for history. The row outlives a removed worktree, and a tree made again on
-- the same branch picks it up. The design is
-- docs/src/design/workspace/change-requests.md.
CREATE TABLE change_requests (
    id              TEXT PRIMARY KEY,
    session_id      TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    forge           TEXT NOT NULL,              -- 'github'
    host            TEXT NOT NULL,              -- 'github.com', or an Enterprise host
    project         TEXT NOT NULL,              -- 'owner/repo'
    remote          TEXT NOT NULL,              -- the git remote it was pushed to
    number          INTEGER NOT NULL,
    url             TEXT NOT NULL,
    source_branch   TEXT NOT NULL,
    target_branch   TEXT NOT NULL,
    title           TEXT NOT NULL,
    state           TEXT NOT NULL,              -- 'draft' | 'open' | 'merged' | 'closed'
    last_synced_at  TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE UNIQUE INDEX change_requests_open
    ON change_requests(session_id) WHERE state IN ('draft', 'open');

CREATE INDEX change_requests_session
    ON change_requests(session_id, created_at DESC);
