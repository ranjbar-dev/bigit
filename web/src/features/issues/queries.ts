"use client";
import { useQuery } from "@tanstack/react-query";
import { api, read, type Models } from "@/lib/api/client";
import { filterQuery, readAll, type Group, type Project } from "./model";

export type Owner =
  { kind: "project"; item: Project } | { kind: "group"; item: Group };

export const keys = {
  labels: (owner: Owner) => ["labels", owner.kind, owner.item.id] as const,
  milestones: (owner: Owner) =>
    ["milestones", owner.kind, owner.item.id] as const,
  issues: (project: number) => ["issues", project] as const,
  issue: (project: number, iid: number) => ["issue", project, iid] as const,
  statistics: (project: number, query: object) =>
    ["issues", project, "statistics", query] as const,
  members: (project: number) => ["assignable", project] as const,
};

/** Every label usable in `owner`: project lists include ancestor group labels. */
export function useLabels(owner: Owner) {
  return useQuery({
    queryKey: keys.labels(owner),
    queryFn: () =>
      readAll<Models["Label"]>((cursor) => {
        const params = {
          path: { id: String(owner.item.id) },
          query: { cursor, per_page: 100 },
        };
        return owner.kind === "project"
          ? api.GET("/api/v1/projects/{id}/labels", { params })
          : api.GET("/api/v1/groups/{id}/labels", { params });
      }),
  });
}

/** Open milestones an issue of `project` can use, including group ones. */
export function useActiveMilestones(project: Project) {
  return useQuery({
    queryKey: [
      ...keys.milestones({ kind: "project", item: project }),
      "active",
    ],
    queryFn: () =>
      readAll<Models["Milestone"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/milestones", {
          params: {
            path: { id: String(project.id) },
            query: {
              state: "active",
              include_ancestors: true,
              cursor,
              per_page: 100,
            },
          },
        }),
      ),
  });
}

export type Candidate = Pick<
  Models["ProjectMember"],
  "id" | "username" | "name" | "avatar_path"
>;
/**
 * People who can be assigned or asked for review: active direct and inherited
 * members (`GET /projects/:id/members/all`). The first 100 are loaded up
 * front; `search` asks the server for matching people beyond them.
 */
export function useAssignable(project: Project, enabled = true, search = "") {
  return useQuery({
    queryKey: [...keys.members(project.id), search],
    enabled,
    staleTime: 60000,
    queryFn: async () => {
      const people = await read(
        api.GET("/api/v1/projects/{id}/members/all", {
          params: {
            path: { id: String(project.id) },
            query: { search: search || undefined, per_page: 100 },
          },
        }),
      );
      return people
        .map(({ id, username, name, avatar_path }) => ({
          id,
          username,
          name,
          avatar_path,
        }))
        .sort((a, b) => a.username.localeCompare(b.username));
    },
  });
}

/** Open, closed and total counts for the project's issues. */
export function useStatistics(
  project: Project,
  query: Partial<ReturnType<typeof filterQuery>> = {},
  enabled = true,
) {
  return useQuery({
    queryKey: keys.statistics(project.id, query),
    enabled,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/issues_statistics", {
          params: { path: { id: String(project.id) }, query },
        }),
      ),
  });
}
