# Issues

Use issues to track bugs, features and tasks. Each issue has a title, a Markdown description, comments, and optional labels, assignees, a milestone and a due date. Issues are numbered per project and referenced as `#12`, or `my-group/my-project#12` from another project.

## Create an issue

1. In the project, select **Issues** in the sidebar, then **New issue**. You can also use **Create new** ("+") in the top bar.
2. Enter a **Title (required)** and a **Description**.
3. Optionally select **This issue is confidential**. See [Confidential issues](#confidential-issues).
4. If you have the Reporter role or higher, set **Assignees**, **Labels** and **Milestone** in the side panel.
5. Select **Create issue**.

Anyone who can see the project's issues can create one, including Guests and, on internal projects, every signed-in user.

## Write descriptions and comments

The description and comment editor supports Markdown, with **Write** and **Preview** tabs and a toolbar for bold, italic, code, links, lists, checklists and quotes. Keyboard shortcuts: `Ctrl+B` bold, `Ctrl+I` italic, `Ctrl+K` link, and `Ctrl+Enter` to submit (`⌘` instead of `Ctrl` on macOS).

- **Attachments:** drag a file onto the editor, paste it, or select the paperclip. Files can be up to 10 MiB. PNG, JPEG, GIF and WebP images are shown inline; other files are links.
- **References:** `#12` links an issue, `!3` a merge request, and `@username` mentions a person. Use `my-group/my-project#12` for another project. References link only to things the reader is allowed to see.
- **HTML:** common tags work, such as `<br>`, `<kbd>`, `<details>`, `<img width="200">`, tables and `<p align="center">`. Scripts, styles and forms are removed.
- **Images from other sites** are loaded by BGit for you, so the other site does not see who reads the page.

### Task lists

A checklist in the description becomes a task list:

```text
- [ ] Write the migration
- [x] Update the docs
```

People who can edit the issue can tick and untick tasks directly in the rendered description. If someone else changed the description in the meantime, the change is refused and the page reloads the latest text.

## Edit an issue

Open the issue to see its description, the activity timeline with comments and system notes, and the sidebar.

- Select **Edit** to change the title and description, then **Save changes**.
- Select **Close issue** or **Reopen issue**.
- In the sidebar, select **Edit** next to **Assignees**, **Labels**, **Milestone**, **Due date** or **Confidentiality**. Changes apply immediately. With no assignee, select **assign yourself**.
- The **Assignees** list opens with the people who can be assigned: members of the project and of its parent groups. Current assignees come first, then you, then everyone else by username, with each person's role. Type to search by username or name, and select a person (or press Enter) to add or remove them; the list stays open so you can pick several. More people load when you scroll to the end or select **Load more users**. Press Escape to close the editor.
- Use **Copy reference** to copy the issue's reference.

The author, assignees and members with the Reporter role or higher can edit the title and description and close or reopen the issue. Labels, assignees, the milestone and the due date need the Reporter role. An issue can have up to 20 assignees.

## Comments and threads

At the bottom of the issue, write a comment and choose its type:

- **Comment** adds a general comment.
- **Start thread** opens a discussion that can be resolved.

Select **Reply** to answer in a thread, and **Resolve thread** when the discussion is settled. You can edit or delete your own comments; Maintainers and Owners can edit or delete anyone's.

To react, select **Add reaction** under the issue or a comment and pick an emoji. Pick the same emoji again to remove your reaction.

## Confidential issues

A confidential issue is visible only to:

- members with the Reporter role or higher
- the issue's author
- its assignees

Everyone else can't see it, and it is left out of lists, counts, search results and references. To change an existing issue, select **Edit** next to **Confidentiality** in the sidebar and choose **Turn on confidentiality** or **Turn off confidentiality**.

## Labels

Labels categorize issues and merge requests. Select **Labels** in the project or group sidebar to manage them.

To create a label:

1. Select **New label**.
2. Enter a **Label title**, an optional description, and a color (pick one of the **Suggested colors** or enter a hex code such as `#cc338b`).
3. Select **Create label**.

You need the Reporter role to create, edit or delete labels. Label titles must be unique and can't contain commas.

Group labels are available in every project of the group and its subgroups. A project's labels page lists them under **Labels inherited from parent groups**; manage them from the group.

### Scoped labels

A label whose title contains `::` is scoped, for example `priority::high` or `workflow::in review`. The part before the last `::` is the scope. An issue can have only one label per scope: adding `priority::low` removes `priority::high`. Scoped labels are shown with their scope and value as two halves.

## Milestones

Milestones group issues into a time period, such as a release or a sprint. Projects and groups both have milestones. A group milestone can be used on issues of every project in that group and its subgroups.

To create a milestone:

1. Select **Milestones** in the sidebar, then **New milestone**.
2. Enter a **Title**, and optionally a **Start date**, a **Due date** and a description.
3. Select **Create milestone**.

The milestone page shows its progress and its **Open issues** and **Closed issues**. Use **Edit milestone**, **Close milestone** or **Reopen milestone**, or delete it. You need the Reporter role to manage milestones. Progress counts only the issues you can see.

## Due dates

Set a due date from the **Due date** section of the sidebar. Open issues past their due date show **Past due**. Select **Remove due date** to clear it.

## Find issues

The issue list at `/<group>/<project>/-/issues` has **Open**, **Closed** and **All** tabs with counts.

- Type in **Search or filter results…** and press Enter to search titles and descriptions.
- Select **Filters** to filter by **Author**, **Assignee** (a person, **Any assignee** or **No assignee**; both fields open a searchable list of the project's or group's members), **Milestone** (a milestone, **Any milestone** or **No milestone**), **Confidentiality**, and **Labels** (issues with all the selected labels, with any label, or without labels). Select **Apply filters**.
- Active filters appear as tokens. Remove one with its close button, or select **Clear all**.
- Choose an order under **Sort by**: **Created date**, **Created date, oldest first**, **Updated date** or **Updated date, oldest first**.

Filters and sorting are kept in the URL, so you can bookmark or share a filtered list. The parameters are the familiar ones:

| Parameter | Example |
|---|---|
| `state` | `state=closed`, `state=all` |
| `search` | `search=login+error` |
| `author_username` | `author_username=alex` |
| `assignee_username` | `assignee_username=sam` |
| `assignee_id` | `assignee_id=None`, `assignee_id=Any` |
| `label_name[]` | `label_name[]=bug&label_name[]=priority::high`, or `label_name[]=None` |
| `milestone_title` | `milestone_title=v1.0`, or `None`, `Any` |
| `confidential` | `confidential=yes`, `confidential=no` |
| `sort` | `created_date`, `created_asc`, `updated_desc`, `updated_asc` |

For example: `/my-group/my-project/-/issues?state=all&label_name[]=bug&sort=updated_desc`.

### Group issue lists

Select **Issues** in a group's sidebar to list issues from every project in the group and its subgroups that you can see. The filters work the same way, and each issue shows its full reference, such as `my-group/my-project#12`. Group lists don't show counts on the tabs.

## Bulk edit issues

Members with the Reporter role or higher can change many issues at once.

1. On the issue list, select **Bulk edit**.
2. Select issues with their checkboxes, or select **Select all on this page**.
3. Choose any of: **State**, **Add label**, **Remove label**, **Milestone** and **Assignee** (pick a member from the list, or **Unassigned**). Leave the others at **No change**.
4. Select **Update selected**.

Up to 100 issues can be updated in one go.

## Issue boards

Issue boards show issues as cards in lists, like a Kanban board. Projects and groups can have any number of boards, at `/<group>/<project>/-/boards`. A group board shows issues from every project in the group and its subgroups.

- Every board has a backlog list (open issues without any of the board's list labels) and a closed list, with label lists in between.
- Each label list shows the open issues with that label.
- Drag a card to another list to swap its label for the new list's label. Dragging a card to the closed list closes the issue, and dragging it out reopens it. Drag a card up or down to reorder it.
- Changes appear for everyone looking at the board without reloading.

Anyone who can see the issues can view boards. You need the Reporter role to create, rename and delete boards and lists, and to move cards.

## Description templates

Templates prefill the description of new issues and merge requests. Add Markdown files to the default branch:

- `.bigit/issue_templates/*.md` for issues
- `.bigit/merge_request_templates/*.md` for merge requests

The file name (without `.md`) is the template's name. Templates in `.gitlab/issue_templates` and `.gitlab/merge_request_templates` are also read, so imported projects keep theirs; when both folders have a template with the same name, the `.bigit` one wins.

## Close issues from merge requests

Write `Closes #12` (or `Fixes #12`, `Resolves #12`) in a merge request description or a commit message. When the merge request is merged into the default branch, the issue closes. See [Close issues automatically](merge-requests.md#close-issues-automatically).
