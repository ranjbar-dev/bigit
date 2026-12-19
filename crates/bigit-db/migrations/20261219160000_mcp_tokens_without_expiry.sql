-- MCP tokens may be created without an expiry (NULL: valid until revoked). Still bound to
-- the address allowlist, the chosen permissions and the owner's own access.
ALTER TABLE mcp_tokens ALTER COLUMN expires_at DROP NOT NULL;
