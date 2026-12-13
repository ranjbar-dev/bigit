"use client";
import { useQuery } from "@tanstack/react-query";
import { api, complete, failure, read, type Models } from "@/lib/api/client";
import type { NotesApi } from "@/features/discussions/thread";
import type { ReactionsApi } from "@/features/discussions/reactions";
import { readAll, type Project } from "@/features/issues/model";
import type { DiffPosition, mrFilterQuery } from "./model";

export const mrKeys = {
  list: (project: number) => ["merge_requests", project] as const,
  statistics: (project: number, query: object) =>
    ["merge_requests", project, "statistics", query] as const,
  mr: (project: number, iid: number) =>
    ["merge_request", project, iid] as const,
  part: (project: number, iid: number, part: string, ...rest: unknown[]) =>
    ["merge_request", project, iid, part, ...rest] as const,
  discussions: (project: number, iid: number) =>
    ["discussions", "mr", project, iid] as const,
};

const path = (project: number, iid: number) => ({
  id: String(project),
  iid,
});

/** Every page of a list whose `X-Next-Cursor` is an opaque string. */
export async function readPages<T>(
  request: (cursor: string | undefined) => Promise<{
    response: Response;
    data?: T[];
    error?: unknown;
  }>,
  limit = 20,
) {
  const items: T[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < limit; page++) {
    const { response, data, error } = await request(cursor);
    if (!response.ok || !data) throw failure(response, error);
    items.push(...data);
    const next = response.headers.get("X-Next-Cursor") || undefined;
    if (!next || next === cursor) break;
    cursor = next;
  }
  return items;
}

/** Open, merged, closed and total counts under the list's filters. */
export function useMrStatistics(
  project: Pick<Project, "id">,
  query: Partial<ReturnType<typeof mrFilterQuery>> = {},
  enabled = true,
) {
  return useQuery({
    queryKey: mrKeys.statistics(project.id, query),
    enabled,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/merge_requests_statistics",
        { params: { path: { id: String(project.id) }, query } },
      );
      if (!response.ok || !data) throw failure(response, error);
      return data;
    },
  });
}

export function useMergeRequest(project: Project, iid: number) {
  return useQuery({
    queryKey: mrKeys.mr(project.id, iid),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}", {
          params: { path: path(project.id, iid) },
        }),
      ),
  });
}

export function useMergeability(project: Project, iid: number, enabled = true) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "mergeability"),
    enabled,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/mergeability", {
          params: { path: path(project.id, iid) },
        }),
      ),
  });
}

export function useApprovals(project: Project, iid: number) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "approvals"),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/approvals", {
          params: { path: path(project.id, iid) },
        }),
      ),
  });
}

export function useVersions(project: Project, iid: number) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "versions"),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/versions", {
          params: { path: path(project.id, iid) },
        }),
      ),
  });
}

export function useCommits(project: Project, iid: number) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "commits"),
    queryFn: () =>
      readPages<Models["MergeRequestCommit"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/commits", {
          params: {
            path: path(project.id, iid),
            query: { cursor, per_page: 100 },
          },
        }),
      ),
  });
}

export function useChanges(
  project: Project,
  iid: number,
  version?: number,
  start?: number,
) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "changes", version, start),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/changes", {
          params: {
            path: path(project.id, iid),
            query: { version_id: version, start_version_id: start },
          },
        }),
      ),
  });
}

export function useClosingIssues(project: Project, iid: number) {
  return useQuery({
    queryKey: mrKeys.part(project.id, iid, "closes_issues"),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/closes_issues", {
          params: { path: path(project.id, iid) },
        }),
      ),
  });
}

/** One collapsed file's diff (`GET /changes/file`). */
export function loadDiffFile(
  project: number,
  iid: number,
  file: { old_path: string; new_path: string },
  version?: number,
  start?: number,
) {
  return read(
    api.GET("/api/v1/projects/{id}/merge_requests/{iid}/changes/file", {
      params: {
        path: path(project, iid),
        query: {
          old_path: file.old_path,
          new_path: file.new_path,
          version_id: version,
          start_version_id: start,
        },
      },
    }),
  );
}

export type MrNotesApi = NotesApi & {
  createDiff: (body: string, position: DiffPosition) => Promise<unknown>;
  applySuggestion: (note: number, message?: string) => Promise<unknown>;
  applySuggestions: (notes: number[], message?: string) => Promise<unknown>;
};

/** Merge request discussions, diff threads and suggestions. */
export function mrNotes(project: number, iid: number): MrNotesApi {
  const p = path(project, iid);
  const key = mrKeys.discussions(project, iid);
  return {
    key,
    list: () =>
      readAll<Models["Discussion"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/discussions", {
          params: { path: p, query: { cursor, per_page: 100 } },
        }),
      ),
    create: (body, thread) =>
      thread
        ? read(
            api.POST("/api/v1/projects/{id}/merge_requests/{iid}/discussions", {
              params: { path: p },
              body: { body },
            }),
          )
        : read(
            api.POST("/api/v1/projects/{id}/merge_requests/{iid}/notes", {
              params: { path: p },
              body: { body },
            }),
          ),
    createDiff: (body, position) =>
      read(
        api.POST("/api/v1/projects/{id}/merge_requests/{iid}/discussions", {
          params: { path: p },
          body: { body, position },
        }),
      ),
    reply: (discussion_id, body) =>
      read(
        api.POST(
          "/api/v1/projects/{id}/merge_requests/{iid}/discussions/{discussion_id}/notes",
          { params: { path: { ...p, discussion_id } }, body: { body } },
        ),
      ),
    update: (note_id, body) =>
      read(
        api.PATCH(
          "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}",
          {
            params: { path: { ...p, note_id } },
            body: { body },
          },
        ),
      ),
    remove: (note_id) =>
      complete(
        api.DELETE(
          "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}",
          { params: { path: { ...p, note_id } } },
        ),
      ),
    resolve: (discussion_id, resolved) =>
      read(
        api.PUT(
          "/api/v1/projects/{id}/merge_requests/{iid}/discussions/{discussion_id}/resolve",
          { params: { path: { ...p, discussion_id } }, body: { resolved } },
        ),
      ),
    reactions: (note_id) => ({
      key,
      add: (name) =>
        complete(
          api.POST(
            "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/reactions",
            { params: { path: { ...p, note_id } }, body: { name } },
          ),
        ),
      remove: (name) =>
        complete(
          api.DELETE(
            "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/reactions",
            { params: { path: { ...p, note_id }, query: { name } } },
          ),
        ),
    }),
    toggleTask: (note_id, body) =>
      complete(
        api.PUT(
          "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/tasks",
          { params: { path: { ...p, note_id } }, body },
        ),
      ),
    applySuggestion: (note_id, commit_message) =>
      read(
        api.POST(
          "/api/v1/projects/{id}/merge_requests/{iid}/suggestions/{note_id}/apply",
          {
            params: { path: { ...p, note_id } },
            body: { commit_message: commit_message || null },
          },
        ),
      ),
    applySuggestions: (note_ids, commit_message) =>
      read(
        api.POST(
          "/api/v1/projects/{id}/merge_requests/{iid}/suggestions/batch_apply",
          {
            params: { path: p },
            body: { note_ids, commit_message: commit_message || null },
          },
        ),
      ),
  };
}

export function mrReactions(project: number, iid: number): ReactionsApi {
  const p = path(project, iid);
  return {
    key: mrKeys.mr(project, iid),
    add: (name) =>
      complete(
        api.POST("/api/v1/projects/{id}/merge_requests/{iid}/reactions", {
          params: { path: p },
          body: { name },
        }),
      ),
    remove: (name) =>
      complete(
        api.DELETE("/api/v1/projects/{id}/merge_requests/{iid}/reactions", {
          params: { path: p, query: { name } },
        }),
      ),
  };
}

/** Every branch of the project (up to 2000), for the branch pickers. */
export function useBranches(project: Project, enabled = true) {
  return useQuery({
    queryKey: ["refs", project.id, false, "all"],
    enabled,
    staleTime: 30000,
    queryFn: () =>
      readPages<Models["RepositoryRef"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/repository/branches", {
          params: {
            path: { id: String(project.id) },
            query: { cursor, per_page: 100 },
          },
        }),
      ),
  });
}
