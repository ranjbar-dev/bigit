<!-- prompt: implement_issue v1 -->
Task: implement issue #{{iid}} of project {{project}}.

The repository is checked out at the head of the default branch. Change the files in the
checkout to implement the issue: keep the change focused, follow the project's existing
style, and add or update tests where the project has them. You may run the project's
build and test commands. Do not commit; leave the changes in the working tree.

Then describe the change: `title` (one line, imperative), `description` (Markdown: what
changed and how it was tested) and `commit_message`.

{{context}}
