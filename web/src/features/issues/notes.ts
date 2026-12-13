import { api, complete, read, type Models } from "@/lib/api/client";
import type { NotesApi } from "@/features/discussions/thread";
import type { ReactionsApi } from "@/features/discussions/reactions";
import { readAll } from "./model";

/** Issue discussion and reaction endpoints for the shared discussion UI. */
export function issueNotes(project: number, iid: number): NotesApi {
  const path = { id: String(project), iid };
  return {
    key: ["discussions", "issue", project, iid],
    list: () =>
      readAll<Models["Discussion"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/issues/{iid}/discussions", {
          params: { path, query: { cursor, per_page: 100 } },
        }),
      ),
    create: (body, thread) =>
      thread
        ? read(
            api.POST("/api/v1/projects/{id}/issues/{iid}/discussions", {
              params: { path },
              body: { body },
            }),
          )
        : read(
            api.POST("/api/v1/projects/{id}/issues/{iid}/notes", {
              params: { path },
              body: { body },
            }),
          ),
    reply: (discussion_id, body) =>
      read(
        api.POST(
          "/api/v1/projects/{id}/issues/{iid}/discussions/{discussion_id}/notes",
          { params: { path: { ...path, discussion_id } }, body: { body } },
        ),
      ),
    update: (note_id, body) =>
      read(
        api.PATCH("/api/v1/projects/{id}/issues/{iid}/notes/{note_id}", {
          params: { path: { ...path, note_id } },
          body: { body },
        }),
      ),
    remove: (note_id) =>
      complete(
        api.DELETE("/api/v1/projects/{id}/issues/{iid}/notes/{note_id}", {
          params: { path: { ...path, note_id } },
        }),
      ),
    resolve: (discussion_id, resolved) =>
      read(
        api.PUT(
          "/api/v1/projects/{id}/issues/{iid}/discussions/{discussion_id}/resolve",
          { params: { path: { ...path, discussion_id } }, body: { resolved } },
        ),
      ),
    reactions: (note_id) => ({
      key: ["reactions", "note", project, iid, note_id],
      list: () =>
        read(
          api.GET(
            "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",
            { params: { path: { ...path, note_id } } },
          ),
        ),
      add: (name) =>
        complete(
          api.POST(
            "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",
            { params: { path: { ...path, note_id } }, body: { name } },
          ),
        ),
      remove: (name) =>
        complete(
          api.DELETE(
            "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",
            { params: { path: { ...path, note_id }, query: { name } } },
          ),
        ),
    }),
  };
}

export function issueReactions(project: number, iid: number): ReactionsApi {
  const path = { id: String(project), iid };
  return {
    key: ["reactions", "issue", project, iid],
    list: () =>
      read(
        api.GET("/api/v1/projects/{id}/issues/{iid}/reactions", {
          params: { path },
        }),
      ),
    add: (name) =>
      complete(
        api.POST("/api/v1/projects/{id}/issues/{iid}/reactions", {
          params: { path },
          body: { name },
        }),
      ),
    remove: (name) =>
      complete(
        api.DELETE("/api/v1/projects/{id}/issues/{iid}/reactions", {
          params: { path, query: { name } },
        }),
      ),
  };
}
