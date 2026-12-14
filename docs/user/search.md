# Search

BiGit's global search finds projects, issues, merge requests, users and code across the instance. It only ever shows what you are allowed to read. You must be signed in to search.

## Scopes

Each search looks in one scope:

| Scope | Searches | Notes |
|---|---|---|
| Projects | Projects you can see | |
| Issues | Issue titles and descriptions | Confidential issues only where you are Reporter or higher, the author or an assignee |
| Merge requests | Merge request titles and descriptions | Needs Reporter (any signed-in user on an internal project) |
| Users | Active users | |
| Code | Files on each project's default branch | Needs Reporter (any signed-in user on an internal project) |

You can narrow any search to one project or one group (the group includes its subgroups).

## Search syntax

- **Words** match whole words, ignoring case. Every word must match: `login timeout` finds items that contain both words.
- **Phrases** in double quotes match the words in that order: `"connection refused"`.
- A search must contain at least one word, and can have at most 256 characters and 32 words and filters.
- Wildcards (`*`, `?`) and regular expressions are not supported. A search that uses them is refused.

There is no `OR`, no exclusion of words and no field syntax for projects, issues, merge requests or users.

## Code search

Code search covers the **default branch** of each project. Other branches and older commits are not searched. The index is updated after pushes to the default branch, so new code can take a moment to show up.

In code, identifiers are also split into their parts: `parseConfig` and `parse_config` are both found by `parse` and by `config`.

Code search supports these filters. Put `-` in front of a filter to exclude matches.

| Filter | Matches | Example |
|---|---|---|
| `filename:` | The file name | `filename:Dockerfile` |
| `path:` | Files under a directory | `path:src/net` |
| `extension:` | The file extension | `extension:rs` |
| `lang:` or `language:` | The language detected from the extension | `lang:rust` |

Examples:

```text
retry_policy lang:rust
"fn main" path:crates/bigit-runner
TODO -path:vendor extension:ts
```

Language names come from file extensions, for example Rust, TypeScript, JavaScript, Go, Python, Java, C, C++, C#, Ruby, PHP, HTML, CSS, Shell, Swift, Kotlin, SQL, Markdown, YAML, JSON and TOML.

These files are not indexed:

- files over 1 MiB, binary files and files that are not UTF-8,
- minified files and lock files,
- vendored directories such as `node_modules/` and `vendor/`,
- files beyond the first 50,000 files or 512 MiB of a project.

Each code result shows the project, the file path and up to 12 matching lines in up to 3 snippets, with the matches highlighted.

## Results

- Results are ranked by relevance.
- You can page through at most 1000 results. Refine your search if what you need is not in them.
- A page can show fewer results than the page size: results are checked against your current permissions before they are shown, so a change of access applies at once.

## Search with the API

```bash
curl --fail --header "Authorization: Bearer <your-token>" \
  "https://bigit.example.com/api/v1/search?scope=blobs&search=retry_policy%20lang:rust&group_id=team"
```

- `scope` is `projects`, `issues`, `merge_requests`, `users` or `blobs` (code; `code` also works).
- `project_id` or `group_id` (an ID or a full path) narrows the search.
- `page` starts at 1, and `per_page` is at most 100.
- Search is limited to 1800 requests per user per hour.

## Command palette

Press **Ctrl+K** (**Cmd+K** on macOS) to open the command palette. Type to filter, then press **Enter**.

The palette lists:

- the pages of the current project or group, and your main pages,
- your settings pages,
- create actions, such as a new issue, merge request, group or project,
- the theme choices (light, dark, system),
- **Help** (this guide) and **Keyboard shortcuts**.

You can also open it by pressing `/` or `s` when you are not typing in a field. See [Keyboard shortcuts](keyboard-shortcuts.md) for other shortcuts.
