# MCP server

BGit has an MCP server, so AI clients such as Claude Code and Codex can work with it for you: read code, look at failed jobs, write issues, commit to a branch, or open a merge request.

## What a token can do

Each client uses a token that you create. A token acts as you, with two limits:

- **Your own access.** A token never does more than you can. If you lose access to a project, so does the token.
- **The permissions you choose.** Each area (projects, repository, issues, merge requests, CI/CD and wiki) has separate permissions for reading and for making changes. Approving and merging is a permission of its own.

A token works only from the IP addresses you list. It can't be used for Git, the REST API or the registry, and never for administration, passwords, keys, tokens or members.

Changes a client makes appear under your name, and are recorded in the audit log.

> The client sends what it reads to its AI provider. This includes private projects and confidential issues you can see, if you allow it to read them.

## Create a token

1. Open the avatar menu and select **MCP server**.
2. Select **Add new token** and enter a name.
3. Under **Allowed IP addresses**, enter the addresses the client connects from, one per line. The page fills in the address you are using now. You can also enter blocks, such as `10.1.2.0/24`.
4. Choose the permissions. A new token starts with reading only.
5. Choose an expiration date within a year, or leave **Expiration date (optional)** empty for a token that never expires. Confirm your password and select **Create token**.
6. Copy the token. It is shown only once.

You get a security email when a token is created, and another a week before it expires.

A token without an expiration date works until you revoke it, and no reminder is sent for it. Give it only the permissions and addresses its task needs, and revoke it when the client no longer uses it.

## Connect Claude Code

Run the command shown after you create the token:

```bash
claude mcp add --transport http bgit https://bgit.nshub.net/api/v1/mcp --header "Authorization: Bearer <token>"
```

Then start Claude Code and use `/mcp` to check the connection.

## Connect Codex

Add this to `~/.codex/config.toml`, and set the environment variable `BGIT_MCP_TOKEN` to your token:

```toml
[mcp_servers.bgit]
url = "https://bgit.nshub.net/api/v1/mcp"
bearer_token_env_var = "BGIT_MCP_TOKEN"
```

Other clients work too if they support the Streamable HTTP transport and a bearer token. Clients that run in the cloud connect from their provider's addresses, not yours.

## Change or revoke a token

Select **Edit** next to a token to change its name, permissions or addresses. Select **Revoke** to end it. Both apply to the next call.

## Problems

| Message | What to do |
|---|---|
| `This token may not be used from …` | Your address changed. Add the address in the message to the token. |
| `The token is unknown, expired or revoked` | Create a new token. |
| `This token does not have the permission …` | Edit the token and add the permission. |
| `404 … you cannot see it` | Check the project path, and that you have access. |
