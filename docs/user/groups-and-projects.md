# Groups and projects

Groups organize projects and people. A project holds a Git repository together with its issues, merge requests and pipelines. Paths follow the hierarchy, for example `my-group/backend/api`.

## Groups and subgroups

A group can contain projects and subgroups. Subgroups can nest up to 10 levels deep. Members of a group get the same access to everything inside it, including subgroups and their projects.

Any signed-in user can create a top-level group and becomes its Owner. Maintainers and Owners of a group can create subgroups and projects in it.

To create a subgroup:

1. Go to the group's overview page.
2. Select **New subgroup**.
3. Enter a **Group name** and **Group path**, then select **Create group**.

The **Groups** link in the sidebar lists the groups you are a member of. A group page shows your access level and, for Maintainers and Owners, the **New project** and **New subgroup** buttons.

### Subgroups and projects

Below that, the group's overview lists what is inside the group under **Subgroups and projects**: first its direct subgroups, by name, then its projects. Each project shows its visibility, its description and, if it is archived, **Archived**.

- To find a subgroup or project, type part of its name or path in **Search by name**. The list updates as you type.
- To change the order of the projects, choose **Name, A to Z**, **Name, Z to A**, **Created date, newest first** or **Created date, oldest first**. Subgroups are always listed by name.
- Long lists show the first 50 entries. Select **Load more** to see the next ones.

The list only shows what you can see. Projects of subgroups appear on each subgroup's own page. If the group has nothing in it yet, Maintainers and Owners see a **New project** button.

Scripts can read the same lists with `GET /api/v1/groups/:id/projects` and `GET /api/v1/groups/:id/subgroups` (a personal access token with the `read_api` scope is enough).

### Groups you see through a project

If you are a member of a project or subgroup but not of the group above it, you can still open that group, and every group on the way to your project, for example from the breadcrumb on the project page. The group page then says that you are not a member of the group, and shows:

- the group's name and description;
- under **Subgroups and projects**, only the projects and subgroups you have access to (and internal projects, which every signed-in user can see);
- the group's members, without the controls to change them;
- the group's issues, merge requests, labels, milestones and issue boards, with only the issues and merge requests of projects you can see. Counts and milestone progress count only those.

You don't get a role in the group: you can't see its other projects or subgroups, its settings, CI/CD variables, runners or webhooks, and you can't create projects or subgroups in it. Such groups don't appear in your **Groups** list, which lists the groups you are a member of. When you are removed from your last project or subgroup inside the group, the group is hidden from you again.

### Group settings

Owners of a group open its settings with **Settings** in the group header, or **Settings > General** in the sidebar (`/<group>/-/settings/general`). Other members don't see this page. Select **Expand** to open a section:

- **Naming**: change the **Group name** and the **Group description (optional)**, then select **Save changes**. The **Group ID** is shown with a copy button. Below it you can set the **Group avatar**; see [Project and group avatars](#project-and-group-avatars).
- **Permissions and group features**: require two-factor authentication for the group's members. See [Enforced two-factor authentication](account-security.md#enforced-two-factor-authentication).
- **Advanced**: change the group URL, transfer the group or delete it.

To change the group URL, enter the new path under **Change group URL** and select **Change group URL**. The URLs of every subgroup and project inside change with it. Old URLs redirect to the new ones and stay reserved, but update your local Git remotes.

To move a group, under **Transfer group** choose the new parent in **Select parent group** (a group you own, or **No parent group (top level)**), type the group's full path to confirm and select **Transfer group**. A transfer is refused when the group is already there, the destination is inside the group, the result would be more than 10 levels deep, the path is taken in the destination, or the destination is less visible than the group.

To delete a group, under **Delete group** type its full path, enter your current password and select **Delete group**. Its subgroups and projects are deleted with it. An Owner can restore it for seven days: go to **Groups**, select **Restore group**, enter the **Group ID** and select **Restore group**. A subgroup can't be restored while its parent group is deleted.

Groups also have group-wide pages in the sidebar: **Issues** and **Merge requests** (lists across every project in the group and its subgroups), **Labels** and **Milestones**. See [Issues](issues.md) and [Merge requests](merge-requests.md).

## Projects

To create a project, see [Create a project](getting-started.md#create-a-project). Every project belongs to a group or to a person.

### Personal projects

A project in your own namespace has the address `/<your-username>/<project>`. Only you can create projects there, and you always stay their Owner. Nobody gets access through a group: add people under **Manage > Members**.

**Projects** in the sidebar lists your projects in tabs:

- **All**: every project you can see, including internal ones of other people.
- **Personal**: projects in your own namespace.
- **Member**: projects you have a role on.
- **Inactive**: archived projects you have a role on.

Type part of a name in **Filter by name** to narrow the list.

An administrator can't change your username while you have personal projects. Transfer or delete them first.

## User profiles

Select a person's name, or **Your profile** in the user menu, to open their profile (`/<username>`). It shows a calendar of their contributions in the last 12 months and their latest activity: pushes, issues, merge requests and comments. The sidebar has the full **Activity**, their **Groups**, **Contributed projects**, **Personal projects** and **Snippets**.

You only see activity in projects that you can open yourself, so two people can see different numbers on the same profile.

## Project page

The project overview page shows the repository: the branch switcher, **Find file**, the **Code** button with clone URLs, the latest commit, the file list, the languages bar and the README. Below that, **Project overview** shows the project ID, the visibility and your access level.

## Visibility levels

| Visibility | Who can see the project |
|---|---|
| **Private** | Only members of the project or of one of its parent groups |
| **Internal** | Every signed-in user of the instance |

There is no public visibility: everyone must sign in. On an internal project, signed-in users who are not members can read the code, issues and merge requests, create issues and comment. Your access level then shows as **Internal access**.

An Owner can change the visibility under **Settings > General**.

## Members and roles

Each member has one of five roles. A role given on a group applies to all of its subgroups and projects. When you have several roles through a group and its parents and the project itself, the highest one applies.

To see the members, select **Manage > Members** in the project or group sidebar. The first list shows direct members. **Inherited members** below it shows the people who have access through a parent group, with the group their role comes from. Change an inherited role in that group.

### Add or change a member

Only Owners can manage members.

1. Open **Manage > Members**.
2. Select the **User** field. A list of users opens right away, sorted by username; type part of a username or name to narrow it, then choose the person with the mouse or the arrow keys and Enter. People who are already direct members are not listed. Members who only inherit access from a parent group are listed, so you can give them a role on this project or subgroup directly.
3. Choose an **Access level** and select **Add member**.

To change a role, select **Edit role**, choose the new role and select **Save role**. To remove a member, select **Remove** and then **Confirm removal**. Removing a direct member doesn't remove access they inherit from a parent group.

You can't change your own membership, and a project or group always keeps at least one Owner.

### What each role can do

| Action | Guest | Reporter | Developer | Maintainer | Owner |
|---|---|---|---|---|---|
| View issues, create issues and comment | Yes | Yes | Yes | Yes | Yes |
| Clone and browse the repository, view merge requests and pipelines | No | Yes | Yes | Yes | Yes |
| Set labels, assignees, milestones and due dates on issues, bulk edit, manage labels and milestones | No | Yes | Yes | Yes | Yes |
| Push to unprotected branches, create branches and tags | No | No | Yes | Yes | Yes |
| Create, approve and merge merge requests (when the target branch is not protected) | No | No | Yes | Yes | Yes |
| Run, retry and cancel pipelines | No | No | Yes | Yes | Yes |
| Manage protected branches and tags, merge request settings, CI/CD settings and variables | No | No | No | Yes | Yes |
| Edit or delete other people's comments | No | No | No | Yes | Yes |
| Create projects and subgroups in a group | No | No | No | Yes | Yes |
| Manage members | No | No | No | No | Yes |
| Rename, change visibility, archive, transfer or delete a project | No | No | No | No | Yes |
| Manage project access tokens and deploy tokens | No | No | No | No | Yes |
| Rename, transfer or delete a group; require two-factor authentication for it | No | No | No | No | Yes |

Authors of issues and merge requests can also edit their own titles and descriptions and close or reopen them. Protected branch rules can narrow who may push to or merge into a branch. See [Protected branches and tags](repositories.md#protected-branches-and-tags).

Instance administrators manage users and instance settings. They don't automatically get access to projects they are not members of.

## Project settings

Project settings are split across pages in the sidebar's **Settings** section (**Members** is under **Manage**). Each page shows its sections collapsed; select **Expand** to open one.

| Page | Path | Who |
|---|---|---|
| **General** | `/<group>/<project>/-/settings/general` | Maintainer (Owners also rename, change visibility and see **Advanced**) |
| **Project members** | `/<group>/<project>/-/settings/members` | Everyone can view, Owners manage |
| **Repository** | `/<group>/<project>/-/settings/repository` | Maintainer |
| **Merge requests** | `/<group>/<project>/-/settings/merge_requests` | Maintainer (others see them read-only) |
| **CI/CD** | `/<group>/<project>/-/settings/ci_cd` | Maintainer |
| **Access tokens** | `/<group>/<project>/-/settings/access_tokens` | Owner |

Merge request settings are described in [Merge request settings](merge-requests.md#merge-request-settings), CI/CD settings in [CI/CD](ci-cd.md), and repository settings in [Repositories](repositories.md#repository-settings).

**General settings** has three sections:

- **Naming**: the **Project name** (Owners can change it), the **Project ID** with a copy button, the project description, and the **Project avatar**.
- **Visibility, project features, permissions**: the **Project visibility** (Owners) and, for Maintainers, switches for **Wiki**, **Snippets**, **Container registry**, **Package registry** and **Git Large File Storage (LFS)**. Select **Save changes** after changing them. Turned-off features leave the sidebar and their pages are not found.
- **Advanced** (Owners): change the path, archive, transfer or delete the project.

Changes are saved on the page; a message confirms them.

### Project and group avatars

A project or group without an avatar shows a coloured tile with its initials. To use your own picture:

1. Open **Settings > General**. The avatar is in the **Naming** section. You need the Maintainer role for a project and the Owner role for a group.
2. Under **Project avatar** (or **Group avatar**), choose a PNG, JPEG, WebP or GIF image. It is cropped to a square and resized to at most 512 × 512 pixels. Animated GIFs stay animated (at most 2 MB, 120 frames and 60 seconds).
3. Check the preview and select **Save avatar**, or **Cancel** to keep the current one.

Select **Remove avatar** to go back to the coloured tile. Everyone who can see the project or group sees its avatar; nobody else can load it. The avatar of an archived project can't be changed.

### Rename a project or change its visibility

1. Open **Settings > General**.
2. Under **Naming**, change the **Project name** and select **Save changes**.
3. To change the visibility, expand **Visibility, project features, permissions**, choose the **Project visibility** and select **Save changes**.

### Change the project path

1. Open **Settings > General** and expand **Advanced**.
2. Under **Change path**, enter the new **Path** and select **Change path**.
3. Check the old and new paths and select **Confirm path change**.

Changing the path changes the project's URL. Links to the old path redirect to the new location, and the old path stays reserved so another project can't take it over. Update your local Git remotes.

### Transfer a project

You need the Owner role on the project and on the destination group. You can also move a project into your personal namespace.

1. Open **Settings > General** and expand **Advanced**.
2. Under **Transfer project**, choose the **Destination namespace**.
3. Type the project's full path to confirm and select **Transfer project**.

The project gets a new URL, and members of the destination group inherit access to it.

### Archive and unarchive a project

Archiving makes a project read-only: nobody can push, comment or change settings until it is unarchived.

1. Open **Settings > General** and expand **Advanced**.
2. Select **Archive project**.

To unarchive, open the same section and select **Unarchive project**. An archived project can still be deleted.

### Delete and restore a project

Deletion is soft: an Owner can restore a deleted project for seven days.

1. Open **Settings > General** and expand **Advanced**.
2. Under **Delete project**, type the project's full path, enter your current password, and select **Delete project**.
3. Note the project ID that BGit shows. You need it to restore the project.

To restore it within seven days:

1. Go to **Projects** and select **Restore project**.
2. Enter the **Project ID** and select **Restore project**.

## Project access tokens and deploy tokens

Project access tokens and deploy tokens give a script or service access to one project only. They are not tied to a person, so they keep working when the person who created them leaves the project. Project access tokens start with `bgp_` and deploy tokens with `bgd_`.

Use them for Git over HTTPS, the container registry and the package registries. Their scopes are `read_repository`, `write_repository`, `read_registry`, `write_registry`, `read_package` and `write_package`.

Only Owners manage them. Project access tokens are under **Settings > Access tokens**; deploy tokens are under **Settings > Repository**, in the **Deploy tokens** section (like GitLab).

To create one:

1. Open **Settings > Access tokens**, or **Settings > Repository** and expand **Deploy tokens**.
2. Enter your current password and select **Continue**. The token settings stay unlocked for 10 minutes; select **Lock token settings** to lock them sooner.
3. Select **Add project access token** or **Add deploy token**.
4. Enter a **Token name** (up to 100 characters), choose the **Scopes** and an **Expiration date** within the next 365 days.
5. Select **Create token** and copy the token. You can't view it again.

To revoke a token, select **Revoke** and confirm. Anything using it loses access at once.

With Git, enter any username and the token as the password:

```bash
git clone https://bigit.example.com/my-group/my-project.git
# Username: deploy
# Password: bgd_...
```
