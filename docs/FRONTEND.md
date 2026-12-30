# BGit — Frontend (Next.js)

## Stack

- **Next.js 15** (App Router, React Server Components, `output: "standalone"`), **TypeScript strict**, **pnpm**
- **Tailwind CSS v4** with **shadcn/ui** (Radix primitives) and **lucide-react** icons
- **TanStack Query** for client data, **react-hook-form + zod** for forms, **cmdk** for the command palette, **sonner** for toasts
- **Shiki** for syntax highlighting (lazy-loaded grammars), **CodeMirror 6** for the YAML and file editors, **@dnd-kit** for boards
- **openapi-typescript + openapi-fetch** for a typed API client generated from `/api/v1/openapi.json` (`pnpm gen:api`)
- Testing: **Vitest** with Testing Library for units, and **Playwright** for e2e (in `/e2e`)
- Lint: ESLint (next and strict type-checked rules) and Prettier. Treat `next build` warnings as errors in CI.

## Design system

- Brand: name **BGit**, a monochrome neutral base (zinc) with a single accent color (indigo-600 / indigo-400 in dark). Status colors:
  - success: emerald
  - failed: red
  - running: blue
  - pending: amber
  - canceled and skipped: zinc
- Typography: Inter (UI) and JetBrains Mono (code). Base size 14px, compact density by default, with a "comfortable" toggle.
- Dark and light themes through `next-themes`, defaulting to the system setting and stored in the user profile.
- Layout:
  - Top bar: logo, global search (`/`), command palette (`⌘K`), "+" create menu, to-dos, avatar menu (with **Help** and **Keyboard shortcuts**).
  - Left sidebar: context-aware (project, group, admin, user settings, or "Your work"). It can collapse to icons. See "Sidebar navigation" below.
  - Content: max width 1280 px, except for diffs and logs, which use the full width.
- Every list has empty states with a call to action, a loading spinner (see "Loading and transitions"), and error boundaries with a retry action.
- Accessibility: Radix primitives, a visible focus ring, `aria-live` for pipeline status changes, WCAG AA color contrast in both themes.
  - `e2e/a11y.spec.ts` runs axe (WCAG 2.0/2.1 A and AA, WCAG 2.2 AA target size, best practices) on every route family, in light and dark, at 1280 and 375 px, and with the command palette, shortcuts dialog, a dropdown menu, the ref selector (also at 375 px), a modal and a toast open. The assertion is zero violations; nothing is excluded. It also checks for no sideways scrolling at 375 px, the keyboard paths below, error states with retry, and that a hidden project reads the same as a missing one.
  - Accessible names start with the visible text (WCAG 2.5.3 label in name), preferably by naming a control from its content plus `sr-only` text rather than `aria-label`: for example "Commands: open command palette", "main, Switch branch or tag" and "Issues 3 open". Keyboard hints in a control (`kbd`) are `aria-hidden` and exposed through `aria-keyshortcuts`.
  - Links inside running text are underlined, not only colored. Code is highlighted with the high-contrast GitHub themes, so every token meets 4.5:1.
  - A scrollable `<pre>` gets `tabIndex={0}` and a name, so keyboard users can scroll it. Heading anchors in rendered Markdown are `aria-hidden` and taken out of the tab order.
  - Below `md` the sidebar is a modal drawer (Radix Dialog): it traps focus, closes on Escape and returns focus to its trigger. Dropdown menus are not portalled, so they stay inside the landmark of their trigger.
  - Keyboard: "Skip to content" is the first Tab stop and moves focus to `<main>`. Every overlay closes on Escape and returns focus. In CodeMirror, Esc then Tab leaves the editor (no trap). A board card moves with its "Move issue" menu.
  - A page a user may not see renders the same "Page not found" as a missing one. A page whose data fails to load shows its title as the `h1`, the error and "Try again".
  - Settings pages use `SettingsPage` and `SettingsBlock` (`features/shared/settings.tsx`): breadcrumbs ending in "Settings › <page>", the `h1` "<page> settings" and collapsed Expand blocks, each with a one-line description; an Expand button's name carries its block title in `sr-only` text ("Expand Protected tags").
  - `RenderedMarkdown` passes a memoized `{ __html }`: Next.js's bundled React replaces inner HTML when the object changes, which dropped the task boxes' names and state on every re-render.

## Loading and transitions

- **Spinners only, no skeletons or shimmer.** Every loading state uses `Loading` from `web/src/components/ui/spinner.tsx`; nothing else draws a placeholder (no `animate-pulse`, gradients or grey boxes). It is a `role="status"` region whose text starts with "Loading" (`label`, e.g. "Loading issues"), present for assistive technology from the start.
  - `variant="page"`: a whole page's or list's content, centred in a region about a screen tall (`min-h-[60dvh]`). Route `loading.tsx`, `dynamic()` fallbacks, Suspense fallbacks and list pages use it.
  - `variant="panel"` (default): a panel, tab or section, centred in `min-h-56`; pass a `min-h-*` class when the content's usual height is known.
  - `variant="inline"`: a line or small block (popovers, previews), no reserved height.
  - Buttons that are busy use `<Button pending>`: disabled, a small spinner over the label, which stays (invisible) so the width and accessible name do not change. "Load more" works the same way. No "Please wait…" or "Loading…" labels.
  - The spinner graphic (`Spinner`, sizes `sm`/`md`/`lg`) is decorative (`aria-hidden`) and drawn in `currentColor`.
- **Short delay.** The spinner fades in after 180 ms (`SPINNER_DELAY_MS`, `useDelayed`), so fast responses never flash it; the region keeps its space meanwhile.
- **No jump after loading.**
  - The shell (top bar, sidebar) stays mounted; only the content region shows a spinner. While the account loads, the top bar keeps the signed-in layout's slots empty so its controls do not move.
  - Breadcrumbs, page titles, tabs and filter bars render at once in their final place; only the data region below them waits. Banners must not mount late above content: reserve their space or overlay them.
  - The loading region reserves the space of its content (see the variants); avatars, images, icons and badges have fixed dimensions; counts sit in a fixed-width, `tabular-nums` slot.
  - `scrollbar-gutter: stable` on `<html>`, so the scrollbar appearing does not shift the page sideways (and modals' scroll lock does not add its width again).
  - Data already on screen stays while it refetches or a filter, search, sort or page changes: TanStack Query `placeholderData` (`keepPreviousData`, or `keepWithin(key, scope)` / `usePages(…, { scope })` from `features/shared/pages.tsx`, which keep it only for the same resource). Mark the kept region `aria-busy={query.isPlaceholderData}`; it dims slightly after the spinner delay. "Load more" appends below what is shown.
  - The web fonts swap in late (`font-display: swap`); metric-matched local fallbacks ("Inter Fallback", "JetBrains Mono Fallback" in `globals.css`, computed as `next/font` does) take the same space, so the swap does not move text.
- **Fade transitions.**
  - A client-side route change (including tabs that are their own routes) fades the content region in (`RouteFade` in `web/src/components/ui/route-fade.tsx`, Web Animations API): 150 ms, ease-out, opacity only, no sliding or scaling. The shell does not fade.
  - A full page load cross-fades through a CSS cross-document view transition (`@view-transition` in `globals.css`, where the browser supports it); the header and sidebar are named parts that do not fade.
  - Content that replaces a spinner fades in the same way (the `Loading` region fades in the elements that take its place).
  - Under `prefers-reduced-motion: reduce` nothing fades and the spinner stands still with its "Loading" text visible.

## Brand

The BGit B has two commit nodes on a vertical branch. The two loops return
to that branch inside a rounded square. Use only this original artwork.
Never use another company's name, logo, distinctive shapes or brand assets
as BGit branding.

- Use `Logo` from `@/components/brand/logo` at 16 px or larger. Leave at
  least a quarter of the mark's width clear on each side. Use the lockup
  at 32 px or larger, with the name in the app's bold sans serif.
- Light mode uses white on indigo `#4f39f6`. Dark mode uses zinc
  `#18181b` on lavender `#a3a2ff`. These are the panel and accent
  tokens. The fixed white-on-indigo tile works on either background.
  For single-ink use, `monochrome` draws just the B in the text color.
- The lockup names itself with visible text. Set `decorative` on a mark
  beside an existing BGit label. Use plain text in mail.
- Keep the component geometry in sync with `web/src/app/icon.svg`.
  Run `node scripts/icons.mjs` in `web/` after changing it and commit
  the resulting icons and social card. Production builds use the checked-in files.

## Sidebar navigation

The sidebar is defined in `web/src/features/shell/nav.ts` (`buildNav`: pure, unit-tested) and rendered by `web/src/features/shell/sidebar.tsx`. Like current self-hosted GitLab, it shows a few pinned entries and then collapsible sections (dense 32 px rows, nested pages indented without icons):

| Context | Pinned | Sections → pages (each only for roles that can open it) |
|---|---|---|
| Project | Project overview, AI chat (when AI assist is on; Reporter+) | **Manage**: Members, Labels · **Plan**: Issues, Issue boards, Milestones, Wiki · **Code**: Merge requests, Repository, Branches, Commits, Tags, Compare revisions, Snippets · **Build**: Pipelines, Pipeline editor, Pipeline schedules, AI tasks · **Deploy**: Releases, Container registry, Package registry · **Settings**: General, Webhooks, Access tokens, Repository, Merge requests, CI/CD, Packages and registries, Mirroring repositories, AI · then **Your work** and, for administrators, **Admin area**. Wiki and Snippets are left out while the project turns them off. |
| Group | Group overview | **Manage**: Members, Labels · **Plan**: Issues, Issue boards, Milestones · **Code**: Merge requests · **Settings**: General (Owner), Webhooks, CI/CD, Packages and registries · Your work · Admin area |
| Admin area (`/-/admin`) | – | **Overview**: Users · **CI/CD**: Runners, CI/CD variables · **Monitoring**: Audit events · **Settings**: General, Network, Registry, AI · Your work |
| User profile (`/<username>`, `/users/<username>/…`) | The person, Activity, Groups, Contributed projects, Personal projects, Snippets | Your work · Admin area |
| User settings (`/-/profile`) | – | **Profile**: Profile, Account, Preferences, Notifications · **Access**: Password, Access tokens, SSH keys, GPG keys, Security, Active sessions · Your work · Admin area. Below `md` the page also shows its own "User settings" strip. |
| Everything else | Projects, Groups, To-Do List | Admin area |

- The section holding the current page (by its entry, or by the route family, e.g. `/-/blob/…` → Code, `/-/jobs/…` → Build) opens on its own. The others are closed by default; opening or closing one is stored per context in `localStorage` (`bigit:sidebar:<context>`). Closing the current section lasts until the next navigation. The stored state is read with `useSyncExternalStore` and an empty server snapshot, so hydration never mismatches.
- Section headers are `<button>`s with `aria-expanded` and `aria-controls`; the controlled list is always rendered (`hidden` when closed). The opening animation is skipped under `prefers-reduced-motion`.
- Collapsed to icons, a pinned entry is an icon link (named by `aria-label`, with a tooltip) and a section is a menu button whose dropdown lists its pages. Below `md` the full sidebar opens in the navigation drawer.
- Names follow the accessibility rules above: counts read "Issues 3 open"; a label that repeats another one gets `sr-only` context ("Repository settings").
- The command palette lists every sidebar destination with its long name ("Repository settings", "Admin · Users").
- E2E specs click sidebar links through `e2e/sidebar.ts` (`sidebarLink` opens a closed section first).

## GitLab-familiar structure

BGit must feel immediately familiar to anyone who has used self-hosted GitLab, while looking modern.

- **Same structure:** keep GitLab's information architecture: the group → subgroup → project hierarchy, the context-aware left sidebar with the same sections in the same order (Project overview, Code / Repository, Merge requests, Issues and Plan, Build / CI/CD, Deploy / Packages and registries, Settings), the top bar, and the project page layout (README, clone dropdown, last commit, branch/tag switcher).
- **Same URLs:** GitLab-style paths (`/<group>/<project>/-/merge_requests/<iid>`, `/-/tree/<ref>/…`, `/-/pipelines/<id>`, etc.) so links and muscle memory carry over.
- **Same vocabulary:** merge request (not pull request), pipeline, job, stage, runner, milestone, label, to-do, protected branch, access level names (Guest, Reporter, Developer, Maintainer, Owner), `!iid` for MRs and `#iid` for issues.
- **Same workflows and shortcuts:** MR tabs (Overview, Commits, Pipelines, Changes), merge widget, issue boards, pipeline graph, and GitLab keyboard shortcuts (`g p`, `g i`, `g m`, `t`, `/`).
- **Modern look:** a clean, dense, modern UI built from shadcn/ui and Tailwind with BGit's own design system (below): crisp typography, consistent spacing, smooth but minimal transitions (opacity fades), spinner loading, dark mode, and a command palette. Do not copy GitLab's visual assets, logos, icons, or branding.
- When unsure how a page should be organized, match where GitLab puts it, then simplify. The GitLab FOSS source (`app/views`, `app/assets/javascripts`) and <https://docs.gitlab.com> are the reference; see `AGENTS.md` → "Use open-source GitLab as the reference implementation".

## Routes (App Router)

```
/                                   → dashboard (your projects, MRs to review, assigned issues, to-dos)
/[?tab=personal|member|inactive]    → project list (All / Personal / Member / Inactive tabs with counts, name filter;
                   each row shows the default branch's newest pipeline as a live status icon, a spinner while it runs)
/<username>                        → user profile: contribution calendar and latest activity (a path of one segment
                                     that is no group)
/users/<username>/activity|groups|contributed|projects|snippets
/dashboard/todos[?state=done]       → to-do list (To Do / Done tabs)
/login, /login/2fa, /invite/[token], /password/reset
/explore                            → projects, groups
/search?search=&scope=&project_id=&group_id=&page=
                                    (GitLab's names; scope=projects|blobs|issues|merge_requests|users, `code` is
                                    accepted for blobs; default blobs inside a project, else projects. The header
                                    field and the command palette search the current project or group)
/-/profile/{account,password,security,tokens,ssh-keys,gpg-keys,notifications,appearance,sessions}
/-/admin/{overview,users,groups,projects,runners,pipelines,jobs,ci_cd,settings,audit,health,ai}
                                    (runners: connectivity, busy/free slots and registration;
                                    pipelines and jobs: all projects, newest first, filter by status,
                                    link to readable details, refresh every 10 s like runner workload;
                                    ci_cd: instance CI/CD variables;
                                    ai: instance AI switch, pause, backends, quotas, runner tag, agent runners, usage;
                                    sudo mode like every admin page)
/-/help[/<page>]                    → user guide compiled from docs/user/*.md (`pnpm gen:help`); unknown pages 404.
                                    The administrator guide (docs/admin) is linked from the help index for
                                    administrators, not rendered (DECISIONS.md)
/-/admin/registry                   → garbage collection and instance signing keys (sudo)
/-/admin/users                      → user list (default view): tabs, search, sort, row actions (sudo)
/-/admin/users/new                  → invite a user ("New user")
/-/admin/users/<username>           → account, groups and projects, actions (sudo)
/-/admin/users/<username>/edit      → name, username, email, Access level: Regular | Administrator (sudo)
/-/admin/settings/network           → Outbound requests allowlist for webhooks (sudo)
/groups/new ; /projects/new (blank | template | import)
/groups/restore[?id=] ; /projects/restore[?id=]   → restore a deleted group or project by ID (Owner, 7 days)
/groups/new ; /projects/new (Create blank project) ; /projects/import (Import project tab: repository by URL, or
                                    GitLab instance URL + project + token; then /<proj>/-/import shows the status)
/-/snippets[/new|/<id>[/edit]]      → personal snippets ("Your snippets"); /explore/snippets lists internal ones
/[...path]                          → catch-all resolver: group page or project page
  group subroutes: /<group>/-/labels   /<group>/-/milestones[/new|/<id>[/edit]]
                   /<group>/-/issues   /<group>/-/merge_requests   (lists across the group and its subgroups,
                   same query parameters as the project lists, full references such as group/project#1)
                   /<group>/-/settings/general (Owner: Naming; Permissions and group features (2FA policy, sudo);
                   Advanced: group URL, transfer, delete with the typed path and sudo)
                   /<group>/-/settings/ci_cd (group variables for Maintainers, group runners for Owners)
                   /<group>/-/settings/registry (group signing keys, Maintainer+)
                   /<group>/-/settings/webhooks[/<id>[/hook_logs/<delivery id>]] (Owner)
                   /<group>/-/boards[/<id>] (group issue boards; cards show the project path)
  project subroutes (after /-/ separator, GitLab-style):
  /<proj>                           → repo overview (README, clone box, last commit, languages)
  /<proj>/-/tree/<ref>/<path>       /-/blob/<ref>/<path>   /-/blame/<ref>/<path>   /-/raw/<ref>/<path>
  /<proj>/-/commits/<ref>           /-/commit/<sha>        /-/compare/<from>...<to>
  /<proj>/-/branches  /-/tags (each tag links to its release, or "Create release")
  /<proj>/-/releases[/new[?tag_name=]|/permalink/latest|/<tag>[/edit]]   (Deploy > Releases)
  /<proj>/-/edit/<ref>/<path>   /-/new/<ref>[/<dir>]   /-/upload/<ref>[/<dir>]   /-/create_dir/<ref>[/<dir>]
    the web editor (one file per commit; <ref> is one encoded segment): commit to the branch or to a new branch
    started from it, then optionally the new merge request form. Delete is a dialog on the blob page; the
    directory "+" menu links New file / Upload file / New directory (adds <dir>/.gitkeep).
  /<proj>/-/merge_requests[/new|/<iid>[/diffs|/commits|/pipelines]]
    merge request list query: state=opened|merged|closed|all, search, author_username, assignee_username |
    assignee_id=None|Any, reviewer_username | reviewer_id=None|Any, label_name[], milestone_title, draft=yes|no,
    target_branch, sort, cursor. The state tabs and the sidebar entry show counts from merge_requests_statistics.
    new: compares the branches from their merge base (GitLab's three-dot compare) and preselects the
    "Delete source branch" and squash options from the project's merge request settings
    new query: ?merge_request[source_branch]=&merge_request[target_branch]= (GitLab's names; branch pages link here)
    diffs: ?diff_id=<version id>&start_sha=<older version head> compares versions; #<line_code> and
    #note_<id> deep-link a line or a note. M3 ships the inline (unified) view only; side-by-side and
    virtualized rendering are not built yet (files mount progressively, large files start collapsed).
  /<proj>/-/issues[/new|/<iid>]     /-/boards[/<id>]       /-/milestones[/new|/<id>[/edit]]  /-/labels
    boards accept the issue list's filter query (without state and sort); new issue and merge request forms
    offer the project's description templates (.bigit/ then .gitlab/ issue_templates, merge_request_templates)
    issue list query (GitLab names): state, search, author_username, assignee_username | assignee_id=None|Any,
    label_name[] (repeatable, or None|Any), milestone_title (or None|Any), confidential=yes|no,
    sort=created_date|created_asc|updated_desc|updated_asc, cursor
  /<proj>/-/wikis[/pages|/git_access|/new|/<slug>[/edit|/history|/diff?from=&to=]]   (?version_id= shows a version)
  /<proj>/-/snippets[/new|/<id>[/edit]]   (Code > Snippets)
  /<proj>/-/pipelines[/new|/<id>[/builds|/failures|/test_report]]
    list query: status, source, ref, before (keyset cursor); new: ?ref= plus variables; <id>: Pipeline (graph with
    a "Show dependencies" toggle), Jobs (builds), Failed jobs (failures) and Tests (test_report, shown when the
    pipeline has JUnit reports) tabs
  /<proj>/-/jobs/<id>[/raw|/artifacts/browse[/<path>]]   (#L<n> deep-links a log line)
  /<proj>/-/pipeline_schedules[/new|/<id>/edit]
  /<proj>/-/ci/editor[?branch_name=]   /-/ci/lint
  /<proj>/-/container_registry[/<repo>]       /-/packages[/<id>]
  /<proj>/-/ai/tasks[?status=][/<id>]   (Reporter+; list with status tabs; <id>: live log, result, Cancel/Retry)
  /<proj>/-/ai/chat[/<id>]              (Reporter+ reads; writing needs `can_chat`; fills the window: full width; chats by day with search, rename and delete; scrolling conversation with live steps, commit, pipeline, deployment and manual jobs; composer with files by picker, paste anywhere or drop, notes on the site, model and effort menus, commit only or commit and deploy, one waiting message, drafts per tab, meters for context, 5-hour and weekly limit; next to it the site preview with browse, element and area mode, address, screen sizes and screenshot, in a resizable split or a tab below `lg`. Changing chats uses `history.pushState`, so the preview stays)
  /<proj>/-/settings/{general,members,repository,merge_requests,ci_cd,registry,webhooks,access_tokens,mirroring,ai}
    merge_requests: merge method, squash option, merge checks and approval settings (Maintainer+; read-only
    with an explanation below Maintainer)
    ai: enable, automatic review, allowed task kinds, backend, daily limits (Reporter+ read, Maintainer+ edit)
  /<proj>/-/container_registry[/<repository id>[/tags/<tag>]]   (Deploy > Container registry)
  /<proj>/-/packages[/<package id>][?type=&search=]               (Deploy > Package registry)
  /<proj>/-/ai/tasks[/<id>]
  /<proj>/-/settings/{general,members,repository,merge_requests,ci_cd,registry,webhooks,access_tokens,mirroring,ai}
    general (Maintainer+): Naming (name for Owners, ID, read-only description); Visibility, project features,
    permissions (visibility for Owners; Wiki, Snippets, Container registry, Package registry, Git LFS switches);
    Advanced (Owner: change path, archive/unarchive, transfer, delete). A turned-off wiki or snippets reads Page not found.
    repository (Maintainer+): Mirroring repositories (link), Protected branches, Protected tags, Deploy keys,
    Deploy tokens (Owner, sudo), Git LFS (switch, usage against the limit, client setup)
    access_tokens: project access tokens only (Owner, sudo); mirroring: push and pull
    mirrors with write-only credentials, "Update now" (rate limited) and the last status and error
    merge_requests: merge method, squash option, merge checks and approval settings (Maintainer+; read-only
    with an explanation below Maintainer)
    registry: "Packages and registries" (container registry, cleanup policy with dry run, signing keys,
    package registry; Maintainer+)
    webhooks[/<id>[/hook_logs/<delivery id>]]: hook list and form, edit page with test events and the delivery
    log, delivery detail with Redeliver (Maintainer+)
```

The path resolver uses `GET /api/v1/resolve?path=` to decide between group and project and to follow redirects from renamed paths.

## Key screens and components

- **File browser:** a ref selector next to the path breadcrumb (see below), a tree table with last-commit info loaded lazily, a file viewer (Shiki, line numbers with anchors, rendered Markdown and images, a "binary/LFS" notice), and the `t` file finder (fuzzy).
- **Ref selector** (`features/repository/ref-selector.tsx`, GitLab's `ref_selector.vue`): the one component for choosing a branch, tag or commit. `RefSelector` (props `project`, `value`, `onSelect(ref, kind)`, `label`, and optional `tags` (default on), `commits`, `name` (hidden form input), `placeholder`, `footer`, `block`) and `RefField` (adds a visible label and `hint`). The trigger shows an icon, the ref and a chevron (`aria-haspopup="listbox"`, `aria-expanded`); its name is the visible ref, then the `sr-only` label ("main, Source branch"). The dropdown is not portalled: it opens below the button, left-aligned, 320 px wide (moved left and narrowed only as far as needed to stay on screen at 375 px), with a focused search box (`role="combobox"`, `aria-activedescendant`) over a listbox with "Branches" and "Tags" groups and counts ("100+" while more pages exist), the default branch first with a "default" badge, a "protected" badge, a checkmark on the current ref, and a "Commits" group when `commits` is set and the search is a 7–40 character hex string that `GET /repository/commits/:sha` resolves. Data: the first page of `GET /repository/branches` and `/tags` (100 each, keyset `cursor`) when it opens, the next page when the list is scrolled or the arrow keys reach the end; the endpoints have no name filter, so a search (debounced 250 ms) matches loaded refs and keeps paging until 20 match or the list ends. States: loading, "No matching results", and an error with "Try again". Keyboard: ArrowDown/ArrowUp or typing on the button opens it, arrows move across groups, Enter selects (never submits a form), Escape and Shift+Tab close and return focus to the button, Tab moves to "View all branches"/"View all tags" and closes when focus leaves; a click outside closes. Used by the repository pages (keeps the view and path), Compare revisions, new merge request source and target, "Create from" for a new branch or tag and a new release's tag, Run pipeline, pipeline schedules and the pipeline editor branch. Filters (pipeline list ref, merge request list target branch) and name patterns (protected refs, webhook branch filters) stay text fields or selects.
- **Diff viewer:** custom component with unified and split modes, a file tree sidebar, per-file collapse and "viewed" checkboxes, inline comment forms on lines or line ranges, a suggestion block editor, virtualized rendering for large diffs (`@tanstack/react-virtual`), and expandable context.
- **MR page:**
  - Header with state, draft toggle, and merge widget.
  - The merge widget shows mergeability checks, pipeline status, approvals, a merge-method selector, and "merge when pipeline succeeds".
  - Tabs for Overview (discussion timeline), Commits, Pipelines, and Changes.
  - A sidebar with assignees, reviewers, labels, and milestone.
- **Issue list:** a filter bar with tokens (`author:`, `label:`, `assignee:`, `milestone:`, `is:open`), bulk edit, and saved sort.
- **Board:** horizontal lists, drag and drop with optimistic updates through `/issues/:iid/move`, and an issue card with labels, assignees, and due date.
- **Pipeline graph:** stage columns with job pills, `needs` edges drawn in SVG on toggle, and retry, cancel, and play actions in a hover menu.
- **Job log:** virtualized ANSI renderer, collapsible sections, follow-tail toggle, search, and links to raw output and artifacts.
- **Registry:** tag table with scan and signature badges, and a CVE detail drawer.
- **Command palette:** jump to a project, group, MR, or issue (`!123`, `#45`), run actions (new issue, new MR, toggle theme), and recent items.
- **Markdown editor:** write and preview tabs, a toolbar, @mention and #/! autocomplete, paste and drag uploads, `⌘Enter` to submit. @mention suggests project members, and `@bigit-bot` (with a usage hint) when AI assist is available to the viewer; `#` suggests the project's open issues and `!` its open merge requests (an exact number through the single-item endpoint, otherwise the list endpoints' `search`), and inserts `#iid`/`!iid`. The command palette offers "Go to" for `#45` and `!123` in the current project (the item endpoint; nothing when it is hidden or missing).
- **User picker** (`features/users/user-picker.tsx`, `UserPicker`): the one component for choosing people. Use it wherever a person is chosen, never a username or ID text field. It is an ARIA 1.2 combobox: a search field (`role="combobox"`, `aria-activedescendant`) that opens a listbox of candidates as soon as it is focused, before anything is typed; typing narrows it on the server (debounced 250 ms); arrows, Page Up/Down, Enter and Escape (closes the list, focus stays in the field) work; "Load more users" and scrolling to the end fetch the next keyset page. Rows show the avatar, name, `@username`, the role where the source knows it and a "You" marker; rows that cannot be chosen show disabled with the reason. Single mode shows the choice as a chip with a remove button; `multiple` keeps the list open and checks selected rows; `specials` add non-person choices first (filters: "Any …"/"No …"; bulk edit: "Unassigned"); `name` adds a hidden form field with the selected IDs; `inline` keeps the list in the page flow for sidebar editors. The popup is not portalled (it stays in the trigger's landmark). Sources (`UserSource`): `project`/`group` (`GET /projects/:id/users`, `GET /groups/:id/users`: members of it and its ancestor groups) for assignees, reviewers and the author/assignee/reviewer/trigger author filters, with the current selection first and the viewer next (`pinMe`); `instance` (`GET /users` with `exclude_project_id`/`exclude_group_id`) for "Add member". Query keys start with `["users", "picker"]` or `["assignable"]`; membership changes invalidate both (`pickerInvalidations()`). Used by: project and group member forms, issue and merge request sidebars and new forms (assignees, reviewers), issue, merge request and board filters (project and group), issue bulk edit and the pipeline list's trigger author filter.
- **Keyboard shortcuts:** one registry (`features/shortcuts`): pages declare shortcuts with `useShortcuts`, one window listener matches keys and two-key sequences, nothing fires while typing (inputs, text areas, contenteditable, CodeMirror) or with Ctrl/Alt/⌘, and `?` opens a help dialog listing the current page's shortcuts by group. Global: `/` and `s` (command palette), `g p`, `g g`, `g t`; project: `g o`, `g f`, `g c`, `g l`, `g i`, `g m`, `g b` (boards), `g w` (wiki), and with a repository `g s` (snippets) and `g r` (releases); group: `g o`, `g i`, `g m`; issue/MR: `e`, `r`, `a`, `l`, `m`, `n`, `p`; MR changes: `]`/`[` (also `j`/`k`); repository: `t`, and `e` on a file; wiki page: `e`. Always on (no user preference yet).
- **AI assist:** shown only when the project's AI settings say `available` and the viewer's role allows the kind (Developer+ to start). MR: "AI review" (backend menu when several), auto-review indicator, "Generate description" in the MR forms (fills the form; asks before replacing edited text); issue: "Implement with AI" and "Suggest labels" (sidebar); failed job: "Fix with AI"; pipeline editor: "Convert CI config"; release form: "Generate release notes" for the changes since an earlier tag (asks before replacing written notes). "Fix with AI" on a registry vulnerability is not built: the API does not expose the image scan id the `cve_fix` kind needs. Every action shows the task's status with a link to it and updates live (`job:<id>` topic). Content by `bigit-bot` carries an "AI" chip; its draft MRs say a human must mark them ready. Bot text in task results is shown as plain text.

## Data and auth

- **Forms before hydration:** every form uses `method="post"` with no `action`, prevents the default submit in
  `onSubmit`, and keeps its submit button `disabled` in the server-rendered HTML until React has hydrated
  (`useHydrated()`; the shared `Form` does this). A disabled default button also blocks implicit (Enter key)
  submission, so typed credentials never leave the browser in a native form submission. `e2e/hydration.spec.ts`
  holds back the JavaScript bundles and checks this on the sign-in and invitation forms.
- Server Components fetch with `fetch(INTERNAL_API_URL + path, { headers: { cookie } , cache: "no-store" })` through a `serverApi()` helper. Client components use the typed `api` client with TanStack Query.
- Every mutation goes through `api` with the CSRF header read from the `__Host-bigit_csrf` cookie (exposed through a `/api/v1/csrf` endpoint, since `__Host-` cookies can be HttpOnly).
- Middleware redirects unauthenticated users to `/login?next=`. Pages that need 2FA setup redirect to `/-/profile/security?enforce=1`.
- **Previews:** `components/ui/hover-card.tsx` shows a preview while the pointer rests on a link or the keyboard focus is on it (250 ms; Escape closes; nothing on touch). In the pipeline graph a job shows the end of its log and follows it live (the last 16 KiB, never the whole log); a commit's pipeline icon lists the pipeline's jobs by stage with their status. A preview never holds anything the link does not lead to.
- **Realtime:** one shared `EventSource('/-/events/stream?topics=')` per tab (`features/live/connection.ts`). The shell's `LiveUpdates` follows the areas of the current route (`routeTopics` in `features/live/topics.ts`) and invalidates the matching queries through the topic→query-key registry there; a feature whose page shows an area the route does not imply calls `useLive(topics)`, and item topics (`issue:`, `mr:`, `pipeline:`, `job:`, `board:`, `todos`) use `useLiveUpdates(topics, handler)` on the same stream. A new query key prefix must be added to the registry to be live. While a write request is in flight refetches wait; while the page has unsaved input (`useUnsavedChanges`, or focus in an editable field) they are held and a "This page changed" notice offers to show the changes (or to reload when a draft would be lost). Refetches go through an observer that can load the query, never through a `skipToken` reader. No page polls for changes that have an event while the stream delivers them; the runners lists alone refresh every 5 minutes, because a runner going offline is the absence of an event. Views waiting for a state to settle (AI tasks, webhook deliveries, imports, mirrors, registry scans) check every 5 s while their topic is not delivered (`useLiveFallback`: stream refused, failed or reconnecting), item topics learned from loaded data catch up once carried (`useLiveUpdates(…, { catchUp: true })`), and a stream down for 10 s shows a fixed "Live updates are paused" status.
- CSP nonce: Next.js middleware generates a nonce and sets the CSP header, and the root layout passes it to scripts. Inline scripts other than Next's own are not allowed.

## Showing users

Every place that shows another person shows their avatar (GitLab does the same), through the shared component in `web/src/features/shared/avatar.tsx`; feature code never builds its own avatar markup.
- `UserAvatar` (image or fallback), `UserLink` (avatar and name, linked to the profile unless the account is gone), `UserHandle` (avatar and `@username` for "by @user" lines), `AvatarStack` (overlapping avatars with "+N" for assignees, reviewers and participants) and `GitAuthor` (a commit's Git name with the matched account's avatar, or initials).
- Sizes: 16 inline in text ("by …", system notes, search hits), 20 in list rows and tables, 24 in stacks and sidebars, 32 for comment authors, members and to-dos, 40 in the avatar menu, 96 on the profile page. Only 16, 20, 24, 32, 40, 64 and 96 are allowed.
- Images come only from `/-/avatars/:id` on this origin (`avatarSource` drops anything else). No Gravatar or other third-party avatar host, ever (SECURITY.md, CSP `img-src 'self'`). Without an image, or when it fails to load (anonymous viewers get 401), initials render on a colour derived from the user ID (or the Git name), with no request. Deleted users show a ghost, bots a small bot badge.
- Animated avatars play at 32 px and above; at 24 px and below, and for `prefers-reduced-motion: reduce` (a `<picture>` source, no script), the server's PNG still (`?still=1`) is shown.
- Accessibility: next to a visible name the avatar is hidden from assistive technology (`alt=""` inside an `aria-hidden` wrapper); standing alone (`alone`) it is named by `sr-only` text, never by an `aria-label` that differs from visible text. Fixed width and height, lazy loading.
- Lists get user data with the rows (`UserRef` or a shape with `avatar_path`), never one request per row.

## Showing projects and groups

A project or group is shown with `EntityAvatar` from the same file: its uploaded avatar (`avatar_path`, only `/-/avatars/project/:id` and `/-/avatars/group/:id` on this origin), else a default tile.
- The shape is a rounded square, as in GitLab, so it never reads as a person (people are circles).
- The default tile draws the initials of the name (first letters of the first two words: "forex-terminal" → "FT"; one letter below 24 px) in white on one of eight two-colour gradients chosen from the id, so neighbouring rows differ and a project keeps its colour everywhere. White on every start colour is above 4.5:1. No request is made.
- Sizes: 32 in group overview rows, 40 in the Projects and Groups lists, 48 beside the page title of a project or group, 96 in settings.
- It is always decorative (`aria-hidden`): it sits next to the name. Animated avatars follow the rules for people.
- The avatar is changed under **Settings > General > Naming** with `AvatarSetting` (`features/namespaces/avatar_setting.tsx`): choose, preview at the final size, then save or cancel; remove.

## Performance budgets

- First load JS on project pages is under 200 KB gzipped. Shiki, CodeMirror, and the diff virtualizer are dynamically imported.
- Route transitions use RSC streaming and a `loading.tsx` spinner (see "Loading and transitions").
- Images use `next/image` with avatars served from `/-/avatars/` (Caddy → bigit-server).
- Route transitions use RSC streaming and `loading.tsx` skeletons.
- Avatars are plain fixed-size `<img>` elements (no image optimizer) served from `/-/avatars/` (Caddy → bigit-server); other images use `next/image`.
