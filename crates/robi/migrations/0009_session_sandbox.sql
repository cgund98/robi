-- The sandbox a session runs in, decided once instead of on every command.
--
-- `sandbox_mechanism` is `os`, `container`, or `microvm`. It is null on a
-- session that chose Default and has not yet run a sandboxed command, and on
-- every row that predates this column; those rows count as Default and store a
-- value on their next sandboxed command. From then on the global
-- `sandbox_mechanism` setting and the workspace file's `mechanism` no longer
-- apply to that session.
--
-- `sandbox_mechanism_source` is `default` or `override`. It says whether the
-- user picked the mechanism when the session was created, which explains why
-- the workspace file was skipped. Null reads as `default`.
ALTER TABLE chat_sessions ADD COLUMN sandbox_mechanism TEXT;
ALTER TABLE chat_sessions ADD COLUMN sandbox_mechanism_source TEXT;
