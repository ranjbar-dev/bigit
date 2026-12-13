CREATE INDEX password_resets_pending ON password_resets(user_id) WHERE used_at IS NULL;
CREATE INDEX users_active_id ON users(id) WHERE state='active';
CREATE INDEX namespace_owners ON namespaces(owner_user_id) WHERE owner_user_id IS NOT NULL;
