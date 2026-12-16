# Repositories

Every project has a Git repository. You can work with it over HTTPS or SSH, browse it in the browser, and protect important branches and tags.

## Clone a repository

On the project page, select **Code** to open the **Clone repository** dialog. It shows both clone URLs, with copy buttons:

- HTTPS: `https://bigit.example.com/<group>/<project>.git`
- SSH: `git@bigit.example.com:<group>/<project>.git`

You need the Reporter role to clone a private project. Every signed-in user can clone an internal project.

### Clone over HTTPS

Use a [personal access token](account-security.md#personal-access-tokens) as the password: `read_repository` to clone and pull, `write_repository` or `api` to push.

```bash
git clone https://bigit.example.com/my-group/my-project.git
```

When Git asks, enter your username and paste the token as the password. Your account password works only while you have no two-factor authentication and no passkey; after that, Git over HTTPS needs a token. To avoid typing the token each time, use your operating system's Git credential helper.

### Clone over SSH

Add your public key on the [SSH keys](account-security.md#ssh-keys) page, then:

```bash
git clone git@bigit.example.com:my-group/my-project.git
```

Before you accept the server's key the first time, [verify the SSH host key](account-security.md#verify-the-ssh-host-key).

### Download the source

The **Code** dialog also offers **Download source** as zip or tar.gz for the branch or tag you are viewing.

### Verify file integrity

**SHA256SUMS**, next to the zip and tar.gz downloads, lists the SHA-256 checksum of every file in the branch, tag or commit you are viewing. While building the list, BiGit reads every file and checks it against its Git object ID; if one does not match, you get an error instead of a list. To check your copy, save the file outside the source folder, then run this in the top folder of a clone or extracted archive:

```bash
sha256sum -c --quiet ../SHA256SUMS
```

No output means that every file matches. Check out the same commit first. Keep in mind:

- Checksums cover the content stored in Git. Files that Git changes on checkout do not match, such as Windows line endings (`core.autocrlf`) and Git LFS files, which are stored as pointers.
- Files left out of archives with `export-ignore` are reported as missing from an archive.
- Symbolic links and submodules are not listed.

The page of a file up to 1 MiB also shows its **SHA-256** below the contents.

## Browse the repository

Select **Code > Repository** in the project sidebar. The repository pages have these tabs: **Files**, **Commits**, **Branches**, **Tags** and **Compare revisions**.

### Files

- Use the branch switcher (the button with the current branch, next to the path) to view another branch, tag or commit. It opens a list below the button with **Branches** and **Tags** sections; the default branch comes first, and **default** and **protected** badges mark refs. Type to search, or paste a commit SHA to find the commit. Use the arrow keys and Enter, or select a ref; Escape closes the list. You stay on the same page and path (file, folder, blame or history) on the new ref. **View all branches** and **View all tags** open the full lists.
- Select a folder to open it, or a file to view it with syntax highlighting. Markdown files are rendered, and images are shown.
- The README of each folder is shown below the file list.
- Select **Last commit** next to an entry to see the latest commit that changed it.
- On a file, select **History** for its commits, **Blame** to see who last changed each line, **Raw** for the plain text, or download the file.

File URLs look like `/<group>/<project>/-/blob/main/src/lib.rs`, and folders like `/<group>/<project>/-/tree/main/src`.

### Find a file

Press `t` on a repository page, or select **Find file**, to search all file names in the current branch. Type part of a path and select a result.

### Commits

**Commits** lists the history of the current branch, newest first. Select a commit to see its message, author, parents and changes, with a **Verified** or **Unverified** signature badge. See [GPG keys and signed commits](account-security.md#gpg-keys-and-signed-commits).

### Branches and tags

**Branches** and **Tags** list every ref with its latest commit. Developers can:

- select **New branch** or **New tag**, enter a name, choose the branch, tag or commit to **Create from**, and select **Create branch** or **Create tag**
- select **Delete** next to a branch or tag that is not the default branch
- select **Merge request** next to a branch to start a merge request from it

**Default** and **Protected** badges mark the default branch and protected refs.

### Compare revisions

1. Select **Compare revisions**.
2. Choose a branch or tag in **From** and **To**. To compare a commit, type its SHA in the search box of the list.
3. Select **Compare**.

The page lists the commits in **To** that are not in **From**, and the file changes since the two refs diverged, like a merge request would show. You can also open a comparison by URL: `/<group>/<project>/-/compare/main...my-feature`. Very large comparisons are truncated.

## Repository settings

Maintainers and Owners open **Settings > Repository** (`/<group>/<project>/-/settings/repository`). Select **Expand** to open a section:

- **Mirroring repositories**: a link to the mirroring page. See [Mirroring](#mirroring).
- **Protected branches** and **Protected tags**: see below.
- **Deploy keys**: SSH keys that give a server access to this repository. See [Deploy keys](#deploy-keys).
- **Deploy tokens** (Owners): tokens for Git over HTTPS and the registries. See [Project access tokens and deploy tokens](groups-and-projects.md#project-access-tokens-and-deploy-tokens).
- **Git Large File Storage (LFS)**: turn LFS on or off and see the storage used. See [Git LFS](#git-lfs).

## Protected branches and tags

Protection rules control who can push to or merge into a branch, and who can create a tag. Maintainers manage them under **Settings > Repository**, in the **Protected branches** and **Protected tags** sections.

To protect a branch:

1. Expand **Protected branches** and select **Add protected branch**.
2. Enter the **Branch**: a name, or a pattern where `*` matches any characters, including `/`. For example `release/*` protects every release branch.
3. Choose who is **Allowed to merge** and **Allowed to push and merge**: **No one**, **Developers and above**, **Maintainers and above**, or **Owners**.
4. Set **Required approvals** for merge requests into the branch.
5. Select any options: **Require signed commits**, **Allow force push**, **Allow deletion**.
6. Select **Protect**.

To protect a tag, expand **Protected tags**, select **Add tag**, enter the **Tag** name or pattern (for example `v*`), choose who is **Allowed to create** it, optionally select **Allow deletion**, and select **Protect**.

How the rules work:

- A change must satisfy every rule that matches the ref.
- Force pushes and deletion are refused unless the rule allows them.
- With **Require signed commits**, every pushed commit must have a verified signature.
- When a rule requires approvals, nobody can push directly to the branch. Changes must go through a merge request.

To change a rule, select **Edit**, change it and select **Save changes**. To remove it, select **Unprotect** and then **Confirm unprotect**.

Pushes are also limited in size: a push may not exceed 2 GiB or contain a file over 100 MiB. Use [Git LFS](#git-lfs) for large files.

## Deploy keys

A deploy key is an SSH key that gives a server or script access to one repository, without a user account. It works only for Git over SSH (and Git LFS through SSH): never for the API, the web UI, wikis or snippets. A deploy key is read-only unless you grant it write permissions, and it can never push to a protected branch or tag.

Maintainers manage deploy keys under **Settings > Repository > Deploy keys**:

1. Select **Add new key**.
2. Enter a **Title** and paste the public **Key** (Ed25519, ECDSA, or RSA with 3072 bits or more). Never paste a private key.
3. To let the key push, select **Grant write permissions to this key**.
4. Optionally choose an **Expiration date (optional)**.
5. Enter your current password and select **Add key**.

The list shows each key's title, type and fingerprint, whether it is read-only or read-write, its expiry and when it was last used. A key that is already registered anywhere, as someone's SSH key or another deploy key, can't be added again.

To remove a key, select **Remove**, enter your current password and select **Remove deploy key**. Anything using it loses access at once.

## Edit files in the browser

BiGit can commit a change to a single file from the browser: create, edit or delete a file and commit it to an existing branch or a new one. The commit follows the same protected branch rules as a push, and you need at least the Developer role. If someone changed the file since you opened it, the commit is refused so you don't overwrite their work.

## Git LFS

Git LFS stores large files outside the repository. It is on by default for every project, and works over HTTPS and SSH (over SSH, the LFS client fetches the files over HTTPS with a short-lived credential).

```bash
git lfs install
git lfs track "*.psd"
git add .gitattributes design.psd
git commit -m "Add design file"
git push
```

On the repository pages, LFS files show a **Git LFS pointer** note.

Limits: by default, one object can be up to 5 GiB and a project can store up to 10 GiB. Your administrator may set other limits. Maintainers can turn LFS off for a project.

### File locking

Lock a file to tell others you are editing it. You need the Developer role to lock files.

```bash
git lfs lock images/banner.psd
git lfs locks
git lfs unlock images/banner.psd
```

Only the owner of a lock can unlock it. A Maintainer can remove someone else's lock with `git lfs unlock --force`.

## Mirroring

Maintainers can mirror a repository to or from another Git server over HTTPS (SSH remotes are not supported).

- **Pull mirror:** BiGit fetches branches and tags from the remote on an interval (5 to 1440 minutes, 30 by default). A project can have one pull mirror. New branches and tags are created and branches are fast-forwarded; a branch that diverged is left alone and reported, unless the mirror is set to overwrite diverged branches. Pipelines run for mirrored changes only when the mirror is set to trigger them.
- **Push mirror:** BiGit pushes your branches and tags to the remote after every push and on the interval. A project can have up to ten push mirrors. By default the remote is overwritten to match; a mirror can be set to keep divergent refs instead.
- Either kind can be limited to protected branches and tags only, and can be synced on demand (at most once a minute).

Credentials for the remote are stored encrypted and are never shown again. If a run fails, the mirror shows a short reason, such as an authentication failure or a diverged branch, and retries later.

## Import a project

You can create a project by importing an existing repository. You need permission to create projects in the target group (the Maintainer role).

- **From any Git URL or a GitHub URL:** BiGit copies the branches and tags over HTTPS. You can give a username and password or token for a private repository.
- **From a GitLab instance:** give the instance URL, the project's path or ID, and a personal access token with the `read_api` and `read_repository` scopes. Besides the repository, BiGit imports labels, milestones, issues and merge requests, with their comments. Original issue and merge request numbers are kept.

When an administrator imports, authors are matched to BiGit users by their public email on GitLab against the verified primary email in BiGit (never by username); otherwise nobody is matched. Anything by an unmatched user is attributed to you, with a note at the end naming the original author. Merge requests from forks are skipped. Imports run in the background, and credentials are deleted when the import ends. GitHub issues and pull requests are not imported.

For a step-by-step migration, see [Migrating from GitLab](migrating-from-gitlab.md).
