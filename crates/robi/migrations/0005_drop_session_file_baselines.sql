-- S1/S2: the edit tools and the review routes are deleted, and they were the
-- only writer and reader of pre-edit baselines. `git diff` is the review path.
DROP TABLE session_file_baselines;
