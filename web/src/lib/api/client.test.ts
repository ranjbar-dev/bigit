import { afterEach, expect, it, vi } from "vitest";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});
it("refreshes CSRF for every mutation after session rotation", async () => {
  const observed: Array<string | null> = [];
  const tokens = [crypto.randomUUID(), crypto.randomUUID()];
  let i = 0;
  vi.stubGlobal("fetch", (request: Request) => {
    if (new URL(request.url).pathname === "/api/v1/csrf")
      return Promise.resolve(Response.json({ token: tokens[i++] }));
    observed.push(request.headers.get("X-CSRF-Token"));
    return Promise.resolve(new Response(null, { status: 204 }));
  });
  const { api } = await import("./client");
  await api.POST("/api/v1/auth/sudo", {
    body: { password: crypto.randomUUID() },
  });
  await api.DELETE("/api/v1/user/sessions/{id}", {
    params: { path: { id: "1" } },
  });
  expect(observed).toEqual(tokens);
});
it("blocks authenticated writes without a CSRF token", async () => {
  const fetch = vi.fn(() =>
    Promise.resolve(new Response(null, { status: 401 })),
  );
  vi.stubGlobal("fetch", fetch);
  const { api, ApiFailure } = await import("./client");
  await expect(api.POST("/api/v1/auth/logout")).rejects.toBeInstanceOf(
    ApiFailure,
  );
  expect(fetch).toHaveBeenCalledTimes(1);
});
it("allows login and password reset after a session expires", async () => {
  const writes: string[] = [];
  vi.stubGlobal("fetch", (request: Request) => {
    if (request.method === "GET")
      return Promise.resolve(new Response(null, { status: 401 }));
    expect(request.headers.has("X-CSRF-Token")).toBe(false);
    writes.push(new URL(request.url).pathname);
    return Promise.resolve(new Response(null, { status: 204 }));
  });
  const { api } = await import("./client");
  const password = crypto.randomUUID();
  await api.POST("/api/v1/auth/login", { body: { login: "user", password } });
  await api.POST("/api/v1/auth/password/forgot", {
    body: { email: "user@example.org" },
  });
  await api.POST("/api/v1/auth/password/reset", {
    body: { password, token: crypto.randomUUID() },
  });
  expect(writes).toEqual([
    "/api/v1/auth/login",
    "/api/v1/auth/password/forgot",
    "/api/v1/auth/password/reset",
  ]);
});
