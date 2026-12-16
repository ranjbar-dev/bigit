import type { Models } from "@/lib/api/client";
export type Project = Models["Project"];
export type Browse = { project: Project; revision: string; path: string };
export function link(
  project: Pick<Project, "full_path">,
  view: string,
  revision?: string,
  path?: string,
) {
  return (
    "/" +
    project.full_path +
    "/-/" +
    [view, ...(revision ? [revision] : []), ...(path ? path.split("/") : [])]
      .map(encodeURIComponent)
      .join("/")
  );
}
/**
 * The URL segments of a page. Next.js passes them percent-encoded, so `feat%2Fone`
 * must become `feat/one`; undefined when an escape is malformed.
 */
export function decodeRoute(segments: string[]) {
  try {
    return segments.map(decodeURIComponent);
  } catch {
    return undefined;
  }
}
const forbidden = /[\p{Cc}\\]/u;
export function validParts(parts: string[]) {
  return parts.every(
    (value) =>
      value.length > 0 &&
      value !== "." &&
      value !== ".." &&
      !forbidden.test(value) &&
      !value.includes("/"),
  );
}
export function repositoryRoute(route: string[]) {
  const [view, revision, ...parts] = route;
  if (!view) return true;
  if (view === "settings")
    return (
      route.length === 2 &&
      [
        "members",
        "general",
        "repository",
        "merge_requests",
        "access_tokens",
      ].includes(revision)
    );
  if (["branches", "tags"].includes(view)) return route.length === 1;
  if (view === "compare")
    return (
      route.length === 1 ||
      (route.length === 2 &&
        revision.split("...").length === 2 &&
        revision.split("...").every((ref) => validParts(ref.split("/"))))
    );
  if (view === "commit")
    return route.length === 2 && /^[\da-f]{7,64}$/i.test(revision);
  if (!["tree", "blob", "blame", "raw", "commits"].includes(view)) return false;
  return (
    !!revision &&
    validParts(revision.split("/")) &&
    validParts(parts) &&
    (parts.length > 0 || view === "tree" || view === "commits")
  );
}
export function matchPath(path: string, search: string) {
  const lower = path.toLowerCase();
  let at = 0,
    score = 0;
  for (const letter of search.trim().toLowerCase()) {
    const next = lower.indexOf(letter, at);
    if (next < 0) return -1;
    score += next - at;
    at = next + letter.length;
  }
  return score;
}
