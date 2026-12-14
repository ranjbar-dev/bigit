import { api, complete, read, type Models } from "@/lib/api/client";
import type { Hook, HookDelivery, HookScope } from "./model";

export const hookKeys = {
  list: (scope: HookScope) => ["hooks", scope.kind, scope.id] as const,
  hook: (scope: HookScope, id: number) =>
    ["hooks", scope.kind, scope.id, id] as const,
  deliveries: (scope: HookScope, id: number) =>
    ["hooks", scope.kind, scope.id, id, "deliveries"] as const,
  delivery: (scope: HookScope, id: number, delivery: number) =>
    ["hooks", scope.kind, scope.id, id, "deliveries", delivery] as const,
};

/** Every hook of the scope (at most 100 exist; `after` keyset pages of 100). */
export async function listHooks(scope: HookScope) {
  const hooks: Hook[] = [];
  let after: number | undefined;
  for (let page = 0; page < 5; page++) {
    const query = { after, per_page: 100 };
    const path = { id: String(scope.id) };
    const rows = await read(
      scope.kind === "project"
        ? api.GET("/api/v1/projects/{id}/hooks", { params: { path, query } })
        : api.GET("/api/v1/groups/{id}/hooks", { params: { path, query } }),
    );
    hooks.push(...rows);
    if (rows.length < 100) break;
    after = rows[rows.length - 1].id;
  }
  return hooks;
}

export function getHook(scope: HookScope, hook: number) {
  const path = { id: String(scope.id), hook_id: hook };
  return read(
    scope.kind === "project"
      ? api.GET("/api/v1/projects/{id}/hooks/{hook_id}", { params: { path } })
      : api.GET("/api/v1/groups/{id}/hooks/{hook_id}", { params: { path } }),
  );
}

export function createHook(scope: HookScope, body: Models["CreateHook"]) {
  const path = { id: String(scope.id) };
  return read(
    scope.kind === "project"
      ? api.POST("/api/v1/projects/{id}/hooks", { params: { path }, body })
      : api.POST("/api/v1/groups/{id}/hooks", { params: { path }, body }),
  );
}

export function updateHook(
  scope: HookScope,
  hook: number,
  body: Models["UpdateHook"],
) {
  const path = { id: String(scope.id), hook_id: hook };
  return read(
    scope.kind === "project"
      ? api.PATCH("/api/v1/projects/{id}/hooks/{hook_id}", {
          params: { path },
          body,
        })
      : api.PATCH("/api/v1/groups/{id}/hooks/{hook_id}", {
          params: { path },
          body,
        }),
  );
}

export function deleteHook(scope: HookScope, hook: number) {
  const path = { id: String(scope.id), hook_id: hook };
  return complete(
    scope.kind === "project"
      ? api.DELETE("/api/v1/projects/{id}/hooks/{hook_id}", {
          params: { path },
        })
      : api.DELETE("/api/v1/groups/{id}/hooks/{hook_id}", { params: { path } }),
  );
}

export function testHook(scope: HookScope, hook: number, trigger: string) {
  const path = { id: String(scope.id), hook_id: hook, trigger };
  return read(
    scope.kind === "project"
      ? api.POST("/api/v1/projects/{id}/hooks/{hook_id}/test/{trigger}", {
          params: { path },
        })
      : api.POST("/api/v1/groups/{id}/hooks/{hook_id}/test/{trigger}", {
          params: { path },
        }),
  );
}

export const DELIVERIES_PER_PAGE = 20;

export function listDeliveries(
  scope: HookScope,
  hook: number,
  before?: number,
): Promise<HookDelivery[]> {
  const path = { id: String(scope.id), hook_id: hook };
  const query = { before, per_page: DELIVERIES_PER_PAGE };
  return read(
    scope.kind === "project"
      ? api.GET("/api/v1/projects/{id}/hooks/{hook_id}/deliveries", {
          params: { path, query },
        })
      : api.GET("/api/v1/groups/{id}/hooks/{hook_id}/deliveries", {
          params: { path, query },
        }),
  );
}

export function getDelivery(scope: HookScope, hook: number, delivery: number) {
  const path = { id: String(scope.id), hook_id: hook, delivery_id: delivery };
  return read(
    scope.kind === "project"
      ? api.GET(
          "/api/v1/projects/{id}/hooks/{hook_id}/deliveries/{delivery_id}",
          { params: { path } },
        )
      : api.GET(
          "/api/v1/groups/{id}/hooks/{hook_id}/deliveries/{delivery_id}",
          { params: { path } },
        ),
  );
}

export function redeliver(scope: HookScope, hook: number, delivery: number) {
  const path = { id: String(scope.id), hook_id: hook, delivery_id: delivery };
  return read(
    scope.kind === "project"
      ? api.POST(
          "/api/v1/projects/{id}/hooks/{hook_id}/deliveries/{delivery_id}/redeliver",
          { params: { path } },
        )
      : api.POST(
          "/api/v1/groups/{id}/hooks/{hook_id}/deliveries/{delivery_id}/redeliver",
          { params: { path } },
        ),
  );
}
