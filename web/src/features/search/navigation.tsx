"use client";
import { useEffect, useState } from "react";
import { Command } from "cmdk";
import { useQuery } from "@tanstack/react-query";
import {
  CircleDot,
  Container,
  FolderGit2,
  GitMerge,
  KeyRound,
  Network,
  Package,
  PackageCheck,
  Search,
  Webhook,
} from "lucide-react";
import { useHydrated } from "@/features/shared/hydrated";
import { api, read, type Models } from "@/lib/api/client";
import { projectLink } from "@/features/issues/model";
import { MAX_QUERY, resultLinks, searchHref } from "./model";

type Project = Models["Project"];
type Group = Models["Group"];
type Link = { href: string; label: string; icon: typeof Search };

/** Project sidebar, "Deploy": Container registry and Package registry (Reporter+, or internal). */
export function deployLinks(project: Project): Link[] {
  if (project.access_level < 20 && project.visibility !== "internal") return [];
  return [
    {
      label: "Container registry",
      href: projectLink(project, "container_registry"),
      icon: Container,
    },
    {
      label: "Package registry",
      href: projectLink(project, "packages"),
      icon: Package,
    },
  ];
}

/** Project sidebar, "Settings": Webhooks and Packages and registries (Maintainer+). */
export function projectSettingsLinks(project: Project): Link[] {
  if (project.access_level < 40) return [];
  return [
    {
      label: "Webhooks",
      href: projectLink(project, "settings", "webhooks"),
      icon: Webhook,
    },
    {
      label: "Packages and registries",
      href: projectLink(project, "settings", "registry"),
      icon: PackageCheck,
    },
  ];
}

/** Group sidebar: Webhooks (Owner) and Packages and registries (Maintainer+). */
export function groupLinks(group: Group): Link[] {
  return [
    ...(group.access_level >= 50
      ? [
          {
            label: "Webhooks",
            href: "/" + group.full_path + "/-/settings/webhooks",
            icon: Webhook,
          },
        ]
      : []),
    ...(group.access_level >= 40
      ? [
          {
            label: "Packages and registries",
            href: "/" + group.full_path + "/-/settings/registry",
            icon: PackageCheck,
          },
        ]
      : []),
  ];
}

export const adminLinks: Link[] = [
  {
    href: "/-/admin/registry",
    label: "Admin · Registry",
    icon: KeyRound,
  },
  {
    href: "/-/admin/settings/network",
    label: "Admin · Network",
    icon: Network,
  },
];

/** `/search` scoped to the current project or group. */
function scoped(search: string, project?: Project, group?: Group) {
  return project
    ? searchHref({ search, project_id: project.full_path, scope: "blobs" })
    : group
      ? searchHref({ search, group_id: group.full_path })
      : searchHref({ search });
}

/** The top bar's search field (desktop): submits to `/search`, scoped to the current project or group. */
export function HeaderSearch({
  project,
  group,
}: {
  project?: Project;
  group?: Group;
}) {
  const hydrated = useHydrated();
  const [text, setText] = useState("");
  return (
    <form
      method="post"
      role="search"
      aria-label="Search"
      className="hidden w-64 md:ml-auto md:block lg:w-80"
      onSubmit={(event) => {
        event.preventDefault();
        const search = text.trim();
        if (search) location.assign(scoped(search, project, group));
      }}
    >
      <div className="relative">
        <Search
          aria-hidden
          size={16}
          className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
        />
        <input
          type="search"
          value={text}
          maxLength={MAX_QUERY}
          aria-label={
            project
              ? "Search this project"
              : group
                ? "Search this group"
                : "Search BiGit"
          }
          placeholder={
            project
              ? "Search this project"
              : group
                ? "Search this group"
                : "Search BiGit"
          }
          className="h-10 w-full rounded-lg border border-line bg-zinc-50 pr-3 pl-9 text-sm dark:bg-zinc-900"
          onChange={(event) => {
            setText(event.target.value);
          }}
        />
        <button type="submit" className="sr-only" disabled={!hydrated}>
          Search
        </button>
      </div>
    </form>
  );
}

function useDebounced(value: string, ms: number) {
  const [current, setCurrent] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => {
      setCurrent(value);
    }, ms);
    return () => {
      clearTimeout(timer);
    };
  }, [value, ms]);
  return current;
}

/**
 * Command palette entries for a typed query: "Search for … in this project /
 * group / in all of BiGit", plus the top project matches (debounced 250 ms;
 * a newer query cancels the older request).
 */
export function PaletteSearch({
  query,
  project,
  group,
}: {
  query: string;
  project?: Project;
  group?: Group;
}) {
  const search = query.trim().slice(0, MAX_QUERY);
  const debounced = useDebounced(search, 250);
  const ready = debounced.length >= 2 && debounced === search;
  const projects = useQuery({
    queryKey: ["search", "palette", debounced],
    enabled: ready,
    staleTime: 60000,
    retry: false,
    queryFn: ({ signal }) =>
      read(
        api.GET("/api/v1/search", {
          params: {
            query: { scope: "projects", search: debounced, per_page: 5 },
          },
          signal,
        }),
      ),
  });
  if (search.length < 2) return null;
  const reference = project ? parseReference(search) : undefined;
  const entries = [
    ...(project
      ? [{ label: "in this project", href: scoped(search, project) }]
      : group
        ? [{ label: "in this group", href: scoped(search, undefined, group) }]
        : []),
    { label: "in all of BiGit", href: searchHref({ search }) },
  ];
  const matches = ready ? (projects.data?.projects ?? []) : [];
  return (
    <>
      {project && reference && (
        <ReferenceJump project={project} reference={reference} />
      )}
      <Command.Group
        heading="Search"
        forceMount
        className="[&_[cmdk-group-heading]]:px-3 [&_[cmdk-group-heading]]:py-1 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:text-muted"
      >
        {entries.map((entry) => (
          <Command.Item
            key={entry.href}
            value={"search " + entry.label + " " + search}
            forceMount
            onSelect={() => {
              location.assign(entry.href);
            }}
          >
            <Search size={16} />
            <span className="min-w-0 truncate">
              Search for “{search}” {entry.label}
            </span>
          </Command.Item>
        ))}
      </Command.Group>
      {matches.length > 0 && (
        <Command.Group
          heading="Projects"
          forceMount
          className="[&_[cmdk-group-heading]]:px-3 [&_[cmdk-group-heading]]:py-1 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:text-muted"
        >
          {matches.map((match) => (
            <Command.Item
              key={match.id}
              value={"project " + match.path_with_namespace + " " + search}
              forceMount
              onSelect={() => {
                location.assign(resultLinks.project(match));
              }}
            >
              <FolderGit2 size={16} />
              <span className="min-w-0 truncate">
                {match.path_with_namespace}
              </span>
            </Command.Item>
          ))}
        </Command.Group>
      )}
    </>
  );
}

/** `#45` (issue) or `!123` (merge request) typed in the palette. */
export function parseReference(text: string) {
  const match = /^([#!])(\d{1,18})$/.exec(text.trim());
  if (!match) return undefined;
  return {
    kind: match[1] === "#" ? "issue" : "mr",
    iid: Number(match[2]),
  } as const;
}

/**
 * "Go to" for `#45` or `!123` in the current project: the issue or merge
 * request with that number, if the viewer can see it (GitLab's palette jump).
 */
function ReferenceJump({
  project,
  reference,
}: {
  project: Project;
  reference: NonNullable<ReturnType<typeof parseReference>>;
}) {
  const { kind, iid } = reference;
  const target = useQuery({
    queryKey: ["palette", "reference", project.id, kind, iid],
    staleTime: 60000,
    retry: false,
    queryFn: async () => {
      const path = { id: String(project.id), iid };
      const item =
        kind === "issue"
          ? await read(
              api.GET("/api/v1/projects/{id}/issues/{iid}", {
                params: { path },
              }),
            )
          : await read(
              api.GET("/api/v1/projects/{id}/merge_requests/{iid}", {
                params: { path },
              }),
            );
      return { iid: item.iid, title: item.title };
    },
  });
  if (!target.data) return null;
  const sign = kind === "issue" ? "#" : "!";
  const Icon = kind === "issue" ? CircleDot : GitMerge;
  const href = projectLink(
    project,
    kind === "issue" ? "issues" : "merge_requests",
    String(target.data.iid),
  );
  return (
    <Command.Group
      heading="Go to"
      forceMount
      className="[&_[cmdk-group-heading]]:px-3 [&_[cmdk-group-heading]]:py-1 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:text-muted"
    >
      <Command.Item
        value={"go to " + sign + String(iid)}
        forceMount
        onSelect={() => {
          location.assign(href);
        }}
      >
        <Icon size={16} />
        <span className="min-w-0 truncate">
          {kind === "issue" ? "Issue " : "Merge request "}
          {sign}
          {target.data.iid}: {target.data.title}
        </span>
      </Command.Item>
    </Command.Group>
  );
}
