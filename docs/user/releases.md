# Releases

A release marks a version of your project. It belongs to a Git tag and adds a name, release notes, links to assets and, optionally, milestones. Releases are listed under `/<group>/<project>/-/releases`, newest release date first.

## Who can do what

| Action | Minimum role |
|---|---|
| See releases | Reporter (any signed-in user on an internal project) |
| Create, edit and delete releases and their links | Developer |

On a protected tag, you also need the right to push that tag (see [Repositories](repositories.md)).

Releases need repository access, so Guests cannot see them, unlike public GitLab projects.

## Create a release

A release needs a tag. You can use an existing tag or let BiGit create one:

- For an existing tag, give its name.
- For a new tag, give the name and the branch, tag or commit to create it from (`ref`). BiGit creates a lightweight tag with the same rules as a push, so protected tag rules apply. Annotated tags with a message are not created this way; push an annotated tag first if you need one.

Each tag can have one release.

A release has:

- **Tag name**: required.
- **Name**: optional; the tag name is used when it is empty.
- **Release notes**: a Markdown description.
- **Release date**: when the release happened. The default is now. A date in the future marks an **upcoming release**.
- **Milestones**: milestones of the project or of its parent groups, by title.
- **Links**: links to assets such as binaries, packages, runbooks or images.

With the API (personal access token with `api`):

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
     --header "Content-Type: application/json" \
     --data '{
       "tag_name": "v1.4.0",
       "ref": "main",
       "name": "1.4.0",
       "description": "## Changes\n\n- Faster clones\n- New search filters",
       "milestones": ["1.4"],
       "assets": {"links": [{"name": "Linux binary", "url": "https://bigit.example.com/api/v1/projects/42/packages/generic/tool/1.4.0/tool-linux-amd64", "link_type": "package"}]}
     }' \
     https://bigit.example.com/api/v1/projects/42/releases
```

If AI assist is enabled for your project, it can draft release notes from the changes between two tags (see [AI assist](ai-assist.md)).

## Assets

Every release automatically includes source code archives of its tag (zip and tar.gz).

You can add up to 50 links per release. Each link has:

- a **name**,
- a **URL**: `http` or `https`, without a user name or password, at most 2048 characters,
- a **type**: `other` (the default), `runbook`, `image` or `package`.

Links can point anywhere, for example to files in the [package registry](package-registry.md) or images in the [container registry](container-registry.md).

Manage links with the API:

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
     --header "Content-Type: application/json" \
     --data '{"name": "Checksums", "url": "https://downloads.example.com/tool/1.4.0/SHA256SUMS", "link_type": "other"}' \
     https://bigit.example.com/api/v1/projects/42/releases/v1.4.0/assets/links
```

Use `PUT` or `DELETE` on `.../assets/links/<link-id>` to change or remove a link.

## Edit and delete releases

You can change a release's name, notes, date, milestones and links. Deleting a release keeps its tag.

## Latest release

The newest release that is not upcoming is always available at a fixed API address:

```text
https://bigit.example.com/api/v1/projects/<project-id>/releases/permalink/latest
```

## Not available

- Release webhooks are not sent.
- The `release:` keyword in CI/CD configuration is not supported. To create a release from a pipeline, call the releases API from a job with a token stored in a [CI/CD variable](ci-cd.md#variables).
