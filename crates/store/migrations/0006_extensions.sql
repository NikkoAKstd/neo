-- Skills and MCP servers: operator overrides of the configured defaults, the
-- discovered MCP tool cache, and the MCP tools frozen into each session.

-- One row per skill or MCP server the operator switched explicitly; no row
-- means "the configuration default applies".
CREATE TABLE extension_state (
    kind       TEXT NOT NULL CHECK (kind IN ('skill', 'mcp')),
    name       TEXT NOT NULL,
    enabled    INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (kind, name)
);

-- Tools discovered on an MCP server, valid while `config_hash` matches the
-- server's current configuration.
CREATE TABLE mcp_tool_cache (
    server        TEXT PRIMARY KEY NOT NULL,
    config_hash   TEXT NOT NULL,
    tools_json    TEXT NOT NULL,
    discovered_at INTEGER NOT NULL
);

-- MCP tools frozen at session creation (a JSON array), like `tools_json`.
ALTER TABLE sessions ADD COLUMN mcp_tools_json TEXT NOT NULL DEFAULT '[]';
