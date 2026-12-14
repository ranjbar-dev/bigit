-- M4 follow-ups: JUnit test cases, push options on pipeline requests, the "skipped
-- pipelines count as successful" merge setting and merge request pipeline events.

-- GitLab's `allow_merge_on_skipped_pipeline`: with "Pipelines must succeed", a skipped
-- head pipeline does not block the merge.
ALTER TABLE projects
    ADD COLUMN allow_merge_on_skipped_pipeline boolean NOT NULL DEFAULT false;

-- Push options (`git push -o ci.skip`, `-o ci.variable=KEY=VALUE`). Variables are sealed
-- JSON (AD ci_pipeline_requests:variables_enc:<id>) and become run-time pipeline variables.
ALTER TABLE ci_pipeline_requests
    ADD COLUMN skip boolean NOT NULL DEFAULT false,
    ADD COLUMN variables_enc bytea;

-- Failed and errored test cases of a job's JUnit report (`ci_job_artifacts` kind 'junit',
-- whose `report` holds the totals). Passing and skipped cases are only counted. Rows die
-- with the report (expiry, erase) and with the job.
CREATE TABLE ci_test_cases (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artifact_id bigint NOT NULL REFERENCES ci_job_artifacts(id) ON DELETE CASCADE,
    job_id bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    position integer NOT NULL CHECK (position >= 0),
    status text NOT NULL CHECK (status IN ('failed','error')),
    suite text NOT NULL CHECK (octet_length(suite) <= 1024),
    name text NOT NULL CHECK (octet_length(name) <= 1024),
    classname text NOT NULL CHECK (octet_length(classname) <= 1024),
    file text CHECK (octet_length(file) <= 1024),
    execution_time double precision NOT NULL DEFAULT 0 CHECK (execution_time >= 0),
    message text CHECK (octet_length(message) <= 4096),
    system_output text CHECK (octet_length(system_output) <= 16384),
    UNIQUE (job_id, position)
);
CREATE INDEX ci_test_cases_by_artifact ON ci_test_cases(artifact_id);

-- Merge request widgets refetch when a pipeline of their head commit is created or
-- changes status: `mr:<id>:pipelines` (ids only, delivered on commit).
CREATE OR REPLACE FUNCTION realtime_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('pipeline:' || NEW.id, 'updated');
    IF TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status THEN
        PERFORM realtime_event('mr:' || m.id, 'pipelines') FROM merge_requests m
        WHERE m.source_project_id = NEW.project_id AND m.source_branch = NEW.ref
          AND m.state IN ('opened','locked') AND m.head_sha = NEW.sha;
        IF NEW.mr_id IS NOT NULL THEN
            PERFORM realtime_event('mr:' || NEW.mr_id, 'pipelines');
        END IF;
    END IF;
    RETURN NULL;
END $$;

GRANT SELECT, INSERT, UPDATE, DELETE ON ci_test_cases TO bigit_app;
