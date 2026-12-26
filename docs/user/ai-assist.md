# AI assist

AI assist lets the `@bigit-bot` assistant review merge requests, answer questions, draft fixes and write descriptions. BGit has no AI model of its own: each request runs as a job on an agent runner that your administrator set up with the Claude Code CLI or the Codex CLI.

Apart from the [AI chat](#ai-chat), everything the assistant produces is a suggestion. It posts comments, opens **draft** merge requests or fills in a form for you to review. It can never approve, merge, close or mark a merge request as ready, and it never changes settings.

## When AI assist is available

AI assist appears only when all of these are true:

- an administrator turned it on for the instance and did not pause it,
- a project Maintainer turned it on in the project's **AI settings**,
- the kind of task is in the project's allowed list, and
- you have at least the **Developer** role in the project.

When it is not available, BGit shows no AI buttons. Reporters see the results (comments, merge requests, the **AI tasks** list) but cannot start tasks, and their `@bigit-bot` mentions are ignored.

Anything written by the assistant carries an **AI** badge next to the author.

## What it can do

| Task | How to start it | Result |
|---|---|---|
| AI review | **AI review** on a merge request, `@bigit-bot review` in a merge request comment, or automatically | Comments on changed lines and a summary comment |
| Answer a question | `@bigit-bot <your question>` in a comment on an issue or merge request | A reply in the same thread |
| Implement an issue | **Implement with AI** on an open issue, or `@bigit-bot implement` in an issue comment | A draft merge request from an `ai/issue-…` branch that closes the issue |
| Fix a failed job | **Fix with AI** on a failed job | A draft merge request from an `ai/fix-…` branch into the job's branch |
| Generate a description | **Generate description** when you create or edit a merge request | A title and description in the form |
| Suggest labels | **Suggest labels** in the issue sidebar, or `@bigit-bot triage` in an issue comment | Suggested labels and possible duplicate issues |
| Convert CI configuration | **Convert CI config** in the pipeline editor | A proposed `.bigit-ci.yml` in a dialog |

Release notes and fixes for container scanning findings are also task kinds. They appear where those features have a button for them.

## AI chat

**AI chat** in the project sidebar works like the Claude Code or Codex command line. Describe a change, and the AI edits the code, tests it where it can and commits it to the project's default branch in your name. Your pipeline then builds it and, if you choose so, deploys it.

**Nobody reviews the change before it is committed.** If you want a review first, use **Implement with AI** on an issue instead: it opens a draft merge request.

You can write in the chat if you may push to the default branch yourself. Reporters and above can read a project's chats, including every message, so do not paste passwords or keys.

- **Files and images.** Select the paper clip, press Ctrl+V anywhere on the page to paste a screenshot or file, or drop files: up to 10 files of 10 MiB per message. Long pasted text becomes a file by itself. The AI can still see the files later in the same chat.
- **Point at your site.** **Site preview** opens the project's site next to the chat. Use it like any browser. Then choose **Select element** and click something, or **Select area** and draw a box, and write what should change there. You can add up to 10 notes, also on different pages, before you send. A Maintainer sets the address in **Settings → AI**.
- **It is your real site.** Forms you send in the preview are real, and what you type there passes through BGit. Signing in with Google or similar, captchas and live connections may not work in the preview.
- **Commit only or commit and deploy.** With **Commit only** the change is committed and built, and the deployment waits until you start it. With **Commit and deploy** BGit starts the deployment when the build has passed, and the preview then shows the new version. The choice stays for the chat.
- **Model and effort.** Choose them below the message. **Opus** suits most work, **Fable** the hardest tasks, **Sonnet** and **Haiku** are faster and use less of the plan. More effort means more thinking and more use. **Default** leaves the choice to Claude Code. Your last choice is remembered.
- **Usage.** Three meters show how much of the model's context the last answer used, and how much of the 5-hour and weekly limits of the instance's Claude plan is used and left. The limits are as of the last answer.
- **Ask or change.** A question about the code gets an answer and changes nothing.
- **Write ahead.** While the AI works you can send one more message. It waits and goes out when the AI has finished, as long as the page stays open.
- **Follow along.** While the AI works you see each step: files it reads and edits, and commands it runs. **Stop** ends the work; nothing is committed.
- **After the commit** the chat links to it and shows the pipeline. Deployments and other **manual jobs** are listed with a **Run** button.
- **If the pipeline or a deployment fails**, the AI reads the log and commits a fix, up to three times in a row. It stops as soon as you write something, and it leaves failed rollback jobs to you.
- **Find, rename and delete chats** in the list of chats. You can change your own chats; Maintainers can change all. Deleting removes the messages for everyone. Commits stay.
- **If somebody changed the same lines** in the meantime, nothing is committed. Select **Try again**.

The AI follows the project's `CLAUDE.md` and `AGENTS.md`. It can download packages from public registries to build and test, and it does not see `.env` files, keys or CI/CD variables.

## Reviews

Select **AI review** at the top of a merge request.

The assistant reads the changes and posts:

- comments on the lines it has something to say about, as normal diff threads you can reply to and resolve, and
- one summary comment.

Comments that do not point at a line of the latest changes are left out, and the summary says so.

If the project has **Review merge requests automatically** turned on, a review starts when a Developer or above opens a merge request or marks a draft as ready. The merge request page then shows "Automatic review when a merge request is opened or marked ready".

## Ask with @bigit-bot

Mention the assistant in a comment on an issue or merge request:

- `@bigit-bot implement` on an issue: implement the issue in a draft merge request.
- `@bigit-bot triage` on an issue: suggest labels and possible duplicates.
- `@bigit-bot review` on a merge request: review it.
- `@bigit-bot` followed by anything else: answer it as a question, in the same thread.

When you type `@` in a project's comment box, `@bigit-bot` is suggested first if you can use it. The suggestion shows these examples.

The assistant only reacts to new comments by Developers and above. It never reacts to its own comments, and mentions inside its own output notify no one.

## Draft merge requests from the assistant

**Implement with AI** and **Fix with AI** push the assistant's work to a new branch that starts with `ai/` and open a **draft** merge request by `@bigit-bot` with the `ai-generated` label. The merge request page says it was opened by the AI assistant.

Review the changes like any other contribution. When they are good, a project member marks the merge request as ready and merges it as usual; protected branch rules and approvals apply. Pushes by the assistant do not start pipelines; push a commit yourself or run a pipeline to test the branch.

**Implement with AI** is not available on confidential issues.

## Generate a description

On **New merge request**, choose the source and target branches, then select **Generate description**. On an existing merge request, select **Edit description** and then **Generate description**.

When the task finishes, the title and description appear in the form. Nothing is saved until you save the form. If you already changed the title or description, BGit asks before replacing your text: select **Replace** or **Keep my text**. On a draft merge request the generated title keeps the `Draft:` prefix.

## Suggest labels

On an open issue, select **Suggest labels** under **AI suggestions** in the sidebar. The assistant suggests existing project labels and lists issues that may be duplicates, with the reason. Nothing changes until you select **Apply** next to a label (or **Apply all suggested labels**), which needs the Reporter role or higher.

## Convert a CI configuration

In the pipeline editor, select **Convert CI config**, choose **GitLab CI** or **GitHub Actions workflow**, paste the configuration (up to 128 KiB) and select **Convert**. BGit shows the proposed `.bigit-ci.yml`, whether it passes CI Lint, and notes about anything that could not be converted. Select **Use this configuration** to put it into the editor. It is not committed: review it, then commit it as usual. See [Migrating from GitLab](migrating-from-gitlab.md).

## Follow a task

Every request becomes a task. After you start one, the button shows its status and a link to it. The page updates by itself when the task finishes.

The project's **AI tasks** page (under **Build** in the sidebar when AI assist is enabled) lists all tasks with their kind, status, target, who started them and how, backend, duration and cost. Filter by status with the tabs at the top.

A task page shows:

- the live **Log** of the agent job: the runner's steps and the assistant's last messages, never its token or prompt,
- the **Result**: links to the comments, branch or merge request it created, and the text it returned,
- why it failed, if it failed.

| Status | Meaning |
|---|---|
| Queued | Waiting for an agent runner |
| Running | The assistant is working |
| Succeeded | The result was posted or returned |
| Failed | The task stopped; the page says why |
| Canceled | Someone canceled it; nothing was posted |

**Cancel** stops a queued or running task. You can cancel your own tasks; Developers can cancel any task in the project. **Retry** starts a finished task again as a new task (Developer role).

## Limits

Your administrator and project Maintainers can limit how many tasks run per day, per person and per project, and how many can be queued or running at once in a project. You can also start at most 60 tasks an hour. When a limit is reached, BGit says so and you can try again later.

The assistant only sees what you can see in the project. It gets no CI/CD variables and no secrets, and it runs in a sandbox whose network access is limited to the destinations your administrator allows (such as the AI provider).

## Settings for Maintainers

Open **Settings > AI** in the project sidebar (Maintainer role):

- **Enable AI assist in this project**.
- **Review merge requests automatically**.
- **Allowed tasks**: the kinds of task people can start.
- **Tasks per day for this project** and **Tasks per person per day**: leave empty to use the instance limits.

Administrators set the instance switch, pause, limits and the agent runner tag in **Admin · AI**, which also lists the agent runners and the usage per day, project, person and kind.
