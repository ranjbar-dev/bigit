import type { Models } from "@/lib/api/client";
import { ApiFailure } from "@/lib/api/client";

export type Issue = Models["Issue"];
export type Label = Models["Label"];
export type Milestone = Models["Milestone"];
export type Project = Models["Project"];
export type Group = Models["Group"];
export type UserRef = Models["UserRef"];

/** GitLab access levels. */
export const REPORTER = 20;
export const MAINTAINER = 40;

/** Planning pages under `/-/`; `group` restricts to the ones groups have. */
export function planningRoute(route: string[], group = false) {
  const [view, argument, action] = route;
  const id = (value: string | undefined) =>
    value !== undefined && /^[1-9]\d{0,17}$/.test(value);
  if (view === "labels") return route.length === 1;
  if (view === "milestones")
    return (
      route.length === 1 ||
      (route.length === 2 && (argument === "new" || id(argument))) ||
      (route.length === 3 && id(argument) && action === "edit")
    );
  if (view === "issues")
    return (
      route.length === 1 ||
      (!group && route.length === 2 && (argument === "new" || id(argument)))
    );
  return false;
}

export function projectLink(
  project: { full_path: string },
  ...parts: string[]
) {
  return (
    "/" +
    project.full_path +
    "/-/" +
    parts.map((part) => encodeURIComponent(part)).join("/")
  );
}
/** The project of a full reference such as `group/project#12` or `group/project!3`. */
export function referenceProject(full: string) {
  return { full_path: full.replace(/[#!]\d+$/, "") };
}

export const issueLink = (project: { full_path: string }, iid: number) =>
  projectLink(project, "issues", String(iid));

/** Who may do what, mirroring the server rules in docs/API.md (M3). */
export function permissions(
  project: Project,
  me: number | undefined,
  issue?: Pick<Issue, "author" | "assignees">,
) {
  const writable = !project.archived;
  const reporter = project.access_level >= REPORTER;
  const involved =
    issue !== undefined &&
    me !== undefined &&
    (issue.author.id === me || issue.assignees.some((a) => a.id === me));
  return {
    /** Labels, assignees, milestone and due date. */
    metadata: writable && reporter,
    /** Title, description, state and confidentiality. */
    update: writable && (reporter || involved),
    comment: writable,
    /** Edit or delete a note written by `author`. */
    moderate: (author: number) =>
      writable && (author === me || project.access_level >= MAINTAINER),
  };
}

// --- Labels -------------------------------------------------------------------

/** GitLab splits a scoped label at the last `::`. */
export function labelScope(name: string) {
  const at = name.lastIndexOf("::");
  return at > 0 && at < name.length - 2
    ? { scope: name.slice(0, at), value: name.slice(at + 2) }
    : undefined;
}

/** Adds `name`, dropping other labels of its scope (the server keeps the last one too). */
export function toggleLabel(selected: string[], name: string) {
  if (selected.includes(name)) return selected.filter((n) => n !== name);
  const scope = labelScope(name)?.scope;
  return [
    ...selected.filter(
      (other) => scope === undefined || labelScope(other)?.scope !== scope,
    ),
    name,
  ];
}

function channel(value: number) {
  const c = value / 255;
  return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}
/** Normalises `#rgb`/`#rrggbb` to `#rrggbb`, or undefined. */
export function hexColor(value: string) {
  const match = /^#([\da-f]{3}|[\da-f]{6})$/i.exec(value.trim());
  if (!match) return undefined;
  const hex = match[1].length === 3 ? match[1].replace(/./g, "$&$&") : match[1];
  return "#" + hex.toLowerCase();
}
/** The text colour (dark or white) with the higher WCAG contrast on `color`. */
export function readableText(color: string) {
  const hex = hexColor(color) ?? "#6699cc";
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const luminance =
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
  const dark = 0.0327; // relative luminance of #333238
  return (luminance + 0.05) / (dark + 0.05) >= 1.05 / (luminance + 0.05)
    ? "#333238"
    : "#ffffff";
}
/** GitLab's suggested label colours. */
export const LABEL_COLORS = [
  "#009966",
  "#8fbc8f",
  "#3cb371",
  "#00b140",
  "#013220",
  "#6699cc",
  "#0000ff",
  "#e6e6fa",
  "#9400d3",
  "#330066",
  "#808080",
  "#36454f",
  "#f7e7ce",
  "#c21e56",
  "#cc338b",
  "#dc143c",
  "#ff0000",
  "#cd5b45",
  "#ed9121",
  "#eee600",
];

// --- Issue list filters (GitLab URL parameter names) ---------------------------

export const SORTS = {
  created_date: { label: "Created date", order_by: "created_at", sort: "desc" },
  created_asc: {
    label: "Created date, oldest first",
    order_by: "created_at",
    sort: "asc",
  },
  updated_desc: { label: "Updated date", order_by: "updated_at", sort: "desc" },
  updated_asc: {
    label: "Updated date, oldest first",
    order_by: "updated_at",
    sort: "asc",
  },
} as const;
export type Sort = keyof typeof SORTS;
export type IssueState = "opened" | "closed" | "all";
export type IssueFilters = {
  state: IssueState;
  sort: Sort;
  search?: string;
  author?: string;
  /** A username, or `None`/`Any`. */
  assignee?: string;
  /** Label names, or just `None`/`Any`. */
  labels: string[];
  /** A milestone title, or `None`/`Any`. */
  milestone?: string;
  confidential?: boolean;
  cursor?: string;
};
const PRESENCE = new Set(["None", "Any"]);
const short = (value: string | null, max = 255) => {
  const text = value?.trim();
  return text && text.length <= max ? text : undefined;
};

export function parseFilters(params: URLSearchParams): IssueFilters {
  const state = params.get("state");
  const sort = params.get("sort");
  const assignee = params.get("assignee_id") ?? params.get("assignee_username");
  const confidential = params.get("confidential");
  const labels = [
    ...new Set(
      params
        .getAll("label_name[]")
        .map((label) => short(label))
        .filter((label): label is string => !!label && !label.includes(",")),
    ),
  ].slice(0, 20);
  const presence = labels.find((label) => PRESENCE.has(label));
  return {
    state: state === "closed" || state === "all" ? state : "opened",
    sort: sort && sort in SORTS ? (sort as Sort) : "created_date",
    search: short(params.get("search")),
    author: short(params.get("author_username"), 63),
    assignee:
      params.has("assignee_id") && !PRESENCE.has(assignee ?? "")
        ? undefined
        : short(assignee, 63),
    labels: presence ? [presence] : labels,
    milestone: short(params.get("milestone_title")),
    confidential:
      confidential === "yes" ? true : confidential === "no" ? false : undefined,
    cursor: short(params.get("cursor"), 512),
  };
}

/** The address bar form of `filters`, GitLab style. */
export function filterSearch(filters: IssueFilters) {
  const params = new URLSearchParams();
  if (filters.state !== "opened") params.set("state", filters.state);
  if (filters.search) params.set("search", filters.search);
  if (filters.author) params.set("author_username", filters.author);
  if (filters.assignee)
    params.set(
      PRESENCE.has(filters.assignee) ? "assignee_id" : "assignee_username",
      filters.assignee,
    );
  for (const label of filters.labels) params.append("label_name[]", label);
  if (filters.milestone) params.set("milestone_title", filters.milestone);
  if (filters.confidential !== undefined)
    params.set("confidential", filters.confidential ? "yes" : "no");
  if (filters.sort !== "created_date") params.set("sort", filters.sort);
  if (filters.cursor) params.set("cursor", filters.cursor);
  const text = params.toString();
  return text ? "?" + text : "";
}

/** Filters shared by the list and the statistics endpoints. */
export function filterQuery(filters: IssueFilters) {
  const assignee = filters.assignee;
  return {
    search: filters.search,
    author_username: filters.author,
    assignee_id: assignee && PRESENCE.has(assignee) ? assignee : undefined,
    assignee_username:
      assignee && !PRESENCE.has(assignee) ? assignee : undefined,
    labels: filters.labels.length ? filters.labels.join(",") : undefined,
    milestone: filters.milestone,
    confidential: filters.confidential,
  };
}
export function listQuery(filters: IssueFilters, perPage = 20) {
  const sort = SORTS[filters.sort];
  return {
    ...filterQuery(filters),
    state: filters.state,
    order_by: sort.order_by,
    sort: sort.sort,
    cursor: filters.cursor,
    per_page: perPage,
  };
}
export function hasFilters(filters: IssueFilters) {
  return Boolean(
    filters.search ||
    filters.author ||
    filters.assignee ||
    filters.labels.length ||
    filters.milestone ||
    filters.confidential !== undefined,
  );
}

// --- Reactions ------------------------------------------------------------------

/** The award emoji offered in the picker (GitLab names). */
export const EMOJI: Record<string, string> = {
  thumbsup: "👍",
  thumbsdown: "👎",
  smile: "😄",
  tada: "🎉",
  confused: "😕",
  heart: "❤️",
  rocket: "🚀",
  eyes: "👀",
};
export const emoji = (name: string) => EMOJI[name] ?? ":" + name + ":";

// --- Paging ---------------------------------------------------------------------

/** Reads every page of a keyset-paginated list, up to `limit` pages. */
export async function readAll<T>(
  request: (cursor: number | undefined) => Promise<{
    response: Response;
    data?: T[];
  }>,
  limit = 20,
) {
  const items: T[] = [];
  let cursor: number | undefined;
  for (let page = 0; page < limit; page++) {
    const { response, data } = await request(cursor);
    if (!response.ok || !data) throw new ApiFailure(response.status);
    items.push(...data);
    const next = Number(response.headers.get("X-Next-Cursor"));
    if (!Number.isSafeInteger(next) || next <= 0 || next === cursor) break;
    cursor = next;
  }
  return items;
}

export function isNotFound(error: unknown) {
  return error instanceof ApiFailure && error.status === 404;
}
