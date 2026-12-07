-- External MCP servers the owner configured (item 9, D-069).
--
-- The secret is not here: it lives in `credentials` under provider `mcp:<name>`,
-- so it is masked everywhere it is shown, like every other key.
--
-- `roles` holds the role ids the owner granted, comma separated, e.g. `boss,worker`.
-- Empty means nobody, which is the safe default for a server just added.
CREATE TABLE mcp_servers (
    name       TEXT PRIMARY KEY,
    command    TEXT    NOT NULL,
    args       TEXT    NOT NULL DEFAULT '[]',
    secret_env TEXT,
    roles      TEXT    NOT NULL DEFAULT '',
    write_ok   INTEGER NOT NULL DEFAULT 0,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);
