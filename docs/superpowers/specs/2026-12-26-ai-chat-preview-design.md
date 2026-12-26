# AI chat: live preview with page notes, deploy switch, more chat features

Approved by the product owner on 2026-12-26 (option A, a preview proxy). Part of AI-7.
`docs/AI_AGENTS.md` §6 describes the result; this file records what was agreed.

## Goal
Open a project's production site next to its AI chat, use it normally, point at elements or
areas with notes, and have the AI make those changes. Choose per message whether the change is
only committed or also deployed.

## 1. Preview proxy
- Every project with a site URL gets its own origin, `https://p<project id>.<preview host>`
  (production: `bgit-preview.nshub.net`, wildcard DNS, no CDN in front). Caddy gets one
  certificate per project on demand; the server confirms the name first.
- A separate listener of the server (8090) serves only preview hosts. The API is not reachable
  there and the preview is not reachable on the API's hosts.
- `POST /projects/:id/ai/preview` (whoever may write in the chat) returns a single-use link,
  valid for one minute. Opening it sets a host-only cookie on the preview origin, valid for 12
  hours. Rights, the sign-in and the project's settings are checked again on use (cached for
  at most 10 seconds).
- Requests go to the site through `SafeClient`. The proxy removes framing and content security
  headers, maps the site's origin to the preview origin (and back in what the page sends),
  keeps cookies on the preview host, and adds one script, the picker, to documents.
- Calls of the page to sibling hosts (`api.example.com` of `www.example.com`) go through it too.
- Not supported: WebSockets to the site itself, service workers, sign-in with other providers,
  captchas and bot protection bound to the site's name.

## 2. Page notes
- Browse mode leaves the page alone. Element and area mode show an overlay; a click or a drag
  selects, the note is written in BGit's own UI, never in the page.
- A note carries: text, page path, selector, label, visible text, trimmed HTML, main styles,
  position and viewport; an area also lists the elements inside. At most 10 per message.
- The note is the member's instruction. Everything read from the page is untrusted data and is
  fenced in the prompt like repository content.

## 3. Commit only, or commit and deploy
- Deploy jobs are jobs with an `environment`, or the job names set in Settings → AI.
- **Commit only** (default): deploy jobs of that commit wait for a person, also automatic ones.
- **Commit and deploy**: BGit starts the commit's deploy jobs as the member when they are ready.
  Not when the default branch has moved on, when the member lost the right, for jobs named like
  a rollback or stop, or when several environments are possible and none is called production.
- Automatic repairs keep the choice of the message they follow.

## 4. Chat
- Full-width page; resizable split; Chat and Preview tabs on small screens.
- Search, rename and delete chats (creator or Maintainer). Deleting removes messages, replies
  and attachments links; commits, pipelines and the usage counts stay.
- Paste files anywhere on the page, saved drafts, copy, edit and resend, one queued message
  while the AI works (kept by the open page).

## Checks
Server tests against PostgreSQL (authorization, ticket, proxy rewriting against a local site,
deploy and hold), unit tests of the rewriting, component tests, and a browser run of the picker.
