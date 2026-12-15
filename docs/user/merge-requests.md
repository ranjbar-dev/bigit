# Merge requests

A merge request proposes merging the changes of a source branch into a target branch of the same project. It is where code is reviewed, discussed, approved, tested by pipelines and merged. Merge requests are numbered per project and referenced as `!3`.

You need the Reporter role to view merge requests on a private project (every signed-in user can view them on an internal project) and the Developer role to create them.

## Create a merge request

1. Push your branch.
2. Start the merge request in one of these ways:
   - Select **Create new** ("+") in the top bar and choose **New merge request**.
   - On **Branches**, select **Merge request** next to your branch.
   - Open **Merge requests** in the sidebar and select **New merge request**.
3. Choose the **Source branch** and **Target branch**. The page shows the commits and changed files that will be merged.
4. Enter a **Title (required)** and a **Description**.
5. Optionally select **Mark as draft**.
6. Under **Merge options**, choose whether to **Delete source branch when merge request is accepted** and, if the project allows it, to **Squash commits when merge request is accepted**. The project's merge request settings set the defaults.
7. Set **Assignees**, **Reviewers**, **Labels** and **Milestone** in the side panel.
8. Select **Create merge request**.

You can also open the new merge request page with the branches already filled in:

```text
https://bigit.example.com/my-group/my-project/-/merge_requests/new?merge_request[source_branch]=my-feature&merge_request[target_branch]=main
```

Only one open merge request can exist for the same source and target branch. Both branches must be in the same project; forks are not supported.

## Draft merge requests

A draft merge request can't be merged. Use it for work in progress. Select **Mark as draft** when you create it, or on the merge request page; select **Mark as ready** when it is ready for review and merging.

## The merge request page

The header shows the state, the source and target branches, and the merge widget. Below it are four tabs:

- **Overview**: the description, the activity timeline with comments and system notes, and the merge widget.
- **Commits**: the commits in the source branch that are not in the target.
- **Pipelines**: the pipelines for the merge request. See [CI/CD](ci-cd.md).
- **Changes**: the diff, with a file browser.

The sidebar shows **Assignees**, **Reviewers** (with their review state), **Labels**, **Milestone**, the **Notifications** switch, the participants, the reference with **Copy reference**, and **Copy source branch name**.

The author, and members with the Developer role or higher, can edit the title and description and close or reopen the merge request. Assignees, reviewers, labels and the milestone need the Developer role. Up to 20 assignees and 20 reviewers can be set; assignees and reviewers need at least the Reporter role. Both editors open a searchable list of the project's members (as for [issue assignees](issues.md#edit-an-issue)); Guests are shown but can't be chosen.

## Review changes

On **Changes**:

- Select **Show file browser** or **Hide file browser** to toggle the list of changed files. Tick the checkbox next to a file to mark it as viewed; it stays marked for you.
- Very large files start collapsed. Select **Load diff** or **Expand file** to see them.
- The diff is shown inline (unified).

### Comment on a line

1. Hover over a line in the diff and select the comment button for that line.
2. Write your comment.
3. Select **Start thread**.

Diff comments are threads that can be resolved. You can comment on the latest version of the changes. When a later push changes the line, the thread is marked as outdated.

### Compare versions

Every push to the source branch creates a new version of the merge request. On **Changes**, use **Compare** to choose what to compare: the target branch (base) or an older version, **and** the version to show. This lets you review only what changed since your last review.

### Reply and resolve threads

- Select **Reply** to answer in a thread.
- Select **Resolve thread** when the discussion is done, or **Unresolve thread** to reopen it.

The merge request author and members with the Developer role or higher can resolve threads. A project can require every thread to be resolved before merging.

On **Overview**, you can also add a general comment: choose **Comment** for a plain comment or **Start thread** for a resolvable discussion.

## Suggest changes

When you comment on a diff line, select **Insert suggestion** in the editor toolbar. BiGit inserts a fenced code block with the info string `suggestion:-0+0` containing the current line. Edit the line to what it should be and post the comment.

To cover more lines, change the numbers: `suggestion:-1+2` replaces the commented line together with 1 line above and 2 lines below.

People with the Developer role or higher can apply suggestions on an open merge request:

- Select **Apply suggestion** to commit one suggestion to the source branch.
- Or select **Add suggestion to batch** on several suggestions, then **Apply N suggestions** to commit them all in one commit. Select **Remove from batch** to take one out.

The commit is authored by the person who wrote the suggestion and committed by the person who applied it. A suggestion that was already applied, or whose lines changed since, can't be applied.

## Reactions

Select **Add reaction** under the description or a comment to react with an emoji. Pick the same emoji again to remove your reaction.

## Approvals

The merge widget shows the approval state. Members with the Developer role or higher can select **Approve**, and **Revoke approval** to take it back. Authors can't approve their own merge requests.

The number of required approvals comes from the **Required approvals** setting of the protected branch rule for the target branch. See [Protected branches and tags](repositories.md#protected-branches-and-tags). Without such a rule, approval is optional.

An approval applies to the commit that was the head when it was given. If **Remove all approvals when commits are added to the source branch** is on in the merge request settings, a new push resets the approvals.

## Merge checks

The merge widget lists the checks that must pass before merging. **Ready to merge!** means they all pass; otherwise it shows **Merge blocked** and the failing checks:

- Merge request is open
- Merge request is not a draft
- Source branch has commits to merge
- No merge conflicts
- Source branch is up to date with the target (fast-forward merges only)
- All threads are resolved (when the project requires it)
- All required approvals are given
- Pipeline must succeed (when the project requires it)
- Code owners approved (when a protected branch rule requires Code Owner approval; this can't be given yet, so it blocks merging)

When there are conflicts, the widget lists the **Conflicting files**. Resolve them locally, for example by merging or rebasing the target branch into your source branch, and push.

## Merge

To merge, you need the right to merge into the target branch: the Developer role, or the level set as **Allowed to merge** on its protected branch rule.

1. In the merge widget, choose the options:
   - **Delete source branch**
   - **Squash commits**, when the project allows it
   - **Edit commit message**, to change the merge or squash commit message
2. Select **Merge**.

If someone pushed to the source branch after you loaded the page, the merge is refused; reload and try again. Only one merge can run at a time for a merge request.

### Merge methods

The project's merge method decides what the merge does:

| Method | Result |
|---|---|
| **Merge commit** | Creates a merge commit on the target branch, even when a fast-forward would be possible. |
| **Squash and merge** | Squashes the source branch into one commit on the target branch. No merge commit is created. |
| **Fast-forward merge** | Moves the target branch to the source branch. No merge commit is created. The source branch must contain the target branch; if it doesn't, select **Rebase** in the merge widget first. |

### Squash

With the **Merge commit** or **Fast-forward merge** method, you can still squash a single merge request: select **Squash commits**. The source branch's commits then become one commit on the target branch, without a merge commit, as with **Squash and merge**. The squash commit is authored by the merge request's author. Whether the **Squash commits** option is offered, and whether it is selected by default, depends on the project's **Squash commits when merging** setting.

### Merge when pipeline succeeds

When a pipeline for the latest commit is still running and every other check passes, select **Merge when pipeline succeeds**. When the pipeline succeeds, BiGit merges automatically as you, checking everything again. The widget shows who set it.

The automatic merge is canceled when the pipeline fails, when a check no longer passes, or when someone pushes to the source branch. To cancel it yourself, select **Cancel auto-merge**.

## Close issues automatically

Write a closing keyword followed by issue references in the merge request description or in a commit message:

```text
Closes #12
Fixes #12, #13 and my-group/other-project#7
Resolves issue #20
```

The keywords are `close`, `closes`, `closed`, `closing`, `fix`, `fixes`, `fixed`, `fixing`, `resolve`, `resolves`, `resolved`, `resolving`, `implement`, `implements`, `implemented` and `implementing` (the first letter can be uppercase).

When the merge request is merged into the project's default branch, the referenced issues are closed, as long as the person merging is allowed to close them. After the merge, the widget lists the issues it closed. Merge request references after a keyword are ignored.

## Close or reopen a merge request

Select **Close merge request** to close it without merging, or **Reopen merge request** to reopen it.

## Merge request settings

Maintainers and Owners set the merge behavior under **Merge request settings** (`/<group>/<project>/-/settings/merge_requests`). Other members can view the settings.

- **Merge method:** **Merge commit**, **Squash and merge** or **Fast-forward merge**. See [Merge methods](#merge-methods).
- **Merge options:** **Enable “Delete source branch” option by default**.
- **Squash commits when merging:** **Do not allow** (the option is hidden), **Allow** (offered, unselected), **Encourage** (offered, selected) or **Require** (always squashed).
- **Merge checks:** **Pipelines must succeed**, with **Skipped pipelines are considered successful**, and **All threads must be resolved**.
- **Approval settings:** **Remove all approvals when commits are added to the source branch**.

Select **Save changes** to apply them.

## Find merge requests

The list at `/<group>/<project>/-/merge_requests` has **Open**, **Merged**, **Closed** and **All** tabs with counts. Search titles and descriptions, or select **Filters** to filter by **Author**, **Assignee**, **Reviewer** (each a searchable list of members, with **Any** and **No** choices for assignee and reviewer), **Milestone**, **Labels**, **Draft** (drafts only or ready only) and **Target branch**. Sorting works as in the issue list. Filters are kept in the URL, using the same parameter names as the issue list plus `reviewer_username`, `draft=yes|no` and `target_branch`. See [Find issues](issues.md#find-issues).

### Group merge request lists

Select **Merge requests** in a group's sidebar to list merge requests from every project in the group and its subgroups that you can see. Each one shows its full reference, such as `my-group/my-project!3`.
