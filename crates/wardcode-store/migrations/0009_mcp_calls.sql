-- Every call an agent made to an external MCP server (item 9).
--
-- This is the owner's audit trail. It exists because permission to use an outward
-- tool is granted once, when the server is configured, and not asked again per call
-- (owner's decision, 2026-12-02): what an agent did outside must still be readable
-- afterwards.
--
-- Deliberately NOT the `notes` table: notes are project memory and are handed to
-- every agent at the start of a run, which would both pollute that memory and let an
-- agent read its own trail.
CREATE TABLE mcp_calls (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    TEXT    NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    server     TEXT    NOT NULL,
    tool       TEXT    NOT NULL,
    role       TEXT    NOT NULL,
    arguments  TEXT    NOT NULL DEFAULT '',
    ok         INTEGER NOT NULL,
    result     TEXT    NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

CREATE INDEX mcp_calls_project ON mcp_calls (project, id);
