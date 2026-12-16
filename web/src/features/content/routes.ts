import {
  BookText,
  Download,
  FileCode,
  FolderSync,
  SquareKanban,
  Rocket,
  type LucideIcon,
} from "lucide-react";
import type { Models } from "@/lib/api/client";

/**
 * Routes of the M7 pages under a project's or group's `/-/` (GitLab's URLs):
 *
 * - `boards[/<id>]` (projects and groups)
 * - `wikis`, `wikis/pages`, `wikis/git_access`, `wikis/new`,
 *   `wikis/<slug…>[/edit|/history|/diff]`
 * - `snippets[/new|/<id>[/edit]]`
 * - `releases[/new|/permalink/latest|/<tag>[/edit]]`
 * - `edit/<ref>/<path…>`, `new/<ref>[/<dir…>]`, `upload/<ref>[/<dir…>]`,
 *   `create_dir/<ref>[/<dir…>]` (the web editor; `ref` is one encoded segment)
 * - `settings/mirroring`, `import`
 */
export function contentRoute(route: string[], group = false) {
  const [view, argument, action, ...rest] = route;
  if (view === "boards")
    return route.length === 1 || (route.length === 2 && id(argument));
  if (group) return false;
  switch (view) {
    case "wikis":
      return route.length === 1 || safe(route.slice(1));
    case "snippets":
      return (
        route.length === 1 ||
        (route.length === 2 && (argument === "new" || id(argument))) ||
        (route.length === 3 && id(argument) && action === "edit")
      );
    case "releases":
      return (
        route.length === 1 ||
        (route.length === 2 && safe([argument])) ||
        (route.length === 3 &&
          ((argument === "permalink" && action === "latest") ||
            (safe([argument]) && action === "edit")))
      );
    case "edit":
      return route.length >= 3 && safe([argument, action, ...rest]);
    case "new":
    case "upload":
    case "create_dir":
      return route.length >= 2 && safe(route.slice(1));
    case "settings":
      return route.length === 2 && argument === "mirroring";
    case "import":
      return route.length === 1;
    default:
      return false;
  }
}

const id = (value: string | undefined) =>
  value !== undefined && /^[1-9]\d{0,17}$/.test(value);

/** Path segments that can be used in links and API paths. */
export function safe(parts: string[]) {
  return parts.every(
    (part) =>
      part.length <= 1024 &&
      part.split("/").every((name) => !["", ".", ".."].includes(name)) &&
      !/[\p{Cc}\\]/u.test(part),
  );
}

type NavLink = { href: string; label: string; icon: LucideIcon };
const to = (full: string, ...parts: string[]) =>
  "/" + full + "/-/" + parts.map(encodeURIComponent).join("/");

/** Sidebar entries for a project, grouped like GitLab's Plan / Code / Deploy / Settings. */
export function contentLinks(
  project: Pick<
    Models["Project"],
    | "full_path"
    | "access_level"
    | "visibility"
    | "wiki_enabled"
    | "snippets_enabled"
  >,
  section: "plan" | "code" | "deploy" | "settings",
): NavLink[] {
  const full = project.full_path;
  const reader =
    project.access_level >= 20 || project.visibility === "internal";
  switch (section) {
    case "plan":
      return [
        { label: "Issue boards", href: to(full, "boards"), icon: SquareKanban },
        ...(project.wiki_enabled === false
          ? []
          : [{ label: "Wiki", href: to(full, "wikis"), icon: BookText }]),
      ];
    case "code":
      return project.snippets_enabled === false
        ? []
        : [{ label: "Snippets", href: to(full, "snippets"), icon: FileCode }];
    case "deploy":
      return reader
        ? [{ label: "Releases", href: to(full, "releases"), icon: Rocket }]
        : [];
    case "settings":
      return project.access_level >= 40
        ? [
            {
              label: "Mirroring repositories",
              href: to(full, "settings", "mirroring"),
              icon: FolderSync,
            },
          ]
        : [];
  }
}

/** Sidebar entries for a group. */
export function groupContentLinks(group: Pick<Models["Group"], "full_path">) {
  return [
    {
      label: "Issue boards",
      href: to(group.full_path, "boards"),
      icon: SquareKanban,
    },
  ];
}

/** "Create new" menu entries. */
export function contentCreateLinks(
  project:
    | Pick<
        Models["Project"],
        "full_path" | "access_level" | "archived" | "snippets_enabled"
      >
    | undefined,
): NavLink[] {
  return [
    ...(project &&
    !project.archived &&
    project.snippets_enabled !== false &&
    project.access_level >= 20
      ? [
          {
            label: "New snippet in this project",
            href: to(project.full_path, "snippets", "new"),
            icon: FileCode,
          },
        ]
      : []),
    { label: "New snippet", href: "/-/snippets/new", icon: FileCode },
    { label: "Import project", href: "/projects/import", icon: Download },
  ];
}

/** Sub-pages that keep their sidebar entry highlighted. */
export const CONTENT_SECTIONS = /\/-\/(boards|wikis|snippets|releases)$/;
