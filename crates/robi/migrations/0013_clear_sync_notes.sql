-- A finished sync used to leave `synced onto <branch> at <sha7>` in
-- `worktree_message`, shown above the composer until the next send. The shell
-- now shows that result as a passing notice and the row keeps none, so clear
-- the notes rows still hold.
UPDATE chat_sessions
SET worktree_message = NULL
WHERE worktree_message LIKE 'synced onto %';
