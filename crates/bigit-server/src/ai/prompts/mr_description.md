<!-- prompt: mr_description v1 -->
Task: write the title and description of a merge request in project {{project}}.

The repository is checked out at the source branch's head. The commits and the diff of the
change are below. Write `title` (one line, imperative, at most 72 characters) and
`description` (Markdown with the sections "What does this MR do?" and "How was it
tested?"; say "Not stated" where the change does not tell).

{{context}}
