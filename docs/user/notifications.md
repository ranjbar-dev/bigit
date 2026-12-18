# Notifications

BiGit keeps you informed in four ways: email notifications, Telegram messages, the to-do list, and live updates on the pages you have open.

## Email notifications

BiGit sends emails to your verified primary email address, as a formatted message with a plain-text version. They load nothing from the internet and contain no tracking. Emails about the same issue or merge request are threaded together in your mail program. Each email ends with a link to the item, the reason you received it, and a link to your notification settings.

You get an email when one of these happens on an issue or merge request you follow:

- a new issue or merge request is created
- someone comments, including on a diff line
- you are mentioned, including in an edited description
- you are assigned, or your review is requested
- it is closed, reopened or merged
- a merge request is approved or unapproved, or new commits are pushed to it

You never get an email about your own changes. You only get emails about items you can still see when the email is sent.

### Pipeline emails

When a pipeline you started fails, you get an email listing the failed jobs. When a pipeline succeeds after the previous pipeline on the same branch failed, you get a "fixed" email. Pipeline emails are sent at the **Participate** and **Watch** levels.

### Security emails

Security emails, such as a new sign-in, a password or email change, or a new token or key, are always sent and can't be turned off. See [Account security](account-security.md).

## Telegram notifications

You can also get notifications as messages from your instance's Telegram bot. An administrator has to set up the bot first.

### Connect your account

1. Open the avatar menu and select **Telegram**.
2. Select **Connect Telegram**, then **Open Telegram**.
3. Press **Start** in the chat with the bot. The page in BiGit shows that you are connected.

The link works once, for 10 minutes. Don't share it: whoever opens it receives your notifications. You get a security email when an account is connected.

### Choose what you receive

The **Telegram** page lists every event under Repository, Pipelines, Jobs, Issues, Merge requests and Account. Turn events on or off and select **Save changes**. When you connect, everything is on except started, succeeded and canceled jobs, because a pipeline can have many jobs.

For pushes, pipelines and jobs, choose whose you hear about:

- **Only mine**: your own pushes, and the pipelines and jobs you started.
- **Everything in my projects**: also other people's, in every project you are a member of. Projects whose notification level is **Disabled** are left out.

Issues, merge requests and mentions follow your [notification levels](#notification-levels) and subscriptions, like email. As with email, you get no message about your own changes to them.

Messages contain names, titles and links, never the text of comments or descriptions. The title of a confidential issue is left out.

### Disconnect

Select **Disconnect** on the **Telegram** page, or send `/stop` to the bot. If you block the bot, BiGit stops sending and the page offers to connect again.

## Notification levels

Your notification level decides which emails you get. Open the avatar menu and select **Notifications**.

| Level | You get emails for |
|---|---|
| **Watch** | All activity in the groups and projects you are a member of |
| **Participate** | Issues and merge requests you take part in: ones you created, are assigned to, are a reviewer of, commented on, or were mentioned in |
| **On mention** | Only when you are mentioned, assigned, or asked for a review |
| **Disabled** | Nothing, except security emails and items you explicitly subscribed to |

The default is **Participate**.

### Change your global level

1. Open **Notifications**.
2. Under **Global notification level**, choose a level.
3. Select **Save notification level**.

### Set a level for a group or project

The global level applies everywhere unless you choose another level for a group or project.

1. Open **Notifications**.
2. Under **Groups and projects**, select a group or project you are a member of.
3. Choose a level. **Global (use your global level)** removes the override.
4. Select the **Save level for** button, which names the group or project.

## Subscriptions

You can follow or stop following a single issue or merge request with the **Notifications** switch in its sidebar.

- Turn it on to get every email about that item, whatever your level, even at **Disabled**.
- Turn it off to stop all emails about that item. You still get one if someone mentions you again.

Without an explicit choice, you are subscribed to the items you take part in.

### Unsubscribe from an email

Notification emails carry a one-click unsubscribe link that mail programs show as an **Unsubscribe** button. It unsubscribes you from that one issue or merge request, without signing in. The link works for 60 days. To change which emails you get in general, use the notification settings link at the bottom of the email.

## To-dos

Your to-do list collects the issues and merge requests that need your attention. Open it with the **To-Do List** icon in the top bar, which shows a badge with your pending count, or go to `/dashboard/todos`.

A to-do is created when:

- you are assigned to an issue or merge request, also when you assign yourself
- you are asked to review a merge request
- you are mentioned with `@username` in an issue or merge request, its description or a comment, and you can see that item
- a pipeline fails for the latest commit of a merge request you opened or set to merge automatically
- a merge request you opened or set to merge automatically can't be merged
- you select **Add a to-do item** in the sidebar of an issue or merge request

Each to-do shows who acted, what they did, and the item. Select the title to open it.

### Mark to-dos as done

- Select **Mark as done** next to a to-do, or in the sidebar of the issue or merge request.
- Select **Mark all as done** to clear the whole list.
- Commenting on or updating an issue or merge request marks your own pending to-dos for it as done.
- When a merge request is merged or closed, the pending to-dos for it are marked as done for everyone.
- When a failed pipeline is retried and passes, its to-do is marked as done.

Done to-dos move to the **Done** tab. Select **Restore** there to move one back to the **To Do** tab. To-dos for items you can no longer see are hidden.

## Mentions

Type `@username` in an issue, a merge request or a comment to mention someone. In a project, typing `@` suggests project members: use the arrow keys and press Enter or Tab to insert one, or Esc to close the list. A mention links to the person. If they can see the item, they get a to-do, and an email unless their notification level is **Disabled**.
Only individual users can be mentioned. Group mentions and `@all` are not supported.

## Live updates

Pages you have open update by themselves, without reloading:

- issues and merge requests: new comments, edits, state changes, reactions, approvals and new pushes
- the merge widget and merge request pipelines when a pipeline changes status
- pipelines and job logs while they run
- the to-do badge in the top bar

Live updates use a single connection per browser tab. If the connection drops, BiGit reconnects and reloads what is on the screen, so you don't miss changes.
