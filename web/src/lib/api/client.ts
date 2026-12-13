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
  constructor(readonly status: number) {
    super("Request failed");
  }
}

export async function read<T>(
  request: Promise<{ response: Response; data?: T }>,
): Promise<T> {
  const { response, data } = await request;
  if (!response.ok || data === undefined) throw new ApiFailure(response.status);
  return data;
}
export async function complete(request: Promise<{ response: Response }>) {
  const { response } = await request;
  if (!response.ok) throw new ApiFailure(response.status);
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
