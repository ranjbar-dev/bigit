# Container registry

Every project has its own container registry for Docker and OCI images. The registry has a separate host name, set by your administrator. This guide uses `registry.example.com`; your project's registry page and the `CI_REGISTRY` variable show the real one.

The registry implements the OCI Distribution Specification v1.1 and the Docker Registry HTTP API v2. It accepts Docker and OCI manifests, multi-platform images (manifest lists and image indexes), and OCI artifacts. Docker manifest schema 1 is not accepted.

## Enable or disable the registry

The registry is on for new projects. A Maintainer can turn it off, or turn on [require signed images](#require-signed-images), in the project's registry settings. With the registry off, the project's registry pages and API answer "not found", and pushes are refused.

The registry settings also show:

- the registry host to use with `docker login`,
- the image prefix of the project (`registry.example.com/<group>/<project>`),
- the storage used by the project's images.

## Who can do what

| Action | Minimum role |
|---|---|
| Pull images, see repositories, tags and scan results | Reporter (any signed-in user on an internal project) |
| Push images, request a rescan | Developer |
| Delete tags and repositories, manage cleanup policies, registry settings and trusted signing keys | Maintainer |

Archived projects accept no pushes or deletes. There are no anonymous pulls, even for internal projects: every client must log in.

## Log in

Use a [personal access token](account-security.md) as your password:

- `read_registry` to pull,
- `write_registry` or `api` to push (and to delete, with the Maintainer role).

Accounts with two-factor authentication cannot log in with their password, so use a token.

```bash
echo "<your-token>" | docker login registry.example.com --username <your-username> --password-stdin
```

You can also log in with:

- a deploy token or project access token with `read_registry` or `write_registry`. It works only for its own project and acts by its scopes.
- `CI_JOB_TOKEN` inside a pipeline (see [Use the registry in CI/CD](#use-the-registry-in-cicd)).

Failed logins are rate limited per IP address.

## Image names

An image name starts with the project path. You can add up to three more path segments to keep several images in one project. Names are lowercase.

```text
registry.example.com/<group>/<project>:<tag>
registry.example.com/<group>/<subgroup>/<project>/<name>:<tag>
```

For the project `team/api`:

- `registry.example.com/team/api:1.4.0`
- `registry.example.com/team/api/worker:latest`
- `registry.example.com/team/api/tools/migrate:2024-06`

Each distinct name is a **repository** of the project's registry.

## Push and pull

```bash
docker build -t registry.example.com/team/api:1.4.0 .
docker push registry.example.com/team/api:1.4.0
docker pull registry.example.com/team/api:1.4.0
```

Any OCI-compliant client works the same way, for example `podman`, `buildah`, `crane`, `skopeo` or `oras`.

## Use the registry in CI/CD

Every job has these variables:

| Variable | Value |
|---|---|
| `CI_REGISTRY` | The registry host |
| `CI_REGISTRY_IMAGE` | `<registry host>/<project path>` |
| `CI_REGISTRY_USER` | `gitlab-ci-token` |
| `CI_REGISTRY_PASSWORD` | The job's `CI_JOB_TOKEN` |

With these credentials a job can pull from and push to its own project's registry. Pushing needs a pipeline started by a Developer or higher. The job token cannot delete images and cannot reach other projects.

```bash
echo "$CI_REGISTRY_PASSWORD" | docker login "$CI_REGISTRY" --username "$CI_REGISTRY_USER" --password-stdin
docker push "$CI_REGISTRY_IMAGE:$CI_COMMIT_SHORT_SHA"
```

> Job containers have no Docker daemon by default. Use a daemonless build tool in the job image (the pipeline editor has a **Docker build with Kaniko** template), or ask your administrator which build tooling your runners support. See [CI/CD](ci-cd.md).

To pull an image from another project in CI, use a deploy token of that project stored as a [CI/CD variable](ci-cd.md#variables).

## Repositories and tags

The project's container registry page lists its repositories. For each tag it shows:

- the tag and a short digest,
- the size and platforms,
- who pushed it and when,
- the vulnerability scan result,
- the signature status,
- a `docker pull` command you can copy.

A tag's details include its configuration, its layers and, for multi-platform images, each platform's manifest.

## Vulnerability scanning

BiGit scans images with Trivy:

- right after each push (every platform of a multi-platform image separately),
- every night, for tags pushed or pulled in the last 30 days, with an updated vulnerability database.

A scan is `pending`, `scanning`, `done`, `failed` (after three attempts) or `unsupported` (artifacts that are not images).

Results show the number of findings per severity. The findings list shows each vulnerability with its ID, package, installed version, fixed version, severity and a link, and you can filter it by severity.

A Developer can request a rescan of a tag.

If AI assist is enabled for the project, you can ask for a draft merge request that fixes a finding (see [AI assist](ai-assist.md)).

## Image signing with cosign

BiGit stores cosign signatures and attestations next to the image (as OCI referrers, or with cosign's `sha256-<digest>.sig` tags) and checks signatures against the project's **trusted signing keys**.

### Add a trusted key

Trusted keys are public keys (`cosign.pub`, ECDSA P-256 or Ed25519). Keys apply at three levels:

- project keys, added by project Maintainers,
- group keys, added by group Maintainers, which apply to every project in the group and its subgroups,
- instance keys, added by administrators, which apply to every project.

Adding a key checks unverified images again. Removing a key removes its verifications at once.

Keyless signing (Fulcio and Rekor) is not supported.

### Sign an image

Sign by digest with your private key:

```bash
cosign generate-key-pair
cosign sign --key cosign.key registry.example.com/team/api@sha256:<digest>
```

Then add `cosign.pub` as a trusted key of the project or one of its groups.

Each tag shows one of three signature states:

- verified, with the name of the trusted key,
- signed, but not by a trusted key,
- unsigned.

### Require signed images

With **require signed images** on, pulling an image (by tag or digest) that has no signature verified by a trusted key fails with the error "image is not signed by a trusted key".

These pulls are always allowed:

- signatures and attestations themselves,
- the vulnerability scanner,
- the `CI_JOB_TOKEN` of a job that is still running, so a pipeline can push an image and sign it before anyone pulls it.

Denied pulls are recorded in the audit log.

## Cleanup policies

A cleanup policy deletes old tags on a schedule. A Maintainer sets it up in the project's registry settings:

| Setting | Values |
|---|---|
| Enabled | On or off |
| Run cleanup | Every day, 7 days, 14 days, month or 3 months |
| Keep the most recent | 1, 5, 10, 25, 50 or 100 tags per image |
| Remove tags older than | 7, 14, 30, 60 or 90 days |
| Remove tags matching | A regular expression (RE2 syntax) that must match the whole tag name |
| Keep tags matching | A regular expression; matching tags are never removed |

For each image, the policy works like GitLab's:

1. It takes the tags that match "Remove tags matching" and do not match "Keep tags matching". Without a "Remove tags matching" pattern, nothing is removed. To consider every tag, use `.*`.
2. It skips the most recently pushed of these tags, as many as "Keep the most recent" says.
3. It removes the rest that are older than "Remove tags older than" (or all of the rest when no age is set).

The `latest` tag is never removed.

Before you turn a policy on, run a **dry run**: it lists the tags the policy would delete now (up to 1000), without deleting anything. The policy shows when it last ran, how many tags it deleted and when it runs next.

## Delete tags and repositories

A Maintainer can delete a single tag or a whole repository. Deletes are recorded in the audit log.

Deleting tags does not free disk space at once. Unreferenced layers are removed by garbage collection, which runs daily (or when an administrator starts it) and keeps anything referenced in the last 24 hours.

## API

The REST API under `https://bigit.example.com/api/v1` covers the registry:

| Endpoint | Purpose |
|---|---|
| `GET /projects/:id/registry/repositories` | List repositories |
| `GET /projects/:id/registry/repositories/:rid/tags` | List tags with scan and signature status |
| `DELETE /projects/:id/registry/repositories/:rid/tags/:tag` | Delete a tag |
| `POST /projects/:id/registry/repositories/:rid/tags/:tag/scan` | Request a rescan |
| `GET /projects/:id/registry/repositories/:rid/tags/:tag/vulnerabilities` | List findings (`severity=CRITICAL,HIGH`) |
| `GET` or `PUT /projects/:id/registry/cleanup_policy` | Read or set the cleanup policy |
| `POST /projects/:id/registry/cleanup_policy/dry_run` | Preview the cleanup |
| `GET` or `PUT /projects/:id/registry/settings` | `registry_enabled`, `require_signed_images` |
| `GET`, `POST`, `DELETE /projects/:id/signing_keys` | Trusted keys (also under `/groups/:id`) |

The OCI catalog endpoint (`/v2/_catalog`) is disabled; use the repository list instead, which only shows what you may read.
