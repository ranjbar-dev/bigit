import type { Models } from "@/lib/api/client";

export type SearchResults = Models["SearchResults"];

export const SCOPES = [
  ["projects", "Projects"],
  ["blobs", "Code"],
  ["issues", "Issues"],
  ["merge_requests", "Merge requests"],
  ["users", "Users"],
] as const;
export type Scope = (typeof SCOPES)[number][0];

export const MAX_QUERY = 256;
export const PER_PAGE = 20;
/** The server answers at most 1000 results deep (`page × per_page`). */
export const MAX_PAGE = Math.floor(1000 / PER_PAGE);

export type SearchParams = {
  search: string;
  scope: Scope;
  project_id?: string;
  group_id?: string;
  page: number;
};

const SCOPE_VALUES = new Set<string>(SCOPES.map(([value]) => value));
const TARGET =
  /^([1-9]\d{0,17}|[a-z0-9][a-z0-9_-]{0,62}(\/[a-z0-9][a-z0-9_-]{0,62}){0,20})$/;

/**
 * The page's query string, with GitLab's names: `search`, `scope`
 * (`code` is accepted for `blobs`), `project_id`, `group_id` and `page`.
 * Inside a project the default scope is code, as in GitLab.
 */
export function parseSearch(params: URLSearchParams): SearchParams {
  const search = (params.get("search") ?? "").slice(0, MAX_QUERY);
  const rawScope =
    params.get("scope") === "code" ? "blobs" : (params.get("scope") ?? "");
  const project = params.get("project_id") ?? "";
  const group = params.get("group_id") ?? "";
  const project_id = TARGET.test(project) ? project : undefined;
  const group_id = !project_id && TARGET.test(group) ? group : undefined;
  const page = Number(params.get("page"));
  return {
    search,
    scope: SCOPE_VALUES.has(rawScope)
      ? (rawScope as Scope)
      : project_id
        ? "blobs"
        : "projects",
    project_id,
    group_id,
    page: Number.isInteger(page) && page >= 1 && page <= MAX_PAGE ? page : 1,
  };
}

export function searchHref(params: Partial<SearchParams> & { search: string }) {
  const query = new URLSearchParams();
  query.set("search", params.search);
  if (params.scope) query.set("scope", params.scope);
  if (params.project_id) query.set("project_id", params.project_id);
  else if (params.group_id) query.set("group_id", params.group_id);
  if (params.page && params.page > 1) query.set("page", String(params.page));
  return "/search?" + query.toString();
}

const encodePath = (path: string) =>
  path.split("/").map(encodeURIComponent).join("/");

/** In-app links built from paths (not the server's absolute `web_url`). */
export const resultLinks = {
  project: (project: { path_with_namespace: string }) =>
    "/" + project.path_with_namespace,
  issue: (issue: { project_path: string; iid: number }) =>
    "/" + issue.project_path + "/-/issues/" + String(issue.iid),
  mergeRequest: (mr: { project_path: string; iid: number }) =>
    "/" + mr.project_path + "/-/merge_requests/" + String(mr.iid),
  blob: (
    blob: { project_path: string; ref: string; path: string },
    line?: number,
  ) =>
    "/" +
    blob.project_path +
    "/-/blob/" +
    encodePath(blob.ref) +
    "/" +
    encodePath(blob.path) +
    (line ? "#L" + String(line) : ""),
};

export const CODE_FILTERS = [
  ["filename:", "filename:main.rs", "Files with this name"],
  ["path:", "path:src/api", "Files below this directory"],
  ["extension:", "extension:ts", "Files with this extension"],
  ["lang:", "lang:rust", "Files in this language"],
  ["-", "-path:vendor", "Exclude: put a minus before any filter"],
] as const;

/** Splits a code result's lines into chunks of consecutive line numbers. */
export function lineChunks<T extends { number: number }>(lines: T[]) {
  const chunks: T[][] = [];
  for (const line of lines) {
    const last = chunks.at(-1);
    if (last && line.number === last[last.length - 1].number + 1)
      last.push(line);
    else chunks.push([line]);
  }
  return chunks;
}
