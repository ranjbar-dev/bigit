-- NULL includes future resources. An empty array grants access to none.
ALTER TABLE mcp_tokens
    ADD COLUMN project_ids bigint[],
    ADD COLUMN group_ids bigint[];
