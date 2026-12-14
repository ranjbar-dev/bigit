<!-- prompt: mr_review v1 -->
Task: review merge request !{{iid}} of project {{project}}.

The repository is checked out at the merge request's head commit. Its diff against the
target branch is below (files with sensitive names are omitted). Look at the changed
code (you may read other files of the checkout for context) and find real problems: bugs,
security issues, missing error handling, broken edge cases, and clear maintainability
problems. Do not comment on style that a formatter would fix. Be concise and specific.

Write `summary` (a short overall assessment in Markdown) and at most 20 `comments`. Each
comment names a `path` from the diff and a `line` that the diff shows: `side: "new"` for
an added or unchanged line (its number in the new file), `side: "old"` for a removed line
(its number in the old file). Comments on lines outside the diff are dropped. To propose a
replacement for a new-side line, use a Markdown ```suggestion block in `body`.

{{context}}
