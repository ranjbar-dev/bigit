import { render, cleanup, screen, fireEvent } from "@testing-library/react";
import { afterEach, it, expect, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { DeployTokens, ProjectTokens } from "./tokens";
import { api, ApiFailure } from "@/lib/api/client";
import { ReadOnlySession } from "@/features/shared/form";
import { repositoryRoute, type Project } from "./model";

const project: Project = {
  id: 5,
  name: "Example",
  full_path: "team/example",
  visibility: "private",
  namespace_id: 3,
  default_branch: "main",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  access_level: 50,
};
function mount(
  properties: Partial<Project> = {},
  readOnly = false,
  deploy = false,
) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const Tokens = deploy ? DeployTokens : ProjectTokens;
  render(
    <QueryClientProvider client={client}>
      <ReadOnlySession.Provider value={readOnly}>
        <Tokens project={{ ...project, ...properties }} />
      </ReadOnlySession.Provider>
    </QueryClientProvider>,
  );
  return client;
}
function click(name: string) {
  fireEvent.click(screen.getByRole("button", { name }));
}
function fill(name: string, value: string) {
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
}
function unlock() {
  fill("Current password", crypto.randomUUID());
  click("Continue");
}
const tokenInfo = {
  id: 8,
  name: "Release",
  expires_at: new Date(Date.now() + 2 * 86400000).toISOString(),
  scopes: ["read_repository"],
  token_prefix: crypto.randomUUID().slice(0, 6),
};
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it.each([
  [40, false],
  [50, true],
] as const)(
  "hides token settings with level %i and impersonation %s",
  (access_level, readOnly) => {
    const get = vi.spyOn(api, "GET");
    mount({ access_level }, readOnly);
    expect(
      screen.getByRole("heading", { name: "Page not found" }),
    ).toBeDefined();
    expect(get).not.toHaveBeenCalled();
  },
);
it("requires successful sudo before listing token metadata", async () => {
  expect(repositoryRoute(["settings", "access_tokens"])).toBe(true);
  const get = vi.spyOn(api, "GET");
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
  mount();
  unlock();
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
  expect(get).not.toHaveBeenCalled();
});
it.each(["access_tokens", "deploy_tokens"])(
  "issues %s with scoped permissions and displays the secret only once",
  async (kind) => {
    const deploy = kind === "deploy_tokens";
    const token = crypto.randomUUID();
    const post = vi
      .spyOn(api, "POST")
      .mockResolvedValueOnce({
        response: new Response(null, { status: 204 }),
        data: undefined,
      })
      .mockResolvedValueOnce({
        response: new Response(),
        data: { info: tokenInfo, token },
      });
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(),
      data: [],
    });
    const client = mount({}, false, deploy);
    unlock();
    await screen.findByText(
      deploy ? "No deploy tokens yet." : "No project access tokens yet.",
    );
    expect(screen.queryByRole("button", { name: "Deploy tokens" })).toBeNull();
    fireEvent.click(
      await screen.findByRole("button", {
        name: deploy ? "Add deploy token" : "Add project access token",
      }),
    );
    expect(
      screen.getByLabelText<HTMLInputElement>("Token name").maxLength,
    ).toBe(100);
    expect(screen.getAllByRole("checkbox")).toHaveLength(6);
    expect(screen.queryByLabelText("api")).toBeNull();
    expect(screen.queryByLabelText("read_api")).toBeNull();
    fill("Token name", "Release");
    const date = tokenInfo.expires_at.slice(0, 10);
    fill("Expiration date", date);
    click("Create token");
    expect(await screen.findByText(/Choose at least one scope/)).toBeDefined();
    expect(post).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByLabelText("read_repository"));
    click("Create token");
    expect((await screen.findByLabelText("New token")).textContent).toBe(token);
    expect(post).toHaveBeenLastCalledWith("/api/v1/projects/{id}/" + kind, {
      params: { path: { id: 5 } },
      body: {
        name: "Release",
        scopes: ["read_repository"],
        expires_at: date + "T00:00:00Z",
      },
    });
    expect(JSON.stringify(client.getQueriesData({}))).not.toContain(token);
    click("Done");
    expect(screen.queryByText(token)).toBeNull();
    click("Lock token settings");
    expect(screen.getByLabelText("Current password")).toBeDefined();
  },
);
it("allows revocation but blocks issuing tokens on an archived project", async () => {
  vi.spyOn(api, "POST").mockResolvedValue({
    response: new Response(null, { status: 204 }),
    data: undefined,
  });
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: [tokenInfo],
  });
  const remove = vi.spyOn(api, "DELETE").mockRejectedValue(new ApiFailure(404));
  mount({ archived: true });
  unlock();
  await screen.findByText("Release");
  expect(
    screen.queryByRole("button", { name: "Add project access token" }),
  ).toBeNull();
  click("Revoke");
  expect(remove).not.toHaveBeenCalled();
  click("Revoke token");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(remove).toHaveBeenCalledWith(
    "/api/v1/projects/{id}/access_tokens/{token_id}",
    { params: { path: { id: 5, token_id: 8 } } },
  );
});

it("titles the Access tokens page and keeps deploy tokens off it", () => {
  mount();
  expect(
    screen.getByRole("heading", { level: 1, name: "Access token settings" }),
  ).toBeDefined();
  expect(screen.getByText(/view project access tokens/)).toBeDefined();
  expect(screen.queryByText(/deploy token/i)).toBeNull();
});
it.each([
  [40, false],
  [50, true],
] as const)(
  "renders no deploy tokens for level %i with impersonation %s",
  (access_level, readOnly) => {
    const get = vi.spyOn(api, "GET");
    mount({ access_level }, readOnly, true);
    expect(screen.queryByLabelText("Current password")).toBeNull();
    expect(get).not.toHaveBeenCalled();
  },
);
