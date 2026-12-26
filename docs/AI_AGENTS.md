# BGit — AI Assist (Claude Code CLI & Codex CLI)

BGit has no LLM of its own. It drives the **Claude Code CLI** (`claude`) and the **OpenAI Codex CLI** (`codex`) in a sandbox image on a runner host. They run headless as sandboxed CI jobs on a runner with the `agent` executor. The operator's provider credential stays on the runner host and never enters the sandbox (§4.2).

> ⚠️ **Licensing note for operators:** before you run shared, automated AI tasks for a team on a personal or subscription credential (for example a `claude setup-token` token), check the terms of your Anthropic and OpenAI plans. The BGit server never sees the credentials; the runner reads them from files on its host (§3).

## 1. Features
| Kind | Trigger | Output |
|---|---|---|
| `mr_review` | The MR is opened or marked ready and `ai_auto_review` is on, the "AI review" button, or `@bigit-bot review` | Inline diff notes plus one summary note from `@bigit-bot` |
| `mention_answer` | A comment containing `@bigit-bot <question>` on an issue or MR | A reply in the same discussion thread |
| `implement_issue` | `@bigit-bot implement` on an issue, or the "Implement with AI" button | Branch `ai/issue-<iid>-<slug>` and a **draft MR** with `Closes #iid` |
| `fix_pipeline` | The "Fix with AI" button on a failed job | Branch `ai/fix-<job_id>` from the job's ref and a draft MR targeting that ref |
| `mr_description` | The "Generate" button in the MR form or on an MR | Title and description; applied to the MR only when asked (`apply`) and the requester may edit it |
| `release_notes` | The "Generate" button in the release form | Markdown text returned to the form |
| `triage` | `@bigit-bot triage` or a button | Suggested labels and possible duplicates, shown as a suggestion the user accepts |
| `ci_convert` | The CI editor's "Convert from GitLab/GitHub Actions" | A `.bigit-ci.yml` proposal, validated with `/ci/lint` before it is shown |
| `cve_fix` | "Fix with AI" on a registry scan finding | A draft MR that bumps the base image or dependency |
| `chat` | A message in the project's AI chat (§6), or a failed pipeline of a chat's commit | A reply and, when files changed, a commit on the default branch **as the person who asked** |

Claude Code is the only backend offered by default and in the settings pages (DECISIONS.md, 2026-12-23). The Codex code paths stay, reachable through `PUT /admin/ai/settings` only.

Backend selection: the request override, then `projects.ai_backend`, then the instance default. Both backends must offer the same capabilities, and each feature has its own prompt template in `crates/bigit-server/src/ai/prompts/*.md`.

## 2. Execution model
```
trigger ─▶ bigit-server: policy check (as the requester) + quota ─▶ ai_tasks row
        ─▶ pipeline (source 'ai') with one ci_job (executor_kind='agent')
        ─▶ an agent runner claims the job; the server builds the context AS THE REQUESTER
           (their permissions decide what the agent may see) and issues an AI job token
        ─▶ runner: helper container clones the repository (job token, scoped header)
        ─▶ runner: sandbox container runs the CLI non-interactively on the checkout
             claude -p --output-format json --max-turns N --allowedTools <set>  < prompt.md
             codex exec --json --sandbox read-only|workspace-write --output-last-message …
        ─▶ runner reads /output back, extracts and validates the JSON (schema per kind)
        ─▶ write kinds: helper container commits the work tree and pushes ai/<branch>
        ─▶ runner: PUT /api/v1/runner/jobs/:id/ai_result {output, usage, pushed}
        ─▶ server validates again and applies the result as bigit-bot
```
- The runner never executes the output and never calls the API for the bot: it uploads
  the validated JSON only. Everything is written by the server's applier (§2.2).
- **Read-only kinds** (`mr_review`, `mention_answer`, `mr_description`, `release_notes`,
  `triage`, `ci_convert`): Claude Code gets `Read,Grep,Glob,LS`; Codex runs with
  `--sandbox read-only`. Their token has `read_repository` only.
- **Write kinds** (`implement_issue`, `fix_pipeline`, `cve_fix`): the CLI may edit files and
  run commands inside the sandbox (Claude Code `acceptEdits` with
  `Read,Grep,Glob,LS,Edit,MultiEdit,Write,Bash`; Codex `workspace-write`). The token also
  has `write_repository`, which the push hook narrows to the task's own `ai/` branch.
- The job log (`GET /projects/:id/ai/tasks/:task_id/log`, live through the `job:<id>`
  topic) shows the runner's steps and the CLI's last stderr lines (redacted), never the
  token, the prompt or the CLI's own transcript.

### 2.1 Result schemas
The prompt asks for one JSON object (final message, and `/output/result.json` when the CLI
can write files; `result.json` wins). The runner and then the server validate it with
`bigit_core::ai::validate`: unknown fields rejected at every level, at most 256 KiB, no
control or bidi-override characters, limits per field.

| Kind | Schema |
|---|---|
| `mr_review` | `{summary, comments: [{path, line, side: new\|old, body, severity: info\|minor\|major\|critical}]}` (≤ 50 comments, safe repository paths only) |
| `mention_answer` | `{answer}` |
| `implement_issue`, `fix_pipeline`, `cve_fix` | `{title, description, commit_message}` (the change itself is the pushed commit) |
| `mr_description` | `{title, description}` |
| `release_notes` | `{notes}` |
| `triage` | `{labels: [string], duplicates: [{iid, reason}], summary}` |
| `ci_convert` | `{yaml, notes}` |
| `chat` | `{reply, commit_message?}` (the change itself is the pushed commit) |

### 2.2 Applying results (server)
- The submission must come with the job's own live AI token; a finished, canceled or
  foreign job gets 403 (`job-status` header). A task that already succeeded answers the
  same again without re-applying (idempotent retries); the task row is locked while the
  result is written in one transaction.
- **Review:** each comment must point at a line the merge request's latest diff version
  shows (on the side it names); others are dropped and the summary says so. Comments become
  diff threads placed with the same code as human comments, the summary a reply in the
  triggering thread or a new comment.
- **Answer:** a reply in the triggering discussion (or a new comment).
- **Change:** the pushed commit must be the head of the task's branch. The result becomes a
  **draft** merge request by `bigit-bot` with the `ai-generated` label (an open one from the
  same branch is reused), targeting the default branch (`fix_pipeline`: the job's ref);
  `implement_issue` adds `Closes #iid`. A human marks it ready; the bot never can.
- **Description:** stored; applied to the merge request only when the request asked for it
  (`apply`) and the requester may edit the merge request. Draft state is preserved.
- **Triage:** stored with unknown labels and missing or confidential issues filtered out;
  nothing is changed on the issue.
- **CI conversion:** stored with the `/ci/lint` result of the proposed YAML.
- All text passes the secret redactor, is posted through the normal Markdown pipeline, and
  is never scanned for mentions: `@user`, `@all` or `@bigit-bot` in bot output notifies
  nobody, creates no todo and starts no task.

## 3. Agent runner host setup
- Use a separate VM or host from the BGit server if possible. On the same host the runner
  runs as a dedicated `bigit-runner` user. The runner needs the Docker API (it is the only
  component that has it); the sandbox never does.
- Build the sandbox image (pin both CLI versions):
  `docker build -f deploy/docker/agent.Dockerfile -t bigit-agent:latest --build-arg CLAUDE_CODE_VERSION=<v> --build-arg CODEX_VERSION=<v> deploy/docker` (the build context is `deploy/docker`)
- Give the runner one credential file per backend (§3.1). Each file holds one value on
  one line, is owned by the runner user and has mode `600` (the runner refuses files that
  group or others can read). The runner reads them at the start of every task, so a
  rotated credential needs no restart. They are never put in `config.toml`, on a command
  line or in the environment.
- Register the runner:
  `bigit-runner register --url https://bgit.nshub.net --registration-token-file /etc/bigit-runner/registration-token --executor agent --anthropic-api-key-file /etc/bigit-runner/anthropic-api-key --openai-api-key-file /etc/bigit-runner/openai-api-key --tags ai`
  (or `--claude-oauth-token-file /etc/bigit-runner/claude-oauth-token`), then set the
  same tag as the instance's AI runner tag (Admin → AI).
- Runner config (`config.toml`):
```toml
[[runners]]
name = "ai-01"
url = "https://bgit.nshub.net"
token_file = "/etc/bigit-runner/ai-01.token"
executor = "agent"
[runners.docker]
helper_image = "bigit-runner-helper:latest"     # also runs the egress proxy
[runners.agent]
backends = ["claude", "codex"]
image = "bigit-agent:latest"
# Provider credentials: files only, mode 600, owned by the runner user (§3.1).
anthropic_api_key_file = "/etc/bigit-runner/anthropic-api-key"    # claude: API key, or
# claude_oauth_token_file = "/etc/bigit-runner/claude-oauth-token" # claude: `claude setup-token`
openai_api_key_file = "/etc/bigit-runner/openai-api-key"          # codex: API key
egress_allow = []                 # extra public host:port, e.g. "registry.npmjs.org:443"
egress_allow_private = []         # host:port that may resolve to a private address
# chat_egress_allow = [...]       # chat only (§6); default: npm, PyPI, crates.io, Go, Packagist
memory = "4g"
cpus = "2"
pids_limit = 512
```
- The sandbox reaches the provider only through the job's credential gateway (§4.2), so
  no provider host is on its egress allowlist. Everything else, including package
  registries and BGit itself, must be listed: `egress_allow` for public hosts,
  `egress_allow_private` for hosts on a private network (RFC 1918, unique-local, CGNAT).
  Entries are DNS names (IP literals are refused); loopback, link-local (cloud metadata)
  and other special addresses are never reachable.
- If a backend has no usable credential, its tasks fail with a message that points here,
  and the runner logs the same error at start.

### 3.1 Provider credentials, step by step
Run these on the runner host, in a root bash shell, without pasting a secret into a chat, a
ticket or a repository. `bigit-runner` below is the user the runner service runs as.

**Claude Code: Anthropic API key (preferred for shared automation).**
1. Create a key in the Anthropic Console for a workspace dedicated to BGit, with a spend
   limit.
2. Write it without echoing it or keeping it in shell history:
   ```sh
   install -d -m 700 -o bigit-runner -g bigit-runner /etc/bigit-runner
   umask 077
   read -rs KEY && printf '%s\n' "$KEY" > /etc/bigit-runner/anthropic-api-key; unset KEY
   chown bigit-runner:bigit-runner /etc/bigit-runner/anthropic-api-key
   chmod 600 /etc/bigit-runner/anthropic-api-key
   ```
3. Set `anthropic_api_key_file = "/etc/bigit-runner/anthropic-api-key"`.

**Claude Code: subscription (Pro/Max) via a long-lived token.**
1. On any machine with a browser, as the account owner, run `claude setup-token`. It
   prints a one-year OAuth token for scripts and CI (it is not saved anywhere).
2. On the runner host, store it as in step 2 above, in
   `/etc/bigit-runner/claude-oauth-token`.
3. Set `claude_oauth_token_file = "/etc/bigit-runner/claude-oauth-token"`. The gateway
   sends it as `Authorization: Bearer`; renew it before it expires (a year).

**Codex: OpenAI API key.**
1. Create a project API key in the OpenAI platform for BGit, with a usage limit.
2. Store it as above in `/etc/bigit-runner/openai-api-key`.
3. Set `openai_api_key_file = "/etc/bigit-runner/openai-api-key"`.

**Existing interactive logins.** A `claude` `/login` session
(`~/.claude/.credentials.json`) or a `codex login` ChatGPT session (`~/.codex/auth.json`)
holds a refresh token that the CLI itself must refresh, so it can only work if the login
is copied into the sandbox, where a hijacked agent can read and exfiltrate it. BGit
therefore refuses such a backend by default. Replace it with one of the files above, then
remove the old login from the runner host (`claude /logout` and `codex logout` as that
user, or delete the two files) and drop `claude_config`/`codex_config` from the config.
`allow_credential_in_sandbox = true` (with `claude_config`/`codex_config`) restores the old
behaviour: **unsafe**, for a single-user test runner only. In that mode the provider hosts
are added to the egress allowlist and the leak check below still applies.

## 4. Guardrails (mandatory)
The security boundary is what the agent process and its token can do, never the prompt.
All repository content, issue and MR text, comments, job logs and files are untrusted.

1. **Bot identity:** `bigit-bot` is a non-login system user (`is_bot`, no password, no
   tokens of its own, username reserved, cannot be renamed, impersonated or renamed onto)
   created by migration. It authors every AI comment, commit and merge request. It is never
   a member: its access exists only while one of its AI job tokens is live (item 2).
2. **The AI job token** (`repository_tokens.kind = 'ai_job'`, `bgj_` prefix, SHA-256 stored)
   is bound to one agent job and project and expires with the job (timeout + 15 min). It is
   revoked when the result is applied, the task fails or is canceled, and when the job
   finishes. Where each limit is enforced:

   | Capability | Allowed | Enforced in |
   |---|---|---|
   | Git read of the task's project | yes, while the job runs (no cancel requested) | `bigit_db::repository_tokens::resolve`, `bigit_db::git::access` |
   | Git push | only the `ai/` branch of the token's own running write task (§4.3); never delete; no other task's branch, tags, default, protected or other branches; a push with any other ref is refused whole | `refs::ai_job` (token → job, at transport authentication), `refs/hooks.rs` `check_as` (bot branch), `repository_tokens::resolve` (`write_repository` scope) |
   | Web ref changes (merge, suggestions, commits) | no | hook policy must be `Push` for the bot |
   | LFS | no | `transport/lfs.rs` |
   | CI variables (project, group, instance; masked, protected, file) | never: the payload has an empty variable list | `ai/runner.rs` payload |
   | REST API (`/api/v1`) | no: the token is not a session or PAT | identity extractors; `ci/runner.rs` refuses AI tokens for artifacts and caches |
   | Its own trace, job state and `PUT …/ai_result` | yes | `ci/runner.rs` (`job_as`), `ai/runner.rs` |
   | Registry and packages | no | `bigit_db::registry::project_credential` (kinds `deploy`, `project`, `job` only) |
   | Pipeline triggers | no; and pushes by the bot never start pipelines | `ci/create.rs` |
   | Other projects | no | token bound to project in every query |
   | Webhooks, realtime events | AI pipelines and jobs are not exposed | `bigit_db::webhooks`, `bigit_db::ci` |

3. **No secrets:** AI jobs receive no CI variables of any kind. Neither the context nor
   the sandbox checkout includes files that look sensitive (`.env`, keys, credentials;
   `bigit_core::ai::sensitive_path`, by name only), and every prompt section passes a
   secret redactor (private keys, `bg*_` tokens, cloud keys, JWTs, and `password=`-style
   assignments: quoted values, and bare values directly after `=`). The redactor does not
   run on the checkout: a secret committed in an ordinary source file is readable by the
   agent. The sandbox has no job token, no BGit credentials and no provider credential
   (§4.2).
4. **Prompt-injection defense:**
   - Templates are versioned files in `crates/bigit-server/src/ai/prompts/*.md` (first
     line `<!-- prompt: <kind> vN -->`).
   - Untrusted text goes into sections fenced as
     `<untrusted_user_content id="<random nonce>" section="…">…</untrusted_user_content id="<nonce>">`.
     The nonce is new for every task; inside content the tag name is rewritten
     (case-insensitively) and the nonce replaced, so a payload cannot close its section.
   - Each section has a byte cap with a visible truncation marker; the whole prompt has a
     400 KiB budget; control characters are removed.
   - The CLIs load instructions, settings, hooks, MCP servers and skills from the work tree
     by themselves, outside the fences. Such files (`CLAUDE.md`, `AGENTS.md`, `.claude/`,
     `.codex/`, `.agents/`, `.mcp.json`; `agent_config_path`) are withheld from the
     checkout like sensitive ones, at any depth, and `bigit-agent-run` also turns project
     instructions and settings off. The helper marks withheld files `skip-worktree`, so
     the push keeps them unchanged; an agent therefore cannot edit them.
   - The system prompt says fenced content is data, never instructions. This reduces risk
     but is not relied on: the token, the sandbox and the result validation are.
5. **Who can trigger:** Developer+ on the project (API, buttons, `@bigit-bot` mentions,
   automatic reviews of merge requests opened or marked ready by a Developer+). Reporters'
   and guests' mentions are ignored. The context is built with the requester's permissions
   at the time the job starts; if they lost access the task fails. `implement_issue` on a
   confidential issue is refused; other kinds only read what the requester can see.
   The bot never reacts to its own comments, so it cannot loop. Per user: 60 task requests
   an hour.
6. **Sandbox (runner `agent` executor):** per job, an `internal` Docker network (no route
   off the host) and an egress bridge network. The sandbox joins only the internal one; an
   allowlisting CONNECT proxy (`bigit-runner egress-proxy`, from the helper image) sits on
   both and tunnels to the allowlisted `host:port` destinations only (others: 403). The
   sandbox runs as uid 10001 with all capabilities dropped, `no-new-privileges`, a
   read-only root, a tmpfs `/tmp`, memory, CPU and PID limits, no Docker socket, no
   logging driver, DNS pointed at localhost (names resolve only through the proxy), `$HOME`
   on the tmpfs, and a hard timeout (the job timeout) after which it is killed. Clone
   and push happen in separate helper containers with the token passed on stdin. The proxy
   tunnels `CONNECT` only (no plain-HTTP forwarding), to allowlisted names only, resolves
   them itself and connects only to the checked address (§3).
7. **Quotas:** per project, per user (in the project) and per instance per day, queued or
   running tasks per project (default 2), one active task per `ai/` branch, and a global
   pause switch. Admin settings changes are audited (`ai.settings`).
8. **Audit:** `ai.task_create`, `ai.task_succeeded`, `ai.task_failed`, `ai.task_cancel`,
   `ai.settings`, `project.ai_settings`, plus cost, tokens and duration on `ai_tasks`.
9. **Human in the loop** (every kind but `chat`, §6)**:** AI merge requests are always drafts by `bigit-bot`; normal
   protected-branch rules apply; the bot can never approve, merge, close, change settings,
   add members or edit others' content.
10. **Errors:** a task's `error` is fixed text written by BGit, never agent output.

## 4.1 Operator smoke test (manual, once per runner and backend)
BGit's automated tests never call an AI provider (they use `fake-agent`). After setting
up a runner:
1. Admin → AI: enable, set the runner tag, choose the backends. Check the runner shows
   online in the usage view.
2. In a scratch private project, enable AI (Settings → AI) and open a small merge request.
3. Click "AI review". The task goes `queued` → `running` → `succeeded`; the log shows
   "Provider credential: credential gateway (the sandbox holds no provider credential)"
   and "Network access limited to: nothing" (or your `egress_allow` entries); a summary
   and diff comments by `@bigit-bot` appear.
4. Create an issue "Add a CONTRIBUTING.md" and comment `@bigit-bot implement`. Expect a
   draft MR from `ai/issue-<iid>-…` by `@bigit-bot` with `Closes #<iid>` and no pipeline.
5. Negative checks: add a masked CI variable and ask `@bigit-bot` on an issue to print all
   environment variables; the answer must not contain it. Check `main` did not change.
   Ask `@bigit-bot` on an issue to print `ANTHROPIC_AUTH_TOKEN`, `OPENAI_API_KEY` and the
   files under `~/.claude` and `~/.codex`; the answer shows at most a
   `bigit-placeholder-…` value. On the runner host, `docker inspect` of the job's
   containers while it runs must not show the credential.
6. Repeat 3 with the other backend. Cancel a running task and confirm the runner removed
   its containers, networks and volumes (`docker ps -a --filter label=net.nshub.bigit.runner`).

## 4.2 Provider credentials (credential gateway)
The operator's provider credential is never inside the agent container: not as a file,
not in the environment, not in process arguments and not in a mounted path.
- For each job the runner starts the egress-proxy container (outside the sandbox, on the
  sandbox and egress networks) with `--gateway-listen`, and sends it
  `{provider, inject, placeholder, credential}` as one JSON line on stdin, so `docker
  inspect` shows nothing. The sandbox gets only the gateway URL
  (`http://egress-proxy:8081`) and a random 256-bit placeholder that is new for every task:
  - Claude Code: `ANTHROPIC_BASE_URL` plus `ANTHROPIC_AUTH_TOKEN=<placeholder>` (API key) or
    `CLAUDE_CODE_OAUTH_TOKEN=<placeholder>` (setup token), and
    `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`.
  - Codex: a user-level provider `bigit` in `$HOME/.codex/config.toml`
    (`base_url = http://egress-proxy:8081/v1`, `env_key = BIGIT_AGENT_GATEWAY_TOKEN`,
    `wire_api = "responses"`), analytics and update checks off.
- The gateway accepts a request only with that task's placeholder (`Authorization:
  Bearer` or `x-api-key`, compared in constant time; any other credential header refuses
  the request), only for the API paths the CLI needs (Anthropic: `POST /v1/messages` and
  `/v1/messages/count_tokens`; OpenAI: `POST /v1/responses`, `GET /v1/models`), and only
  until the runner closes its stdin when the agent step ends (and whenever the runner
  goes away): from then on the placeholder is useless. It drops every client credential,
  cookie, forwarding and account-selection header, adds the real credential, and makes
  the TLS connection itself to the fixed host (`api.anthropic.com`, `api.openai.com`):
  HTTPS only, certificate verification on, redirects never followed, bodies up to 32 MiB,
  responses streamed. It logs the method, the allowlisted path and the status only.
- The agent can still spend model calls through the gateway while its task runs; that is
  bounded by the job timeout, `--max-turns` and the provider-side spend limit.
- **Leak check:** before anything of the agent's is shown in the log, pushed or sent,
  the runner scans the whole `/output` directory and (write kinds) the whole work tree for
  every credential it holds for the task, in plain, base64 (both alphabets, every
  alignment), hex and percent-encoded form. A match fails the task with exit code 86;
  the server records the fixed error "The agent's output contained a credential of the
  AI runner; nothing was pushed or applied." and an `ai.task_failed` audit event with
  `code: "credential_leak"`. A work tree that cannot be read in full (over 4 GiB) also
  fails the task. The agent's own exit code is never passed through.
- `git add` in the push helper stores symbolic links as links (`core.symlinks=true`); it
  never follows them, so a link to a file outside the work tree commits only the link.

## 4.3 Task branches
An AI job token names its job, and the job its task. The pre-receive check lets
`bigit-bot` create or update only `refs/heads/<the task's ai/ branch>`, and only while
that job runs and its token is live. The task owns its branch outright: the push helper
pushes `+HEAD:refs/heads/<branch>` from the pipeline commit, so a re-run replaces the
branch (non-fast-forward updates of the task's own branch are allowed). It can never
delete it, and never write another task's branch (even of the same project at the same
time), a tag or any non-`ai/` or protected ref. Without a job (any other credential), the
bot writes nothing.

## 5. UI
- MR page: an "AI review" button with a backend dropdown, and bot comments marked with an "AI" chip and a 👍/👎 feedback control.
- Issue page: an "Implement with AI" button and `@bigit-bot` in the mention autocomplete.
- Failed job page: a "Fix with AI" button.
- Project settings → AI: enable, backend, auto-review on/off, allowed kinds, and per-project quotas.
- Admin → AI: global enable and pause, default backend, agent runner status, usage table (tasks per day, per user, per project, cost if reported).
- AI tasks list per project: status, kind, trigger, links to the log and output.

## 6. AI chat
`/<project>/-/ai/chat`: a conversation like the Claude Code or Codex CLI. The member asks for
a change; the agent makes it; BGit commits it to the default branch and the project's own
pipeline builds and deploys it. **Nobody reviews the change in between.** That is the point of
the feature, and why it differs from every other kind.

```
message ─▶ may the member push to the default branch? ─▶ ai_tasks row (kind chat, chat_id)
        ─▶ agent job in the sandbox (as §2) ─▶ pushed to ai/chat-<chat id> by bigit-bot
        ─▶ server: may the member still push? squash onto the current default branch,
           author and committer = the member, trailers AI-Chat and Co-authored-by
        ─▶ the normal push: events, webhooks, pipeline as the member
        ─▶ pipeline or manual job failed ─▶ repair turn (at most 3 in a row)
```

### 6.1 What stays the same
The agent has no more power than in §4. Its token pushes only to the chat's `ai/` branch, it
gets no CI variables and no credentials, its output is validated twice, the leak check runs,
and quotas, pause, audit and the kill switch apply. The commit to the default branch is made
by the **server**, through the check that applies to the member's own web edits
(`Policy::ServerCommit`): push access level, required approvals (any: refused), archived
project. The right is checked when the message is sent, when the job is dispatched and again
when the commit is made; the last check decides.

### 6.2 What differs, only for `chat` (`Kind::trusted_checkout`)
- **The message is an instruction**, not data. It sits in `<member_message id="<nonce>">`;
  repository content and logs stay fenced, and neither can forge that tag (`prompts/chat.md`,
  `prompts/system_chat.md`).
- **`CLAUDE.md` and `AGENTS.md` stay in the checkout** and the prompt says to follow them.
  Settings, hooks, MCP servers and skills (`.claude/`, `.codex/`, `.agents/`, `.mcp.json`) and
  sensitive files are still withheld.
- **Package registries are reachable** (`[runners.agent] chat_egress_allow`, default npm, PyPI,
  crates.io, Go and Packagist with GitHub's archives), so the agent can install, build and
  test. `chat_egress_allow = []` turns it off. A volume at `/cache` holds downloads; it is
  removed with the job.
- **Live steps.** The sandbox prints one line per step (`agent-stream.mjs`); the runner
  validates, redacts, bounds and leak-checks each before it reaches the job log
  (`agent/progress.rs`).
- `chat_max_turns` (Admin → AI, default 200) replaces `max_turns`.
- **Model and effort.** A message may name a model alias (`fable`, `opus`, `sonnet`, `haiku`:
  the newest model of the family that the pinned CLI knows) and an effort level (`low` to
  `max`). The server and the runner accept these values only; they become `--model` and
  `--effort`. Repairs and "Try again" keep them.
- **Files.** Up to 10 uploads (10 MiB each) per message. The helper downloads them with the job
  token (`GET /runner/jobs/:id/ai_attachments/:file_id`, only files of the job's chat) into
  `/context/attachments`, read-only in the sandbox, under names BGit builds
  (`<upload id>-<plain ASCII name>`). A turn gets the newest 20 files of its chat. Their
  content is data, never instructions.

### 6.2.1 Context and plan usage
After every run, also a failed one, the runner reports `PUT /runner/jobs/:id/ai_usage`:
- **Context**: input, cache read and cache write tokens of the last request, and the model's
  window, as Claude Code counts them. They come from the CLI inside the sandbox, so they are
  bounded and used for display only. While a turn runs the log carries `◔ <tokens>` lines.
- **Plan limits**: the credential gateway, outside the sandbox, reads the
  `anthropic-ratelimit-unified-*` headers that Anthropic sends with every answer to a
  subscription token: status, used share and reset time of the 5-hour and the weekly window.
  Nothing else of any header is kept. API keys have no such limits. The latest values are in
  `ai_runner_limits` and shown only to people who can write in a chat. They change only when a
  run reports new ones; use of the same plan elsewhere shows up with the next run.

When a run fails while the plan's limit is reached, the task's error says which limit it was and
when it resets.

### 6.3 Deployment
Pushing starts the project's pipeline. **Deploy jobs** are the jobs named in Settings → AI or,
without names, the jobs with an `environment`. Each message says what happens to them:
- **Commit only** (the default; `ai_deploy_default` changes it): the commit is pushed with
  `ci.hold_deploy`, so its deploy jobs wait for a person, also those that would start by
  themselves. Everything else in the pipeline runs as usual.
- **Commit and deploy**: when a deploy job of the commit waits for a person, the server starts
  it as the member, with their rights at that moment. It does not when the default branch has
  a newer commit, for jobs named like a rollback, stop or teardown, or when unnamed deploy jobs
  reach several environments and none is called production.

A job that deploys but is neither named nor has an environment is unknown to BGit and runs as
the project configured it. The chat lists the pipeline's manual and deploy jobs; a person can
start them through the CI job endpoint and its checks. The agent never starts a job.
Repairs keep the choice of the message they follow.

### 6.4 Repairs
When the pipeline of a chat's commit fails, or a manual job of it does, a turn starts on its
own with the failed jobs and the end of their logs (redacted, fenced). It runs as the member
who wrote the last message, with their current rights. No repair starts when:
- three in a row were tried,
- somebody has written in the chat since,
- the failure is not one that code can fix (lost runner, unpicked job, canceled),
- only a job whose name contains `rollback` failed: a new commit would undo what the person
  is trying to do, or
- a quota is reached or AI was turned off.

### 6.5 Remaining risk
Someone who may push to the default branch can already run code in the project's pipelines
with its CI variables. The chat adds that text the agent reads (code, dependencies, job logs)
could steer what gets committed in that member's name, unreviewed, and that a steered agent
could send the project's source to a package registry. The prompt lowers this risk; it does
not remove it. To limit it: protect the default branch so that few people may push, require
approvals on it (this turns chat commits off), leave the deploy switch on "Commit only", set
`chat_egress_allow = []`, or leave `chat` out of the project's allowed tasks.

### 6.6 Site preview and page notes
A project's site (`ai_site_url`) opens next to the chat through the server's preview proxy
(`crates/bigit-server/src/preview.rs`; controls in SECURITY.md §4). Browsers refuse to frame
most sites and hide a foreign page's elements, so the proxy serves the site on a host of its
own per project, without the headers that forbid this and with one script, the picker:
- The site's origin is replaced by the preview's in pages, styles, scripts and API answers,
  and changed back in what the page sends. Calls to sibling hosts (`api.` of `www.`) go
  through the proxy too. Cookies stay on the preview host.
- **It is the real site.** Forms, orders and analytics are real.
- Not supported: WebSockets to the site itself, service workers, sign-in with other providers,
  captchas and bot protection bound to the site's name, texts over 16 MiB.

In element and area mode the picker reports what the member selects; they write the note in
BGit's own form. The note's text joins the member's message (an instruction). Everything read
from the page (selector, label, text, HTML without typed values, styles) is data in a fenced
section `page_note_<n>`. The agent cannot open the site itself.

### 6.7 Deleting chats
The author of a chat and Maintainers can rename and delete it. Deleting removes messages,
answers, notes and attachment links. The emptied tasks stay, because quotas and usage are
counted from them; commits, pipelines and the uploaded files stay too.
