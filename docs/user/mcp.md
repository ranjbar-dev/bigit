# MCP server

BGit has an MCP server, so AI clients such as Claude Code and Codex can work with it for you: read code, look at failed jobs, write issues, commit to a branch, or open a merge request.

## What a token can do

Each client uses a token that you create. Three limits apply.

- **Your own access.** A token never does more than you can. If you lose access to a project, so does the token.
- **Projects and groups.** By default, a token can use all the projects and groups you can access, including ones you gain access to later. You can limit each list independently. Selecting a group does not include its projects or subgroups.
- **The permissions you choose.** Each area (projects, repository, issues, merge requests, CI/CD and wiki) has separate permissions for reading and for making changes. Approving and merging is a permission of its own, and so are CI/CD variables.

A token works only from the IP addresses you list. It can't be used for Git, the REST API or the registry, and never for administration, passwords, keys, tokens or members.

Changes a client makes appear under your name, and are recorded in the audit log.

> The client sends what it reads to its AI provider. This includes private projects and confidential issues you can see, if you allow it to read them.

### CI/CD variables

With the permissions for CI/CD variables, a client can list, create, change and delete the variables of projects and groups where you are at least a Maintainer. It sees keys and settings, but never values: only a person can reveal one, in the browser and with their password. A changed or deleted value can't be restored, so keep a copy of anything you may need again.

A value you give the client is sent to its AI provider and stays in the conversation. For an important secret, let the client create the variable with a placeholder, then enter the value yourself under **Settings > CI/CD**.

The client can list inherited variables only from allowed groups. Changing a group variable can still affect every project that inherits it, including projects outside the token’s selection. Instance variables, which only administrators manage, aren't available.

## Create a token

1. Open the avatar menu and select **MCP server**.
2. Select **Add new token** and enter a name.
3. Under **Allowed IP addresses**, enter the addresses the client connects from, one per line. The page fills in the address you are using now. You can also enter blocks, such as `10.1.2.0/24`.
4. Under **Resources**, leave **All projects** and **All groups** checked for full coverage. To choose individual projects or groups, clear the matching checkbox and select the paths you want. An empty list allows none. For example, to allow just one project, clear both boxes and select only that project.
5. Choose the permissions. A new token starts with reading only.
6. Choose an expiration date within a year, or leave **Expiration date (optional)** empty for a token that never expires. Confirm your password and select **Create token**.
7. Copy the token. It is shown only once.

You get a security email when a token is created, and another a week before it expires.

A token without an expiration date works until you revoke it, and no reminder is sent for it. Give it only the permissions and addresses its task needs, and revoke it when the client no longer uses it.

## Connect Claude Code

Run the command shown after you create the token:

```bash
claude mcp add --scope user --transport http bgit https://bgit.nshub.net/api/v1/mcp --header "Authorization: Bearer <token>"
```

Run it once, in any folder. `--scope user` makes BGit available in all your projects on this computer. Then start Claude Code and use `/mcp` to check the connection.

If you added BGit to a single project before, that entry is used there instead of the new one. Remove it by running this in the project's folder:

```bash
claude mcp remove --scope local bgit
```

## Connect Codex

Add this to `~/.codex/config.toml`, which applies to all your projects, and set the environment variable `BGIT_MCP_TOKEN` to your token:

```toml
[mcp_servers.bgit]
url = "https://bgit.nshub.net/api/v1/mcp"
bearer_token_env_var = "BGIT_MCP_TOKEN"
```

Other clients work too if they support the Streamable HTTP transport and a bearer token. Clients that run in the cloud connect from their provider's addresses, not yours.

## Change or revoke a token

Select **Edit** next to a token to change its name, projects, groups, permissions or addresses. Select **Revoke** to end it. Both apply to the next call. After you add a permission, restart the client or reconnect it (`/mcp` in Claude Code), so that it loads the new tools.

## Problems

| Message | What to do |
|---|---|
| `This token may not be used from …` | Your address changed. Add the address in the message to the token. |
| `The token is unknown, expired or revoked` | Create a new token. |
| `This token does not have the permission …` | Edit the token and add the permission. |
| `404 … you cannot see it` | Check the project path, and that you have access. |
