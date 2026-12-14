-- Live pages: coarse "something changed" events for every page that shows server state
-- (API.md "Event stream", ARCHITECTURE.md §8). Triggers publish
-- `<scope>:<id>:<family>[:<gate kind>:<gate id>]` on the existing `bigit_events` channel:
--   scope  project | group | user | instance (id 0)
--   family root (the project, group or user itself: settings, members, labels, lists of
--          own projects and groups) or a feature list: repository, issues, merge_requests,
--          pipelines, releases, wiki, snippets, registry, packages, webhooks, mirrors,
--          import, ai_tasks, runners, settings, admin, explore
--   gate   an item a receiver must also be able to read (a confidential issue, an AI
--          pipeline…); the event itself never names it.
-- Payloads carry ids only and pg_notify delivers them on commit; identical payloads of one
-- transaction are sent once (a push that moves 50 refs is one event). Every writer goes
-- through these triggers, the server and the worker alike. The server checks who may
-- receive each event with `live_visible` and `live_gate`, the same rules as the read
-- endpoints, so a subscriber who loses access stops receiving events.

CREATE FUNCTION live_publish(scope text, target bigint, family text, gate text DEFAULT NULL)
RETURNS void LANGUAGE sql VOLATILE AS $$
    SELECT pg_notify('bigit_events', scope || ':' || target || ':' || family || coalesce(':' || gate, ''))
$$;

-- The groups of a namespace and its ancestors.
CREATE FUNCTION live_groups(ns bigint, family text, gate text DEFAULT NULL) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_publish('group', g, family, gate) FROM unnest(ancestor_group_ids(ns)) AS g;
END $$;

-- A project's family and the same family of every group above it (group lists).
CREATE FUNCTION live_project_and_groups(project bigint, family text, gate text DEFAULT NULL)
RETURNS void LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_publish('project', project, family, gate);
    PERFORM live_groups(p.namespace_id, family, gate) FROM projects p WHERE p.id = project;
END $$;

-- Dashboards ("Your projects", "Your groups") of everyone with a direct grant on a
-- namespace, its ancestors or a project in it. Bounded: dashboards also refetch when the
-- tab becomes visible again.
CREATE FUNCTION live_members(ns bigint, project bigint) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_publish('user', u.user_id, 'root') FROM (
        SELECT DISTINCT m.user_id FROM members m
        WHERE (m.source_type = 'group' AND m.source_id = ANY(ancestor_group_ids(ns)))
           OR (m.source_type = 'project' AND m.source_id = project)
        LIMIT 2000
    ) u;
END $$;

-- Who may receive an event of a family (mirrors the read endpoints; hidden is refused
-- exactly like missing). Instance administrators get no implicit project access.
CREATE FUNCTION live_visible(viewer bigint, scope text, target bigint, family text) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM users u WHERE u.id = viewer AND u.state = 'active') AND CASE scope
    WHEN 'project' THEN coalesce((
        SELECT CASE family
            WHEN 'root' THEN l.level >= 10 OR p.visibility = 'internal'
            WHEN 'repository' THEN l.level >= 20 OR p.visibility = 'internal'
            WHEN 'releases' THEN l.level >= 20 OR p.visibility = 'internal'
            WHEN 'import' THEN l.level >= 20 OR p.visibility = 'internal'
            WHEN 'issues' THEN (l.level >= 10 OR p.visibility = 'internal') AND p.issues_enabled
            WHEN 'wiki' THEN (l.level >= 10 OR p.visibility = 'internal') AND p.wiki_enabled
            WHEN 'snippets' THEN (l.level >= 10 OR p.visibility = 'internal') AND p.snippets_enabled
            WHEN 'merge_requests' THEN (l.level >= 20 OR p.visibility = 'internal') AND p.mrs_enabled
            WHEN 'pipelines' THEN (l.level >= 20 OR p.visibility = 'internal') AND p.ci_enabled
            WHEN 'registry' THEN (l.level >= 20 OR p.visibility = 'internal') AND p.registry_enabled
            WHEN 'packages' THEN (l.level >= 20 OR p.visibility = 'internal') AND p.packages_enabled
            WHEN 'ai_tasks' THEN l.level >= 20
            WHEN 'runners' THEN l.level >= 40 AND p.ci_enabled
            WHEN 'webhooks' THEN l.level >= 40
            WHEN 'mirrors' THEN l.level >= 40
            WHEN 'settings' THEN l.level >= 40
            ELSE false END
        FROM projects p CROSS JOIN LATERAL (SELECT effective_level(viewer, p.namespace_id, p.id) AS level) l
        WHERE p.id = target AND p.deleted_at IS NULL), false)
    WHEN 'group' THEN coalesce((
        SELECT CASE family
            WHEN 'root' THEN l.level >= 10
            WHEN 'issues' THEN l.level >= 10
            WHEN 'merge_requests' THEN l.level >= 10
            WHEN 'registry' THEN l.level >= 10
            WHEN 'settings' THEN l.level >= 40
            WHEN 'runners' THEN l.level >= 50
            WHEN 'webhooks' THEN l.level >= 50
            ELSE false END
        FROM groups g CROSS JOIN LATERAL (SELECT effective_level(viewer, g.namespace_id, NULL) AS level) l
        WHERE g.id = target AND g.deleted_at IS NULL), false)
    WHEN 'user' THEN family = 'root' AND viewer = target
    WHEN 'instance' THEN CASE family
        WHEN 'explore' THEN true
        WHEN 'admin' THEN EXISTS (SELECT 1 FROM users u WHERE u.id = viewer AND u.is_admin)
        -- Instance runners are listed to administrators and on every runners page a
        -- project Maintainer or group Owner can open.
        WHEN 'runners' THEN EXISTS (SELECT 1 FROM users u WHERE u.id = viewer AND u.is_admin)
            OR EXISTS (SELECT 1 FROM members m WHERE m.user_id = viewer AND m.access_level >= 40
                       AND (m.expires_at IS NULL OR m.expires_at > now()))
        ELSE false END
    ELSE false END
$$;

-- The item behind a gated event must be readable too.
CREATE FUNCTION live_gate(viewer bigint, kind text, target bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE kind
        WHEN 'issue' THEN issue_visible(viewer, target)
        WHEN 'mr' THEN mr_visible(viewer, target)
        WHEN 'ai_task' THEN ai_task_visible(viewer, target)
        WHEN 'snippet' THEN snippet_visible(viewer, target)
        ELSE false END
$$;

-- ---------------------------------------------------------------------------------------
-- Repository: every ref change (push over HTTP or SSH, web editor, merge, branch and tag
-- API, mirror, import) is recorded by `bigit_db::git::pushed` as a `push` event.
CREATE FUNCTION live_push() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish('project', NEW.project_id, 'repository');
    RETURN NULL;
END $$;
CREATE TRIGGER push_live AFTER INSERT ON events
    FOR EACH ROW WHEN (NEW.action = 'push' AND NEW.project_id IS NOT NULL) EXECUTE FUNCTION live_push();

-- Projects: the project, its default branch, the lists that show it.
CREATE FUNCTION live_project() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE p projects; listed boolean;
BEGIN
    IF TG_OP = 'DELETE' THEN p := OLD; ELSE p := NEW; END IF;
    PERFORM live_publish('project', p.id, 'root');
    listed := TG_OP <> 'UPDATE' OR OLD.name IS DISTINCT FROM NEW.name
        OR OLD.full_path IS DISTINCT FROM NEW.full_path OR OLD.visibility IS DISTINCT FROM NEW.visibility
        OR OLD.archived_at IS DISTINCT FROM NEW.archived_at OR OLD.deleted_at IS DISTINCT FROM NEW.deleted_at
        OR OLD.namespace_id IS DISTINCT FROM NEW.namespace_id OR OLD.description IS DISTINCT FROM NEW.description;
    IF TG_OP = 'UPDATE' AND OLD.default_branch IS DISTINCT FROM NEW.default_branch THEN
        PERFORM live_publish('project', p.id, 'repository');
    END IF;
    IF listed THEN
        PERFORM live_groups(p.namespace_id, 'root');
        PERFORM live_members(p.namespace_id, p.id);
        IF TG_OP = 'UPDATE' AND OLD.namespace_id IS DISTINCT FROM NEW.namespace_id THEN
            PERFORM live_groups(OLD.namespace_id, 'root');
            PERFORM live_members(OLD.namespace_id, p.id);
        END IF;
        PERFORM live_publish('instance', 0, 'admin');
        IF p.visibility = 'internal' OR (TG_OP = 'UPDATE' AND OLD.visibility = 'internal') THEN
            PERFORM live_publish('instance', 0, 'explore');
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER project_live AFTER INSERT OR DELETE ON projects
    FOR EACH ROW EXECUTE FUNCTION live_project();
CREATE TRIGGER project_update_live AFTER UPDATE ON projects
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_project();

-- Groups: the group, its parent's subgroup list, dashboards and admin lists.
CREATE FUNCTION live_group() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE g groups; ns namespaces;
BEGIN
    IF TG_OP = 'DELETE' THEN g := OLD; ELSE g := NEW; END IF;
    PERFORM live_publish('group', g.id, 'root');
    SELECT * INTO ns FROM namespaces WHERE id = g.namespace_id;
    IF ns.parent_id IS NOT NULL THEN
        PERFORM live_groups(ns.parent_id, 'root');
    END IF;
    PERFORM live_members(g.namespace_id, NULL);
    PERFORM live_publish('instance', 0, 'admin');
    IF g.visibility = 'internal' OR (TG_OP = 'UPDATE' AND OLD.visibility = 'internal') THEN
        PERFORM live_publish('instance', 0, 'explore');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER group_live AFTER INSERT OR DELETE ON groups
    FOR EACH ROW EXECUTE FUNCTION live_group();
CREATE TRIGGER group_update_live AFTER UPDATE ON groups
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_group();

-- Renames and transfers of a group namespace.
CREATE FUNCTION live_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish('group', g.id, 'root') FROM groups g WHERE g.namespace_id = NEW.id;
    PERFORM live_groups(NEW.parent_id, 'root') WHERE NEW.parent_id IS NOT NULL;
    PERFORM live_groups(OLD.parent_id, 'root')
        WHERE OLD.parent_id IS NOT NULL AND OLD.parent_id IS DISTINCT FROM NEW.parent_id;
    PERFORM live_members(NEW.id, NULL);
    PERFORM live_publish('instance', 0, 'admin');
    RETURN NULL;
END $$;
CREATE TRIGGER namespace_live AFTER UPDATE OF path, full_path, parent_id ON namespaces
    FOR EACH ROW WHEN (NEW.kind = 'group' AND (OLD.full_path IS DISTINCT FROM NEW.full_path
        OR OLD.parent_id IS DISTINCT FROM NEW.parent_id)) EXECUTE FUNCTION live_namespace();

-- Members: the member list, and the member's own dashboards.
CREATE FUNCTION live_member() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE m members;
BEGIN
    IF TG_OP = 'DELETE' THEN m := OLD; ELSE m := NEW; END IF;
    PERFORM live_publish(m.source_type, m.source_id, 'root');
    PERFORM live_publish('user', m.user_id, 'root');
    RETURN NULL;
END $$;
CREATE TRIGGER member_live AFTER INSERT OR DELETE ON members
    FOR EACH ROW EXECUTE FUNCTION live_member();
CREATE TRIGGER member_update_live AFTER UPDATE ON members
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_member();

-- Labels and milestones belong to the project or group pages (root).
CREATE FUNCTION live_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE project bigint; grp bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN
        project := OLD.project_id; grp := OLD.group_id;
    ELSE
        project := NEW.project_id; grp := NEW.group_id;
    END IF;
    IF project IS NOT NULL THEN
        PERFORM live_publish('project', project, 'root');
    END IF;
    IF grp IS NOT NULL THEN
        PERFORM live_publish('group', grp, 'root');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER label_live AFTER INSERT OR UPDATE OR DELETE ON labels
    FOR EACH ROW EXECUTE FUNCTION live_owned();
CREATE TRIGGER milestone_live AFTER INSERT OR UPDATE OR DELETE ON milestones
    FOR EACH ROW EXECUTE FUNCTION live_owned();

-- Issues: project and group lists. A confidential issue gates the event on reading that
-- issue, so viewers who cannot see it learn nothing; an issue that was public before the
-- change is announced to everyone who could see it.
CREATE FUNCTION live_issue_changed(issue bigint, project bigint, confidential boolean) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_project_and_groups(project, 'issues',
        CASE WHEN confidential THEN 'issue:' || issue END);
END $$;
CREATE FUNCTION live_issue() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- Nobody can read a deleted issue: announce public ones only.
        IF NOT OLD.confidential THEN
            PERFORM live_issue_changed(OLD.id, OLD.project_id, false);
        END IF;
    ELSIF TG_OP = 'INSERT' THEN
        PERFORM live_issue_changed(NEW.id, NEW.project_id, NEW.confidential);
    ELSE
        PERFORM live_issue_changed(NEW.id, NEW.project_id, OLD.confidential AND NEW.confidential);
        IF OLD.project_id IS DISTINCT FROM NEW.project_id THEN
            PERFORM live_issue_changed(NEW.id, OLD.project_id, OLD.confidential AND NEW.confidential);
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER issue_live AFTER INSERT OR DELETE ON issues
    FOR EACH ROW EXECUTE FUNCTION live_issue();
-- Board rebalancing moves only positions: boards have their own topic.
CREATE TRIGGER issue_update_live AFTER UPDATE ON issues
    FOR EACH ROW WHEN (OLD.title IS DISTINCT FROM NEW.title OR OLD.state IS DISTINCT FROM NEW.state
        OR OLD.confidential IS DISTINCT FROM NEW.confidential OR OLD.milestone_id IS DISTINCT FROM NEW.milestone_id
        OR OLD.due_date IS DISTINCT FROM NEW.due_date OR OLD.updated_at IS DISTINCT FROM NEW.updated_at
        OR OLD.project_id IS DISTINCT FROM NEW.project_id OR OLD.author_id IS DISTINCT FROM NEW.author_id)
    EXECUTE FUNCTION live_issue();

-- Merge requests: target and source project lists, group lists.
CREATE FUNCTION live_mr_changed(mr bigint, deleted boolean) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_project_and_groups(m.project_id, 'merge_requests', 'mr:' || mr)
        FROM merge_requests m WHERE m.id = mr AND NOT deleted;
    PERFORM live_publish('project', m.source_project_id, 'merge_requests', 'mr:' || mr)
        FROM merge_requests m WHERE m.id = mr AND m.source_project_id <> m.project_id AND NOT deleted;
END $$;
CREATE FUNCTION live_mr() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- Gone, so nobody can read it any more: the project list (same rule) only.
        PERFORM live_publish('project', OLD.project_id, 'merge_requests');
    ELSE
        PERFORM live_mr_changed(NEW.id, false);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER mr_live AFTER INSERT OR DELETE ON merge_requests
    FOR EACH ROW EXECUTE FUNCTION live_mr();
CREATE TRIGGER mr_update_live AFTER UPDATE ON merge_requests
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_mr();

-- Assignees, reviewers and labels change list rows.
CREATE FUNCTION live_issue_link() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE target bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN target := OLD.issue_id; ELSE target := NEW.issue_id; END IF;
    PERFORM live_issue_changed(i.id, i.project_id, i.confidential) FROM issues i WHERE i.id = target;
    RETURN NULL;
END $$;
CREATE TRIGGER issue_assignee_live AFTER INSERT OR DELETE ON issue_assignees
    FOR EACH ROW EXECUTE FUNCTION live_issue_link();
CREATE FUNCTION live_mr_link() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM live_mr_changed(OLD.mr_id, false);
    ELSE
        PERFORM live_mr_changed(NEW.mr_id, false);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER mr_assignee_live AFTER INSERT OR DELETE ON mr_assignees
    FOR EACH ROW EXECUTE FUNCTION live_mr_link();
CREATE TRIGGER mr_reviewer_live AFTER INSERT OR UPDATE OR DELETE ON mr_reviewers
    FOR EACH ROW EXECUTE FUNCTION live_mr_link();
CREATE FUNCTION live_label_link() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE l labels_links;
BEGIN
    IF TG_OP = 'DELETE' THEN l := OLD; ELSE l := NEW; END IF;
    IF l.target_type = 'issue' THEN
        PERFORM live_issue_changed(i.id, i.project_id, i.confidential) FROM issues i WHERE i.id = l.target_id;
    ELSIF l.target_type = 'mr' THEN
        PERFORM live_mr_changed(l.target_id, false);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER label_link_live AFTER INSERT OR DELETE ON labels_links
    FOR EACH ROW EXECUTE FUNCTION live_label_link();

-- Boards: the project's or group's board list (each board has its own `board:` topic).
CREATE FUNCTION live_board() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE b boards;
BEGIN
    IF TG_OP = 'DELETE' THEN b := OLD; ELSE b := NEW; END IF;
    IF b.project_id IS NOT NULL THEN
        PERFORM live_publish('project', b.project_id, 'issues');
    ELSE
        PERFORM live_publish('group', b.group_id, 'issues');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER board_live AFTER INSERT OR UPDATE OR DELETE ON boards
    FOR EACH ROW EXECUTE FUNCTION live_board();

-- ---------------------------------------------------------------------------------------
-- CI: pipeline and job lists (`project:<id>:pipelines`, read like `ci_project_visible`).
-- AI pipelines are not listed there (their task pages follow `pipeline:<id>`), so they
-- publish nothing here.
--
-- This replaces the project-list publish `20261214100000_gaps.sql` added to
-- `realtime_pipeline()`: that function goes back to the per-pipeline topic only, so one
-- pipeline change is one list event.
CREATE OR REPLACE FUNCTION realtime_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('pipeline:' || NEW.id, 'updated');
    RETURN NULL;
END $$;

CREATE FUNCTION live_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.source <> 'ai' THEN
        PERFORM live_publish('project', NEW.project_id, 'pipelines');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER pipeline_live AFTER INSERT ON ci_pipelines
    FOR EACH ROW EXECUTE FUNCTION live_pipeline();
CREATE TRIGGER pipeline_update_live AFTER UPDATE ON ci_pipelines
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.started_at IS DISTINCT FROM NEW.started_at
        OR OLD.finished_at IS DISTINCT FROM NEW.finished_at OR OLD.yaml_errors IS DISTINCT FROM NEW.yaml_errors)
    EXECUTE FUNCTION live_pipeline();
CREATE FUNCTION live_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM ci_pipelines p WHERE p.id = NEW.pipeline_id AND p.source = 'ai') THEN
        PERFORM live_publish('project', NEW.project_id, 'pipelines');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER job_live AFTER INSERT ON ci_jobs
    FOR EACH ROW EXECUTE FUNCTION live_job();
CREATE TRIGGER job_update_live AFTER UPDATE ON ci_jobs
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.retried IS DISTINCT FROM NEW.retried
        OR OLD.erased_at IS DISTINCT FROM NEW.erased_at OR OLD.runner_id IS DISTINCT FROM NEW.runner_id)
    EXECUTE FUNCTION live_job();
-- External commit statuses appear with the commit's pipelines.
CREATE FUNCTION live_commit_status() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish('project', NEW.project_id, 'pipelines');
    RETURN NULL;
END $$;
CREATE TRIGGER commit_status_live AFTER INSERT OR UPDATE ON commit_statuses
    FOR EACH ROW EXECUTE FUNCTION live_commit_status();
-- Schedules (Reporter+ read them).
CREATE FUNCTION live_project_family() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE project bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN project := OLD.project_id; ELSE project := NEW.project_id; END IF;
    IF project IS NOT NULL THEN
        PERFORM live_publish('project', project, TG_ARGV[0]);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER schedule_live AFTER INSERT OR UPDATE OR DELETE ON ci_pipeline_schedules
    FOR EACH ROW EXECUTE FUNCTION live_project_family('pipelines');
CREATE TRIGGER trigger_token_live AFTER INSERT OR DELETE ON ci_trigger_tokens
    FOR EACH ROW EXECUTE FUNCTION live_project_family('settings');
CREATE TRIGGER trigger_token_update_live AFTER UPDATE ON ci_trigger_tokens
    FOR EACH ROW WHEN (OLD.description IS DISTINCT FROM NEW.description OR OLD.owner_id IS DISTINCT FROM NEW.owner_id)
    EXECUTE FUNCTION live_project_family('settings');
CREATE TRIGGER protected_ref_live AFTER INSERT OR UPDATE OR DELETE ON protected_refs
    FOR EACH ROW EXECUTE FUNCTION live_project_family('settings');
CREATE TRIGGER protected_ref_repository_live AFTER INSERT OR UPDATE OR DELETE ON protected_refs
    FOR EACH ROW EXECUTE FUNCTION live_project_family('repository');

-- Variables of a project or group (Maintainer+).
CREATE FUNCTION live_scoped() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE kind text; target bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN kind := OLD.scope_type; target := OLD.scope_id;
    ELSE kind := NEW.scope_type; target := NEW.scope_id; END IF;
    IF kind IN ('project', 'group') AND target IS NOT NULL THEN
        PERFORM live_publish(kind, target, TG_ARGV[0]);
    ELSIF kind = 'instance' THEN
        PERFORM live_publish('instance', 0, 'admin');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER variable_live AFTER INSERT OR UPDATE OR DELETE ON ci_variables
    FOR EACH ROW EXECUTE FUNCTION live_scoped('settings');
CREATE TRIGGER webhook_live AFTER INSERT OR UPDATE OR DELETE ON webhooks
    FOR EACH ROW EXECUTE FUNCTION live_scoped('webhooks');
CREATE TRIGGER registration_token_live AFTER INSERT OR UPDATE OR DELETE ON ci_runner_registration_tokens
    FOR EACH ROW EXECUTE FUNCTION live_scoped('runners');

-- Runners: where they are listed. "Last contact" moves on every poll, so contact
-- publishes at most once a minute per runner (and when it comes online); going offline
-- after two hours without contact is time-based and has no event (the runner pages keep
-- a slow refresh for it).
CREATE FUNCTION live_runner_lists(runner bigint, kind text) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF kind = 'instance' THEN
        PERFORM live_publish('instance', 0, 'runners');
        RETURN;
    END IF;
    PERFORM live_publish('project', s.project_id, 'runners')
        FROM ci_runner_scopes s WHERE s.runner_id = runner AND s.project_id IS NOT NULL;
    PERFORM live_publish('group', s.group_id, 'runners')
        FROM ci_runner_scopes s WHERE s.runner_id = runner AND s.group_id IS NOT NULL;
    -- Project runner pages also list the runners of their groups.
    PERFORM live_publish('project', p, 'runners') FROM (
        SELECT DISTINCT unnest(namespace_tree_project_ids(g.namespace_id)) AS p
        FROM ci_runner_scopes s JOIN groups g ON g.id = s.group_id
        WHERE s.runner_id = runner LIMIT 5000) t;
    PERFORM live_publish('instance', 0, 'admin');
END $$;
CREATE FUNCTION live_runner() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.runner_type = 'instance' THEN
            PERFORM live_publish('instance', 0, 'runners');
        END IF;
        PERFORM live_publish('instance', 0, 'admin');
    ELSE
        PERFORM live_runner_lists(NEW.id, NEW.runner_type);
        IF NEW.runner_type = 'instance' THEN
            PERFORM live_publish('instance', 0, 'admin');
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER runner_live AFTER INSERT OR DELETE ON ci_runners
    FOR EACH ROW EXECUTE FUNCTION live_runner();
CREATE TRIGGER runner_update_live AFTER UPDATE ON ci_runners
    FOR EACH ROW WHEN (
        (OLD.contacted_at IS NULL) <> (NEW.contacted_at IS NULL)
        OR date_trunc('minute', OLD.contacted_at) IS DISTINCT FROM date_trunc('minute', NEW.contacted_at)
        OR OLD.description IS DISTINCT FROM NEW.description OR OLD.tags IS DISTINCT FROM NEW.tags
        OR OLD.paused IS DISTINCT FROM NEW.paused OR OLD.locked IS DISTINCT FROM NEW.locked
        OR OLD.run_untagged IS DISTINCT FROM NEW.run_untagged OR OLD.protected_only IS DISTINCT FROM NEW.protected_only
        OR OLD.max_concurrent IS DISTINCT FROM NEW.max_concurrent OR OLD.maximum_timeout_s IS DISTINCT FROM NEW.maximum_timeout_s
        OR OLD.version IS DISTINCT FROM NEW.version OR OLD.executors IS DISTINCT FROM NEW.executors)
    EXECUTE FUNCTION live_runner();
-- Scope rows: publish to the scope that gained or lost the runner (a deleted runner's
-- scopes are deleted with it).
CREATE FUNCTION live_runner_scope() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE s ci_runner_scopes;
BEGIN
    IF TG_OP = 'DELETE' THEN s := OLD; ELSE s := NEW; END IF;
    IF s.project_id IS NOT NULL THEN
        PERFORM live_publish('project', s.project_id, 'runners');
    ELSE
        PERFORM live_publish('group', s.group_id, 'runners');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER runner_scope_live AFTER INSERT OR DELETE ON ci_runner_scopes
    FOR EACH ROW EXECUTE FUNCTION live_runner_scope();

-- ---------------------------------------------------------------------------------------
-- Container registry: repositories, tags, scans and signatures (project and group pages).
CREATE FUNCTION live_registry_repository(repository bigint) RETURNS void
LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    PERFORM live_project_and_groups(r.project_id, 'registry')
        FROM registry_repositories r WHERE r.id = repository;
END $$;
CREATE FUNCTION live_registry() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM live_registry_repository(OLD.repository_id);
    ELSE
        PERFORM live_registry_repository(NEW.repository_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER registry_tag_live AFTER INSERT OR DELETE ON registry_tags
    FOR EACH ROW EXECUTE FUNCTION live_registry();
CREATE TRIGGER registry_tag_update_live AFTER UPDATE ON registry_tags
    FOR EACH ROW WHEN (OLD.manifest_digest IS DISTINCT FROM NEW.manifest_digest OR OLD.name IS DISTINCT FROM NEW.name)
    EXECUTE FUNCTION live_registry();
CREATE TRIGGER image_scan_live AFTER INSERT OR DELETE ON image_scans
    FOR EACH ROW EXECUTE FUNCTION live_registry();
CREATE TRIGGER image_scan_update_live AFTER UPDATE ON image_scans
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.scanned_at IS DISTINCT FROM NEW.scanned_at)
    EXECUTE FUNCTION live_registry();
CREATE TRIGGER image_signature_live AFTER INSERT OR UPDATE OR DELETE ON image_signatures
    FOR EACH ROW EXECUTE FUNCTION live_registry();
-- A manifest's signature check finished or must run again ("pending" in the tag lists).
CREATE TRIGGER registry_manifest_live AFTER UPDATE ON registry_manifests
    FOR EACH ROW WHEN ((OLD.signatures_checked_at IS NULL) <> (NEW.signatures_checked_at IS NULL))
    EXECUTE FUNCTION live_registry();
CREATE FUNCTION live_registry_root() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM live_project_and_groups(OLD.project_id, 'registry');
    ELSE
        PERFORM live_project_and_groups(NEW.project_id, 'registry');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER registry_repository_live AFTER INSERT OR DELETE ON registry_repositories
    FOR EACH ROW EXECUTE FUNCTION live_registry_root();
CREATE TRIGGER registry_cleanup_live AFTER INSERT OR UPDATE OR DELETE ON registry_cleanup_policies
    FOR EACH ROW EXECUTE FUNCTION live_project_family('registry');
CREATE FUNCTION live_signing_key() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE k trusted_signing_keys;
BEGIN
    IF TG_OP = 'DELETE' THEN k := OLD; ELSE k := NEW; END IF;
    IF k.project_id IS NOT NULL THEN
        PERFORM live_publish('project', k.project_id, 'registry');
    ELSIF k.group_id IS NOT NULL THEN
        PERFORM live_publish('group', k.group_id, 'registry');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER signing_key_live AFTER INSERT OR UPDATE OR DELETE ON trusted_signing_keys
    FOR EACH ROW EXECUTE FUNCTION live_signing_key();

-- Packages.
CREATE TRIGGER package_live AFTER INSERT OR UPDATE OR DELETE ON packages
    FOR EACH ROW EXECUTE FUNCTION live_project_family('packages');
CREATE TRIGGER package_file_live AFTER INSERT OR DELETE ON package_files
    FOR EACH ROW EXECUTE FUNCTION live_project_family('packages');
CREATE TRIGGER package_tag_live AFTER INSERT OR UPDATE OR DELETE ON package_tags
    FOR EACH ROW EXECUTE FUNCTION live_project_family('packages');

-- Webhook delivery log (Maintainer+; group hooks Owner+).
CREATE FUNCTION live_delivery() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish(h.scope_type, h.scope_id, 'webhooks')
        FROM webhooks h WHERE h.id = NEW.webhook_id AND h.scope_type IN ('project', 'group');
    RETURN NULL;
END $$;
CREATE TRIGGER delivery_live AFTER INSERT ON webhook_deliveries
    FOR EACH ROW EXECUTE FUNCTION live_delivery();
CREATE TRIGGER delivery_update_live AFTER UPDATE ON webhook_deliveries
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.attempt IS DISTINCT FROM NEW.attempt)
    EXECUTE FUNCTION live_delivery();

-- Mirrors and imports (status pages).
CREATE TRIGGER mirror_live AFTER INSERT OR DELETE ON mirrors
    FOR EACH ROW EXECUTE FUNCTION live_project_family('mirrors');
CREATE TRIGGER mirror_update_live AFTER UPDATE ON mirrors
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_project_family('mirrors');
CREATE TRIGGER import_live AFTER INSERT OR DELETE ON imports
    FOR EACH ROW EXECUTE FUNCTION live_project_family('import');
CREATE TRIGGER import_update_live AFTER UPDATE ON imports
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.stage IS DISTINCT FROM NEW.stage
        OR OLD.stats IS DISTINCT FROM NEW.stats OR OLD.error IS DISTINCT FROM NEW.error)
    EXECUTE FUNCTION live_project_family('import');

-- Releases.
CREATE TRIGGER release_live AFTER INSERT OR UPDATE OR DELETE ON releases
    FOR EACH ROW EXECUTE FUNCTION live_project_family('releases');
CREATE FUNCTION live_release_part() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE release bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN release := OLD.release_id; ELSE release := NEW.release_id; END IF;
    PERFORM live_publish('project', r.project_id, 'releases') FROM releases r WHERE r.id = release;
    RETURN NULL;
END $$;
CREATE TRIGGER release_link_live AFTER INSERT OR UPDATE OR DELETE ON release_links
    FOR EACH ROW EXECUTE FUNCTION live_release_part();
CREATE TRIGGER release_milestone_live AFTER INSERT OR DELETE ON release_milestones
    FOR EACH ROW EXECUTE FUNCTION live_release_part();

-- Snippets: project snippets gate on the snippet; personal ones reach their author (and
-- the explore page when internal).
CREATE FUNCTION live_snippet() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE s snippets;
BEGIN
    IF TG_OP = 'DELETE' THEN s := OLD; ELSE s := NEW; END IF;
    IF s.project_id IS NOT NULL THEN
        IF TG_OP = 'DELETE' THEN
            IF s.visibility = 'internal' THEN
                PERFORM live_publish('project', s.project_id, 'snippets');
            END IF;
        ELSE
            PERFORM live_publish('project', s.project_id, 'snippets', 'snippet:' || s.id);
        END IF;
    ELSE
        PERFORM live_publish('user', s.author_id, 'root');
    END IF;
    IF s.visibility = 'internal' OR (TG_OP = 'UPDATE' AND OLD.visibility = 'internal') THEN
        PERFORM live_publish('instance', 0, 'explore');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER snippet_live AFTER INSERT OR DELETE ON snippets
    FOR EACH ROW EXECUTE FUNCTION live_snippet();
CREATE TRIGGER snippet_update_live AFTER UPDATE ON snippets
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION live_snippet();

-- AI tasks (each gated on reading the task).
CREATE FUNCTION live_ai_task() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish('project', NEW.project_id, 'ai_tasks', 'ai_task:' || NEW.id);
    RETURN NULL;
END $$;
CREATE TRIGGER ai_task_live AFTER INSERT ON ai_tasks
    FOR EACH ROW EXECUTE FUNCTION live_ai_task();
CREATE TRIGGER ai_task_update_live AFTER UPDATE ON ai_tasks
    FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status OR OLD.pipeline_id IS DISTINCT FROM NEW.pipeline_id
        OR OLD.merge_request_id IS DISTINCT FROM NEW.merge_request_id OR OLD.error IS DISTINCT FROM NEW.error)
    EXECUTE FUNCTION live_ai_task();

-- Project access tokens and deploy tokens (CI job tokens are internal), deploy keys.
CREATE FUNCTION live_repository_token() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE t repository_tokens;
BEGIN
    IF TG_OP = 'DELETE' THEN t := OLD; ELSE t := NEW; END IF;
    IF t.job_id IS NULL AND t.project_id IS NOT NULL THEN
        PERFORM live_publish('project', t.project_id, 'settings');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER repository_token_live AFTER INSERT OR DELETE ON repository_tokens
    FOR EACH ROW EXECUTE FUNCTION live_repository_token();
CREATE TRIGGER repository_token_update_live AFTER UPDATE ON repository_tokens
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name OR OLD.expires_at IS DISTINCT FROM NEW.expires_at
        OR OLD.scopes IS DISTINCT FROM NEW.scopes)
    EXECUTE FUNCTION live_repository_token();

-- ---------------------------------------------------------------------------------------
-- The signed-in user's own lists (SSH and GPG keys, tokens, sessions, passkeys, emails,
-- notification settings, profile). "Last used" timestamps alone do not publish.
CREATE FUNCTION live_user_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE owner bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN owner := OLD.user_id; ELSE owner := NEW.user_id; END IF;
    IF owner IS NOT NULL THEN
        PERFORM live_publish('user', owner, 'root');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ssh_key_live AFTER INSERT OR DELETE ON ssh_keys
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER ssh_key_update_live AFTER UPDATE ON ssh_keys
    FOR EACH ROW WHEN (OLD.title IS DISTINCT FROM NEW.title OR OLD.expires_at IS DISTINCT FROM NEW.expires_at
        OR OLD.can_push IS DISTINCT FROM NEW.can_push)
    EXECUTE FUNCTION live_user_owned();
-- Deploy keys (project-owned SSH keys).
CREATE TRIGGER deploy_key_live AFTER INSERT OR DELETE ON ssh_keys
    FOR EACH ROW EXECUTE FUNCTION live_project_family('settings');
CREATE TRIGGER deploy_key_update_live AFTER UPDATE ON ssh_keys
    FOR EACH ROW WHEN (OLD.title IS DISTINCT FROM NEW.title OR OLD.expires_at IS DISTINCT FROM NEW.expires_at
        OR OLD.can_push IS DISTINCT FROM NEW.can_push)
    EXECUTE FUNCTION live_project_family('settings');
CREATE TRIGGER gpg_key_live AFTER INSERT OR UPDATE OR DELETE ON gpg_keys
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER personal_token_live AFTER INSERT OR DELETE ON personal_access_tokens
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER personal_token_update_live AFTER UPDATE ON personal_access_tokens
    FOR EACH ROW WHEN (OLD.revoked_at IS DISTINCT FROM NEW.revoked_at OR OLD.name IS DISTINCT FROM NEW.name
        OR OLD.expires_at IS DISTINCT FROM NEW.expires_at)
    EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER session_live AFTER INSERT OR DELETE ON sessions
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER session_update_live AFTER UPDATE ON sessions
    FOR EACH ROW WHEN (OLD.revoked_at IS DISTINCT FROM NEW.revoked_at) EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER passkey_live AFTER INSERT OR DELETE ON webauthn_credentials
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER passkey_update_live AFTER UPDATE ON webauthn_credentials
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER user_email_live AFTER INSERT OR UPDATE OR DELETE ON user_emails
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();
CREATE TRIGGER notification_setting_live AFTER INSERT OR UPDATE OR DELETE ON notification_settings
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();

-- Accounts: the user's own profile and the admin user list.
CREATE FUNCTION live_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM live_publish('instance', 0, 'admin');
        RETURN NULL;
    END IF;
    PERFORM live_publish('user', NEW.id, 'root');
    PERFORM live_publish('instance', 0, 'admin');
    RETURN NULL;
END $$;
CREATE TRIGGER account_live AFTER INSERT OR DELETE ON users
    FOR EACH ROW EXECUTE FUNCTION live_account();
CREATE TRIGGER account_update_live AFTER UPDATE ON users
    FOR EACH ROW WHEN (OLD.username IS DISTINCT FROM NEW.username OR OLD.name IS DISTINCT FROM NEW.name
        OR OLD.email IS DISTINCT FROM NEW.email OR OLD.state IS DISTINCT FROM NEW.state
        OR OLD.is_admin IS DISTINCT FROM NEW.is_admin OR OLD.avatar_path IS DISTINCT FROM NEW.avatar_path
        OR OLD.totp_enabled_at IS DISTINCT FROM NEW.totp_enabled_at OR OLD.locale IS DISTINCT FROM NEW.locale
        OR OLD.theme IS DISTINCT FROM NEW.theme OR OLD.locked_until IS DISTINCT FROM NEW.locked_until
        OR OLD.two_factor_required_since IS DISTINCT FROM NEW.two_factor_required_since)
    EXECUTE FUNCTION live_account();

-- Administration: settings, the audit log, invitations.
CREATE FUNCTION live_admin() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM live_publish('instance', 0, 'admin');
    RETURN NULL;
END $$;
CREATE TRIGGER instance_setting_live AFTER INSERT OR UPDATE OR DELETE ON instance_settings
    FOR EACH ROW EXECUTE FUNCTION live_admin();
CREATE TRIGGER audit_live AFTER INSERT ON audit_events
    FOR EACH STATEMENT EXECUTE FUNCTION live_admin();
CREATE TRIGGER invitation_live AFTER INSERT OR UPDATE OR DELETE ON invitations
    FOR EACH STATEMENT EXECUTE FUNCTION live_admin();
