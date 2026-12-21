-- Project-first indexes cannot serve instance-wide status filters.
CREATE INDEX ci_pipelines_admin_status ON ci_pipelines(status, id DESC) WHERE source <> 'ai';
CREATE INDEX ci_jobs_admin_status ON ci_jobs(status, id DESC) WHERE executor_kind <> 'agent';
