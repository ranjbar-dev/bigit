/**
 * Which page areas a route follows, and which cached queries an area event
 * makes stale. Area topics (API.md "Event stream"): `project:<id>` and
 * `project:<id>:<family>`, `group:<id>[:<family>]`, `user:<id>`,
 * `instance:<family>`. The query keys are the features' own (see each
 * feature's `…Keys`); keeping the whole mapping here means a feature only has
 * to list its key prefix once to be live.
 */
import type { QueryKey } from "@tanstack/react-query";

export type Family =
  | "root"
  | "repository"
  | "issues"
  | "merge_requests"
  | "pipelines"
  | "releases"
  | "wiki"
  | "snippets"
  | "registry"
  | "packages"
  | "webhooks"
  | "mirrors"
  | "import"
  | "ai_tasks"
  | "runners"
  | "settings"
  | "admin"
  | "explore";

export type Area =
  | { scope: "project" | "group" | "user"; id: number; family: Family }
  | { scope: "instance"; family: Family };

const FAMILIES = new Set<string>([
  "repository",
  "issues",
  "merge_requests",
  "pipelines",
  "releases",
  "wiki",
  "snippets",
  "registry",
  "packages",
  "webhooks",
  "mirrors",
  "import",
  "ai_tasks",
  "runners",
  "settings",
  "admin",
  "explore",
]);

export function parseArea(topic: string): Area | undefined {
  const parts = topic.split(":");
  if (parts[0] === "instance" && parts.length === 2 && FAMILIES.has(parts[1]))
    return { scope: "instance", family: parts[1] as Family };
  if (parts.length < 2 || parts.length > 3) return undefined;
  const [scope, id] = parts;
  const family = parts.length === 3 ? parts[2] : "root";
  if (
    (scope !== "project" && scope !== "group" && scope !== "user") ||
    !/^[1-9]\d{0,17}$/.test(id) ||
    (family !== "root" && !FAMILIES.has(family))
  )
    return undefined;
  return { scope, id: Number(id), family: family as Family };
}

export function areaTopic(area: Area): string {
  if (area.scope === "instance") return "instance:" + area.family;
  return (
    area.scope +
    ":" +
    String(area.id) +
    (area.family === "root" ? "" : ":" + area.family)
  );
}

/** A query key prefix; `ID` stands for the area's id, `ANY` for anything. */
const ID = Symbol("id");
const ANY = Symbol("any");
type Pattern = readonly (string | number | typeof ID | typeof ANY)[];

const PROJECT: Record<string, Pattern[]> = {
  // The project itself: settings forms, members, labels, milestones, tokens.
  root: [
    ["resource"],
    ["members", ANY, ID],
    ["labels", "project", ID],
    ["milestones", "project", ID],
    ["assignable", ID],
    ["ai", ID, "settings"],
    ["registry", ID, "settings"],
    ["packages", ID, "settings"],
    ["project-tokens", ID],
    ["templates", ID],
    ["ancestors"],
  ],
  repository: [
    ["tree", ID],
    ["tree-commits", ID],
    ["summary", ID],
    ["refs", ID],
    ["file", ID],
    ["commits", ID],
    ["blame", ID],
    ["languages", ID],
    ["commit", ID],
    ["changes", ID],
    ["compare", ID],
    ["lfs", ID],
    ["releases", ID, "tags"],
    ["ci", ID, "config"],
    ["ci", ID, "editor-file"],
  ],
  issues: [
    ["issues", ID],
    ["boards", "project", ID],
    ["milestones", "project", ID],
  ],
  merge_requests: [["merge_requests", ID]],
  pipelines: [
    ["ci", ID, "pipelines"],
    ["ci", ID, "jobs"],
    ["ci", ID, "schedules"],
    ["ci", ID, "sha"],
    ["ci", ID, "merge_request"],
    // The pipelines of an AI chat's commits.
    ["ai", ID, "chats"],
    // The pipeline icons of project lists (not the tabs' counts).
    ["project", "list", ANY, ANY],
    ["group", ANY, "projects"],
    ["people", ANY, "projects"],
    ["people", ANY, "contributed"],
  ],
  releases: [["releases", ID]],
  wiki: [["wiki", ID]],
  snippets: [["snippets", ID]],
  registry: [["registry", ID]],
  packages: [["packages", ID]],
  webhooks: [["hooks", "project", ID]],
  mirrors: [["mirrors", ID]],
  import: [["import", ID]],
  ai_tasks: [
    ["ai", ID, "tasks"],
    ["ai", ID, "chats"],
  ],
  runners: [["ci", "runners", "project", ID]],
  settings: [
    ["ci", "variables", "project", ID],
    ["ci", ID, "settings"],
    ["ci", ID, "triggers"],
    ["project-tokens", ID],
    ["refs", ID],
    ["deploy", ID],
  ],
};

const GROUP: Record<string, Pattern[]> = {
  root: [
    ["resource"],
    ["members", ANY, ID],
    ["labels", "group", ID],
    ["milestones", "group", ID],
    ["projects", "in-group", ID],
    // The overview's "Subgroups and projects" list.
    ["group", ID, "subgroups"],
    ["group", ID, "projects"],
  ],
  issues: [
    ["group_issues", ID],
    ["boards", "group", ID],
    ["milestones", "group", ID],
  ],
  merge_requests: [["group_merge_requests", ID]],
  registry: [["registry", "group", ID]],
  runners: [["ci", "runners", "group", ID]],
  webhooks: [["hooks", "group", ID]],
  settings: [["ci", "variables", "group", ID]],
};

/** The signed-in user's own lists (the topic is only delivered to them). */
const USER: Pattern[] = [
  ["user"],
  ["project", "list"],
  ["group", "list"],
  ["sessions"],
  ["passkeys"],
  ["ssh"],
  ["gpg"],
  ["tokens"],
  ["emails"],
  ["notification_settings"],
  ["telegram"],
  ["mcp"],
  ["snippets", "personal"],
];

const INSTANCE: Record<string, Pattern[]> = {
  admin: [
    ["admin"],
    ["ci", "runners", "instance"],
    ["ci", "variables", "instance"],
  ],
  // Instance runners are listed on every runners page.
  runners: [["ci", "runners"]],
  explore: [
    ["project", "list"],
    ["group", "list"],
    ["snippets", "personal"],
  ],
};

function matches(key: QueryKey, pattern: Pattern, id: number | undefined) {
  if (key.length < pattern.length) return false;
  return pattern.every((part, i) =>
    part === ANY ? true : part === ID ? key[i] === id : key[i] === part,
  );
}

/** The patterns an area event makes stale (empty for unknown topics). */
function patterns(area: Area): Pattern[] {
  switch (area.scope) {
    case "project":
      return PROJECT[area.family] ?? [];
    case "group":
      return GROUP[area.family] ?? [];
    case "user":
      return USER;
    case "instance":
      return INSTANCE[area.family] ?? [];
  }
}

/** A predicate selecting the cached queries an event on `topic` makes stale. */
export function staleQueries(
  topic: string,
): ((key: QueryKey) => boolean) | undefined {
  const area = parseArea(topic);
  if (!area) return undefined;
  const list = patterns(area);
  if (!list.length) return undefined;
  const id = area.scope === "instance" ? undefined : area.id;
  return (key) => list.some((pattern) => matches(key, pattern, id));
}

type Resource =
  { kind: "project"; id: number } | { kind: "group"; id: number } | undefined;

/** The families a project page shows, from its route after `/-/`. */
function projectFamilies(route: string[]): Family[] {
  const [view = "", sub]: (string | undefined)[] = route;
  switch (view) {
    case "":
    case "tree":
    case "blob":
    case "blame":
    case "raw":
    case "commits":
    case "commit":
    case "branches":
    case "tags":
    case "compare":
    case "edit":
    case "new":
    case "files":
      return ["repository", "pipelines", "releases"];
    case "issues":
    case "boards":
    case "milestones":
    case "labels":
      return ["issues"];
    case "merge_requests":
      return ["merge_requests", "pipelines", "repository"];
    case "pipelines":
    case "jobs":
    case "pipeline_schedules":
    case "ci":
      return ["pipelines", "repository"];
    case "releases":
      return ["releases", "repository"];
    case "wikis":
      return ["wiki"];
    case "snippets":
      return ["snippets"];
    case "container_registry":
      return ["registry"];
    case "packages":
      return ["packages"];
    case "ai":
      return ["ai_tasks", "pipelines"];
    case "import":
      return ["import", "repository"];
    case "settings":
      switch (sub) {
        case "webhooks":
          return ["webhooks", "settings"];
        case "repository":
          return ["settings", "mirrors", "repository"];
        case "mirroring":
          return ["mirrors", "settings", "repository"];
        case "ci_cd":
          return ["settings", "runners", "pipelines"];
        case "registry":
          return ["settings", "registry", "packages"];
        default:
          return ["settings"];
      }
    default:
      return ["repository"];
  }
}

function groupFamilies(route: string[]): Family[] {
  const [view, sub]: (string | undefined)[] = route;
  switch (view) {
    case "issues":
    case "boards":
    case "milestones":
    case "labels":
      return ["issues"];
    case "merge_requests":
      return ["merge_requests"];
    case "container_registry":
      return ["registry"];
    case "settings":
      return sub === "webhooks"
        ? ["webhooks", "settings"]
        : sub === "ci_cd"
          ? ["runners", "settings"]
          : ["settings"];
    default:
      return [];
  }
}

/**
 * The area topics the page at `pathname` follows: the signed-in user's own
 * lists everywhere; instance lists on administration, explore and dashboard
 * pages; on project and group pages the project or group itself, the counts
 * in the sidebar and the lists the route shows.
 */
export function routeTopics(
  pathname: string,
  user: { id: number; is_admin?: boolean } | undefined,
  resource: Resource,
): string[] {
  if (!user) return [];
  const topics = ["user:" + String(user.id)];
  if (pathname.startsWith("/-/admin")) {
    if (user.is_admin) topics.push("instance:admin", "instance:runners");
    return topics;
  }
  if (
    pathname === "/" ||
    pathname.startsWith("/explore") ||
    pathname === "/-/snippets" ||
    pathname.startsWith("/-/snippets/")
  ) {
    topics.push("instance:explore");
    return topics;
  }
  if (pathname.startsWith("/-/") || pathname.startsWith("/dashboard"))
    return topics;
  const index = pathname.indexOf("/-/");
  const route =
    index < 0
      ? []
      : pathname
          .slice(index + 3)
          .split("/")
          .filter(Boolean);
  if (resource?.kind === "project") {
    const prefix = "project:" + String(resource.id);
    topics.push(prefix, prefix + ":issues", prefix + ":merge_requests");
    for (const family of projectFamilies(route))
      topics.push(prefix + ":" + family);
    if (route[0] === "settings" && route[1] === "ci_cd")
      topics.push("instance:runners");
  } else if (resource?.kind === "group") {
    const prefix = "group:" + String(resource.id);
    topics.push(prefix);
    for (const family of groupFamilies(route))
      topics.push(prefix + ":" + family);
    if (route[0] === "settings" && route[1] === "ci_cd")
      topics.push("instance:runners");
  }
  return [...new Set(topics)];
}
