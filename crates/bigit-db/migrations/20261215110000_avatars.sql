-- Animated avatars (docs/SECURITY.md, uploads): the server's own re-encoded GIF beside the
-- PNG, which stays the still (first frame). Stored PNG avatars are unchanged.
ALTER TABLE user_avatars
    ADD COLUMN gif bytea CHECK (gif IS NULL OR octet_length(gif) BETWEEN 1 AND 2097152);
