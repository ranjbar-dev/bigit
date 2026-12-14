"use client";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import type { Owner } from "@/features/issues/queries";
import type { BoardFilters, IssuePage } from "./model";
import { boardQuery } from "./model";

const ownerKey = (owner: Owner) => [owner.kind, owner.item.id] as const;

export const boardKeys = {
  boards: (owner: Owner) => ["boards", ...ownerKey(owner)] as const,
  board: (owner: Owner, board: number) =>
    ["board", ...ownerKey(owner), board] as const,
  lists: (owner: Owner, board: number, filters: BoardFilters) =>
    ["board", ...ownerKey(owner), board, "lists", boardQuery(filters)] as const,
  issues: (owner: Owner, board: number, list: number, filters: BoardFilters) =>
    [
      "board",
      ...ownerKey(owner),
      board,
      "issues",
      list,
      boardQuery(filters),
    ] as const,
};

const id = (owner: Owner) => String(owner.item.id);

export function listBoards(
  owner: Owner,
  query: { cursor?: number; per_page: number },
) {
  const params = { path: { id: id(owner) }, query };
  return owner.kind === "project"
    ? api.GET("/api/v1/projects/{id}/boards", { params })
    : api.GET("/api/v1/groups/{id}/boards", { params });
}

export function getBoard(owner: Owner, board: number) {
  const params = { path: { id: id(owner), board_id: board } };
  return read(
    owner.kind === "project"
      ? api.GET("/api/v1/projects/{id}/boards/{board_id}", { params })
      : api.GET("/api/v1/groups/{id}/boards/{board_id}", { params }),
  );
}

export function createBoard(owner: Owner, name: string) {
  const params = { path: { id: id(owner) } };
  const body = { name };
  return read(
    owner.kind === "project"
      ? api.POST("/api/v1/projects/{id}/boards", { params, body })
      : api.POST("/api/v1/groups/{id}/boards", { params, body }),
  );
}

export function updateBoard(
  owner: Owner,
  board: number,
  body: {
    name?: string;
    hide_backlog_list?: boolean;
    hide_closed_list?: boolean;
  },
) {
  const params = { path: { id: id(owner), board_id: board } };
  return read(
    owner.kind === "project"
      ? api.PUT("/api/v1/projects/{id}/boards/{board_id}", { params, body })
      : api.PUT("/api/v1/groups/{id}/boards/{board_id}", { params, body }),
  );
}

export function deleteBoard(owner: Owner, board: number) {
  const params = { path: { id: id(owner), board_id: board } };
  return complete(
    owner.kind === "project"
      ? api.DELETE("/api/v1/projects/{id}/boards/{board_id}", { params })
      : api.DELETE("/api/v1/groups/{id}/boards/{board_id}", { params }),
  );
}

export function getLists(owner: Owner, board: number, filters: BoardFilters) {
  const params = {
    path: { id: id(owner), board_id: board },
    query: boardQuery(filters),
  };
  return read(
    owner.kind === "project"
      ? api.GET("/api/v1/projects/{id}/boards/{board_id}/lists", { params })
      : api.GET("/api/v1/groups/{id}/boards/{board_id}/lists", { params }),
  );
}

export function createList(owner: Owner, board: number, label: number) {
  const params = { path: { id: id(owner), board_id: board } };
  const body = { label_id: label };
  return read(
    owner.kind === "project"
      ? api.POST("/api/v1/projects/{id}/boards/{board_id}/lists", {
          params,
          body,
        })
      : api.POST("/api/v1/groups/{id}/boards/{board_id}/lists", {
          params,
          body,
        }),
  );
}

export function moveList(
  owner: Owner,
  board: number,
  list: number,
  position: number,
) {
  const params = { path: { id: id(owner), board_id: board, list_id: list } };
  const body = { position };
  return read(
    owner.kind === "project"
      ? api.PUT("/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}", {
          params,
          body,
        })
      : api.PUT("/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}", {
          params,
          body,
        }),
  );
}

export function deleteList(owner: Owner, board: number, list: number) {
  const params = { path: { id: id(owner), board_id: board, list_id: list } };
  return complete(
    owner.kind === "project"
      ? api.DELETE("/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}", {
          params,
        })
      : api.DELETE("/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}", {
          params,
        }),
  );
}

/** One keyset page of a list's issues. */
export async function listIssues(
  owner: Owner,
  board: number,
  list: number,
  filters: BoardFilters,
  cursor: string | undefined,
): Promise<IssuePage> {
  const params = {
    path: { id: id(owner), board_id: board, list_id: list },
    query: { ...boardQuery(filters), cursor, per_page: 20 },
  };
  const { response, data } = await (owner.kind === "project"
    ? api.GET(
        "/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}/issues",
        { params },
      )
    : api.GET("/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}/issues", {
        params,
      }));
  if (!response.ok || !data) throw new ApiFailure(response.status);
  const next = response.headers.get("X-Next-Cursor") || undefined;
  return { data, next: next && next !== cursor ? next : undefined };
}

export function moveIssue(
  project: number,
  iid: number,
  body: {
    board_id: number;
    from_list_id: number;
    to_list_id: number;
    move_before_id: number | null;
    move_after_id: number | null;
  },
) {
  return read(
    api.POST("/api/v1/projects/{id}/issues/{iid}/move", {
      params: { path: { id: String(project), iid } },
      body,
    }),
  );
}

export function reorderIssue(
  project: number,
  iid: number,
  body: { move_before_id: number | null; move_after_id: number | null },
) {
  return read(
    api.PUT("/api/v1/projects/{id}/issues/{iid}/reorder", {
      params: { path: { id: String(project), iid } },
      body,
    }),
  );
}
