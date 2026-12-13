-- Group issue and merge request lists page by id (creation order) across the projects of
-- a group. Each visible project contributes its newest rows through an index range scan
-- (`project_id = ? AND state = ? AND id < cursor ORDER BY id DESC LIMIT n`), so a page
-- costs at most `projects x page size` index entries, however deep the cursor is.
CREATE INDEX issue_group_pages ON issues(project_id, state, id);
CREATE INDEX mr_group_pages ON merge_requests(project_id, state, id);
