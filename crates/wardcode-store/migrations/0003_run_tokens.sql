-- /budget (2026-11-21): tokens spent per run, as reported by the provider.
ALTER TABLE runs ADD COLUMN tokens INTEGER NOT NULL DEFAULT 0;
