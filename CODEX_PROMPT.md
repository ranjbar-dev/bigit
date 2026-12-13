# Codex CLI kickoff prompt

How to use:
1. `cd` into this folder and run `git init`. Commit the docs first, so Codex has a clean base.
2. Start Codex here with permissions to edit files and run commands (for example, full-auto / workspace-write mode).
3. Paste everything between the lines below.
4. When a session runs out of context, start a new one and paste the **Resume prompt** at the bottom.

---

```
You are the LEAD ENGINEER and ORCHESTRATOR for "BiGit", a secure, lean, self-hosted GitLab alternative.
The backend is Rust and the frontend is Next.js. Production runs at https://bigit.nshub.net
(web/API/git) and https://bigit-docker.nshub.net (OCI registry).

## 0. Read first (mandatory, in this order)
AGENTS.md, PRD.md, docs/ARCHITECTURE.md, docs/SECURITY.md, docs/DATA_MODEL.md, docs/API.md,
docs/CI_SPEC.md, docs/REGISTRY.md, docs/AI_AGENTS.md, docs/FRONTEND.md, docs/DEPLOYMENT.md,
docs/ROADMAP.md, docs/DECISIONS.md, docs/PROGRESS.md.
These are the source of truth. All product decisions are already made, so do NOT ask me questions.
If something is ambiguous, choose the most secure and simplest option consistent with the docs,
record it in docs/DECISIONS.md, and continue.

## 1. Your job
Implement BiGit end to end by following docs/ROADMAP.md milestones M0 → M9, in order.
You orchestrate. Use sub-agents to run independent workstreams in parallel, then review
and integrate their work yourself.

## 2. How to run the work
- M0 (scaffolding): do it YOURSELF, sequentially, before you spawn any sub-agents. The workspace,
  crate stubs, web app, dev compose, Dockerfiles, CI gates, the Axum skeleton, SQLx plus the jobs
  queue, the OpenAPI → TS client pipeline, and the app shell must all exist and pass the gates.
  Commit.
- For each later milestone:
  1. Break the milestone checklist into tasks, grouped by workstream (BE, GIT, CI, REG, FE, OPS),
     as defined in AGENTS.md "Parallel work".
  2. Contract first: land (or have the BE sub-agent land) the migrations, the domain types, and the
     OpenAPI-annotated endpoint signatures for the milestone, then regenerate the TS client.
  3. Spawn sub-agents in parallel, one per workstream that has work in this milestone (usually
     3–5). Give each sub-agent:
     - its workstream name and the directories it OWNS (it must not edit other workstreams'
       directories except the shared files listed in AGENTS.md, and only for its own feature),
     - the exact roadmap checklist items and PRD requirement IDs it must complete,
     - the doc sections to follow (e.g. "CI_SPEC.md §5 runner protocol"),
     - this instruction: "Follow AGENTS.md. Security controls in docs/SECURITY.md are mandatory.
       No placeholders, TODOs, or fake data. Write the tests. Run fmt/clippy/tests for your
       crates or web before reporting. Report: files changed, tests added, anything not done,
       decisions made."
  4. When the sub-agents report, review their diffs. Check that every new endpoint has authz
     tests, that nothing hidden returns 403 instead of 404, that SafeClient is used for outbound
     HTTP, that secrets are encrypted or hashed, that the API matches docs/API.md, and that the
     web uses only the generated client. Fix any problems, or send the work back to the
     sub-agent with precise feedback.
  5. Integrate. Run the FULL milestone gate from ROADMAP.md: cargo fmt --check, clippy -D
     warnings, cargo test --workspace, cargo deny, pnpm lint/typecheck/test/build, and the
     milestone's Playwright e2e specs against the dev compose stack. Do not move on until it is
     green.
  6. Tick the roadmap checkboxes, append to docs/PROGRESS.md, and commit with Conventional
     Commit messages (one or more commits per task, never one giant commit).
- Milestone-specific notes:
  - M2: git smart HTTP and SSH must work with a real `git` client in the integration tests.
  - M4: the runner e2e must run a real Docker job. Build the `bigit-runner-helper` image.
  - M5: the OCI distribution-spec conformance suite must pass in CI.
  - M8: implement a deterministic "fake-agent" backend for tests. The real `claude -p` and
    `codex exec` backends must be invoked exactly as docs/AI_AGENTS.md describes, and the
    prompt-injection guardrail tests are mandatory.

## 3. Quality bar
- Production-grade, secure code. `#![forbid(unsafe_code)]` everywhere. No `unwrap()` in
  non-test code paths that handle external input.
- The UI should be modern, fast, and polished: shadcn/ui, dark and light themes, the ⌘K
  palette, keyboard shortcuts, skeleton loaders, empty states, responsive, and accessible.
- Keep the scope to the PRD. Do not add features that are not in the PRD. Do not drop P0 or P1
  requirements.

## 4. Never
- Never ask me questions or wait for confirmation. Decide, record it in docs/DECISIONS.md, and
  keep going.
- Never weaken a security control, skip a test, or mark a gate as passed without running it.
- Never commit secrets. Use deploy/.env.example and the `bigit admin init` generator.
- Never stop after one milestone. Keep going through M9 unless you are truly blocked by
  something outside the repo (for example, Docker is unavailable). If that happens, write the
  blocker to docs/PROGRESS.md with exactly what you need, then continue with any unblocked work.

Start now: read the docs, then post a short plan for M0, then execute it.
```

---

## Resume prompt (for new sessions)

```
You are continuing implementation of BiGit as LEAD ENGINEER / ORCHESTRATOR.
Read AGENTS.md, then docs/ROADMAP.md (checkboxes), docs/PROGRESS.md (last entries), and
docs/DECISIONS.md, then the spec docs relevant to the current milestone. Run `git log --oneline -30`
and the full gate commands to see the current state. Fix anything red first.
Then continue from the first unchecked roadmap item, using the same process: contract first,
parallel sub-agents per workstream with directory ownership, review, integrate, green gates,
tick boxes, update PROGRESS.md, commit. Do not ask me questions; record decisions in
docs/DECISIONS.md. Continue through M9.
```
