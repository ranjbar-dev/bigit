"use client";
import {
  useInfiniteQuery,
  useQueries,
  type QueryKey,
} from "@tanstack/react-query";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import type { Browse, Project } from "./model";
export function useGitPages<T>(
  key: QueryKey,
  request: (query: {
    cursor?: string;
    per_page: number;
  }) => Promise<{ response: Response; data?: T[] }>,
  enabled = true,
) {
  const result = useInfiniteQuery({
    queryKey: key,
    initialPageParam: "",
    enabled,
    queryFn: async ({ pageParam }) => {
      const { response, data } = await request({
        cursor: pageParam || undefined,
        per_page: 100,
      });
      if (!response.ok || !data) throw new ApiFailure(response.status);
      return { data, next: response.headers.get("X-Next-Cursor") || undefined };
    },
    getNextPageParam: (last, _all, _param, params) =>
      last.next && !params.includes(last.next) ? last.next : undefined,
  });
  return {
    ...result,
    items: result.data?.pages.flatMap((page) => page.data) ?? [],
  };
}
export function useTree(
  { project, revision, path }: Browse,
  recursive = false,
) {
  return useGitPages<Models["TreeEntry"]>(
    ["tree", project.id, revision, path, recursive],
    (query) =>
      api.GET("/api/v1/projects/{id}/repository/tree", {
        params: {
          path: { id: String(project.id) },
          query: {
            ...query,
            ref: revision,
            path: path || undefined,
            recursive,
          },
        },
      }),
  );
}
/** Entries whose last commit one request looks up (the server's limit). */
const COMMIT_PAGE = 25;
/**
 * The last commit of each of the first `count` entries of a directory, by path. They
 * load after the list, 25 at a time, because each needs a walk of the history; a page
 * that fails leaves its cells empty.
 */
export function useTreeCommits(
  { project, revision, path }: Browse,
  count: number,
) {
  return useQueries({
    queries: Array.from({ length: Math.ceil(count / COMMIT_PAGE) }, (_, n) => ({
      queryKey: ["tree-commits", project.id, revision, path, n],
      queryFn: () =>
        read(
          api.GET("/api/v1/projects/{id}/repository/tree/commits", {
            params: {
              path: { id: String(project.id) },
              query: {
                ref: revision,
                path: path || undefined,
                per_page: COMMIT_PAGE,
                cursor: n ? String(n * COMMIT_PAGE) : undefined,
              },
            },
          }),
        ),
    })),
    combine: (results) =>
      new Map(
        results.flatMap(({ data }) =>
          (data ?? []).map((entry) => [entry.path, entry] as const),
        ),
      ),
  });
}
export function useRefs(
  project: Pick<Project, "id">,
  tags: boolean,
  enabled = true,
) {
  return useGitPages<Models["RepositoryRef"]>(
    ["refs", project.id, tags],
    (query) =>
      api.GET(
        tags
          ? "/api/v1/projects/{id}/repository/tags"
          : "/api/v1/projects/{id}/repository/branches",
        { params: { path: { id: String(project.id) }, query } },
      ),
    enabled,
  );
}
