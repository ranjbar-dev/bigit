# Package registry

Each project can host packages in three formats:

- **npm** packages, for `npm install` and `npm publish`,
- **cargo** crates, through a sparse index,
- **generic** packages: any file, uploaded and downloaded over HTTP.

The package registry is served by the main BiGit host (`bigit.example.com` in this guide), under `/api/v1`.

## Enable packages

Packages are on for new projects. A Maintainer can turn them off in the project's package settings (`packages_enabled`). With packages off, the package pages and every package client endpoint of the project answer "not found".

The settings also show the storage the project's packages use, the number of files and the project's quota.

## Who can do what

| Action | Minimum role |
|---|---|
| Read and install packages | Reporter |
| Publish packages, change npm dist-tags, yank and unyank crates | Developer |
| Deprecate and unpublish npm packages, delete packages and package files | Maintainer |

A package version can never be changed once published. Publishing the same version again is refused.

A package name belongs to one project per top-level group (or user namespace) and package type, because an npm scope and a cargo index span the whole namespace.

## Authentication

Package clients use tokens, never passwords:

| Credential | Read | Publish |
|---|---|---|
| Personal access token | `read_package`, `write_package`, `read_api` or `api` | `write_package` or `api` |
| Deploy token or project access token | `read_package` or `write_package` | `write_package` |
| `CI_JOB_TOKEN` | its own project | its own project (a package published from CI is linked to its pipeline) |

Deploy tokens can never delete packages. `CI_JOB_TOKEN` acts at most with the Developer role.

You can send the token in any of these forms:

- `Authorization: Bearer <your-token>`
- `Authorization: <your-token>` (what cargo sends)
- HTTP Basic authentication with any user name and the token as the password
- the `PRIVATE-TOKEN`, `DEPLOY-TOKEN` or `JOB-TOKEN` header

Send only one credential per request. Without a credential the answer is 401, with a token that lacks a package scope 403, and for a project you cannot see 404, each in the client's own error format.

Create personal access tokens in your user settings (see [Account security](account-security.md)).

## npm

npm packages must be scoped, and the scope is the path of the project's top-level group or user namespace. For a project in the group `team`, packages are named `@team/<name>`. Versions must be valid SemVer.

### Configure npm

There are two registry URLs:

- the instance-level registry, `https://bigit.example.com/api/v1/packages/npm/`, which finds the project that holds `@team/<name>` within the `team` namespace,
- the project-level registry, `https://bigit.example.com/api/v1/projects/<project-id>/packages/npm/`.

Add this to the `.npmrc` of your project or your home directory, and set `BIGIT_TOKEN` in your environment:

```ini
@team:registry=https://bigit.example.com/api/v1/packages/npm/
//bigit.example.com/api/v1/packages/npm/:_authToken=${BIGIT_TOKEN}
```

To use the project-level registry instead:

```ini
@team:registry=https://bigit.example.com/api/v1/projects/<project-id>/packages/npm/
//bigit.example.com/api/v1/projects/<project-id>/packages/npm/:_authToken=${BIGIT_TOKEN}
```

Check the setup with `npm whoami --registry https://bigit.example.com/api/v1/packages/npm/` or `npm ping`.

### Publish and install

```bash
npm publish
npm install @team/my-lib
```

- Each publish uploads one version and one tarball. BiGit checks that the tarball matches its checksums and its `package.json`.
- When you publish a new package name to the instance-level registry, it is stored in the project of the token for deploy, project and job tokens. With a personal access token it goes to the namespace's `packages` project, which BiGit creates the first time if you are a Maintainer of the group.
- There is no proxy to the public npm registry: only packages stored in BiGit are served.

In a pipeline, publish with the job token:

```yaml
publish:
  image: node:22-alpine
  rules:
    - if: $CI_COMMIT_TAG
  script:
    - echo "@team:registry=${CI_API_V1_URL}/projects/${CI_PROJECT_ID}/packages/npm/" > .npmrc
    - echo "${CI_API_V1_URL#https:}/projects/${CI_PROJECT_ID}/packages/npm/:_authToken=${CI_JOB_TOKEN}" >> .npmrc
    - npm publish
```

### Dist-tags, deprecate and unpublish

```bash
npm dist-tag add @team/my-lib@2.0.0 next
npm dist-tag rm @team/my-lib next
npm deprecate @team/my-lib@1.0.0 "Use 2.x"
npm unpublish @team/my-lib@1.0.0
```

- Adding and removing dist-tags needs the Developer role. The `latest` tag cannot be removed.
- `npm deprecate` and `npm unpublish` need the Maintainer role.

## Cargo

Each group (top-level or nested) and user namespace has a sparse cargo index:

```text
sparse+https://bigit.example.com/api/v1/packages/cargo/<namespace-path>/index/
```

### Configure cargo

In `.cargo/config.toml` (in your project or `~/.cargo/config.toml`):

```toml
[registries.bigit]
index = "sparse+https://bigit.example.com/api/v1/packages/cargo/team/index/"
credential-provider = "cargo:token"
```

Give cargo your token in one of these ways:

```bash
cargo login --registry bigit
# or
export CARGO_REGISTRIES_BIGIT_TOKEN="<your-token>"
```

The index always needs authentication, also for downloads.

### Publish

To allow publishing only to BiGit, add this to the crate's `Cargo.toml`:

```toml
[package]
publish = ["bigit"]
```

Then publish:

```bash
cargo publish --registry bigit
```

BiGit picks the project that stores the crate in this order:

1. The project that already holds the crate name.
2. The project named in `package.metadata.bigit.project` (a path inside the namespace, relative or full).
3. The token's own project (deploy, project and job tokens).
4. The namespace's `packages` project, created the first time by a group Maintainer.

```toml
[package.metadata.bigit]
project = "rust-crates"
```

Crate names follow crates.io rules: names that differ only in case or in `-` versus `_` are the same crate. Versions are SemVer and must be unique ignoring build metadata.

### Use a crate

```toml
[dependencies]
my-lib = { version = "1.2", registry = "bigit" }
```

### Yank

```bash
cargo yank --registry bigit --version 1.2.0 my-lib
cargo yank --registry bigit --version 1.2.0 --undo my-lib
```

Yanking needs the Developer role and shows in the index at once. Cargo's owner commands (`cargo owner`) are not supported: access follows project membership.

## Generic packages

Generic packages store any file under a package name and version.

### Upload

```bash
curl --fail --header "PRIVATE-TOKEN: <your-token>" \
     --upload-file tool.tar.gz \
     "https://bigit.example.com/api/v1/projects/<project-id>/packages/generic/tool/1.2.3/tool.tar.gz"
```

In a pipeline, use the job token:

```bash
curl --fail --header "JOB-TOKEN: $CI_JOB_TOKEN" \
     --upload-file tool.tar.gz \
     "${CI_API_V1_URL}/projects/${CI_PROJECT_ID}/packages/generic/tool/${CI_COMMIT_TAG}/tool.tar.gz"
```

- Names, versions and file names are 1 to 255 characters from `A-Z`, `a-z`, `0-9`, `.`, `_` and `-` (versions may also contain `+`; file names also `+`, `~` and `@`). They cannot start with `.` or `-`, and `latest` is not a valid version.
- A file name can be uploaded only once per version (409 on a second upload).
- The answer contains the file's SHA-256 (`file_sha256`).
- Add `?status=hidden` to keep the version out of the package list.

### Download

```bash
curl --fail --header "PRIVATE-TOKEN: <your-token>" --output tool.tar.gz \
     "https://bigit.example.com/api/v1/projects/<project-id>/packages/generic/tool/1.2.3/tool.tar.gz"
```

Use `latest` as the version to get the newest version by SemVer order:

```bash
curl --fail --header "PRIVATE-TOKEN: <your-token>" --output tool.tar.gz \
     "https://bigit.example.com/api/v1/projects/<project-id>/packages/generic/tool/latest/tool.tar.gz"
```

## Browse and delete packages

The project's package list shows each package's type, name, latest version and last update. A package's page shows its versions, its files with size and SHA-256, the README (npm and cargo), install instructions and the pipeline that published it.

A Maintainer can delete a package version or a single file. Deletes are recorded in the audit log.

The same data is available from the API:

| Endpoint | Purpose |
|---|---|
| `GET /projects/:id/packages` | List packages (`package_type`, `package_name`, `status=default`, `hidden` or `yanked`) |
| `GET /projects/:id/packages/:package_id` | A package with its files and versions |
| `GET /projects/:id/packages/:package_id/package_files/:file_id/download` | Download a file |
| `DELETE /projects/:id/packages/:package_id` | Delete a package version |
| `GET` or `PUT /projects/:id/packages/settings` | `packages_enabled`, storage used and quota |

## Limits and quotas

Your administrator sets these limits. The defaults are:

| Limit | Default |
|---|---|
| npm tarball | 256 MiB |
| Cargo crate | 128 MiB |
| Generic file | 5 GiB |
| Storage per project (all package types) | 50 GiB |

Uploads over a limit or over the project's quota are refused (413). npm tarballs and `.crate` files may unpack to at most 1 GiB and 100,000 entries, and must not contain absolute paths, `..`, links or device files. Publishing is limited to 600 uploads per user per hour.
