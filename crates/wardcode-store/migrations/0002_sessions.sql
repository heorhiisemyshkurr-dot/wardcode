-- Session resume (2026-11-18): what a restored team needs to restart its containers.
ALTER TABLE projects ADD COLUMN language TEXT;
ALTER TABLE projects ADD COLUMN test_command TEXT;
ALTER TABLE projects ADD COLUMN test_approved INTEGER NOT NULL DEFAULT 0;
