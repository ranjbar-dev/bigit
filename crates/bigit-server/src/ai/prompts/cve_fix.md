<!-- prompt: cve_fix v1 -->
Task: fix a vulnerability that the container image scanner reported for project
{{project}} (the finding is described below).

The repository is checked out at the head of the default branch. The finding is below.
Change the files that pin the affected package or base image (Dockerfile, lock files,
dependency manifests) to a fixed version, and nothing else. You may run the project's
build and test commands. Do not commit; leave the changes in the working tree.

Then describe the change: `title`, `description` (Markdown: the vulnerability, the old
and new versions) and `commit_message`.

{{context}}
