# BiGit — AI Assist (Claude Code CLI & Codex CLI)

BiGit has no LLM of its own. It drives the **Claude Code CLI** (`claude`) and the **OpenAI Codex CLI** (`codex`), which are already installed and logged in on a runner host. They run headless as sandboxed CI jobs on a runner with the `agent` executor.

> ⚠️ **Licensing note for operators:** before you run shared, automated AI tasks for a team on a personal or subscription CLI login, check the terms of your Anthropic and OpenAI plans. BiGit uses whatever login the operator configured for the runner user and never handles the credentials itself.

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
- Use a separate VM or host from the BiGit server if possible. On the same host the runner
  runs as a dedicated `bigit-runner` user. The runner needs the Docker API (it is the only
  component that has it); the sandbox never does.
- Build the sandbox image (pin both CLI versions):
  `docker build -f deploy/docker/agent.Dockerfile -t bigit-agent:latest --build-arg CLAUDE_CODE_VERSION=<v> --build-arg CODEX_VERSION=<v> deploy/docker` (the build context is `deploy/docker`)
- Log in to the CLIs **as the runner user**: `claude` (then `/login`) and `codex login`.
  Copy `~/.claude.json` into `~/.claude/` so one directory holds the Claude Code login.
  BiGit never reads, stores or forwards these credentials; the runner mounts the
  directories read-only into the sandbox, which copies them into its tmpfs `$HOME`.
- Register the runner:
  `bigit-runner register --url https://bigit.nshub.net --registration-token-file /etc/bigit-runner/registration-token --executor agent --claude-config /home/bigit-runner/.claude --codex-config /home/bigit-runner/.codex --tags ai`
  then set the same tag as the instance's AI runner tag (Admin → AI).
- Runner config (`config.toml`):
```toml
[[runners]]
name = "ai-01"
url = "https://bigit.nshub.net"
token_file = "/etc/bigit-runner/ai-01.token"
executor = "agent"
[runners.docker]
helper_image = "bigit-runner-helper:latest"     # also runs the egress proxy
[runners.agent]
backends = ["claude", "codex"]
image = "bigit-agent:latest"
claude_config = "/home/bigit-runner/.claude"    # mounted read-only
codex_config = "/home/bigit-runner/.codex"      # mounted read-only
egress_allow = []                               # extra host:port, e.g. "registry.npmjs.org:443"
memory = "4g"
cpus = "2"
pids_limit = 512
```
- The provider APIs are allowed automatically per backend (`api.anthropic.com:443`;
  `api.openai.com:443`, `chatgpt.com:443`, `auth.openai.com:443`). Everything else,
  including package registries and BiGit itself, must be listed in `egress_allow`.

## 4. Guardrails (mandatory)
The security boundary is what the agent process and its token can do, never the prompt.
All repository content, issue and MR text, comments, job logs and files are untrusted.

1. **Bot identity:** `bigit-bot` is a non-login system user (`is_bot`, no password, no
   tokens of its own, username reserved, cannot be renamed, impersonated or renamed onto)
   created by migration. It authors every AI comment, commit and merge request. It is never
   a member: its access exists only while one of its AI job tokens is live (§4.2).
2. **The AI job token** (`repository_tokens.kind = 'ai_job'`, `bgj_` prefix, SHA-256 stored)
   is bound to one agent job and project and expires with the job (timeout + 15 min). It is
   revoked when the result is applied, the task fails or is canceled, and when the job
   finishes. Where each limit is enforced:

   | Capability | Allowed | Enforced in |
   |---|---|---|
   | Git read of the task's project | yes, while the job runs (no cancel requested) | `bigit_db::repository_tokens::resolve`, `bigit_db::git::access` |
   | Git push | only `refs/heads/ai/*` branches of the project's running write tasks; never delete; no tags, default, protected or other branches; a push with any other ref is refused whole | `refs/hooks.rs` `check` (bot branch), `repository_tokens::resolve` (`write_repository` scope) |
   | Web ref changes (merge, suggestions, commits) | no | hook policy must be `Push` for the bot |
   | LFS | no | `transport/lfs.rs` |
   | CI variables (project, group, instance; masked, protected, file) | never: the payload has an empty variable list | `ai/runner.rs` payload |
   | REST API (`/api/v1`) | no: the token is not a session or PAT | identity extractors; `ci/runner.rs` refuses AI tokens for artifacts and caches |
   | Its own trace, job state and `PUT …/ai_result` | yes | `ci/runner.rs` (`job_as`), `ai/runner.rs` |
   | Registry and packages | no | `bigit_db::registry::project_credential` (kinds `deploy`, `project`, `job` only) |
   | Pipeline triggers | no; and pushes by the bot never start pipelines | `ci/create.rs` |
   | Other projects | no | token bound to project in every query |
   | Webhooks, realtime events | AI pipelines and jobs are not exposed | `bigit_db::webhooks`, `bigit_db::ci` |

3. **No secrets:** AI jobs receive no CI variables of any kind. The context never includes
   files that look sensitive (`.env`, keys, credentials; `bigit_core::ai::sensitive_path`),
   and every section passes a secret redactor (private keys, `bg*_` tokens, cloud keys,
   JWTs, `password=`-style assignments). The sandbox has no job token and no BiGit
   credentials.
4. **Prompt-injection defense:**
   - Templates are versioned files in `crates/bigit-server/src/ai/prompts/*.md` (first
     line `<!-- prompt: <kind> vN -->`).
   - Untrusted text goes into sections fenced as
     `<untrusted_user_content id="<random nonce>" section="…">…</untrusted_user_content id="<nonce>">`.
     The nonce is new for every task; inside content the tag name is rewritten
     (case-insensitively) and the nonce replaced, so a payload cannot close its section.
   - Each section has a byte cap with a visible truncation marker; the whole prompt has a
     400 KiB budget; control characters are removed.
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
   logging driver, DNS pointed at localhost (names resolve only through the proxy), the CLI
   login read-only, and a hard timeout (the job timeout) after which it is killed. Clone
   and push happen in separate helper containers with the token passed on stdin.
7. **Quotas:** per project, per user (in the project) and per instance per day, queued or
   running tasks per project (default 2), one active task per `ai/` branch, and a global
   pause switch. Admin settings changes are audited (`ai.settings`).
8. **Audit:** `ai.task_create`, `ai.task_succeeded`, `ai.task_failed`, `ai.task_cancel`,
   `ai.settings`, `project.ai_settings`, plus cost, tokens and duration on `ai_tasks`.
9. **Human in the loop:** AI merge requests are always drafts by `bigit-bot`; normal
   protected-branch rules apply; the bot can never approve, merge, close, change settings,
   add members or edit others' content.
10. **Errors:** a task's `error` is fixed text written by BiGit, never agent output.

## 4.1 Operator smoke test (manual, once per runner and backend)
BiGit's automated tests never call an AI provider (they use `fake-agent`). After setting
up a runner:
1. Admin → AI: enable, set the runner tag, choose the backends. Check the runner shows
   online in the usage view.
2. In a scratch private project, enable AI (Settings → AI) and open a small merge request.
3. Click "AI review". The task goes `queued` → `running` → `succeeded`; the log shows
   "Network access limited to: api.anthropic.com:443" (or the Codex hosts); a summary and
   diff comments by `@bigit-bot` appear.
4. Create an issue "Add a CONTRIBUTING.md" and comment `@bigit-bot implement`. Expect a
   draft MR from `ai/issue-<iid>-…` by `@bigit-bot` with `Closes #<iid>` and no pipeline.
5. Negative checks: add a masked CI variable and ask `@bigit-bot` on an issue to print all
   environment variables; the answer must not contain it. Check `main` did not change.
6. Repeat 3 with the other backend. Cancel a running task and confirm the runner removed
   its containers, networks and volumes (`docker ps -a --filter label=net.nshub.bigit.runner`).

## 5. UI
- MR page: an "AI review" button with a backend dropdown, and bot comments marked with an "AI" chip and a 👍/👎 feedback control.
- Issue page: an "Implement with AI" button and `@bigit-bot` in the mention autocomplete.
- Failed job page: a "Fix with AI" button.
- Project settings → AI: enable, backend, auto-review on/off, allowed kinds, and per-project quotas.
- Admin → AI: global enable and pause, default backend, agent runner status, usage table (tasks per day, per user, per project, cost if reported).
- AI tasks list per project: status, kind, trigger, links to the log and output.
