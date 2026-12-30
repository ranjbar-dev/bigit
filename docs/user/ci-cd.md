# CI/CD

BGit runs pipelines from a YAML file in your repository. The file format is a subset of GitLab CI, so most `.gitlab-ci.yml` files work with few or no changes. Jobs run on a runner (`bigit-runner`) with the Docker or shell executor.

## Pipelines, stages and jobs

- A **pipeline** is one run of your CI/CD configuration for a commit on a branch or tag.
- A pipeline has **stages** (for example `build`, `test`, `deploy`). Stages run in order.
- Each stage holds **jobs**. Jobs of the same stage run in parallel when runners are free. A job can also start early with `needs`, which turns the pipeline into a graph (DAG).
- A **runner** picks up jobs and runs their scripts.

Pipelines start when you:

- push commits or tags,
- open or update a merge request (see [Merge request pipelines](#merge-request-pipelines)),
- select **Run pipeline** on the pipelines page,
- reach the time of a [pipeline schedule](#pipeline-schedules),
- call the [trigger API](#pipeline-trigger-tokens) or the REST API.

Who can do what:

| Action | Minimum role |
|---|---|
| See pipelines, jobs, logs, artifacts, schedules and commit statuses | Reporter (any signed-in user on an internal project) |
| Run a pipeline, retry, cancel, run a manual job, create and run a schedule, use CI lint | Developer, plus the right to push or merge on a protected branch or tag |
| Keep a job's artifacts | Developer |
| Erase a job, delete artifacts, take ownership of a schedule, manage trigger tokens, project variables, project runners and CI/CD settings | Maintainer |
| Group variables | group Maintainer |
| Group runners | group Owner |
| Delete a pipeline | Owner |
| Instance runners and instance variables | administrator |

## The configuration file

By default BGit reads `.bigit-ci.yml` at the root of the repository. If that file does not exist, BGit reads `.gitlab-ci.yml` instead.

To use another path:

1. In the project, open **Settings > CI/CD** in the left sidebar (Maintainer).
2. Expand **General pipelines**.
3. Enter the path in **CI/CD configuration file**, relative to the repository root.
4. Select **Save changes**.

The same section has:

- **Auto-cancel redundant pipelines**: a new pipeline on the same branch cancels the older, still running pipeline's `interruptible` jobs.
- **Timeout (minutes)**: the longest a job may run (10 minutes to 30 days). A runner or the job itself can set a shorter timeout.

A minimal configuration:

```yaml
stages: [build, test]

default:
  image: rust:1.83

build:
  stage: build
  script:
    - cargo build --release
  artifacts:
    paths: [target/release/app]
    expire_in: 1 week

test:
  stage: test
  needs: [build]
  script:
    - cargo test
```

Limits:

- At most 1 MiB of configuration after includes, 50 included files and 500 jobs.
- `extends` can be at most 10 levels deep.
- YAML anchors and aliases (`&name`, `*name`, `<<: *name`) are supported.
- YAML 1.2 rules apply: `yes` and `no` are strings, not booleans. A duplicate key produces a warning and the last value wins.

## Keyword reference

BGit accepts only the keywords below. Any other keyword makes the configuration invalid, and lint tells you which keyword is not supported (for example "uses `trigger:`, which is not supported in BGit"). The pipeline for such a configuration is created with status `failed` and shows the errors.

### Global keywords

| Keyword | Meaning | Example |
|---|---|---|
| `stages` | The stages and their order. The default is `.pre`, `build`, `test`, `deploy`, `.post`. | `stages: [build, test, deploy]` |
| `variables` | Variables for every job. A value is a string or `{value, description}`. | `variables: {RUST_LOG: info}` |
| `default` | Defaults for every job: `image`, `services`, `before_script`, `after_script`, `cache`, `artifacts`, `tags`, `retry`, `timeout`, `interruptible`. | `default: {image: alpine:3.21}` |
| `include` | Merge other YAML files: `local` (same repository and ref) or `project` with `file` and optional `ref` (another project on this instance that you can read). | `include: [{local: ci/test.yml}]` |
| `workflow` | Decide whether a pipeline is created at all with `rules` (`if`, `changes`, `exists`, `when: always` or `never`, `variables`), and name it with `name`. | `workflow: {name: "Nightly build"}` |

A top-level `image`, `services`, `cache`, `before_script` or `after_script` (the older GitLab form) sets the same key of `default`. Setting a key in both places is an error.

An `include` example:

```yaml
include:
  - local: ci/build.yml
  - project: platform/ci-templates
    ref: main
    file: rust.yml
```

### Job keywords

| Keyword | Meaning | Example |
|---|---|---|
| `script` | The commands to run (string or list; nested lists are flattened). Required in every job. | `script: [make test]` |
| `before_script` | Commands that run before `script`, in the same shell. | `before_script: [npm ci]` |
| `after_script` | Commands that run after `script`, even when it failed or the job was canceled (at most 5 minutes). | `after_script: [./cleanup.sh]` |
| `image` | The Docker image of the job: a name, or `{name, entrypoint, pull_policy}`. | `image: node:22-alpine` |
| `services` | Extra containers, such as a database: a name, or `{name, alias, entrypoint, command, variables}`. | `services: [{name: postgres:16, alias: db}]` |
| `stage` | The stage of the job (default `test`). | `stage: build` |
| `needs` | Jobs this job waits for, ignoring stage order. Items are job names or `{job, artifacts, optional}`. `needs: []` starts the job at once. | `needs: [build]` |
| `dependencies` | The jobs whose artifacts this job downloads. | `dependencies: [build]` |
| `rules` | When the job is added: `if`, `changes` (paths, `compare_to`), `exists`, `when`, `allow_failure`, `variables`. | `rules: [{if: $CI_COMMIT_TAG}]` |
| `only` / `except` | When the job is added, without `rules`: `refs` (branch names, `branches`, `tags`, `merge_requests` and regular expressions), `variables` (expressions) and `changes` (paths). `only` needs every kind you give to match; `except` leaves the job out when any matches. | `only: {refs: [main], changes: ["src/**/*"]}` |
| `inherit` | Which `default` keys and global `variables` the job takes: `true`, `false` or a list of names for each. | `inherit: {default: [image], variables: false}` |
| `when` | `on_success`, `on_failure`, `always`, `manual`, `never`, or `delayed` with `start_in`. | `when: manual` |
| `start_in` | The delay of a `when: delayed` job. | `start_in: 30 minutes` |
| `allow_failure` | Let the job fail without failing the pipeline: `true`, or `{exit_codes: [...]}`. | `allow_failure: {exit_codes: [42]}` |
| `retry` | Retry a failed job automatically: 0 to 2, or `{max, when}` with `script_failure`, `runner_system_failure`, `stuck_or_timeout_failure`, `unknown_failure`. | `retry: {max: 2, when: [runner_system_failure]}` |
| `timeout` | A job timeout, up to the runner's and the project's limit. | `timeout: 1h 30m` |
| `tags` | Only runners that have all these tags pick up the job. | `tags: [docker, linux]` |
| `variables` | Variables for this job. | `variables: {NODE_ENV: test}` |
| `artifacts` | Files to keep: `paths`, `exclude`, `name`, `expire_in`, `when`, `untracked`, `reports: {junit}`. | `artifacts: {paths: [dist/], expire_in: 1 week}` |
| `cache` | Files reused between pipelines: `key` (a string or `{files, prefix}`), `paths`, `policy` (`pull`, `push`, `pull-push`), `when`, `untracked`. Can be a list of at most 4 caches. | `cache: {key: {files: [Cargo.lock]}, paths: [target/]}` |
| `parallel` | Run 2 to 50 copies of the job, or a one-level `matrix` (at most 50 jobs). | `parallel: 3` |
| `extends` | Reuse another job or hidden job (`.name`). Hashes merge, arrays replace, as in GitLab. | `extends: .rust-defaults` |
| `interruptible` | The job may be canceled when a newer pipeline starts on the same ref. | `interruptible: true` |
| `resource_group` | Only one job with this name runs at a time in the project. | `resource_group: production` |
| `coverage` | A regular expression that reads the coverage percentage from the log (the last match counts). | `coverage: '/Coverage: \d+\.\d+%/'` |
| `environment` | Only `name` is used. It is exposed as `CI_ENVIRONMENT_NAME`; there are no environment pages. | `environment: production` |

A `parallel: matrix` example:

```yaml
test:
  script: cargo test --target "$TARGET"
  parallel:
    matrix:
      - TARGET: [x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu]
```

### Rule expressions

`rules:if` and `workflow:rules:if` use GitLab's expression syntax:

- `==`, `!=`, `=~` and `!~` (regular expressions such as `/^release-/`), `&&`, `||` and parentheses.
- `$VAR`, `null` and quoted strings.
- Regular expressions use RE2 syntax: look-around and backreferences are not supported.
- Variables are expanded with `$VAR` or `${VAR}`; `$$` is a literal `$`. Expansion goes one level deep, and `%VAR%` is not supported.

```yaml
deploy:
  script: ./deploy.sh
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH && $DEPLOY != "off"
      when: manual
    - when: never
```

### Not supported

These GitLab features make lint fail:

- Job keywords `trigger`, `release`, `pages`, `secrets`, `hooks`, `id_tokens`, `identity`, `dast_configuration` and `manual_confirmation`.
- `include:remote`, `include:template`, `include:component`, wildcard paths in `include:local`, and `rules`, `inputs` or `cache` on an include.
- CI inputs (`spec:`) and the old `types:` keyword (use `stages`).
- The `!reference` tag (use `extends` or YAML anchors).
- `needs:project`, `needs:pipeline`, `rules:needs`, `retry:exit_codes`, `workflow:auto_cancel`, `cache:fallback_keys` and `artifacts:expose_as`.
- `only:kubernetes` and `except:kubernetes`.
- `image:docker` and `image:kubernetes`.

These are accepted with a warning and ignored:

- `artifacts:reports` other than `junit`.
- `environment` options other than `name`.

## Predefined variables

Every job gets these variables.

| Group | Variables |
|---|---|
| Server | `CI` (`true`), `BIGIT_CI` (`true`), `GITLAB_CI` (`true`, for compatibility), `CI_SERVER_URL`, `CI_SERVER_HOST`, `CI_API_V1_URL`, `CI_API_V4_URL` (the same `/api/v1` URL, for compatibility) |
| Project | `CI_PROJECT_ID`, `CI_PROJECT_NAME`, `CI_PROJECT_PATH`, `CI_PROJECT_PATH_SLUG`, `CI_PROJECT_NAMESPACE`, `CI_PROJECT_URL`, `CI_PROJECT_DIR`, `CI_DEFAULT_BRANCH` |
| Pipeline and job | `CI_PIPELINE_ID`, `CI_PIPELINE_IID`, `CI_PIPELINE_SOURCE`, `CI_PIPELINE_URL`, `CI_JOB_ID`, `CI_JOB_NAME`, `CI_JOB_STAGE`, `CI_JOB_URL`, `CI_JOB_TOKEN`, `CI_JOB_STARTED_AT`, `CI_NODE_INDEX`, `CI_NODE_TOTAL`, `CI_ENVIRONMENT_NAME` |
| Commit | `CI_COMMIT_SHA`, `CI_COMMIT_SHORT_SHA`, `CI_COMMIT_REF_NAME`, `CI_COMMIT_REF_SLUG`, `CI_COMMIT_BRANCH`, `CI_COMMIT_TAG`, `CI_COMMIT_MESSAGE`, `CI_COMMIT_TITLE`, `CI_COMMIT_BEFORE_SHA`, `CI_COMMIT_AUTHOR`, `CI_COMMIT_TIMESTAMP`, `CI_COMMIT_REF_PROTECTED` |
| Merge request | `CI_MERGE_REQUEST_IID`, `CI_MERGE_REQUEST_SOURCE_BRANCH_NAME`, `CI_MERGE_REQUEST_TARGET_BRANCH_NAME`, `CI_MERGE_REQUEST_DIFF_BASE_SHA`, `CI_MERGE_REQUEST_TITLE`, `CI_MERGE_REQUEST_LABELS` |
| Registry | `CI_REGISTRY` (the registry host), `CI_REGISTRY_IMAGE` (`<registry host>/<project path>`), `CI_REGISTRY_USER` (`gitlab-ci-token`), `CI_REGISTRY_PASSWORD` (the job token) |
| Runner | `CI_RUNNER_ID`, `CI_RUNNER_TAGS` |
| Git | `GIT_STRATEGY` (`fetch`, `clone` or `none`), `GIT_DEPTH` (default 20), `GIT_SUBMODULE_STRATEGY` |

`CI_PIPELINE_SOURCE` is one of `push`, `merge_request_event`, `web`, `schedule`, `api` or `trigger`.

## Variables

You can define CI/CD variables for a project, a group or the whole instance, in addition to the `variables` in your YAML.

When the same key is defined more than once, the later source in this list wins:

1. Predefined variables.
2. Instance variables.
3. Group variables, from the top-level group down to the closest group.
4. Project variables.
5. Global `variables` in the YAML.
6. Job `variables` in the YAML.
7. Variables given for one run: a schedule's variables, trigger variables, the variables you enter on **Run pipeline**, or push option variables.

> Unlike GitLab, YAML variables win over project, group and instance variables.

### Add a variable

1. Open the variables page:
   - Project: **Settings > CI/CD** in the left sidebar, then **Variables** (Maintainer).
   - Group: the group's **CI/CD settings**, then **Variables** (group Maintainer).
   - Instance: **Admin · CI/CD variables** (administrator).
2. Select **Add variable**.
3. Fill in the form and select **Save changes**.

| Field | Meaning |
|---|---|
| **Type** | **Variable (default)** puts the value in an environment variable. **File** writes the value to a temporary file and puts the file's path in the variable, for example for an SSH key or a kubeconfig. |
| **Environments** | The environment scope, `*` (all) by default. When several variables have the same key, the one whose scope matches the job's `environment:name` is used. Instance variables always use `*`. |
| **Protect variable** | Only jobs of pipelines on protected branches and tags get the variable. For a merge request pipeline, the source branch must be protected. |
| **Mask variable** | The runner hides the value in job logs, also its base64 and URL-encoded forms. The value must be at least 8 characters, on one line, without spaces. |
| **Expand variable reference** | `$` in the value starts a reference to another variable. Clear it to use the value literally (a "raw" variable). |
| **Key** | Letters, digits and `_`, at most 255 characters. |
| **Value** | At most 10,000 characters. |

Values are hidden in the list. To see the value of a project or group variable, select the eye button (**Reveal value**) in its row and enter the password of your account. BGit asks for it every time, and records in the audit log who revealed which variable. You need the Maintainer role in the project or group that defines the variable. Closing the window hides the value again. Values of instance variables cannot be revealed.

To change a value, edit the variable and enter a new one; leave the field empty to keep the current one.

A project's **Variables** list also shows the variables it gets from its groups, with a **Group** flag and a link to the group that defines them. Change them in that group's CI/CD settings. **Overridden** means that a variable with the same key and environment scope in the project, or in a closer group, is used instead.

> Masking reduces the risk of leaks, but a job script can still send a value elsewhere. Use protected variables for secrets that only trusted branches need.

## Runners

A runner is a `bigit-runner` process on a machine that runs jobs. Runners can serve:

- the whole instance (instance runners, managed by an administrator in **Admin · Runners**),
- one group and its projects (group runners, managed by group Owners in the group's **CI/CD settings**),
- one project (project runners, managed by Maintainers in the project's **CI/CD settings** under **Runners**).

A job runs on a runner whose tags include all of the job's `tags`. A runner with **Runs untagged jobs** also takes jobs without tags.

### Register a runner

1. Open **Runners** in the project's or group's **CI/CD settings** (or **Admin · Runners**).
2. Select **Reset registration token**, then **Create new token**. Copy the token: it is shown once and is valid for 30 days. A new token revokes the old one; runners that are already registered keep working.
3. Install `bigit-runner` on the runner host (your administrator can tell you how) and run the commands shown on the page. They store the token in a protected file instead of the command line.

```bash
sudo install -d -m 0700 /etc/bigit-runner
# Paste the registration token, then press Ctrl-D:
sudo sh -c 'umask 077; cat > /etc/bigit-runner/registration-token'
sudo bigit-runner register --url https://bigit.example.com \
     --registration-token-file /etc/bigit-runner/registration-token \
     --executor docker --tags docker,linux --description build-01
sudo systemctl enable --now bigit-runner
```

Useful `register` options: `--run-untagged`, `--executor docker` or `shell`, `--tags`, `--description` and `--tls-ca-file` for a private certificate authority. `bigit-runner verify` checks that the server still accepts the runner, and `bigit-runner unregister --name <name>` removes it.

### Manage a runner

Each runner in the list shows its status (**Online**, **Offline**, **Stale** or **Never contacted**), version, platform, executors and last contact. You can:

- **Pause** a runner so it takes no new jobs, and **Resume** it later.
- **Edit** its description, **Tags**, **Runs untagged jobs**, **Locked to this project**, **Protected refs only** (it runs only jobs of protected branches and tags) and **Maximum job timeout (seconds)** (600 to 2,592,000).
- **Delete** it.

### How jobs run

- With the Docker executor each job gets a fresh container and its own network, without privileged mode or the Docker socket. The job script runs as the non-root user `1000:1000` unless the runner's administrator changed that. Scripts that install system packages need an image that does not require root, or a runner configured for it.
- The shell executor runs jobs as an unprivileged user on the runner host. It is meant for trusted projects only.

## Pipelines page

Open **Pipelines** in the left sidebar. The list shows each pipeline's status, number, ref, commit, source, who started it, stages and duration, newest first.

- Filter by **Status**, **Source**, **Branch or tag** and **Trigger author** (a searchable list of the project's members; the `username` URL parameter).
- **Retry** or **Cancel** a pipeline from its row.
- **Run pipeline** starts a pipeline: choose a branch or tag in **Run for branch name or tag**, optionally add **Variables** (a variable or a file), then select **Run pipeline**.
- **CI lint** opens the [lint tool](#pipeline-editor-and-ci-lint).

A project without pipelines shows **Get started with CI/CD**.

## Pipeline details and graph

Select a pipeline to open it. The page has tabs:

- **Pipeline**: the graph. Stages are columns and jobs are cards with status icons. Turn on **Show dependencies** to draw the `needs` links. Each job card offers retry, cancel or run actions. Point at a job to see the end of its log; while the job runs, new lines appear by themselves. On the project page and in commit lists, point at a commit's pipeline icon to see its jobs and their status.
- **Jobs**: every job with stage, status, duration and coverage.
- **Failed jobs**: only the jobs that failed.
- **Tests**: the JUnit test report, shown when jobs uploaded one (see [Test reports](#test-reports)).

A pipeline with configuration errors shows them at the top. The pipeline status updates live.

An Owner can select **Delete pipeline** once the pipeline has finished.

## Jobs and the job log

Select a job to see its log and details: status, duration, queued time, timeout, runner and its tags, coverage, exit code and failure reason.

The log streams live while the job runs.

- ANSI colors are shown, and sections (`section_start` / `section_end` markers) can be collapsed.
- Search the log with **Search job log**.
- **Follow log** keeps the newest lines in view.
- Each line has an anchor: add `#L<n>` to the URL to link to line `n`.
- Open the raw log (plain text) from the job page, or at `/-/jobs/<id>/raw`.
- BGit stores the first 16 MiB of a log. A longer log is cut, and the job page says so.
- Values of masked variables are replaced in the log by the runner.

Job actions:

- **Retry** runs the job again as a new job. The old attempt stays visible (marked as retried).
- **Cancel** asks the runner to stop. The job keeps the status `running` until the runner reports back, and `after_script` still runs (at most 5 minutes).
- **Erase** (Maintainer) removes the job's log and artifacts.
- **Fix with AI** appears on a failed job when AI assist is enabled for the project. It asks the AI assistant for a draft merge request that fixes the failure (see [AI assist](ai-assist.md)).

A job that waits for a runner says so: it needs a runner whose tags match. Check the project's runners if it stays pending. A job that stays pending for more than a day fails.

### Manual and delayed jobs

- A `when: manual` job waits with status `manual`. Select **Run job** (Developer) to start it. The job then runs as you.
- A `when: delayed` job waits with status `scheduled` and starts by itself after `start_in`. The job page shows when it starts.

```yaml
deploy:
  stage: deploy
  script: ./deploy.sh
  when: manual

notify:
  stage: .post
  script: ./notify.sh
  when: delayed
  start_in: 10 minutes
```

## Artifacts

Artifacts are files a job keeps after it finishes, defined with `artifacts:paths`.

- The job page shows the archive's size and when it expires. Select **Download** for the zip file or **Browse** to look through its folders and open single files.
- Artifacts expire after 30 days unless `expire_in` says otherwise. Use `expire_in: never` to keep them.
- Select **Keep** (Developer) to remove the expiry of one job's artifacts.
- Select **Delete artifacts** (Maintainer) to delete them early. The log stays.
- By default a job downloads the artifacts of every job in earlier stages. With `needs`, it downloads those of the needed jobs (unless `artifacts: false`); with `dependencies`, only those of the listed jobs.
- An archive can be at most 1 GiB.

To download one file from the newest successful pipeline of a branch, use the API with a personal access token (`read_api`):

```bash
curl --fail --header "Authorization: Bearer <your-token>" \
  "https://bigit.example.com/api/v1/projects/<project-id>/jobs/artifacts/main/raw/dist/app.tar.gz?job=build" \
  --output app.tar.gz
```

Single files are served as downloads, except safe images.

## Test reports

Upload JUnit XML reports to see test results in BGit:

```yaml
test:
  script:
    - cargo nextest run --profile ci
  artifacts:
    when: always
    reports:
      junit: target/nextest/ci/junit.xml
```

- The pipeline's **Tests** tab shows the totals (passed, failed, skipped, errors), the success rate and each test suite. Jobs named like `rspec 1/3` and `rspec 2/3` are grouped into one suite.
- Failed and errored tests are listed with their output (select **View output**). BGit keeps up to 1000 failed or errored cases per job.
- On a merge request, the test summary compares the merge request's newest pipeline with the newest finished pipeline of the target branch and lists the new failures (**Show new failures**).
- A broken report never changes the job's status.

## Merge request pipelines

By default, the pipeline of a merge request is the branch pipeline of its newest commit. To run separate merge request pipelines, mention the merge request source in a rule:

```yaml
test:
  script: make test
  rules:
    - if: $CI_PIPELINE_SOURCE == "merge_request_event"
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
```

The merge request shows its pipelines, their status and the test summary. With **Merge when pipeline succeeds**, the merge request merges itself once the pipeline succeeds. See [Merge requests](merge-requests.md) for the merge checks, including "Pipelines must succeed".

## Skip a pipeline and push options

To push without running a pipeline, put `[skip ci]` or `[ci skip]` in the commit message, or use the push option:

```bash
git push -o ci.skip
```

BGit then records a pipeline with status `skipped` and no jobs. A skipped pipeline blocks merging when "Pipelines must succeed" is on, unless the project also considers skipped pipelines successful.

To build a push without deploying it, make its deploy jobs wait for you (jobs with an `environment`, or those named in **Settings → AI**):

```bash
git push -o ci.hold_deploy
```

To pass variables to the pipelines of a push:

```bash
git push -o ci.variable="DEPLOY=off" -o ci.variable="LOG_LEVEL=debug"
```

At most 50 variables per push; invalid ones are ignored without failing the push.

## Pipeline schedules

Schedules run pipelines at fixed times.

1. Open **Pipeline schedules** in the left sidebar and select **New schedule**.
2. Enter a **Description**.
3. Choose an **Interval pattern**: every day, every week, every month, or **Custom (cron syntax)** with five cron fields, for example `0 4 * * 1-5`.
4. Choose the **Cron time zone**.
5. Choose the target branch or tag.
6. Optionally add variables for the scheduled pipelines.
7. Keep **Activated** selected and save.

The list shows each schedule's target, last pipeline, next run and owner.

- Run a schedule at once with **Run pipeline schedule**.
- A schedule runs as its owner. If the owner can no longer run pipelines on the target, BGit deactivates the schedule.
- A Maintainer can **Take ownership** of a schedule; the owner or a Maintainer can edit or delete it.

## Pipeline trigger tokens

A trigger token lets another system start a pipeline without a user session.

1. In **CI/CD settings**, expand **Pipeline trigger tokens** (Maintainer).
2. Enter a **Description** and select **Create pipeline trigger token**.
3. Copy the token. It is shown once. Store it as a secret, for example in a `TRIGGER_TOKEN` environment variable.

Start a pipeline for a branch or tag:

```bash
curl --fail --request POST \
     --header "Content-Type: application/json" \
     --data "{\"token\": \"$TRIGGER_TOKEN\", \"ref\": \"main\", \"variables\": {\"DEPLOY\": \"on\"}}" \
     https://bigit.example.com/api/v1/projects/<project-id>/trigger/pipeline
```

- The pipeline runs as the token's owner, with the owner's current permissions, and its source is `trigger`.
- The list shows each token's prefix, owner and last use. Revoke a token with the delete button.
- Each project accepts at most 60 trigger requests per minute.

## Commit statuses and the pipeline badge

BGit sets a commit status named `bigit-ci` from each pipeline. Commit statuses appear on commits and merge requests.

External systems can post their own status (Developer, personal access token with `api`). `state` is `pending`, `running`, `success`, `failed`, `canceled` or `skipped`; posting the same name again updates it.

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
     --header "Content-Type: application/json" \
     --data '{"state": "success", "name": "security-scan", "target_url": "https://ci.example.com/runs/42"}' \
     https://bigit.example.com/api/v1/projects/<project-id>/statuses/<commit-sha>
```

The **Pipeline status badge** section of **CI/CD settings** gives Markdown and HTML for a badge showing the newest pipeline status of the default branch. The badge image is:

```text
https://bigit.example.com/api/v1/projects/<project-id>/badges/pipeline.svg?ref=main
```

The badge follows the project's visibility: only people who can see the project can load it.

## Pipeline editor and CI lint

Open **Pipeline editor** in the left sidebar to edit the configuration file of a branch.

- **Branch** selects the branch whose file you edit.
- **Edit** is a YAML editor that validates while you type and marks errors and warnings on their lines.
- **Template** inserts a starting point: **Basic**, **Rust**, **Node**, **Docker build with Kaniko** or **Deploy over SSH**.
- **Visualize** shows the stages and jobs the configuration creates.
- **Validate** lists the jobs with their stage, `when` and script.
- **Full configuration** shows the merged YAML after `include` and `extends`.

The editor does not commit for you. Under **Commit changes**, select **Copy configuration**, save it as the configuration file in your working copy and push it. The push starts a pipeline.

**CI lint** (on the pipelines page, or `/-/ci/lint`) checks any YAML you paste, with includes resolved on the default branch. Select **Validate** to see "Pipeline syntax is correct." or the list of errors. Lint needs the Developer role.

If AI assist is enabled for your project, **Convert CI config** in the pipeline editor proposes a `.bigit-ci.yml` from a GitLab CI or GitHub Actions file. See [Migrating from GitLab](migrating-from-gitlab.md#convert-ci-config-with-ai-assist).

## CI job token

Each running job gets a token in `CI_JOB_TOKEN`. It belongs to the job's project and stops working when the job finishes, is canceled or times out.

It can:

- clone the job's own repository over HTTPS (user name `gitlab-ci-token`, read-only), including Git LFS downloads,
- pull images from and push images to the job's own project in the [container registry](container-registry.md) (user name `gitlab-ci-token`; pushing needs a job started by a Developer or higher),
- read and publish packages of the job's own project in the [package registry](package-registry.md),
- download the artifacts of earlier jobs in the same pipeline and use the project's cache (the runner does this for you).

It cannot:

- access any other project,
- push to the repository,
- delete registry images or packages.

When a job is canceled or times out, its token loses Git access at once.

Even when an administrator starts the job, the job token has only this project-scoped access.
