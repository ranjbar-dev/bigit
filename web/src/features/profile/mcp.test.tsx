import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { McpTokens, expirySchema, parseAddresses, tokenSchema } from "./mcp";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const settings = {
  url: "https://git.example.test/api/v1/mcp",
  current_ip: "203.0.113.7",
  available_permissions: [
    {
      key: "issues:read",
      group: "Issues",
      label: "Read issues",
      write: false,
    },
    {
      key: "issues:write",
      group: "Issues",
      label: "Edit issues",
      write: true,
    },
  ],
  tokens: [
    {
      id: 4,
      name: "Laptop",
      token_prefix: "bgm_abcd",
      access: { project_ids: [2], group_ids: [3] },
      permissions: ["issues:read"],
      allowed_ips: ["203.0.113.7/32"],
      expires_at: "2030-01-01T00:00:00Z",
      last_used_at: null,
      last_used_ip: null,
    },
  ],
};
function reply(data?: unknown, next?: string) {
  const headers = next ? { "X-Next-Cursor": next } : undefined;
  return {
    response: new Response(null, { status: 204, headers }),
    data,
  } as never;
}
function show(failGroupsOnce = false) {
  vi.spyOn(api, "GET").mockImplementation(((
    path: string,
    options?: { params: { query: { cursor?: number } } },
  ) => {
    if (path === "/api/v1/user/mcp") return Promise.resolve(reply(settings));
    if (path === "/api/v1/projects")
      return Promise.resolve(
        options?.params.query.cursor
          ? reply([{ id: 2, full_path: "team/web" }])
          : reply([{ id: 1, full_path: "team/api" }], "1"),
      );
    if (path === "/api/v1/groups" && failGroupsOnce) {
      failGroupsOnce = false;
      return Promise.reject(new Error("Offline"));
    }
    if (path === "/api/v1/groups")
      return Promise.resolve(reply([{ id: 3, full_path: "team" }]));
    return Promise.resolve(
      reply({
        username: "ann",
        sudo_expires_at: new Date(Date.now() + 6e5).toISOString(),
      }),
    );
  }) as never);
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <McpTokens />
    </QueryClientProvider>,
  );
}

it("reads addresses from lines and commas, and requires one", () => {
  expect(parseAddresses(" 10.0.0.1\n10.0.0.1, 2001:db8::/64 \n")).toEqual([
    "10.0.0.1",
    "2001:db8::/64",
  ]);
  const base = { name: "x", permissions: ["issues:read"] };
  expect(tokenSchema.safeParse({ ...base, allowed_ips: [] }).success).toBe(
    false,
  );
  expect(
    tokenSchema.safeParse({ ...base, allowed_ips: ["example.com"] }).success,
  ).toBe(false);
  expect(
    tokenSchema.safeParse({
      ...base,
      permissions: [],
      allowed_ips: ["10.0.0.1"],
    }).success,
  ).toBe(false);
});

it("creates a read-only token for the current address and shows the setup once", async () => {
  const post = vi
    .spyOn(api, "POST")
    .mockImplementation(((path: string) =>
      Promise.resolve(
        path === "/api/v1/auth/sudo"
          ? reply()
          : reply({ id: 9, token: "bgm_secret" }),
      )) as never);
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Add new token" }));
  for (const name of ["All projects", "All groups"])
    expect(
      screen.getByRole<HTMLInputElement>("checkbox", { name }).checked,
    ).toBe(true);
  expect(
    screen.getByLabelText<HTMLTextAreaElement>("Allowed IP addresses").value,
  ).toBe("203.0.113.7");
  expect(
    screen.getByRole<HTMLInputElement>("checkbox", { name: /Read issues/ })
      .checked,
  ).toBe(true);
  expect(
    screen.getByRole<HTMLInputElement>("checkbox", { name: /Edit issues/ })
      .checked,
  ).toBe(false);
  const date = new Date(Date.now() + 30 * 864e5).toISOString().slice(0, 10);
  fireEvent.change(screen.getByLabelText("Token name"), {
    target: { value: "Claude" },
  });
  fireEvent.change(screen.getByLabelText("Expiration date (optional)"), {
    target: { value: date },
  });
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "a long password" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Create token" }));
  expect((await screen.findByLabelText("Token")).textContent).toBe(
    "bgm_secret",
  );
  expect(post).toHaveBeenCalledWith("/api/v1/user/mcp/tokens", {
    body: {
      name: "Claude",
      access: { project_ids: null, group_ids: null },
      permissions: ["issues:read"],
      allowed_ips: ["203.0.113.7"],
      expires_at: date + "T00:00:00Z",
    },
  });
  expect(screen.getByLabelText("Claude Code").textContent).toContain(
    "claude mcp add --scope user --transport http bgit https://git.example.test/api/v1/mcp",
  );
});

it("edits saved choices across pages and can deny all groups independently", async () => {
  const put = vi.spyOn(api, "PUT").mockResolvedValue(reply());
  vi.spyOn(api, "POST").mockResolvedValue(reply());
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Edit Laptop" }));
  expect((await screen.findByLabelText<HTMLInputElement>("team")).checked).toBe(
    true,
  );
  fireEvent.click(screen.getByLabelText("team"));
  fireEvent.click(await screen.findByLabelText("team/api"));
  fireEvent.click(screen.getByRole("button", { name: "Load more" }));
  expect(
    (await screen.findByLabelText<HTMLInputElement>("team/web")).checked,
  ).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await waitFor(() => {
    expect(put).toHaveBeenCalledWith("/api/v1/user/mcp/tokens/{id}", {
      params: { path: { id: 4 } },
      body: {
        name: "Laptop",
        permissions: ["issues:read"],
        allowed_ips: ["203.0.113.7/32"],
        access: { project_ids: [2, 1], group_ids: [] },
      },
    });
  });
});

it("retries a failed resource list without saving the token", async () => {
  const put = vi.spyOn(api, "PUT").mockResolvedValue(reply());
  show(true);
  fireEvent.click(await screen.findByRole("button", { name: "Edit Laptop" }));
  const retry = await screen.findByRole<HTMLButtonElement>("button", {
    name: "Try again",
  });
  expect(retry.type).toBe("button");
  fireEvent.click(retry);
  expect((await screen.findByLabelText<HTMLInputElement>("team")).checked).toBe(
    true,
  );
  expect(put).not.toHaveBeenCalled();
});

it("changes permissions and addresses without overwriting resource choices", async () => {
  vi.spyOn(api, "POST").mockResolvedValue(reply());
  const put = vi.spyOn(api, "PUT").mockResolvedValue(reply());
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Edit Laptop" }));
  fireEvent.click(screen.getByRole("checkbox", { name: /Edit issues/ }));
  fireEvent.change(screen.getByLabelText("Allowed IP addresses"), {
    target: { value: "10.0.0.0/24" },
  });
  const password = screen.queryByLabelText("Current password");
  if (password)
    fireEvent.change(password, { target: { value: "a long password" } });
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await waitFor(() => {
    expect(put).toHaveBeenCalledWith("/api/v1/user/mcp/tokens/{id}", {
      params: { path: { id: 4 } },
      body: {
        name: "Laptop",
        permissions: ["issues:read", "issues:write"],
        allowed_ips: ["10.0.0.0/24"],
      },
    });
  });
});

it("accepts an empty expiration date as a token that never expires", () => {
  expect(expirySchema.parse("")).toBeNull();
  const date = new Date(Date.now() + 30 * 864e5).toISOString().slice(0, 10);
  expect(expirySchema.parse(date)).toBe(date + "T00:00:00Z");
  expect(expirySchema.safeParse("2020-01-01").success).toBe(false);
  expect(expirySchema.safeParse("2100-01-01").success).toBe(false);
});

it("creates a token without an expiration date", async () => {
  const post = vi
    .spyOn(api, "POST")
    .mockImplementation(((path: string) =>
      Promise.resolve(
        path === "/api/v1/auth/sudo"
          ? reply()
          : reply({ id: 9, token: "bgm_secret" }),
      )) as never);
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Add new token" }));
  fireEvent.click(screen.getByLabelText("All projects"));
  fireEvent.click(await screen.findByLabelText("team/api"));
  fireEvent.click(screen.getByLabelText("All groups"));
  fireEvent.click(await screen.findByLabelText("team"));
  expect(
    screen.getByLabelText<HTMLInputElement>("Expiration date (optional)")
      .required,
  ).toBe(false);
  fireEvent.change(screen.getByLabelText("Token name"), {
    target: { value: "Claude" },
  });
  const password = screen.queryByLabelText("Current password");
  if (password)
    fireEvent.change(password, { target: { value: "a long password" } });
  fireEvent.click(screen.getByRole("button", { name: "Create token" }));
  await screen.findByLabelText("Token");
  expect(post).toHaveBeenCalledWith("/api/v1/user/mcp/tokens", {
    body: {
      name: "Claude",
      access: { project_ids: [1], group_ids: [3] },
      permissions: ["issues:read"],
      allowed_ips: ["203.0.113.7"],
      expires_at: null,
    },
  });
});
