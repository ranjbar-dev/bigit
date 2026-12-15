-- Changing a group's path (rename or transfer) drops the subtree's old aliases that the
-- new paths take back (A -> B -> A) before it records the new ones. The application role
-- could insert and update redirect routes but not delete them, so every group path change
-- failed with "permission denied for table redirect_routes" in production (the app role).
GRANT DELETE ON redirect_routes TO bigit_app;
