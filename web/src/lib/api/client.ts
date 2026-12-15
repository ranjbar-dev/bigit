import createClient from "openapi-fetch";
import type { paths, components } from "./schema";

export type Models = components["schemas"];
export const api = createClient<paths>({
  baseUrl: typeof window === "undefined" ? "" : window.location.origin,
  credentials: "same-origin",
  redirect: "error",
  cache: "no-store",
  referrerPolicy: "no-referrer",
});

export class ApiFailure extends Error {
  constructor(
    readonly status: number,
    /** The problem+json `detail` the server sent, if any. */
    readonly detail?: string,
    /** Seconds from `Retry-After` on 429 responses. */
    readonly retryAfter?: number,
    /** The problem's stable `code` (e.g. `wrong_password`), when the server sent one. */
    readonly code?: string,
  ) {
    super("Request failed");
  }
}

/** An ApiFailure with the server's problem detail, `code` and `Retry-After`. */
export function failure(response: Response, error?: unknown) {
  const problem = typeof error === "object" && error !== null ? error : {};
  const detail =
    "detail" in problem && typeof problem.detail === "string"
      ? problem.detail
      : undefined;
  const code =
    "code" in problem && typeof problem.code === "string"
      ? problem.code
      : undefined;
  const retry = Number(response.headers.get("Retry-After"));
  return new ApiFailure(
    response.status,
    detail,
    Number.isFinite(retry) && retry > 0 ? retry : undefined,
    code,
  );
}

export async function read<T>(
  request: Promise<{ response: Response; data?: T; error?: unknown }>,
): Promise<T> {
  const { response, data, error } = await request;
  if (!response.ok || data === undefined) throw failure(response, error);
  return data;
}
export async function complete(
  request: Promise<{ response: Response; error?: unknown }>,
) {
  const { response, error } = await request;
  if (!response.ok) throw failure(response, error);
}
api.use({
  async onRequest({ request, schemaPath }) {
    if (request.method === "GET") return;
    // Session rotation invalidates the previous CSRF token.
    const { data, response, error } = await api.GET("/api/v1/csrf");
    if (data?.token) {
      request.headers.set("X-CSRF-Token", data.token);
    } else if (!(
      response.status === 401 &&
      (schemaPath === "/api/v1/auth/login" ||
        schemaPath === "/api/v1/auth/webauthn/login/start" ||
        schemaPath === "/api/v1/auth/webauthn/login/finish" ||
        schemaPath === "/api/v1/auth/password/forgot" ||
        schemaPath === "/api/v1/auth/password/reset" ||
        schemaPath === "/api/v1/auth/invitations/{token}/accept")
    )) {
      throw failure(response, error);
    }
  },
});

/**
 * Writes (non-GET requests) still waiting for their response, by request id,
 * with their start time. Live updates (features/live) hold refetches while one
 * is in flight, so a refetch cannot overtake a save or an optimistic change.
 */
const writes = new Map<string, number>();
const WRITE_STALE_MS = 120_000;
export function writing(now = Date.now()): boolean {
  for (const [id, started] of writes)
    if (now - started < WRITE_STALE_MS) return true;
    else writes.delete(id);
  return false;
}
// After the CSRF middleware: a write refused there never started.
api.use({
  onRequest({ request, id }) {
    if (request.method !== "GET") writes.set(id, Date.now());
  },
  onResponse({ id }) {
    writes.delete(id);
  },
  onError({ id }) {
    writes.delete(id);
  },
});
