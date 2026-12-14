import type { Models } from "@/lib/api/client";

export type WikiPage = Models["WikiPage"];
export type WikiEntry = Models["WikiPageEntry"];

/** Single-segment wiki routes that are not pages (GitLab's). */
export const SPECIAL = new Set(["pages", "git_access", "new"]);
export const ACTIONS = new Set(["edit", "history", "diff"]);

export type WikiRoute =
  | { view: "page"; slug: string }
  | { view: "edit"; slug: string }
  | { view: "history"; slug: string }
  | { view: "diff"; slug: string }
  | { view: "pages" }
  | { view: "git_access" }
  | { view: "new" };

/** The wiki route after `/-/wikis/` (`[]` is the home page). */
export function wikiRoute(parts: string[]): WikiRoute {
  if (!parts.length) return { view: "page", slug: "home" };
  if (parts.length === 1 && SPECIAL.has(parts[0]))
    return { view: parts[0] as "pages" | "git_access" | "new" };
  const last = parts.at(-1) ?? "";
  if (parts.length > 1 && ACTIONS.has(last))
    return {
      view: last as "edit" | "history" | "diff",
      slug: parts.slice(0, -1).join("/"),
    };
  return { view: "page", slug: parts.join("/") };
}

/** The slug the server derives from a title: whitespace runs become `-`. */
export const slugOf = (title: string) =>
  title
    .trim()
    .split("/")
    .map((part) => part.trim().replace(/\s+/g, "-"))
    .join("/");

/** A readable title for a slug that has no page yet (`guide/getting-started` → `getting started`). */
export const titleOf = (slug: string) =>
  (slug.split("/").at(-1) ?? slug).replace(/-/g, " ");

export function wikiLink(
  project: { full_path: string },
  slug?: string,
  action?: string,
) {
  return (
    "/" +
    project.full_path +
    "/-/wikis" +
    (slug ? "/" + slug.split("/").map(encodeURIComponent).join("/") : "") +
    (action ? "/" + action : "")
  );
}

export type TreeNode = {
  name: string;
  path: string;
  page?: WikiEntry;
  children: TreeNode[];
};

/** Pages as a directory tree (by slug), directories first, then by name. */
export function pageTree(pages: WikiEntry[]): TreeNode[] {
  const root: TreeNode = { name: "", path: "", children: [] };
  for (const page of pages) {
    if (page.slug === "_sidebar") continue;
    const parts = page.slug.split("/");
    let node = root;
    parts.forEach((part, i) => {
      const path = parts.slice(0, i + 1).join("/");
      let child = node.children.find((c) => c.path === path);
      if (!child) {
        child = { name: part, path, children: [] };
        node.children.push(child);
      }
      if (i === parts.length - 1) child.page = page;
      node = child;
    });
  }
  const sort = (nodes: TreeNode[]): TreeNode[] =>
    nodes
      .map((node) => ({ ...node, children: sort(node.children) }))
      .sort(
        (a, b) =>
          Number(b.children.length > 0) - Number(a.children.length > 0) ||
          (a.path === "home" ? -1 : b.path === "home" ? 1 : 0) ||
          a.name.localeCompare(b.name),
      );
  return sort(root.children);
}

/** A unified diff split into typed lines (`+`/`-` markers stay visible: status is never colour alone). */
export function diffLines(diff: string) {
  return diff
    .split("\n")
    .filter((line, i, all) => !(i === all.length - 1 && line === ""))
    .map((line) => ({
      text: line,
      kind: line.startsWith("@@")
        ? ("hunk" as const)
        : line.startsWith("+++") || line.startsWith("---")
          ? ("file" as const)
          : line.startsWith("+")
            ? ("added" as const)
            : line.startsWith("-")
              ? ("removed" as const)
              : ("context" as const),
    }));
}
