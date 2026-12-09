-- What a session's worktree setup has to tell the user, and when its current
-- step started.
--
-- `worktree_message` means one thing per state: the failure text for
-- `setup_failed`, the reason a workspace cannot hold worktrees for `root`, and a
-- note about a skipped step for `ready`. Null otherwise.
--
-- `worktree_phase_started_at` is when the current setup phase began, so a front
-- end that reloads mid-setup still shows how long it has run. Null when no phase
-- is set.
ALTER TABLE chat_sessions ADD COLUMN worktree_message TEXT;
ALTER TABLE chat_sessions ADD COLUMN worktree_phase_started_at TEXT;
