import { it, expect, vi, afterEach } from "vitest";
import { NextRequest } from "next/server";
import { middleware } from "./middleware";

afterEach(() => {
  vi.unstubAllEnvs();
});
it("allows anonymous SSH verification without opening key management", () => {
  const help = middleware(new NextRequest("https://example.org/-/ssh-help"));
  expect(help.status).toBe(200);
  expect(help.headers.get("cache-control")).toContain("no-store");
  for (const route of ["/-/profile/ssh-keys", "/-/ssh-help/private"]) {
    expect(
      middleware(new NextRequest("https://example.org" + route)).status,
    ).toBe(307);
  }
});
it("redirects on the public origin without including query values", () => {
  vi.stubEnv("BIGIT__EXTERNAL_URL", "https://example.org");
  const response = middleware(
    new NextRequest("http://web:3000/team/project?private=1"),
  );
  expect(response.status).toBe(307);
  expect(response.headers.get("location")).toBe(
    "https://example.org/login?next=%2Fteam%2Fproject",
  );
  expect(response.headers.get("content-security-policy")).toContain(
    "frame-ancestors 'none'",
  );
  expect(response.headers.get("cache-control")).toContain("no-store");
});
it("does not send invitations in referrer headers", () => {
  const response = middleware(
    new NextRequest("https://example.org/invite/" + crypto.randomUUID()),
  );
  expect(response.status).toBe(200);
  expect(response.headers.get("referrer-policy")).toBe("no-referrer");
});
it("frames the preview host only when the instance has one", () => {
  const policy = () =>
    middleware(new NextRequest("https://example.org/-/ssh-help")).headers.get(
      "content-security-policy",
    );
  expect(policy()).not.toContain("frame-src");
  vi.stubEnv("BIGIT__EXTERNAL_URL", "https://example.org");
  vi.stubEnv("BIGIT__PREVIEW__HOST", "preview.example.org");
  expect(policy()).toContain(
    "connect-src 'self'; frame-src 'self' https://*.preview.example.org; frame-ancestors 'none'",
  );
});
