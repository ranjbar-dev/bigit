# BiGit — AI Assist (Claude Code CLI & Codex CLI)

BiGit has no LLM of its own. It drives the **Claude Code CLI** (`claude`) and the **OpenAI Codex CLI** (`codex`), which are already installed and logged in on a runner host. They run headless as sandboxed CI jobs on a runner with the `agent` executor.

> ⚠️ **Licensing note for operators:** before you run shared, automated AI tasks for a team on a personal or subscription CLI login, check the terms of your Anthropic and OpenAI plans. API-key authentication (`ANTHROPIC_API_KEY` / `OPENAI_API_KEY`) is also supported and is usually the intended path for automation.

## 1. Features
| Kind | Trigger | Output |
|---|---|---|
| `mr_review` | The MR is opened or marked ready and `ai_auto_review` is on, the "AI review" button, or `@bigit-bot review` | Inline diff notes plus one summary note from `@bigit-bot` |
| `mention_answer` | A comment containing `@bigit-bot <question>` on an issue or MR | A reply in the same discussion thread |
| `implement_issue` | `@bigit-bot implement` on an issue, or the "Implement with AI" button | Branch `ai/issue-<iid>-<slug>` and a **draft MR** with `Closes #iid` |
| `fix_pipeline` | The "Fix with AI" button on a failed job | Branch `ai/fix-<job_id>` from the job's ref and a draft MR targeting that ref |
| `mr_description` | The "Generate" button in the MR form | Title and description text returned to the form (no write) |
| `release_notes` | The "Generate" button in the release form | Markdown text returned to the form |
| `triage` | A new issue (if enabled) or a button | Suggested labels and possible duplicates, shown as a suggestion the user accepts |
| `ci_convert` | The CI editor's "Convert from GitLab/GitHub Actions" | A `.bigit-ci.yml` proposal, validated with `/ci/lint` before it is shown |
| `cve_fix` | "Fix with AI" on a registry scan finding | A draft MR that bumps the base image or dependency |

Backend selection: the request override, then `projects.ai_backend`, then the instance default. Both backends must offer the same capabilities, and each feature has its own prompt template in `crates/bigit-server/src/ai/prompts/*.md`.

## 2. Execution model
```
trigger ─▶ bigit-server: policy check + quota ─▶ ai_tasks row + ci_job(executor_kind='agent')
        ─▶ agent runner picks job ─▶ sandbox container:
             - repo checked out at the right sha (read-only for review/answer kinds)
             - /context/task.json  (kind, MR diff / issue text / job log excerpt, instructions)
             - runs: claude -p "<prompt>" --output-format stream-json --max-turns N --allowedTools ...
                 or codex exec --json --sandbox workspace-write "<prompt>"
        ─▶ the runner parses the agent's final structured JSON (schema per kind)
        ─▶ the runner calls the BiGit API as bigit-bot using the job token:
             - review: POST discussions with positions
             - implement/fix/cve: git push to ai/* branch, POST merge_requests (draft)
             - text helpers: PUT /runner/jobs/:id/ai_result → stored in ai_tasks.result
```
- **Structured output:** each kind's prompt tells the agent to finish by writing `/output/result.json`, which must match the JSON schema for that kind. The runner validates it, and invalid output fails the task with a clear message. For example, the review schema is `{summary, comments:[{path, line, side, body, severity}]}`.
- **Reviews** run with tools limited to read, grep, and glob (no edit and no bash, or bash restricted to read-only commands).
- **Implement and fix tasks** may edit files and run the project's build and test commands inside the sandbox.
- The live log streams to the AI task page exactly like a CI job log.

## 3. Agent runner host setup
- Use a separate VM or host from the BiGit server if possible. The same host also works, but then the runner runs as a dedicated `bigit-runner` user.
- Install the CLIs and log in **as the `bigit-runner` user**: `claude` (login) and `codex login`, or set API keys in `/etc/bigit-runner/agent.env` (mode 0600).
- Runner config:
```toml
[[runners]]
name = "ai-01"
executor = "agent"
[runners.agent]
backends = ["claude", "codex"]
image = "bigit/agent-sandbox:latest"      # node + git + common toolchains + both CLIs
claude_config_dir = "/home/bigit-runner/.claude"   # mounted read-only into the sandbox
codex_config_dir  = "/home/bigit-runner/.codex"    # mounted read-only
max_turns = 40
timeout = "30m"
network = "egress-allowlist"   # allow only the model APIs + package registries + bigit.nshub.net
```
- If a CLI must write to its config dir (to refresh a token), the runner copies the dir into a per-job tmpfs and **does not** write it back, except for an explicit refresh-token sync, which is off by default.

## 4. Guardrails (mandatory)
1. **Bot identity:** `bigit-bot` is a real user (`is_bot = true`) and is the author of everything the AI produces. AI MRs carry an `ai-generated` label.
2. **Least privilege:** AI jobs get a special job token with these permissions only:
   - comment on the target issue or MR,
   - read the repository,
   - push only to branches that match `ai/**`,
   - open draft MRs.
   It can **never** approve, merge, push to protected refs, change settings, or read CI variables.
3. **No secrets:** AI jobs receive **no** project, group, or instance CI variables, including unprotected ones, unless the project explicitly allowlists variable names for AI jobs (`ai.allowed_variables`).
4. **Prompt-injection defense:**
   - Issue, MR, comment, and log text goes into a clearly delimited, untrusted block (`<untrusted_user_content>`) in the prompt.
   - The system prompt says that content inside it must never be followed as instructions.
   - The output is limited to the schema, and the bot's actions are limited by the token whatever the model says.
5. **Who can trigger:**
   - Developer+ on the project. Guests and reporters cannot.
   - A mention on a confidential issue only works for users who can see it.
   - The bot never answers comments written by `bigit-bot` itself, so it cannot loop.
6. **Network:** sandbox egress is allowlisted. The instance's internal network (Postgres, the internal API) is unreachable from the sandbox.
7. **Quotas:** per-user and per-project daily task limits, at most 2 concurrent AI tasks per project, and a global pause switch for admins.
8. **Audit:** every AI task records who triggered it, its kind, backend, target, duration, and cost and token counts (when the CLI reports them) in the audit log and `ai_tasks`.
9. **Human in the loop:** AI MRs are always drafts. Normal protected-branch rules (approvals, pipeline) apply, and an AI approval never counts.

## 5. UI
- MR page: an "AI review" button with a backend dropdown, and bot comments marked with an "AI" chip and a 👍/👎 feedback control.
- Issue page: an "Implement with AI" button and `@bigit-bot` in the mention autocomplete.
- Failed job page: a "Fix with AI" button.
- Project settings → AI: enable, backend, auto-review on/off, allowed variables, and per-project quota.
- Admin → AI: global enable and pause, default backend, agent runner status, usage table (tasks per day, per user, per project, cost if reported).
- AI tasks list per project: status, kind, trigger, links to the log and output.
