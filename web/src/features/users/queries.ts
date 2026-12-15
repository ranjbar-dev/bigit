"use client";
import { useInfiniteQuery } from "@tanstack/react-query";
import { api, failure, type Models } from "@/lib/api/client";

/** A person the user picker can show and return. */
export type PickerUser = Pick<Models["UserRef"], "id" | "username" | "name"> & {
  avatar_path?: string | null;
  /** The highest role in the project or group, when the source knows it. */
  access_level?: number;
  /**
   * A choice that is not a person, such as "Any assignee" or "Unassigned".
   * Its `username` is the value the caller stores (e.g. `None`).
   */
  special?: boolean;
};

/**
 * Where the candidates come from (docs/FRONTEND.md, "User picker"):
 * - `project` / `group`: the people who can be picked there, i.e. active
 *   members of it and of its ancestor groups (`GET /projects/:id/users`,
 *   `GET /groups/:id/users`).
 * - `instance`: every active user (`GET /users`), optionally without the
 *   direct members of one project or group, for "Add member".
 */
export type UserSource =
  | { kind: "project"; id: number }
  | { kind: "group"; id: number }
  | { kind: "instance"; excludeProject?: number; excludeGroup?: number };

/**
 * Query keys. Every picker key starts with `users` or `assignable` so a
 * membership change can refresh them all (`invalidatePickers`).
 */
export const pickerKeys = {
  all: ["users", "picker"] as const,
  source: (source: UserSource, search: string) =>
    source.kind === "instance"
      ? ([
          ...pickerKeys.all,
          "instance",
          source.excludeProject ?? 0,
          source.excludeGroup ?? 0,
          search,
        ] as const)
      : (["assignable", source.kind, source.id, "picker", search] as const),
};

/** Membership changed: open pickers and member lists load again. */
export function pickerInvalidations(): { queryKey: readonly string[] }[] {
  return [{ queryKey: pickerKeys.all }, { queryKey: ["assignable"] }];
}

type Page = { items: PickerUser[]; next: string | null };

async function page(
  source: UserSource,
  search: string,
  cursor: string | undefined,
): Promise<Page> {
  const term = search || undefined;
  const result =
    source.kind === "project"
      ? await api.GET("/api/v1/projects/{id}/users", {
          params: {
            path: { id: String(source.id) },
            query: { search: term, cursor, per_page: 20 },
          },
        })
      : source.kind === "group"
        ? await api.GET("/api/v1/groups/{id}/users", {
            params: {
              path: { id: String(source.id) },
              query: { search: term, cursor, per_page: 20 },
            },
          })
        : await api.GET("/api/v1/users", {
            params: {
              query: {
                search: term,
                cursor,
                per_page: 20,
                exclude_project_id: source.excludeProject,
                exclude_group_id: source.excludeGroup,
              },
            },
          });
  const { response, data, error } = result;
  if (!response.ok || !data) throw failure(response, error);
  return {
    items: data,
    next: response.headers.get("X-Next-Cursor"),
  };
}

/** Candidates from `source`, 20 at a time, narrowed by `search` on the server. */
export function useUserCandidates(
  source: UserSource,
  search: string,
  enabled: boolean,
) {
  return useInfiniteQuery({
    queryKey: pickerKeys.source(source, search),
    enabled,
    staleTime: 30_000,
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => page(source, search, pageParam),
    getNextPageParam: (last) => last.next ?? undefined,
  });
}
