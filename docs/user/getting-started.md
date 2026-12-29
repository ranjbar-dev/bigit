# Getting started

This page takes you from your invitation email to your first push. BGit is invite-only: there is no public sign-up, so an administrator creates your account and sends you an invitation.

## Sign in

### Accept your invitation

1. Open the invitation link from your email. The link works once and expires after 24 hours. If it has expired, ask your administrator for a new invitation.
2. On the **Accept invitation** page, choose a password and enter it again under **Confirm password**.
3. Select **Accept invitation**. You are signed in.

Passwords must be 12 to 128 characters long and must not appear on the bundled list of commonly breached passwords.

### Sign in with a password

1. Go to `https://bigit.example.com/login`.
2. Enter your **Username or email** and **Password**, then select **Sign in**.
3. If your account has two-factor authentication, BGit asks for a second step (see below).

Repeated failed attempts are rate limited. After 20 failures your account is locked for 30 minutes and you get an email about it.

### Two-factor step

When your account has two-factor authentication, the **Two-factor authentication** page appears after your password:

- Enter the six-digit **Authentication code** from your authenticator app and select **Verify**.
- Or select **Use a passkey** and confirm with your device.
- Or, if you lost your authenticator, select **Use a recovery code** and enter one of your unused recovery codes. Each code works once.

### Sign in with a passkey

If you registered a passkey, select **Sign in with a passkey** on the sign-in page. You don't need to type your username or password.

### Forgot your password

1. On the sign-in page, select **Forgot your password?**.
2. Enter your account email and select **Send reset link**.
3. Open the link from the email within 30 minutes and choose a new password.

Resetting your password signs you out on every device.

> If an administrator or a group you belong to requires two-factor authentication, BGit sends you to **Security** after you sign in until you set it up. See [Enforced two-factor authentication](account-security.md#enforced-two-factor-authentication).

## A tour of the interface

### Top bar

From left to right, the top bar holds:

- **Toggle sidebar**: collapses the left sidebar to icons and expands it again. On narrow screens, a menu button opens the navigation instead.
- **BGit**: the logo takes you to your projects.
- **Commands**: opens the command palette. You can also press `Ctrl+K` (or `⌘K` on macOS). Type to filter, then press Enter. The palette lists the pages of the sidebar, your user settings pages, the create actions, the theme choices (**Use light theme**, **Use dark theme**, **Use system theme**), **Help** and **Keyboard shortcuts**. Pressing `/` or `s` outside a text field opens it too.
- **Create new** (the "+" button): a palette of things to create. It always offers **New group** and **New project**, and **New user** for administrators. Inside a project it also offers **New issue**, and **New merge request** if you have at least the Developer role.
- **To-Do List**: opens your to-dos. A badge shows how many are pending. See [To-dos](notifications.md#to-dos).
- **Toggle theme**: switches between light and dark. Your choice is saved to your account. To follow your operating system instead, choose **Match system** in **Preferences**.
- **Avatar menu**: your user settings (**Edit profile**, **Account**, **Password**, **Preferences**, **Notifications**, **Access tokens**, **SSH keys**, **GPG keys**, **Security**, **Active sessions**), **Admin area** for administrators, and **Sign out**. The menu also has **Help**, which opens this user guide, and **Keyboard shortcuts**.

For all key combinations, see [Keyboard shortcuts](keyboard-shortcuts.md).

### Left sidebar

The sidebar changes with where you are. Pages are grouped into sections: select a section's name to open or close it. The section of the page you are on opens by itself, and BGit remembers which other sections you opened.

- **In a project:** **Project overview**, then **Manage** (**Members**, **Labels**), **Plan** (**Issues**, **Issue boards**, **Milestones**, **Wiki**), **Code** (**Merge requests**, **Repository**, **Branches**, **Commits**, **Tags**, **Compare revisions**, **Snippets**), **Build** (**Pipelines**, and for Developers **Pipeline editor** and **Pipeline schedules**), **Deploy** (**Releases**, **Container registry**, **Package registry**) and, for Maintainers and Owners, **Settings** (**General** and **Access tokens** for Owners; **Webhooks**, **Repository**, **Merge requests**, **CI/CD**, **Packages and registries**, **Mirroring repositories** and **AI** for Maintainers).
- **In a group:** **Group overview**, then **Manage** (**Members**, **Labels**), **Plan** (**Issues**, **Issue boards**, **Milestones**), **Code** (**Merge requests**) and, for Maintainers and Owners, **Settings**.
- **In your user settings:** **Profile** (**Profile**, **Account**, **Preferences**, **Notifications**) and **Access** (**Password**, **Access tokens**, **SSH keys**, **GPG keys**, **Security**, **Active sessions**).
- **Everywhere:** **Your work** (**Projects**, **Groups**, **To-Do List**), and **Admin area** for administrators. On pages outside a project or group, **Projects**, **Groups** and **To-Do List** are shown directly.

Counts next to **Issues** and **Merge requests** show how many are open. When the sidebar is collapsed to icons, select a section's icon to see its pages in a menu.

### URLs

Pages use familiar paths, so you can type or share them directly:

- A group: `https://bigit.example.com/<group>`
- A project: `https://bigit.example.com/<group>/<project>`
- Project pages after `/-/`, for example `/<group>/<project>/-/issues/12`, `/<group>/<project>/-/merge_requests/3` and `/<group>/<project>/-/tree/main`.

## Your profile and avatar

Open the avatar menu and select **Edit profile** to change your name and your **Public avatar**. Your avatar appears wherever BGit shows you: comments, member lists, commits, issues, merge requests and pipelines. People without an avatar are shown with their initials on a colour.

1. Under **Public avatar**, choose a file: PNG, JPEG, WebP or GIF.
2. Check the preview and select **Save avatar**. To go back to your initials, select **Remove avatar**.

Still images are cropped to a square and resized to at most 512 × 512 pixels in your browser; the result must fit in 512 KB. An animated GIF stays animated if it is at most 2 MB, at most 512 × 512 pixels, has at most 120 frames and plays for at most 60 seconds per loop. Frames shorter than 20 ms are slowed to 20 ms. BGit redraws every frame and saves a new copy, so nothing but the pictures is kept. A GIF with a single frame is saved as a still image.

Animated avatars play in comments, the avatar menu and other larger places. Small avatars in lists show the first frame, and nothing animates if your system is set to reduce motion.

## Create a group

Projects of a team live in groups. For a project of your own you can skip this step and use your personal namespace.

1. Select **Create new** ("+") and choose **New group**, or go to **Groups** and select **New group**.
2. Enter a **Group name**.
3. Leave **Parent group** as **No parent group** to create a top-level group, or choose a group to create a subgroup.
4. Enter a **Group path**. Paths use lowercase letters, numbers, hyphens and underscores, and start with a letter or number.
5. Select **Create group**.

You become the group's Owner. To learn more, see [Groups and projects](groups-and-projects.md).

## Create a project

1. Select **Create new** ("+") and choose **New project**. From a group's overview page you can also select **New project** to preselect that group.
2. Enter a **Project name**.
3. Under **Project namespace**, choose your own name for a personal project, or a group. You need at least the Maintainer role in a group to create projects in it.
4. Enter a **Project path**.
5. Choose the **Visibility**: **Private** (members only) or **Internal** (every signed-in user).
6. Under **Initialize repository**, optionally select **Initialize repository with a README**, a **.gitignore template** and a **License**. Leave them all blank to start with an empty repository.
7. Select **Create project**.

## Clone and push

To use Git, you need either a personal access token (for HTTPS) or an SSH key.

- For HTTPS, create a [personal access token](account-security.md#personal-access-tokens) with the `write_repository` scope.
- For SSH, add your public key on the [SSH keys](account-security.md#ssh-keys) page.

On the project page, select **Code** to copy the clone URLs. The same dialog has **Verify SSH host key** and download links for the source as zip or tar.gz.

### Push your first commit to an empty project

```bash
git clone https://bigit.example.com/my-group/my-project.git
cd my-project
echo "# My project" > README.md
git add README.md
git commit -m "Add README"
git branch -M main
git push -u origin main
```

When Git asks for credentials over HTTPS, enter your username and paste the token as the password.

### Push an existing repository

```bash
cd existing-repo
git remote add origin git@bigit.example.com:my-group/my-project.git
git push -u origin --all
git push origin --tags
```

The first time you connect over SSH, compare the host key fingerprint with the one on the SSH host key page before you accept it. See [Verify the SSH host key](account-security.md#verify-the-ssh-host-key).

## Where to go next

- [Account security](account-security.md): two-factor authentication, passkeys, tokens and keys.
- [Groups and projects](groups-and-projects.md): members, roles and project settings.
- [Repositories](repositories.md): browsing code, branches, protected branches and Git LFS.
- [Issues](issues.md) and [Merge requests](merge-requests.md): planning and code review.
- [CI/CD](ci-cd.md): pipelines and runners.
- [Notifications](notifications.md): email, to-dos and live updates.
