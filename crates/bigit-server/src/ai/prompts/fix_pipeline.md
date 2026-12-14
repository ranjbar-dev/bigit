<!-- prompt: fix_pipeline v1 -->
Task: fix a failed CI job of project {{project}} (the job is described below).

The repository is checked out at the commit the job ran on. The end of the job's log is
below. Find the cause of the failure and change the files in the checkout to fix it (the
code, the tests, or the CI configuration `.bigit-ci.yml`, whichever is wrong). You may run
the project's build and test commands. Do not commit; leave the changes in the working
tree.

Then describe the fix: `title` (one line), `description` (Markdown: the cause and the
fix) and `commit_message`.

{{context}}
