-- Assigning or mentioning yourself now creates a to-do (GitLab's behaviour). Until now it
-- created nothing, so give people the to-do they miss for each open issue and merge
-- request they opened and are still assigned to.
INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
SELECT i.author_id,i.author_id,i.project_id,'issue',i.id,'assigned'
FROM issues i JOIN issue_assignees a ON a.issue_id=i.id AND a.user_id=i.author_id
JOIN users u ON u.id=i.author_id AND u.state='active' AND NOT u.is_bot
WHERE i.state='opened' AND NOT EXISTS (
    SELECT 1 FROM todos t WHERE t.target_type='issue' AND t.target_id=i.id AND t.user_id=i.author_id);
INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
SELECT m.author_id,m.author_id,m.project_id,'mr',m.id,'assigned'
FROM merge_requests m JOIN mr_assignees a ON a.mr_id=m.id AND a.user_id=m.author_id
JOIN users u ON u.id=m.author_id AND u.state='active' AND NOT u.is_bot
WHERE m.state='opened' AND NOT EXISTS (
    SELECT 1 FROM todos t WHERE t.target_type='mr' AND t.target_id=m.id AND t.user_id=m.author_id);
