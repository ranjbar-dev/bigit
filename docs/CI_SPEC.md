# BGit — CI/CD Specification

## 1. Config file
- The config file is `.bigit-ci.yml` at the repo root, or at the path set in `projects.ci_config_path`. If neither exists, BGit looks for `.gitlab-ci.yml`.
- The parser lives in `bigit-ci` and is built on `serde_yaml` (or the maintained fork `serde_yml`/`saphyr`). It is fuzz-tested.
- Limits:
  - Maximum file size is 1 MB after includes, with at most 50 includes, 500 jobs, and 10 levels of `extends`.
  - YAML anchors and aliases are supported, with an alias-expansion cap that defends against "billion laughs" inputs.
- Unknown keywords cause a **lint error** with a helpful message such as "`trigger:` is not supported in BGit".

## 2. Supported keywords

### Global
| Keyword | Support |
|---|---|
| `stages` | ✅ default `[.pre, build, test, deploy, .post]` |
| `variables` | ✅ (string values, or `{value, description}`) |
| `default` | ✅ `image, services, before_script, after_script, cache, artifacts, tags, retry, timeout, interruptible` |
| top-level `image`, `services`, `cache`, `before_script`, `after_script` | ✅ GitLab's deprecated globals: each sets the same `default` key (an error when `default` sets it too). A hash with a `script` is a job of that name |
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
| `only` / `except` | ✅ `refs` (branches, tags, merge_requests, sources, regexes), `variables` (expressions) and `changes` (paths), with GitLab's semantics: `only` needs every given kind to match, `except` excludes when any does; `changes` is satisfied without change information. ❌ `kubernetes` |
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
| `inherit` | ✅ `default` and `variables`: `true`, `false` or a list of names |
| `environment` | ⚠️ `name` only, exposed as `CI_ENVIRONMENT_NAME`; no environments UI |
| `trigger`, `release`, `pages`, `secrets`, `hooks`, `id_tokens`, `identity`, `dast_configuration`, `run`, `inputs`, `manual_confirmation`, `publish`, job-level `description` | ❌ (lint error; `release` is P2) |
| `executor: agent` | ✅ **BGit-only**, internal: only AI tasks create agent jobs (`executor_kind='agent'`); user YAML cannot select it |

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
   - BGit evaluates `workflow:rules`, then expands `extends`, `include`, `parallel`, and `matrix`, then evaluates each job's `rules`.
   - Jobs whose `when: never` matches are dropped. An empty pipeline is not created.
   - `[ci skip]` / `[skip ci]` in the commit message, or `git push -o ci.skip`, on push and merge request pipelines of a project that has a CI configuration: a pipeline with status `skipped` and no jobs is created (GitLab). `git push -o ci.variable="KEY=VALUE"` adds run-time variables (pipeline precedence) to every pipeline of the push. Git passes push options to the hooks (`receive.advertisePushOptions`); values are untrusted and capped (32 options, 4 KiB each, 50 variables). `git push -o ci.hold_deploy` (BGit only) makes the push's deploy jobs manual: the jobs named in the project's AI settings, or without names every job with an `environment`. AI chat commits that are not to be deployed use it.
   - A configuration error creates a `failed` pipeline with `yaml_errors`. Failed-at-creation and skipped pipelines go through the same "pipeline finished" step as any pipeline: BGit's `bigit-ci` commit status, the pipeline email, merge request widgets (`mr:<id>:pipelines` event) and "merge when pipeline succeeds".
2. **Persist** the pipeline, its stages, and its jobs in one transaction, with every job in status `created`. Each job's `spec` jsonb holds everything the runner needs except secrets.
3. **Schedule:**
   - A job becomes `pending` when (a) every job in its `needs` succeeded or allow-failed, or, without `needs`, every job in earlier stages finished, and (b) its `when` condition is satisfied.
   - Manual jobs wait in status `manual`.
   - Delayed jobs move to `scheduled` with `run_at`.
4. **Pick up:** `POST /runner/jobs/request` runs a single SQL query with `FOR UPDATE SKIP LOCKED`. It selects the oldest pending job whose tags ⊆ the runner's tags (or that is untagged when `run_untagged`), whose project the runner may serve, and whose executor kind the runner supports.
5. **Run:** the runner streams the trace, and the server checks `remote_state` so it can tell the runner to cancel.
6. **Finish:** the job's status is set, the pipeline's status is recomputed (GitLab semantics), and the server fires SSE, webhooks, commit status, MR mergeability, and "merge when pipeline succeeds".
7. **Timeouts and cancel:**
   - The job's timeout is the smaller of the job, project (`build_timeout`), and runner limits.
   - A cancel (user, superseded interruptible pipeline) or a timeout does not end a running job at once. The server records `cancel_requested_at` and `cancel_reason` (`canceled` or `timeout`), revokes the job token's git and API access, and answers the runner with `Job-Status: canceled`. The runner then runs `after_script` (≤300 s) and reports its final state.
   - Whatever the runner reports, the final state is `canceled` for a cancel and `failed` (`stuck_or_timeout_failure`) for a timeout.
   - A periodic server task (every 15 s) finalizes a job whose runner has not reported 360 s after the cancel or timeout, fails a running job without a keep-alive or trace update for 15 minutes (`runner_system_failure`), and fails a job pending for more than a day (`stuck_or_timeout_failure`).

## 5. Runner protocol (HTTP/JSON over HTTPS)

### Register
`POST /api/v1/runner/register`
```json
{"registration_token":"bgrt_...","description":"build-01","tags":["docker","linux"],
 "run_untagged":false,"executors":["docker","shell"],"max_concurrent":4,
 "version":"1.0.0","platform":"linux","architecture":"amd64"}
```
The response is `{"id": 12, "token": "bgr_..."}`, and the runner stores it in `/etc/bigit-runner/config.toml` (mode 0600).

### Verify and unregister
- `POST /api/v1/runner/verify` with `{"token":"bgr_..."}` returns `{"id": 12}`; `403` for an unknown token.
- `DELETE /api/v1/runner` with `{"token":"bgr_..."}` returns `204` and deletes the runner.

### Request job (long-poll, up to 50 s)
`POST /api/v1/runner/jobs/request` with `{"token":"bgr_...","last_update":"<cursor>","executors":["docker"],"capacity":3}`
- `204` means no job became available within 50 s (at once for a paused runner or `capacity: 0`). The runner retries at once and keeps a jittered backoff on errors.
- Both `201` and `204` carry the queue cursor in the `X-BiGit-Last-Update` header. The runner echoes it in `last_update`; the server treats it as an opaque hint.
- Executors: a runner offering `docker` or `shell` gets ordinary jobs; `agent` gets agent-executor jobs. `executors` filters the runner's registered executors (empty means all of them).
- The pick is one query with `FOR UPDATE SKIP LOCKED`, so two runners never get the same job. A job in a `resource_group` is picked only when no other job of that group in the project runs.
- `201` returns the job payload:
```json
{
  "id": 9876, "token": "bgj_...",
  "pipeline": {"id": 55, "iid": 12},
  "project": {"id": 7, "full_path": "team/api"},
  "git": {"repo_url": "https://gitlab-ci-token:bgj_...@bgit.nshub.net/team/api.git",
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
- `before_script` and `script` are concatenated into one `script` step, the same way GitLab does it.
- `git.before_sha` is always a string (forty zeros when there is none).
- Variables may carry `"raw": true` and artifacts and caches `"untracked": true`; these fields are omitted when false. The runner ignores fields it does not know.
- `cache[].policy` is always one of `pull`, `push`, `pull-push`: a `$VARIABLE` policy is expanded by the server, and anything else becomes `pull-push`. Literal cache keys are expanded; `key:files` becomes a digest of the files' blob ids at the commit (with the optional `prefix`).
- The runner masks variable values in the trace itself; the server stores the trace as received.

### Job token
- `bgj_` + 51 characters, stored only as a SHA-256 hash in `repository_tokens` (`kind = 'job'`), never logged.
- Git: HTTP basic with login `gitlab-ci-token` gives read-only access to the job's project while the job runs. It is revoked when the job finishes, is canceled or times out. This holds whoever triggered the job, administrators included: their job token is accepted with the same project-scoped, read-only access and no administrator rights (deploy and project tokens still never belong to an administrator).
- Runner endpoints (trace, state, artifacts, cache) accept the token while the job is `running`, including the after-script window after a cancel or timeout. Any other job's token, a token of another project, or a finished job's token gets `403`, with `Job-Status: <status>` when the job is known.

### Update trace
`PATCH /api/v1/runner/jobs/:id/trace`, with headers `JOB-TOKEN` and `Content-Range: bytes <start>-<end>` (`end` inclusive) and the raw bytes as the body (≤1 MiB per request).
- `202` returns `Range: 0-<size>`, `Job-Status: running|canceled`, and `X-BiGit-Trace-Update-Interval: 3`.
- `416` (the start is not the current size) returns `Range: 0-<size>`; the runner resends from that offset.
- Without `Content-Range` and with an empty body, the request only reports the size and the remote state.
- The server stores the first 16 MiB of a trace; later bytes are counted (the size grows) but dropped.
- Section markers use GitLab's format, `\e[0Ksection_start:<ts>:<name>[collapsed=true]\r\e[0K`, which lets the UI fold sections.

### Update state
`PUT /api/v1/runner/jobs/:id` with `{"token":"bgj_...","state":"running|success|failed|canceled","failure_reason":"script_failure","exit_code":1,"checksum":"crc32:%08x"}`.
- `state: running` is the keep-alive, sent every 30 s while the job runs.
- `failure_reason` is `script_failure`, `stuck_or_timeout_failure`, `runner_system_failure` or `unknown_failure` (any other GitLab reason is accepted).
- The response is `{"remote_state": "<status>"}` with the same value in the `Job-Status` header.
- The checksum is the CRC32 of the whole trace. A mismatch with the stored trace is logged; the job's status is unaffected.
- `allow_failure: {exit_codes: [...]}` is decided from `exit_code`.

### Artifacts
- Upload: `POST /api/v1/runner/jobs/:id/artifacts?artifact_type=archive|junit&artifact_format=zip|gzip&expire_in=1w` (`expire_in=never` keeps them), as streamed multipart with one part named `file` and the `JOB-TOKEN` header.
  - `archive` must be `zip` (≤1 GiB). Archives with an unsafe entry name anywhere in the central directory (absolute, `..`, backslashes, drive letters, control characters) are refused with `400`. ZIP64 is accepted: the runner's zip writer switches to the ZIP64 end-of-central-directory record past 65 535 entries (the 4 GiB case is beyond the cap); the central directory is capped at 16 MiB and the first 20 000 entries are indexed for browsing.
  - `junit` (gzip, ≤10 MiB): concatenated gzip members, one XML document each (≤100 files, ≤64 MiB inflated). It is parsed on arrival without DTD processing (only predefined entities and character references are expanded); totals and the failed and errored cases (capped, see API.md "Test reports") are stored, the raw report is not. An unreadable report answers `201` and is stored as invalid; the job's status never depends on its report.
  - The default expiry is 30 days. Expired archives and reports are deleted; "keep" (API) clears the expiry.
- Download from a dependency: `GET /api/v1/runner/jobs/:dep_id/artifacts` with the dependent job's own `JOB-TOKEN`. The dependency must be in the caller's pipeline (`404` otherwise). `needs:project` is not supported yet.

### AI result (agent jobs only)
`PUT /api/v1/runner/jobs/:id/ai_result` with the `JOB-TOKEN` header (the job's AI job token) and `{"output": {...}, "usage": {"cost_usd","tokens_in","tokens_out","duration_ms"}, "pushed": {"branch","sha"} | null}`.
- Agent job payloads have `"executor": "agent"`, `"variables": []`, one empty `script` step, a `git` section (strategy `clone`, depth 50) and an `agent` object: `{task_id, kind, backend, prompt, context, branch, write, max_turns}`.
- Their token is an **AI job token** (`kind = 'ai_job'`, owned by `bigit-bot`): Git read of the job's project and, for write kinds, push to the task's `ai/` branch only; the trace, state and this endpoint. Artifacts, caches, the registry, packages and the API refuse it.
- `200 {task_id, status}` once applied (a repeated submission gets the same answer); `422` when validation rejects the result (the task fails); `403` (+ `Job-Status`) for another job, a canceled or finished job.

### Cache
`GET|PUT /api/v1/runner/cache/:project_id/:key` with `JOB-TOKEN`, carrying a zstd-compressed tar body (≤2 GiB).
- Cache entries are scoped per project and per `protected` flag, so unprotected refs cannot poison a protected cache.
- `GET` returns `404` when there is no entry; a token of another project gets `403`.
- `PUT` replaces the entry. Entries unused for 30 days are deleted.

## 6. `bigit-runner` design
- It is one static binary. Commands: `register`, `run` (daemon), `verify`, `unregister`, and `exec <job>` (debug a local `.bigit-ci.yml`).
- Config lives in `/etc/bigit-runner/config.toml`:
```toml
concurrent = 4
log_format = "json"
[[runners]]
name = "build-01"
url = "https://bgit.nshub.net"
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
[runners.agent]                 # see AI_AGENTS.md §3
backends = ["claude", "codex"]
image = "bigit-agent:latest"
anthropic_api_key_file = "/etc/bigit-runner/anthropic-api-key"   # mode 600; never the value
openai_api_key_file = "/etc/bigit-runner/openai-api-key"
egress_allow = []
```
- `register` also writes the Docker settings an isolated daemon needs: `--docker-host` (`[runners.docker] host`, e.g. a rootless daemon's socket), `--helper-server-url` (the URL the helper container uses for git and the runner API when it differs from `--url`; the clone URL's scheme, host and port are replaced by it, the path is kept), `--extra-hosts name:ip,...` (`/etc/hosts` entries of every job container) and, for a new configuration file, `--concurrent`. Plain `http://` is accepted only for loopback and Docker host-gateway names; anything else must be `https://` (with `--tls-ca-file` for a private CA). The development stack uses exactly these (DEPLOYMENT.md, "Local CI runner").
- **Docker executor steps:**
  1. Create the per-job network and start the services, waiting for their exposed ports with a health timeout.
  2. Start a helper container (`bigit-runner-helper` image: git, git-lfs, zstd, the runner binary) that clones or fetches into a per-job volume, restores the cache, and downloads dependency artifacts.
  3. Run the build container from the job image, with the volume mounted at `CI_PROJECT_DIR`. It runs `sh -c` or `bash` on the generated script and executes the `after_script` step.
  4. The helper uploads artifacts and saves the cache.
  5. Remove every container, the network, and the volume.
- **Agent executor** (`executor = "agent"`, AI_AGENTS.md §4): per job an `internal` sandbox network and an egress network, an egress proxy container (`bigit-runner egress-proxy`, CONNECT to the allowlist only, plus the job's credential gateway configured on stdin, AI_AGENTS.md §4.2), a helper container (`bigit-runner agent-helper`) that clones into a work volume and writes the prompt into a context volume, then the sandbox container (uid 10001, read-only root, no capabilities, resource limits, no provider credential, only the gateway URL and a per-task placeholder, hard timeout). The gateway is closed when the sandbox ends. Its `/output` (and for write kinds the work tree) is scanned for the runner's credentials, which fails the task with exit code 86, then read back and validated; for write kinds a second helper commits the work tree and pushes the task's `ai/` branch; then the result is submitted. All containers, networks and volumes are removed by label. `fake_agent = true` (tests and development) runs `bigit-runner fake-agent` from the helper image instead of a CLI.
- **Shell executor:** the same phases run as a dedicated unprivileged user in `builds_dir/<runner>/<project>/<concurrent-id>`, with bash or sh, and with the env cleared except for job variables. Jobs share the user's `HOME`, but each has its own `DOCKER_CONFIG` directory, removed with the job: a copy of the user's `config.json` plus links to the rest of `~/.docker`, so a `docker login` in one job does not affect jobs that run at the same time.
- **Masking:** a streaming redactor using the Aho-Corasick algorithm over masked values and their base64 and URL-encoded variants, which correctly handles values split across chunk boundaries.
- **Graceful shutdown:** `SIGTERM` stops taking new jobs and waits for the running ones (configurable timeout). `SIGQUIT` cancels them.
- The runner exposes Prometheus metrics on `:9252` (local only).

## 7. UI requirements
- The pipeline graph is a DAG view grouped by stage, with `needs` edges drawn on toggle. Job badges show status icons.
- The job page shows a live log through SSE (falling back to polling), an ANSI-to-HTML converter, collapsible sections, line anchors, search, raw view and download, and buttons to retry, cancel, play, and Fix with AI.
- The CI lint page has a YAML editor (CodeMirror) with live validation through `/ci/lint`, plus the merged YAML view.
- The pipeline list filters by status, ref, source, and user. The editor offers templates (Rust, Node, Docker build with Kaniko, deploy over SSH).
- Pipelines expose duration and queued duration, per-stage status, coverage, commit title, triggering user, source and schedule; jobs expose `needs`, runner description and tags, failure reason, `allow_failure`, `playable`/`retryable`/`cancelable`, retried attempts (`include_retried=true`), artifacts (archive and JUnit report, size, expiry), coverage and queued duration. The pipeline page has a Tests tab (`test_report`), and the merge request widget shows the test summary with new failures (`test_report_summary`).
- Single files of an artifact archive open from the browser (`artifacts/*path`), served as attachments except safe raster images.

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
  tags: [kaniko]            # a runner whose [runners.docker] user = "image" (Kaniko runs as root)
  rules: [{if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH}]
  script:
    # Log in with the job token: Kaniko reads only /kaniko/.docker/config.json.
    - mkdir -p /kaniko/.docker
    - |
      AUTH=$(printf '%s:%s' "$CI_REGISTRY_USER" "$CI_REGISTRY_PASSWORD" | base64 | tr -d '\n')
      printf '{"auths":{"%s":{"auth":"%s"}}}' "$CI_REGISTRY" "$AUTH" > /kaniko/.docker/config.json
    - /kaniko/executor --context "$CI_PROJECT_DIR" --dockerfile "$CI_PROJECT_DIR/Dockerfile" --destination "$CI_REGISTRY_IMAGE:$CI_COMMIT_SHORT_SHA"
```
Kaniko needs both the login step and root: the Docker executor runs job scripts as `1000:1000` by default (§6), and as that user Kaniko cannot write `/kaniko/.docker/config.json` or unpack the image's file system. Run image builds on a separate runner (or `[[runners]]` entry) with `user = "image"` and a tag such as `kaniko`, and keep the default user for everything else. The job token pulls (with read access) and pushes (Developer+ job user) only in its own project (REGISTRY.md). The development stack has such a runner entry and its own registry address for jobs (DEPLOYMENT.md, "Local CI runner").
