import type { Models } from "@/lib/api/client";
import {
  filterQuery,
  filterSearch,
  MAINTAINER,
  parseFilters,
  projectLink,
  REPORTER,
  SORTS,
  type IssueFilters,
  type Project,
} from "@/features/issues/model";

export type MergeRequest = Models["MergeRequest"];
export type Mergeability = Models["Mergeability"];
export type DiffFile = Models["DiffFile"];
export type DiffLine = Models["DiffLine"];
export type DiffPosition = Models["DiffPosition"];
export type DiffRefs = Models["DiffRefs"];
export type Discussion = Models["Discussion"];

export const DEVELOPER = 30;

export type MrTab = "overview" | "commits" | "pipelines" | "diffs";

/** `/-/merge_requests[/new|/<iid>[/commits|/pipelines|/diffs]]`. */
export function mergeRequestRoute(route: string[]) {
  const [view, argument, tab] = route;
  if (view !== "merge_requests") return false;
  if (route.length === 1) return true;
  if (argument === "new") return route.length === 2;
  if (!/^[1-9]\d{0,17}$/.test(argument)) return false;
  return (
    route.length === 2 ||
    (route.length === 3 &&
      (tab === "commits" || tab === "pipelines" || tab === "diffs"))
  );
}

export function mrLink(
  project: { full_path: string },
  iid: number,
  tab: MrTab = "overview",
) {
  return tab === "overview"
    ? projectLink(project, "merge_requests", String(iid))
    : projectLink(project, "merge_requests", String(iid), tab);
}

/** Who may do what, mirroring docs/API.md (Merge requests, M3). */
export function mrPermissions(
  project: Project,
  me: number,
  mr?: Pick<MergeRequest, "author" | "state">,
) {
  const writable = !project.archived;
  const developer = project.access_level >= DEVELOPER;
  const author = mr !== undefined && mr.author.id === me;
  const open = mr === undefined || mr.state === "opened";
  return {
    /** Title, description, draft, target branch, close and reopen. */
    update:
      writable && (developer || (author && project.access_level >= REPORTER)),
    /** Labels, assignees, reviewers and milestone. */
    metadata: writable && developer,
    comment: writable,
    resolve: writable && (developer || author),
    /** Edit or delete a note written by `note`. */
    moderate: (note: number) =>
      writable && (note === me || project.access_level >= MAINTAINER),
    approve: writable && developer && !author && open,
    /** Push access: rebase and applying suggestions. */
    push: writable && developer && open,
    create: writable && developer,
  };
}

// --- List filters ----------------------------------------------------------------

export type MrState = "opened" | "merged" | "closed" | "all";
export type MrFilters = Omit<IssueFilters, "state" | "confidential"> & {
  state: MrState;
  /** A username, or `None`/`Any` (as `assignee`). */
  reviewer?: string;
  draft?: boolean;
  target?: string;
};
const PRESENCE = /^(None|Any)$/;
const USERNAME = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,62}$/;
const BRANCH = /^[^\s~^:?*[\\\p{Cc}]{1,255}$/u;

/** `<role>_username=<name>`, or `<role>_id=None|Any`, as GitLab writes them. */
function person(params: URLSearchParams, role: "assignee" | "reviewer") {
  const presence = params.get(role + "_id") ?? "";
  if (PRESENCE.test(presence)) return presence;
  const name = params.get(role + "_username")?.trim() ?? "";
  return USERNAME.test(name) ? name : undefined;
}

/**
 * GitLab's merge request list URL: issue filters plus `state=merged`,
 * `assignee_username`/`reviewer_username` (or `assignee_id`/`reviewer_id`
 * None/Any), `draft=yes|no` and `target_branch`.
 */
export function parseMrFilters(params: URLSearchParams): MrFilters {
  const { search, author, labels, milestone, sort, cursor } =
    parseFilters(params);
  const common = { search, author, labels, milestone, sort, cursor };
  const state = params.get("state");
  const draft = params.get("draft");
  const target = params.get("target_branch")?.trim() ?? "";
  return {
    ...common,
    state:
      state === "merged" || state === "closed" || state === "all"
        ? state
        : "opened",
    assignee: person(params, "assignee"),
    reviewer: person(params, "reviewer"),
    draft: draft === "yes" ? true : draft === "no" ? false : undefined,
    target: BRANCH.test(target) ? target : undefined,
  };
}

export function mrFilterSearch(filters: MrFilters) {
  const params = new URLSearchParams(
    filterSearch({
      ...filters,
      state: "opened",
      assignee: undefined,
      confidential: undefined,
      cursor: undefined,
    }),
  );
  const ordered = new URLSearchParams();
  if (filters.state !== "opened") ordered.set("state", filters.state);
  for (const [key, value] of params)
    if (key !== "sort") ordered.append(key, value);
  for (const [role, value] of [
    ["assignee", filters.assignee],
    ["reviewer", filters.reviewer],
  ] as const)
    if (value)
      ordered.set(role + (PRESENCE.test(value) ? "_id" : "_username"), value);
  if (filters.draft !== undefined)
    ordered.set("draft", filters.draft ? "yes" : "no");
  if (filters.target) ordered.set("target_branch", filters.target);
  if (filters.sort !== "created_date") ordered.set("sort", filters.sort);
  if (filters.cursor) ordered.set("cursor", filters.cursor);
  const text = ordered.toString();
  return text ? "?" + text : "";
}

/** Filters shared by the list and the statistics endpoints. */
export function mrFilterQuery(filters: MrFilters) {
  const common = filterQuery({
    ...filters,
    state: "opened",
    assignee: undefined,
  });
  const id = (value?: string) =>
    value && PRESENCE.test(value) ? value : undefined;
  const name = (value?: string) =>
    value && !PRESENCE.test(value) ? value : undefined;
  return {
    search: common.search,
    author_username: common.author_username,
    labels: common.labels,
    milestone: common.milestone,
    assignee_id: id(filters.assignee),
    assignee_username: name(filters.assignee),
    reviewer_id: id(filters.reviewer),
    reviewer_username: name(filters.reviewer),
    draft: filters.draft,
    target_branch: filters.target,
  };
}

export function mrListQuery(filters: MrFilters, perPage = 20) {
  const sort = SORTS[filters.sort];
  return {
    ...mrFilterQuery(filters),
    state: filters.state,
    order_by: sort.order_by,
    sort: sort.sort,
    cursor: filters.cursor,
    per_page: perPage,
  };
}

export function hasMrFilters(filters: MrFilters) {
  return Boolean(
    filters.search ||
    filters.author ||
    filters.assignee ||
    filters.reviewer ||
    filters.labels.length ||
    filters.milestone ||
    filters.draft !== undefined ||
    filters.target,
  );
}

// --- Merge checks --------------------------------------------------------------

/** GitLab's wording for each mergeability check. */
export const CHECKS: Record<string, string> = {
  not_open: "Merge request is open",
  draft_status: "Merge request is not a draft",
  commits_status: "Source branch has commits to merge",
  conflict: "No merge conflicts",
  need_rebase: "Source branch is up to date with the target (fast-forward)",
  discussions_not_resolved: "All threads are resolved",
  not_approved: "All required approvals are given",
  code_owner_approval: "Code owners approved",
  ci_must_pass: "Pipeline must succeed",
};
export const MERGE_METHODS: Record<string, string> = {
  merge: "Merge commit",
  squash: "Squash and merge",
  ff: "Fast-forward merge",
};

/** Why merging is blocked, from the first failing check, or undefined. */
export function blockedReason(mergeability: Mergeability) {
  if (mergeability.mergeable && mergeability.user_can_merge) return undefined;
  const failed = mergeability.checks.find(
    (check) => check.status !== "success" && check.status !== "inactive",
  );
  if (failed) return failed.message || CHECKS[failed.name] || failed.name;
  if (!mergeability.user_can_merge)
    return "You are not allowed to merge into the target branch.";
  return "This merge request can’t be merged yet.";
}

// --- Diffs -------------------------------------------------------------------------

/** The diff note position for a line, in the shape `POST /discussions` expects. */
export function linePosition(
  refs: DiffRefs,
  file: Pick<DiffFile, "old_path" | "new_path">,
  line: Pick<DiffLine, "old_line" | "new_line" | "line_code" | "type">,
): DiffPosition {
  return {
    base_sha: refs.base_sha,
    start_sha: refs.start_sha,
    head_sha: refs.head_sha,
    old_path: file.old_path,
    new_path: file.new_path,
    old_line: line.type === "new" ? null : (line.old_line ?? null),
    new_line: line.type === "old" ? null : (line.new_line ?? null),
    line_code: line.line_code,
    position_type: "text",
  };
}

/** The `id` of a diff line, used for anchors (`#<line_code>`) as in GitLab. */
export const lineAnchor = (line: Pick<DiffLine, "line_code">) => line.line_code;

/** Whether a note's position points at `line` of `file`. */
export function atLine(
  position: DiffPosition,
  file: Pick<DiffFile, "old_path" | "new_path">,
  line: Pick<DiffLine, "old_line" | "new_line" | "type">,
) {
  if (
    position.new_path !== file.new_path &&
    position.old_path !== file.old_path
  )
    return false;
  if (position.new_line != null)
    return line.type !== "old" && line.new_line === position.new_line;
  return line.type === "old" && line.old_line === position.old_line;
}

/** Added and removed line counts of a unified diff (`FileDiff.diff`). */
export function diffStats(diff: string) {
  let additions = 0;
  let deletions = 0;
  for (const line of diff.split("\n")) {
    if (line.startsWith("+++") || line.startsWith("---")) continue;
    if (line.startsWith("+")) additions++;
    else if (line.startsWith("-")) deletions++;
  }
  return { additions, deletions };
}

/** A title for a new merge request from its source branch, as GitLab does. */
export function titleFromBranch(branch: string) {
  const words = branch.replace(/^.*\//, "").replace(/[-_]+/g, " ").trim();
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : branch;
}

// --- Suggestions ---------------------------------------------------------------

export type Suggestion = { above: number; below: number; lines: string[] };

/**
 * The ```suggestion blocks of a note body (top-level fenced blocks with the
 * info string `suggestion` or `suggestion:-A+B`), as the server parses them.
 * Only used to show the change next to the commented lines; the rendered
 * note itself always comes from the server.
 */
export function parseSuggestions(body: string): Suggestion[] {
  const found: Suggestion[] = [];
  const lines = body.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const open =
      /^(`{3,}|~{3,})\s*suggestion(?::-(\d{1,4})\+(\d{1,4}))?\s*$/.exec(
        lines[i],
      );
    if (!open) continue;
    const fence = open[1];
    const closes = (line: string) => {
      const text = line.trim();
      return (
        text.length >= fence.length && text.split(fence[0]).join("") === ""
      );
    };
    const content: string[] = [];
    let j = i + 1;
    while (j < lines.length && !closes(lines[j])) content.push(lines[j++]);
    found.push({
      above: Number(open.at(2) ?? 0),
      below: Number(open.at(3) ?? 0),
      lines: content,
    });
    i = j;
  }
  return found;
}
