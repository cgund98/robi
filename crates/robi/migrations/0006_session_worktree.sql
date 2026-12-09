-- A workspace can give each chat session its own git worktree. These columns
-- are null on every row that does not have one, so an existing database reads
-- exactly as before: the session works in the workspace root.
--
-- `worktree_state` is one of `preparing`, `awaiting_setup`, `ready`,
-- `setup_failed`, `removed`, or `root`. `root` records a workspace that cannot
-- have worktrees at all (not a git repository, a subdirectory, submodules), so
-- the harness does not retry on every turn.
ALTER TABLE chat_sessions ADD COLUMN worktree_path TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_branch TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_base TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_base_ref TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_state TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_setup_phase TEXT;
