# Migrating from GitLab

BiGit follows GitLab's structure, names and URLs, so most of what you know carries over. This page lists what maps directly, how to bring a project over, and what you need to change.

## Concept mapping

| GitLab | BiGit |
|---|---|
| Groups, subgroups and projects | The same (subgroups up to 10 levels) |
| Roles Guest, Reporter, Developer, Maintainer, Owner | The same, inherited down the group tree |
| Visibility private, internal, public | Private and internal only; there is no public visibility |
| Merge requests, `!iid`, issues, `#iid`, labels, scoped labels, milestones, boards, to-dos | The same |
| `.gitlab-ci.yml` | `.bigit-ci.yml` (BiGit still reads `.gitlab-ci.yml` when there is no `.bigit-ci.yml`) |
| GitLab Runner | `bigit-runner` (Docker and shell executors) |
| Container registry at the registry host | The same, at your BiGit registry host |
| Package registry (`/api/v4/.../packages/...`) | npm, cargo and generic packages under `/api/v1` |
| REST API `/api/v4` | REST API `/api/v1` |
| Personal access tokens, project access tokens, deploy tokens, deploy keys | The same; personal access tokens start with `bgt_` and always expire (at most 365 days). Group access tokens are not available. |
| `.gitlab/issue_templates`, `.gitlab/merge_request_templates` | `.bigit/issue_templates`, `.bigit/merge_request_templates`; the `.gitlab/` directories are read too, and `.bigit` wins on a name clash |
| Webhook header `X-Gitlab-Event` | `X-BiGit-Event`, with the same values (`Push Hook`, `Merge Request Hook`, ...) |
| Webhook secret in `X-Gitlab-Token` | An HMAC signature in `X-BiGit-Signature` and `X-BiGit-Signature-V2` |
| "Merge when pipeline succeeds", "Pipelines must succeed" | The same |

## Import a project

You can import a project into any namespace where you may create projects (group Maintainer or higher). The project is created at once with an empty repository, and the import runs in the background.

### What the GitLab importer brings over

From a GitLab instance (through its API v4), BiGit imports:

- the repository: all branches and tags, and the merge request heads (`refs/merge-requests/<iid>/head`). The default branch is taken from the source.
- labels (with their colors),
- milestones (title, description, state and dates),
- issues: number, title, description, state, close date, confidential flag, due date, milestone, labels, assignees, timestamps and comments with their threads,
- merge requests of the project itself: number, source and target branches, state (open, closed or merged), draft, the commits they point to, labels, assignees, timestamps and comments.

Issue and merge request numbers stay the same, so `#12` and `!7` keep pointing to the same items.

When an administrator runs the import, people are matched to BiGit users by their public email address on GitLab, which must be the verified primary email of the BiGit user. User names are never matched. When anyone else runs it, nobody is matched. Anything written by someone without a match is attributed to you, with a line such as *Created by: `name` (imported from GitLab)* at the end of the text. Assignees are kept only when they are matched and have at least the Reporter role in the new project.

### What the importer does not bring over

- Merge requests from forks, and merge requests whose commits are not in the repository (they are skipped and counted).
- System notes (the automatic "changed the label" style comments).
- Positions of diff comments: they are imported as ordinary comments.
- Approvals, reactions, the wiki, releases, snippets, CI/CD settings and variables, pipelines, members, webhooks, container images, packages and Git LFS objects.

Limits per import: 1000 labels, 1000 milestones, 10,000 issues, 10,000 merge requests and 2000 comments per issue or merge request. Texts longer than 100 KiB are cut. A repository larger than the instance's limit (2 GiB by default) fails.

### Start the import

Start an import with the API, using a BiGit personal access token with the `api` scope. On GitLab, create a personal access token with `read_api` and `read_repository`.

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
     --header "Content-Type: application/json" \
     --data '{
       "source": "gitlab",
       "url": "https://gitlab.example.com",
       "source_project": "team/api",
       "password": "<gitlab-token>",
       "name": "api",
       "path": "api",
       "namespace_id": <namespace-id>,
       "visibility": "private"
     }' \
     https://bigit.example.com/api/v1/projects/import
```

- `url` is the GitLab instance, and `source_project` the project's full path or numeric ID there.
- `namespace_id` is the `namespace_id` of the target group, from `GET /api/v1/groups/<group>`.
- The GitLab token is used only by the importer and deleted when the import finishes or fails.
- Each user can start 30 imports per hour, with at most 3 waiting or running at a time.

To import only a Git repository (from GitLab, GitHub or any HTTPS Git server), use `"source": "url"` with the repository URL in `url`, and `username` and `password` if it is private. A GitHub repository URL with `"source": "github"` works the same way: GitHub issues and pull requests are not imported. A public repository can also be imported by passing `import_url` when you create a project with `POST /api/v1/projects`.

Import URLs must use `https` and must not point to private or local addresses unless your administrator allowed them.

### Follow the import

```bash
curl --fail --header "Authorization: Bearer <your-token>" \
  https://bigit.example.com/api/v1/projects/<project-id>/import
```

The answer shows `import_status` (`scheduled`, `started`, `finished` or `failed`), the current `import_stage` (`repository`, `labels`, `milestones`, `issues`, `merge_requests`, `done`), a fixed error message if it failed, and counts of what was imported and skipped.

Rate limits and server errors on the GitLab side are retried automatically, and a resumed import never creates an item twice. An invalid token or a missing project fails at once.

### After the import

1. Point your clones at BiGit: `git remote set-url origin https://bigit.example.com/team/api.git` (or `git@bigit.example.com:team/api.git`).
2. Add members to the project or its group.
3. Recreate CI/CD variables, protected branches and tags, webhooks and runners.
4. Rename `.gitlab-ci.yml` to `.bigit-ci.yml` (optional) and check it with CI lint (see below).
5. Push your container images and packages to the new registry URLs.

## From .gitlab-ci.yml to .bigit-ci.yml

BiGit supports a subset of GitLab CI. Paste your file into **CI lint** or open it in the **Pipeline editor**: every unsupported keyword is reported with its line. The full list of keywords is in [CI/CD](ci-cd.md#keyword-reference).

### Keywords that need changes

| GitLab | In BiGit |
|---|---|
| Top-level `image`, `services`, `cache`, `before_script`, `after_script` | Not accepted: move them under `default:` |
| `include:remote`, `include:template`, `include:component` | Not supported: copy the file into the repository and use `include:local`, or use `include:project` from a project on the same instance |
| Wildcards in `include:local`, and `rules` or `inputs` on an include | Not supported |
| `spec:inputs` (CI inputs) | Not supported |
| `!reference` | Not supported: use `extends` or YAML anchors |
| `trigger` (child and multi-project pipelines) | Not supported |
| `needs:project`, `needs:pipeline`, `rules:needs` | Not supported |
| `release`, `pages`, `secrets`, `id_tokens`, `identity`, `inherit`, `hooks`, `dast_configuration` | Not supported |
| `only` / `except` with `variables`, `changes` or `kubernetes` | Only `refs` is supported: rewrite them as `rules` |
| `retry:exit_codes`, `retry` above 2 | Not supported: `retry` is 0 to 2, with `when` reasons |
| `workflow:auto_cancel` | Not supported: use **Auto-cancel redundant pipelines** in the project's CI/CD settings and `interruptible` |
| `cache:fallback_keys` | Not supported |
| `artifacts:expose_as` | Not supported |
| `artifacts:reports` other than `junit` | Ignored with a warning |
| `environment` with `url`, `action`, `on_stop` and others | Only `name` is used; there are no environment pages |
| `types` | Use `stages` |

### Behavior differences

- **Variable precedence**: YAML `variables` win over project, group and instance variables. In GitLab the settings variables win. Check variables that are defined in both places.
- **Masked variables** must be at least 8 characters, on one line, without spaces.
- **Variable expansion** goes one level deep; `%VAR%` (Windows syntax) is not supported.
- **YAML 1.2**: `yes`, `no`, `on` and `off` are strings, not booleans. Use `true` and `false`.
- **Cache keys** with `key:files` use a digest of the files' content at the commit, not the last commit that changed them. Caches of protected and unprotected refs are kept apart.
- **Artifacts** expire after 30 days by default and are zip archives of at most 1 GiB.
- **Services** get the job's plain variables, but not masked or file variables.
- **Jobs run as a non-root user** (`1000:1000`) with no Docker daemon or socket by default. Jobs that install system packages or run `docker build` need an image and runner set up for it. Ask your administrator.
- **Private images** for `image:` cannot be pulled with `DOCKER_AUTH_CONFIG`; the runner does not support it.
- **Merge request pipelines** are only created when a rule mentions `$CI_PIPELINE_SOURCE == "merge_request_event"`; otherwise the branch pipeline counts for the merge request, as in GitLab.
- **`[skip ci]`** and `git push -o ci.skip` create a pipeline with status `skipped`, as in GitLab.

### Variables that stay the same

`GITLAB_CI` is `true`, and most `CI_*` variables keep their GitLab names and meanings, including `CI_REGISTRY`, `CI_REGISTRY_IMAGE`, `CI_REGISTRY_USER` (`gitlab-ci-token`), `CI_REGISTRY_PASSWORD` and `CI_JOB_TOKEN`. `CI_API_V4_URL` exists for compatibility but points to BiGit's `/api/v1` API, which is not GitLab's API v4: scripts that call the GitLab API may need changes. `BIGIT_CI` is `true` when you need to tell the two apart.

### Convert CI config with AI assist

If an administrator has enabled AI assist for the instance and it is enabled for your project, the pipeline editor offers a helper that converts a GitLab CI file or a GitHub Actions workflow into a `.bigit-ci.yml` proposal.

1. Open the **Pipeline editor** and select **Convert CI config**.
2. In **Convert from**, choose **GitLab CI (.gitlab-ci.yml)** or **GitHub Actions workflow**.
3. Paste the configuration into **Configuration to convert** (at most 128 KiB). Leave secrets out: use CI/CD variables for them.
4. Select **Convert**. BiGit runs the conversion as an AI task.
5. Review the proposed `.bigit-ci.yml`, its lint result and the notes about what changed.
6. Select **Use this configuration** to load it into the editor (the button reads **Replace the editor content** when you have unsaved changes, which it replaces), fix any errors, then commit it from your Git client as described in [CI/CD](ci-cd.md#pipeline-editor-and-ci-lint).

The helper only proposes text. It does not commit anything or change your project. You need the Developer role, and the project's AI quotas apply. See [AI assist](ai-assist.md).

## Runners

GitLab Runner cannot connect to BiGit. Install `bigit-runner` instead and register it with a registration token from the project's, group's or instance's runner settings. See [Runners](ci-cd.md#runners).

- Executors: `docker` and `shell`. There is no Kubernetes, VirtualBox or other executor.
- Tags, "run untagged jobs", "protected refs only", pausing and a maximum job timeout work as in GitLab.
- The registration token is read from a file or an environment variable, never from the command line.

## Container registry

- Image names keep the same shape: `registry.example.com/<group>/<project>[/<name>]:<tag>`. Only the host changes, so update `docker login`, image references and pull secrets.
- Log in with a personal access token (`read_registry`, `write_registry`), a deploy token or `CI_JOB_TOKEN`. Accounts with two-factor authentication cannot use their password.
- There are no anonymous pulls, even for internal projects.
- In CI, logging in with `$CI_REGISTRY_USER` and `$CI_REGISTRY_PASSWORD` works as before.

To copy images, pull them from GitLab and push them to BiGit, for example with `skopeo`:

```bash
skopeo copy --all \
  docker://registry.gitlab.example.com/team/api:1.4.0 \
  docker://registry.example.com/team/api:1.4.0
```

See [Container registry](container-registry.md).

## Package registry

| Format | GitLab URL | BiGit URL |
|---|---|---|
| npm (instance) | `https://gitlab.example.com/api/v4/packages/npm/` | `https://bigit.example.com/api/v1/packages/npm/` |
| npm (project) | `.../api/v4/projects/<id>/packages/npm/` | `.../api/v1/projects/<id>/packages/npm/` |
| Generic | `.../api/v4/projects/<id>/packages/generic/<name>/<version>/<file>` | `.../api/v1/projects/<id>/packages/generic/<name>/<version>/<file>` |
| Cargo | none | `sparse+https://bigit.example.com/api/v1/packages/cargo/<namespace>/index/` |

- The `PRIVATE-TOKEN`, `DEPLOY-TOKEN` and `JOB-TOKEN` headers work as in GitLab.
- Maven, PyPI, NuGet, Conan, Composer, Go, Helm and other formats are not available.
- A generic file name can be uploaded only once per version.

See [Package registry](package-registry.md).

## Webhooks

Payloads follow GitLab's format (`object_kind`, `user`, `project`, `object_attributes`, `changes`), so most receivers work after two changes:

1. Read the event from `X-BiGit-Event` instead of `X-Gitlab-Event`.
2. Verify `X-BiGit-Signature-V2` (or `X-BiGit-Signature`) instead of comparing `X-Gitlab-Token`. BiGit never sends the secret token.

Other differences:

- User email addresses in payloads are `[REDACTED]`.
- Failed deliveries are retried 3 times (GitLab does not retry). Use `X-BiGit-Delivery` to ignore duplicates.
- Plain `http` URLs and internal addresses need your administrator's allowlist, and TLS is always verified.
- Events: push, tag push, issue, confidential issue, merge request, note, confidential note, pipeline and job. Wiki, release, deployment, member, emoji, feature flag and registry events are not sent.

See [Webhooks](webhooks.md).

## Not available in BiGit

BiGit leaves out these GitLab features:

- Sign-in with SSO, OIDC, LDAP or SAML, and public sign-up. Users are invited by an administrator and sign in with a password plus two-factor authentication or passkeys.
- Public visibility.
- Forks and merge requests from forks.
- Epics, roadmaps, time tracking, GitLab Pages, environments and deployment pages, a security dashboard, the Web IDE and the GraphQL API.
- Kubernetes executors and Helm charts.
- Group wikis.
- GitLab CI features outside the supported subset (see above).
