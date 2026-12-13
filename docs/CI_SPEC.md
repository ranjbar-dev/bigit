# BiGit — CI/CD Specification

## 1. Config file
- The config file is `.bigit-ci.yml` at the repo root, or at the path set in `projects.ci_config_path`. If neither exists, BiGit looks for `.gitlab-ci.yml`.
- The parser lives in `bigit-ci` and is built on `serde_yaml` (or the maintained fork `serde_yml`/`saphyr`). It is fuzz-tested.
- Limits:
  - Maximum file size is 1 MB after includes, with at most 50 includes, 500 jobs, and 10 levels of `extends`.
  - YAML anchors and aliases are supported, with an alias-expansion cap that defends against "billion laughs" inputs.
- Unknown keywords cause a **lint error** with a helpful message such as "`trigger:` is not supported in BiGit".

## 2. Supported keywords

### Global
| Keyword | Support |
|---|---|
| `stages` | ✅ default `[.pre, build, test, deploy, .post]` |
| `variables` | ✅ (string values, or `{value, description}`) |
| `default` | ✅ `image, services, before_script, after_script, cache, artifacts, tags, retry, timeout, interruptible` |
| `include` | ✅ `local` (same repo/ref); ✅ `project` + `ref` + `file` (same instance, permission-checked); ❌ `remote`, `template`, `component` |
| `workflow` | ✅ `rules` (`if`, `changes`, `exists`, `when: never/always`, `variables`), `name` |

### Job
| Keyword | Support |
|---|---|
| `script`, `before_script`, `after_script` | ✅ (string or list; nested lists are flattened) |
| `image` | ✅ string or `{name, entrypoint, pull_policy}` |
| `services` | ✅ string or `{name, alias, entrypoint, command, variables}` |
| `stage` | ✅ |
| `needs` | ✅ list of job names or `{job, artifacts: bool, optional: bool}`; `needs: []` |
| `dependencies` | ✅ |
| `rules` | ✅ `if`, `changes` (paths, `compare_to`), `exists`, `when`, `allow_failure`, `variables` |
| `only` / `except` | ⚠️ `refs` only (branches, tags, merge_requests, regexes), translated to rules |
| `when` | ✅ `on_success`, `on_failure`, `always`, `manual`, `never`, `delayed` + `start_in` |
| `allow_failure` | ✅ bool or `{exit_codes: [..]}` |
| `retry` | ✅ int (0–2) or `{max, when: [script_failure, runner_system_failure, stuck_or_timeout_failure, unknown_failure]}` |
| `timeout` | ✅ (≤ the runner's max) |
| `tags` | ✅ |
| `variables` | ✅ |
| `artifacts` | ✅ `paths`, `exclude`, `name`, `expire_in`, `when`, `untracked`, `reports: {junit}`; other reports are ignored with a warning |
| `cache` | ✅ `key` (string or `{files, prefix}`), `paths`, `policy`, `when`, `untracked`; may be a list (max 4) |
| `parallel` | ✅ int (2–50) ⚠️ `matrix` ✅ (single level) |
| `extends` | ✅ (deep merge using GitLab semantics: hashes merge, arrays replace) |
| `interruptible` | ✅ (new pipeline on same ref cancels older interruptible jobs) |
| `resource_group` | ✅ (simple mutex per project+name) |
| `coverage` | ✅ regex |
| `environment` | ⚠️ `name` only, exposed as `CI_ENVIRONMENT_NAME`; no environments UI |
| `trigger`, `release`, `pages`, `secrets`, `inherit`, `hooks`, `id_tokens`, `identity`, `dast_configuration` | ❌ (lint error; `release` is P2) |
| `executor: agent` | ✅ **BiGit-only**, internal use for AI tasks (cannot be set from user YAML unless `ai.allow_yaml_agent_jobs=true`) |

### Expressions (`rules:if`)
The expression syntax is the same as GitLab's: `==`, `!=`, `=~`, `!~` (RE2 syntax through the Rust `regex` crate), `&&`, `||`, parentheses, `$VAR`, `null`, and string literals. Variables are expanded with `$VAR`, `${VAR}`, and `$$` (escaped). Expansion is not recursive beyond one level.

## 3. Predefined variables
`CI`, `BIGIT_CI=true`, `GITLAB_CI=true` (compatibility), `CI_SERVER_URL`, `CI_SERVER_HOST`, `CI_API_V4_URL` (= `/api/v1`, for compatibility), `CI_API_V1_URL`,
`CI_PROJECT_ID`, `CI_PROJECT_NAME`, `CI_PROJECT_PATH`, `CI_PROJECT_PATH_SLUG`, `CI_PROJECT_NAMESPACE`, `CI_PROJECT_URL`, `CI_PROJECT_DIR`, `CI_DEFAULT_BRANCH`,
`CI_PIPELINE_ID`, `CI_PIPELINE_IID`, `CI_PIPELINE_SOURCE`, `CI_PIPELINE_URL`, `CI_JOB_ID`, `CI_JOB_NAME`, `CI_JOB_STAGE`, `CI_JOB_URL`, `CI_JOB_TOKEN`, `CI_JOB_STARTED_AT`,
`CI_COMMIT_SHA`, `CI_COMMIT_SHORT_SHA`, `CI_COMMIT_REF_NAME`, `CI_COMMIT_REF_SLUG`, `CI_COMMIT_BRANCH`, `CI_COMMIT_TAG`, `CI_COMMIT_MESSAGE`, `CI_COMMIT_TITLE`, `CI_COMMIT_BEFORE_SHA`, `CI_COMMIT_AUTHOR`, `CI_COMMIT_TIMESTAMP`,
`CI_MERGE_REQUEST_IID`, `CI_MERGE_REQUEST_SOURCE_BRANCH_NAME`, `CI_MERGE_REQUEST_TARGET_BRANCH_NAME`, `CI_MERGE_REQUEST_DIFF_BASE_SHA`, `CI_MERGE_REQUEST_TITLE`, `CI_MERGE_REQUEST_LABELS`,
`CI_REGISTRY=bigit-docker.nshub.net`, `CI_REGISTRY_IMAGE=bigit-docker.nshub.net/<project_path>`, `CI_REGISTRY_USER=gitlab-ci-token`, `CI_REGISTRY_PASSWORD=$CI_JOB_TOKEN`,
`CI_NODE_INDEX`, `CI_NODE_TOTAL`, `CI_RUNNER_ID`, `CI_RUNNER_TAGS`, `CI_COMMIT_REF_PROTECTED`, `GIT_STRATEGY` (`fetch`|`clone`|`none`), `GIT_DEPTH` (default 20), `GIT_SUBMODULE_STRATEGY`.

Variable precedence, from lowest to highest: predefined, instance, group (from the root group down to the closest), project, YAML global, YAML job, schedule or trigger or manual-run variables.

## 4. Pipeline lifecycle
1. **Create:**
   - Triggers: post-receive, an MR being opened or updated (an MR pipeline is created if any rule mentions `$CI_PIPELINE_SOURCE == "merge_request_event"`, otherwise a branch pipeline), the web UI, a schedule, the API, or an AI task.
   - BiGit evaluates `workflow:rules`, then expands `extends`, `include`, `parallel`, and `matrix`, then evaluates each job's `rules`.
   - Jobs whose `when: never` matches are dropped. An empty pipeline is not created.
2. **Persist** the pipeline, its stages, and its jobs in one transaction, with every job in status `created`. Each job's `spec` jsonb holds everything the runner needs except secrets.
3. **Schedule:**
   - A job becomes `pending` when (a) every job in its `needs` succeeded or allow-failed, or, without `needs`, every job in earlier stages finished, and (b) its `when` condition is satisfied.
   - Manual jobs wait in status `manual`.
   - Delayed jobs move to `scheduled` with `run_at`.
4. **Pick up:** `POST /runner/jobs/request` runs a single SQL query with `FOR UPDATE SKIP LOCKED`. It selects the oldest pending job whose tags ⊆ the runner's tags (or that is untagged when `run_untagged`), whose project the runner may serve, and whose executor kind the runner supports.
5. **Run:** the runner streams the trace, and the server checks `remote_state` so it can tell the runner to cancel.
6. **Finish:** the job's status is set, the pipeline's status is recomputed (GitLab semantics), and the server fires SSE, webhooks, commit status, MR mergeability, and "merge when pipeline succeeds".
7. **Timeouts:** the job's timeout is the smaller of the job, project, and runner limits. A job with no trace update for 1 hour is marked `stuck_or_timeout_failure`.

## 5. Runner protocol (HTTP/JSON over HTTPS)

### Register
`POST /api/v1/runner/register`
```json
{"registration_token":"bgrt_...","description":"build-01","tags":["docker","linux"],
 "run_untagged":false,"executors":["docker","shell"],"max_concurrent":4,
 "version":"1.0.0","platform":"linux","architecture":"amd64"}
```
The response is `{"id": 12, "token": "bgr_..."}`, and the runner stores it in `/etc/bigit-runner/config.toml` (mode 0600).

### Request job (long-poll, up to 50 s)
`POST /api/v1/runner/jobs/request` with `{"token":"bgr_...","last_update":"<cursor>","executors":["docker"],"capacity":3}`
- `204` means no job is available. The runner retries at once and keeps a jittered backoff on errors.
- `201` returns the job payload:
```json
{
  "id": 9876, "token": "bgj_...",
  "pipeline": {"id": 55, "iid": 12},
  "project": {"id": 7, "full_path": "team/api"},
  "git": {"repo_url": "https://gitlab-ci-token:bgj_...@bigit.nshub.net/team/api.git",
          "ref": "main", "sha": "abc...", "before_sha": "...", "refspecs": ["+refs/heads/main:refs/remotes/origin/main"],
          "depth": 20, "strategy": "fetch", "submodule_strategy": "none"},
  "executor": "docker",
  "image": {"name": "rust:1.83", "entrypoint": null, "pull_policy": ["always","if-not-present"]},
  "services": [{"name": "postgres:16", "alias": "db", "variables": []}],
  "steps": [{"name": "script", "script": ["cargo test"], "when": "on_success", "timeout": 3600},
            {"name": "after_script", "script": ["echo done"], "when": "always", "timeout": 300}],
  "variables": [{"key": "CI_JOB_ID", "value": "9876", "masked": false, "file": false}],
  "artifacts": [{"name": "default", "paths": ["target/release/app"], "exclude": [], "when": "on_success",
                 "expire_in": "1 week", "reports": {"junit": ["report.xml"]}}],
  "cache": [{"key": "cargo-abc123", "paths": ["target/", ".cargo/"], "policy": "pull-push", "when": "on_success"}],
  "dependencies": [{"job_id": 9870, "name": "build", "artifact_file": {"size": 1234}}],
  "timeout": 3600,
  "features": {"trace_sections": true, "masking": true}
}
```
`before_script` and `script` are concatenated into one `script` step, the same way GitLab does it.

### Update trace
`PATCH /api/v1/runner/jobs/:id/trace`, with headers `JOB-TOKEN` and `Content-Range: bytes <start>-<end>` and the raw bytes as the body.
- `202` returns the header `Job-Status: running|canceling|canceled` and `X-BiGit-Trace-Update-Interval: 3`.
- `416` (range mismatch) means the runner resends from the offset the server returns.
- Section markers use GitLab's format, `\e[0Ksection_start:<ts>:<name>[collapsed=true]\r\e[0K`, which lets the UI fold sections.

### Update state
`PUT /api/v1/runner/jobs/:id` with `{"token":"bgj_...","state":"success|failed","failure_reason":"script_failure","exit_code":1,"checksum":"crc32:..."}`.
The runner also sends this every 30 s as a keep-alive while the job runs (`state: running`).

### Artifacts
- Upload: `POST /api/v1/runner/jobs/:id/artifacts?artifact_type=archive&artifact_format=zip&expire_in=1w`, as multipart with field `file` and the `JOB-TOKEN` header. The body is streamed to disk and the size is capped.
- Download from a dependency: `GET /api/v1/runner/jobs/:dep_id/artifacts` with `JOB-TOKEN`. The server checks that the dependency is in the same pipeline, or is a `needs:project` reference the caller is allowed to read.

### Cache
`GET|PUT /api/v1/runner/cache/:project_id/:key` with `JOB-TOKEN`, carrying a zstd-compressed tar body. Cache entries are scoped per project and per `protected` flag, so unprotected refs cannot poison a protected cache.

## 6. `bigit-runner` design
- It is one static binary. Commands: `register`, `run` (daemon), `verify`, `unregister`, and `exec <job>` (debug a local `.bigit-ci.yml`).
- Config lives in `/etc/bigit-runner/config.toml`:
```toml
concurrent = 4
log_format = "json"
[[runners]]
name = "build-01"
url = "https://bigit.nshub.net"
token_file = "/etc/bigit-runner/token"
executor = "docker"           # docker | shell | agent
builds_dir = "/builds"
[runners.docker]
default_image = "alpine:3.21"
privileged = false
allowed_images = ["*"]          # glob allowlist
allowed_services = ["postgres:*", "redis:*", "mysql:*"]
memory = "4g"
cpus = "2"
network_per_job = true
pull_policy = "if-not-present"
volumes = []                    # never /var/run/docker.sock
[runners.agent]                 # see AI_AGENTS.md
backends = ["claude", "codex"]
```
- **Docker executor steps:**
  1. Create the per-job network and start the services, waiting for their exposed ports with a health timeout.
  2. Start a helper container (`bigit-runner-helper` image: git, git-lfs, zstd, the runner binary) that clones or fetches into a per-job volume, restores the cache, and downloads dependency artifacts.
  3. Run the build container from the job image, with the volume mounted at `CI_PROJECT_DIR`. It runs `sh -c` or `bash` on the generated script and executes the `after_script` step.
  4. The helper uploads artifacts and saves the cache.
  5. Remove every container, the network, and the volume.
- **Shell executor:** the same phases run as a dedicated unprivileged user in `builds_dir/<runner>/<project>/<concurrent-id>`, with bash or sh, and with the env cleared except for job variables.
- **Masking:** a streaming redactor using the Aho-Corasick algorithm over masked values and their base64 and URL-encoded variants, which correctly handles values split across chunk boundaries.
- **Graceful shutdown:** `SIGTERM` stops taking new jobs and waits for the running ones (configurable timeout). `SIGQUIT` cancels them.
- The runner exposes Prometheus metrics on `:9252` (local only).

## 7. UI requirements
- The pipeline graph is a DAG view grouped by stage, with `needs` edges drawn on toggle. Job badges show status icons.
- The job page shows a live log through SSE (falling back to polling), an ANSI-to-HTML converter, collapsible sections, line anchors, search, raw view and download, and buttons to retry, cancel, play, and Fix with AI.
- The CI lint page has a YAML editor (CodeMirror) with live validation through `/ci/lint`, plus the merged YAML view.
- The pipeline list filters by status, ref, source, and user. The editor offers templates (Rust, Node, Docker build with Kaniko, deploy over SSH).

## 8. Example
```yaml
stages: [build, test, publish]
default:
  image: rust:1.83
  cache: {key: {files: [Cargo.lock]}, paths: [target/, .cargo/]}
build:
  stage: build
  script: [cargo build --release]
  artifacts: {paths: [target/release/app], expire_in: 1 week}
test:
  stage: test
  needs: [build]
  services: [{name: postgres:16, alias: db}]
  variables: {DATABASE_URL: postgres://postgres@db/test}
  script: [cargo test]
image:
  stage: publish
  image: {name: gcr.io/kaniko-project/executor:debug, entrypoint: [""]}
  rules: [{if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH}]
  script:
    - /kaniko/executor --context . --destination $CI_REGISTRY_IMAGE:$CI_COMMIT_SHORT_SHA
```
