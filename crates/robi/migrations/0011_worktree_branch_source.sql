-- Where a worktree's branch name came from.
--
-- `generated`: robi named it (`<prefix><short id>`) and renames it once from the
-- first title. `user`: the user typed it at create or renamed it; robi never
-- renames it. `existing`: the branch was there before the session (a local
-- branch, or a remote one robi made a tracking branch for); robi never renames
-- or deletes it.
ALTER TABLE chat_sessions ADD COLUMN worktree_branch_source TEXT NOT NULL DEFAULT 'generated';
