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
  ) {
    super("Request failed");
  }
}

/** An ApiFailure with the server's problem detail and `Retry-After`. */
export function failure(response: Response, error?: unknown) {
  const detail =
    typeof error === "object" &&
    error !== null &&
    "detail" in error &&
    typeof error.detail === "string"
      ? error.detail
      : undefined;
  const retry = Number(response.headers.get("Retry-After"));
  return new ApiFailure(
    response.status,
    detail,
    Number.isFinite(retry) && retry > 0 ? retry : undefined,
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
    const { data, response } = await api.GET("/api/v1/csrf");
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
      throw new ApiFailure(response.status);
    }
  },
});
