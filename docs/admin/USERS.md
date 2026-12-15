# Managing users

**Admin area → Users** (`/-/admin/users`) lists every account of the instance. Every page of the admin area asks for your password once per 10-minute sudo window.

## Find users

- **Tabs**: **All**, **Active**, **Admins**, **2FA enabled**, **2FA disabled**, **Blocked**, **Pending** (invited, not yet accepted) and **Bots** (deploy key and token bots, `bigit-bot` and the Ghost User).
- **Search users** matches the start of the username, the name or the email address, case-insensitively.
- **Sort by**: **Last created** (default) or **Oldest created**. **Load more** shows the next 50.

Each row shows the avatar, name, `@username`, email, badges (**Administrator**, **Blocked**, **Pending**, **Bot**, **It's you**), when the account was created and when it last signed in. **Edit** opens the edit form; the **⋯** menu holds the other actions.

## Invite a user

BiGit has no public sign-up. Select **New user** (`/-/admin/users/new`, also **Create new** → **New user**), enter **Username**, **Name** and **Email**, and select **Send invitation**. The link works once for 24 hours. For a pending user, **Resend invitation** sends a new link; earlier links stop working.

## The user page

`/-/admin/users/<username>` shows the account (name, username, email, state, access level, two-factor authentication, the number of SSH keys, GPG keys and active personal access tokens, member since, last sign-in, last activity), the user's groups and projects with their role, and the actions.

## Edit a user and change the access level

**Edit** (`/-/admin/users/<username>/edit`) changes:

- **Name**, **Username** and **Email**. A new username renames the personal namespace. An email address you set counts as confirmed: the user is signed out everywhere, open password-reset and email-change links stop working, the previous address stays a verified secondary address, and both addresses get a notice.
- **Access level**: **Regular** (access to their own groups and projects) or **Administrator** (the admin area, every user and instance setting). GitLab's Auditor and External levels are Enterprise features and do not exist in BiGit.

Rules the server enforces, and the form explains:

- You can't remove your own administrator access, block yourself or delete yourself.
- The last active administrator can't be demoted, blocked or deleted, even by two administrators acting at the same moment.
- Bot accounts can't be edited, made administrators or deleted here.

Granting or removing administrator access is audited (`user.admin_granted`, `user.admin_revoked`) and emailed to the user. Removing it also ends the user's sudo window and any impersonation they started. Other edits are audited as `user.updated` with the names of the changed fields.

## Block, reset two-factor authentication, impersonate

- **Block** signs the user out everywhere and revokes their personal access tokens; **Unblock** lets them sign in again.
- **Reset two-factor authentication** removes the authenticator app, recovery codes and passkeys.
- **Impersonate** replaces your session with a read-only session as an active non-administrator for at most 10 minutes. It is audited and shown in the user's sessions.

## Delete a user

**Delete user** asks you to type the username. As in GitLab, the user's issues, merge requests, comments, snippets, reactions, releases, uploads and CI history stay and are shown as made by the **Ghost User**. The account, its sessions, tokens, SSH and GPG keys, passkeys, email addresses, avatar, memberships, notification settings, subscriptions and to-dos are removed; pipeline trigger tokens and LFS locks are deleted and the user's pipeline schedules are deactivated. The username and email address can be used again. Audit events are never changed and keep the numeric id of the deleted user.

A user who is the only active Owner of a group (directly or through a parent group) can't be deleted: the user page lists those groups. Add another Owner or transfer the group first. Pending users can be deleted the same way.
