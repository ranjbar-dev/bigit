-- A stage "passed with warnings" (GitLab): it succeeded, but a job that may fail
-- (`allow_failure`) failed in it. The pipeline already records this in
-- ci_pipelines.warnings; stages now record it too so their icon is not a plain pass.
ALTER TABLE ci_stages ADD COLUMN warnings boolean NOT NULL DEFAULT false;

UPDATE ci_stages s SET warnings = true
WHERE EXISTS (
    SELECT 1 FROM ci_jobs j
    WHERE j.stage_id = s.id AND NOT j.retried AND j.allow_failure AND j.status = 'failed'
);
