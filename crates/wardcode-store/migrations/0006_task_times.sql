-- Live Crew (D-041): when the Worker first took a task, and when it was accepted.
ALTER TABLE tasks ADD COLUMN started_at INTEGER;
ALTER TABLE tasks ADD COLUMN finished_at INTEGER;
