-- MCP access (INT-1): tokens that let an AI client (Claude, Codex) act as their owner
-- through /api/v1/mcp. Separate from personal access tokens: they are not accepted by the
-- REST API, Git or the registry, and always need an address allowlist.
CREATE TABLE mcp_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 128),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    token_prefix text NOT NULL CHECK (char_length(token_prefix) = 8),
    -- Keys of the server's permission catalogue (bigit_server mcp::tools).
    permissions text[] NOT NULL CHECK (cardinality(permissions) BETWEEN 1 AND 50),
    allowed_ips cidr[] NOT NULL CHECK (cardinality(allowed_ips) BETWEEN 1 AND 50),
    expires_at timestamptz NOT NULL,
    last_used_at timestamptz,
    last_used_ip inet,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX mcp_tokens_live ON mcp_tokens(user_id, id) WHERE revoked_at IS NULL;
CREATE TRIGGER mcp_token_live AFTER INSERT OR DELETE ON mcp_tokens
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER mcp_token_update_live AFTER UPDATE ON mcp_tokens
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name OR OLD.revoked_at IS DISTINCT FROM NEW.revoked_at
        OR OLD.permissions IS DISTINCT FROM NEW.permissions OR OLD.allowed_ips IS DISTINCT FROM NEW.allowed_ips)
    EXECUTE FUNCTION live_user_owned();
GRANT SELECT, INSERT, UPDATE, DELETE ON mcp_tokens TO bigit_app;
