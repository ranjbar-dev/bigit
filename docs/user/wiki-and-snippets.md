# Wiki and snippets

Each project has a wiki for longer documentation. Snippets store small pieces of code or text, either on their own (personal snippets) or in a project. Both are kept in Git repositories, so every change is versioned and you can clone them.

A Maintainer can turn the wiki or project snippets off: open **Settings > General**, expand **Visibility, project features, permissions**, clear **Wiki** or **Snippets** and select **Save changes**. A turned-off feature leaves the sidebar, and its pages and Git repository are not found until it is turned on again. Nothing is deleted.

## Project wiki

The wiki uses GitLab's URLs: `/<group>/<project>/-/wikis/<page>`. The wiki repository is created when the first page is saved.

| Action | Minimum role |
|---|---|
| Read pages, history and attachments | Guest (any signed-in user on an internal project) |
| Create, edit, rename and delete pages, upload attachments, push to the wiki repository | Developer |

### Pages

- Pages are written in Markdown. Other markup formats (AsciiDoc, RDoc, Org) are not supported.
- A page's address (its slug) comes from its title: spaces become `-`. Use `/` in a title to create pages in directories, for example `guide/getting started` becomes `guide/getting-started`.
- The page `home` is the wiki's start page.
- When you change a page's title, the page is renamed (moved) to the new slug.
- Each change is a commit. You can add a commit message.
- If someone else saved the page after you opened it, your save is refused so you do not overwrite their change. Reload the page and apply your edit again.

Titles cannot contain `\ : * ? " < > | # % [ ]`, segments cannot start or end with `.`, the first directory cannot be `uploads`, and a slug cannot end in `.md`. Slugs can have at most 20 levels.

### Links between pages

| Syntax | Result |
|---|---|
| `[[Installation]]` | A link to the page `Installation` |
| `[[Read the setup guide\|guide/setup]]` | A link with your own text |
| `[Setup](guide/setup)` | A relative Markdown link to a wiki page |

### Sidebar

The page named `_sidebar` is the wiki's sidebar. Create or edit it like any other page to choose what the sidebar shows.

### History

Every page has a history: the list of commits that changed it. You can view an older version of the page and compare two versions as a diff.

### Attachments

You can attach files (up to 10 MiB each) to wiki pages. They are committed to the wiki repository under `uploads/` and linked with a Markdown link. PNG, JPEG, GIF and WebP images are shown inline; other files are downloaded.

### Clone the wiki

The wiki is a separate Git repository with one branch, `main`:

```bash
git clone https://bigit.example.com/<group>/<project>.wiki.git
git clone git@bigit.example.com:<group>/<project>.wiki.git
```

Over HTTPS, sign in with your user name and a personal access token (or your password if you do not use two-factor authentication). Project, deploy and CI job tokens do not work for wikis.

When you push:

- only `main` can be pushed, and only as a fast-forward (no force pushes, no other branches),
- every file must be a Markdown page (`.md`) or an attachment under `uploads/`,
- files can be at most 10 MiB, and the wiki at most 10,000 files.

```bash
cd <project>.wiki
echo "# Release process" > release-process.md
git add release-process.md
git commit -m "Add release process page"
git push origin main
```

Wiki changes do not send webhooks and are not included in search.

## Snippets

A snippet holds one to ten files, each up to 1 MiB, with a title and an optional Markdown description (up to 100 KiB). File names cannot contain directories.

### Personal and project snippets

| | Personal snippets | Project snippets |
|---|---|---|
| Belong to | You | A project |
| Who can read a private snippet | Only you | Project members (Guest and higher) |
| Who can read an internal snippet | Every signed-in user | Project members; on an internal project, every signed-in user |
| Who can create | Any signed-in user | Reporter and higher |
| Who can edit and delete | The author | The author, or a Maintainer |

Snippets are **private** or **internal**; there is no public visibility.

### Versions

Every change to a snippet's files is one commit in the snippet's own Git repository. Adding, changing, renaming and deleting files can be combined in one change, but a snippet must always keep at least one file.

Limits: 120 new snippets and 600 changes per user per hour.

### Raw files

Each file has a raw URL that returns the file as plain text, or as a download for files that are not text. It is never rendered as HTML.

```text
https://bigit.example.com/api/v1/snippets/<id>/files/main/<file-name>/raw
https://bigit.example.com/api/v1/projects/<project-id>/snippets/<id>/files/main/<file-name>/raw
```

Replace `main` with a commit ID to get an older version.

### Clone a snippet

```bash
git clone https://bigit.example.com/snippets/<id>.git
git clone https://bigit.example.com/<group>/<project>/snippets/<id>.git
```

SSH works with the same paths, for example `git@bigit.example.com:snippets/<id>.git`.

- Anyone who can read the snippet can clone it, with a password or a personal access token.
- The author (or a project Maintainer for a project snippet) can push to `main`, as a fast-forward only.
- Files must be in the top directory of the repository, at most ten files of up to 1 MiB each.
- A push updates the snippet's file list.

Comments on snippets are not available.
