-- A session being deleted. The delete runs as a background job, and this is
-- what says so after a reload, in another window, and after a restart, when the
-- job is picked up again.
--
-- `deleting_at` is RFC 3339, null on every session that is not being deleted.
--
-- `worktree_state` also gains one value, `removing`: the tree is being taken
-- off disk by a background job and the chat is kept. The column is free text,
-- so no schema change is needed for it.
ALTER TABLE chat_sessions ADD COLUMN deleting_at TEXT;
