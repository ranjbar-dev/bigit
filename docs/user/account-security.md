# Account security

Your security settings are in the avatar menu in the top bar. This page covers passwords, two-factor authentication, passkeys, sessions, tokens and keys.

BiGit emails you about security events, such as a new sign-in, a password change, two-factor authentication being turned on, a new token, or an added or removed key or passkey. These emails can't be turned off.

## Confirm your password for sensitive changes

Sensitive changes ask for your **Current password** ("Confirm your password to authorize this change."). This re-authentication is sometimes called sudo mode, and it lasts 10 minutes. After you confirm once, forms and administrator pages do not ask again until it expires.

You confirm your password to:

- set up two-factor authentication, or add or remove a passkey
- create or revoke a personal access token
- add or remove an SSH key or a GPG key
- view and manage project access tokens and deploy tokens
- delete a project, or change a group's two-factor policy

## Change your password

1. Open the avatar menu and select **Password**.
2. Enter your **Current password**, then the **New password** and the **Password confirmation**.
3. Select **Save password**.

The new password must be 12 to 128 characters long, must differ from the current one, and must not appear on the list of commonly breached passwords. You stay signed in on this device, and every other session is signed out. BiGit emails you to confirm the change. Your personal access tokens keep working.

If you don't know your current password, select **I forgot my password** to get a reset link by email.

## Two-factor authentication

Two-factor authentication (2FA) asks for a second step after your password. BiGit supports an authenticator app (TOTP) and passkeys. Open the avatar menu and select **Security** to manage both.

### Set up an authenticator app

1. On **Security**, under **Authenticator app**, enter your **Current password** and select **Set up two-factor authentication**.
2. Scan the QR code with your authenticator app, or type the setup key shown below it.
3. Enter the six-digit **Authentication code** from the app and select **Enable two-factor authentication**.
4. Save the 10 recovery codes that BiGit shows, then select **Done**.

Each recovery code works once, and you can't view the codes again. Store them somewhere safe, such as a password manager.

### Lose access to your authenticator

At sign-in, select **Use a recovery code** and enter one of your saved codes. If you have no codes left and no passkey, ask an administrator to reset your two-factor authentication. A reset revokes all your sessions and personal access tokens.

### Git over HTTPS with 2FA

Once you have an authenticator app or a passkey, Git over HTTPS no longer accepts your password. Use a [personal access token](#personal-access-tokens) instead, or use SSH.

## Passkeys

A passkey lets you sign in with a device lock or a security key. You can use it as your second factor, or to sign in without a password by selecting **Sign in with a passkey**.

To add a passkey:

1. Open **Security** and select **Register a passkey**.
2. Enter a **Passkey name** that helps you recognize the device, and your **Current password**.
3. Select **Add passkey** and follow your browser's prompt.

Adding a passkey signs out your other sessions. To remove a passkey, select **Remove** next to it, enter your current password, and select **Confirm removal**.

Passkeys need a browser that supports them over a secure connection.

## Enforced two-factor authentication

An administrator can require 2FA for the whole instance, and a group Owner can require it for a group. A grace period of 0 to 30 days can apply.

When the requirement applies to you and the grace period has ended, BiGit sends you to **Security** and only that page is available until you add a passkey or set up an authenticator app. Group requirements also apply to members of subgroups and projects in that group.

To require 2FA in a group you own:

1. In the group, select **Settings > General** and expand **Permissions and group features**.
2. Set **Two-factor authentication** to **Required** and enter the **Grace period in days**.
3. Enter your current password and select **Save changes**.

## Active sessions

Open the avatar menu and select **Active sessions** to see every browser signed in to your account, with the last activity time. Your current browser is marked **Current device**. Select **Revoke** to sign out any other session.

Sessions end after 7 days without activity, and after 30 days at most.

If an administrator starts a read-only support session for your account, it appears in this list and you get an email.

## Personal access tokens

Use a personal access token for Git over HTTPS, the API, the container registry and the package registries. Tokens start with `bgt_`.

To create a token:

1. Open the avatar menu and select **Access tokens**.
2. Select **Add new token**.
3. Enter a **Token name**.
4. Select one or more **Scopes**.
5. Choose an **Expiration date**. It is required and must be within the next 365 days. The token expires at midnight UTC on that date.
6. Enter your **Current password** and select **Create token**.
7. Copy the token. You can't view it again.

| Scope | Grants |
|---|---|
| `read_api` | Read access to the API |
| `api` | Full read and write access to the API, including Git over HTTPS |
| `read_repository` | Clone and pull over HTTPS |
| `write_repository` | Clone, pull and push over HTTPS |
| `read_registry` | Pull container images |
| `write_registry` | Push and pull container images |
| `read_package` | Download packages |
| `write_package` | Publish and download packages |

Give each token only the scopes and lifetime it needs. The list shows each token's prefix, scopes, last use and expiry. BiGit emails you seven days before a token expires. To revoke a token, select **Revoke**, enter your current password, and select **Revoke token**.

To use a token with Git, enter your username and paste the token as the password:

```bash
git clone https://bigit.example.com/my-group/my-project.git
# Username: your username
# Password: bgt_...
```

## SSH keys

Add an SSH key to use Git over SSH. BiGit accepts Ed25519 and ECDSA keys, and RSA keys of 3072 bits or more.

1. Open the avatar menu and select **SSH keys**.
2. Select **Add new SSH key**.
3. Enter a **Title** and paste your **Public key** (for example the contents of `~/.ssh/id_ed25519.pub`). Never paste a private key.
4. Optionally choose an **Expiration date**.
5. Enter your **Current password** and select **Add SSH key**.

If you don't have a key yet, create one:

```bash
ssh-keygen -t ed25519 -C "you@example.com"
```

To remove a key, select **Revoke**, enter your current password, and select **Revoke SSH key**.

### Verify the SSH host key

Before your first SSH connection, check that you are talking to the real server.

1. Open `https://bigit.example.com/-/ssh-help`. The **SSH keys** page and the clone dialog link to it as **Verify SSH host key**.
2. Connect once, for example with `ssh -T git@bigit.example.com`. SSH shows the server's Ed25519 key fingerprint, starting with `SHA256:`.
3. Paste that fingerprint into **Fingerprint from SSH**. The page tells you whether the fingerprints match.

If they differ, or SSH warns that the host key changed, cancel the connection and check with your administrator through a trusted channel.

Once your key is added, the same command replies `Welcome to BiGit, @your-username!` and closes the connection. BiGit offers no shell. A deploy key is greeted as `Anonymous`.

## GPG keys and signed commits

BiGit checks GPG and SSH commit signatures and shows a badge on the commit page and on the newest commit in a list: **Verified** or **Unverified**.

To add a GPG key:

1. Open the avatar menu and select **GPG keys**.
2. Select **Add new GPG key**.
3. Paste your ASCII-armored public key (it starts with `-----BEGIN PGP PUBLIC KEY BLOCK-----`).
4. Enter your **Current password** and select **Add GPG key**.

A commit shows **Verified** when:

- it is signed with a GPG key on your **GPG keys** page, or with an SSH key on your **SSH keys** page
- the commit's committer email is your verified primary email address (for GPG keys, the key must also list that email)
- the key was valid when the commit was signed (not expired or revoked)

Keys whose self-signatures use SHA-1, MD5 or RIPEMD-160 are refused.

To sign commits with Git:

```bash
# GPG
git config --global user.signingkey <your key id>
git config --global commit.gpgsign true

# SSH
git config --global gpg.format ssh
git config --global user.signingkey ~/.ssh/id_ed25519.pub
git config --global commit.gpgsign true
```

A protected branch can require signed commits. See [Protected branches and tags](repositories.md#protected-branches-and-tags).
