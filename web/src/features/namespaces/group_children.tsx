"use client";
import { useEffect, useId, useState, type ReactNode } from "react";
import Link from "next/link";
import { FolderPlus, Lock, Plus, SearchX } from "lucide-react";
import { api, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { usePages, LoadMore } from "@/features/shared/pages";
import { PipelineStatus } from "@/features/ci/commit";
import { AvatarStack, EntityAvatar } from "@/features/shared/avatar";
import { useLiveProjects } from "./live";

type Group = Models["Group"];
type Project = Models["Project"];

/** The project orderings `GET /groups/:id/projects` pages by keyset. */
export const SORTS = {
  name_asc: { label: "Name, A to Z", order_by: "name", sort: "asc" },
  name_desc: { label: "Name, Z to A", order_by: "name", sort: "desc" },
  created_desc: {
    label: "Created date, newest first",
    order_by: "created_at",
    sort: "desc",
  },
  created_asc: {
    label: "Created date, oldest first",
    order_by: "created_at",
    sort: "asc",
  },
} as const;
type SortKey = keyof typeof SORTS;

export function useDebounced<T>(value: T, ms = 300) {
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

export const childKeys = {
  subgroups: (group: number, search: string) =>
    ["group", group, "subgroups", search] as const,
  projects: (group: number, search: string, sort: SortKey) =>
    ["group", group, "projects", search, sort] as const,
};

function Visibility({ value }: { value: string }) {
  return (
    <span className="inline-flex items-center gap-1 rounded-full border border-line px-2 py-0.5 text-xs text-muted capitalize">
      {value === "private" && <Lock aria-hidden size={12} />}
      {value}
    </span>
  );
}

function Row({
  href,
  name,
  description,
  tile,
  badges,
  members,
  pipeline,
}: {
  href: string;
  name: string;
  description?: string;
  tile: ReactNode;
  badges?: ReactNode;
  members?: Models["MembersPreview"] | null;
  pipeline?: ReactNode;
}) {
  return (
    <li className="flex items-start gap-3 p-4">
      {tile}
      <div className="grid min-w-0 flex-1 gap-1">
        <div className="flex flex-wrap items-center gap-2">
          <Link
            href={href}
            className="inline-flex min-h-6 items-center font-semibold wrap-anywhere hover:underline"
          >
            {name}
          </Link>
          {badges}
        </div>
        {description && (
          <p className="line-clamp-2 text-sm text-muted wrap-anywhere">
            {description}
          </p>
        )}
      </div>
      {pipeline && <div className="inline-flex self-center">{pipeline}</div>}
      {members && (
        <div className="hidden min-w-24 justify-end self-center sm:flex">
          <AvatarStack
            users={members.users}
            total={members.count}
            max={4}
            label={"Members of " + name}
          />
        </div>
      )}
    </li>
  );
}

/**
 * GitLab's "Subgroups and projects" on the group overview: direct subgroups
 * (by name) first, then the group's own projects, with search, sort and
 * keyset "Load more".
 */
export function GroupChildren({ group }: { group: Group }) {
  const searchId = useId();
  const sortId = useId();
  const [text, setText] = useState("");
  const [sort, setSort] = useState<SortKey>("name_asc");
  const search = useDebounced(text.trim(), 300);
  const id = String(group.id);
  const subgroups = usePages<Group>(
    childKeys.subgroups(group.id, search),
    (query) =>
      api.GET("/api/v1/groups/{id}/subgroups", {
        params: {
          path: { id },
          query: { ...query, search: search || undefined },
        },
      }),
    { scope: 3 },
  );
  const projects = usePages<Project>(
    childKeys.projects(group.id, search, sort),
    (query) =>
      api.GET("/api/v1/groups/{id}/projects", {
        params: {
          path: { id },
          query: {
            ...query,
            search: search || undefined,
            order_by: SORTS[sort].order_by,
            sort: SORTS[sort].sort,
          },
        },
      }),
    { scope: 3 },
  );
  useLiveProjects(projects);
  const failed = subgroups.isError
    ? subgroups
    : projects.isError
      ? projects
      : undefined;
  // Projects follow the subgroups, so they appear once every subgroup is loaded.
  const showProjects = !subgroups.hasNextPage;
  const empty =
    !subgroups.items.length && (!showProjects || !projects.items.length);
  const canCreate = group.access_level >= 40;
  return (
    <section aria-labelledby={searchId + "-heading"} className="grid gap-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <h2 id={searchId + "-heading"} className="text-lg font-semibold">
          Subgroups and projects
        </h2>
        <div className="flex w-full flex-wrap gap-2 sm:w-auto">
          <label htmlFor={searchId} className="sr-only">
            Search by name
          </label>
          <Input
            id={searchId}
            type="search"
            value={text}
            maxLength={255}
            placeholder="Search by name"
            autoComplete="off"
            className="sm:w-64"
            onChange={(event) => {
              setText(event.target.value);
            }}
          />
          <label htmlFor={sortId} className="sr-only">
            Sort projects by
          </label>
          <Select
            id={sortId}
            value={sort}
            className="sm:w-56"
            onChange={(event) => {
              setSort(event.target.value as SortKey);
            }}
          >
            {Object.entries(SORTS).map(([value, option]) => (
              <option key={value} value={value}>
                {option.label}
              </option>
            ))}
          </Select>
        </div>
      </div>
      {failed ? (
        <Retry error={failed.error} refetch={failed.refetch} />
      ) : subgroups.isPending || (showProjects && projects.isPending) ? (
        <Loading />
      ) : empty ? (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          {search ? (
            <>
              <SearchX aria-hidden className="text-muted" size={32} />
              <p className="text-lg font-semibold">No results found</p>
              <p className="text-muted">Edit your search and try again.</p>
            </>
          ) : (
            <>
              <FolderPlus aria-hidden className="text-accent" size={32} />
              <p className="text-lg font-semibold">
                This group has no projects yet
              </p>
              {canCreate && (
                <Button asChild>
                  <Link
                    href={
                      "/projects/new?namespace=" + String(group.namespace_id)
                    }
                  >
                    <Plus aria-hidden />
                    New project
                  </Link>
                </Button>
              )}
            </>
          )}
        </Panel>
      ) : (
        <>
          <Panel className="p-0 sm:p-0">
            <ul
              className="divide-y divide-line"
              aria-label="Subgroups and projects"
              aria-busy={
                subgroups.isPlaceholderData || projects.isPlaceholderData
              }
            >
              {subgroups.items.map((child) => (
                <Row
                  key={"g" + String(child.id)}
                  href={"/" + child.full_path}
                  name={child.name}
                  description={child.description}
                  members={child.members}
                  tile={<EntityAvatar entity={child} kind="group" size={32} />}
                  badges={
                    <span className="rounded-full border border-line px-2 py-0.5 text-xs text-muted">
                      Subgroup
                    </span>
                  }
                />
              ))}
              {showProjects &&
                projects.items.map((project) => (
                  <Row
                    key={"p" + String(project.id)}
                    href={"/" + project.full_path}
                    name={project.name}
                    description={project.description}
                    members={project.members}
                    pipeline={
                      project.last_pipeline && (
                        <PipelineStatus
                          project={project}
                          pipeline={project.last_pipeline}
                        />
                      )
                    }
                    tile={
                      <EntityAvatar entity={project} kind="project" size={32} />
                    }
                    badges={
                      <>
                        <Visibility value={project.visibility} />
                        {project.archived && (
                          <span className="rounded-full border border-line px-2 py-0.5 text-xs text-muted">
                            Archived
                          </span>
                        )}
                      </>
                    }
                  />
                ))}
            </ul>
          </Panel>
          <LoadMore list={showProjects ? projects : subgroups} />
        </>
      )}
    </section>
  );
}
