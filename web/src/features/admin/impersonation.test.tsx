import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, it, expect, vi } from "vitest";
import { UsersList } from "./users/list";
import { Shell } from "@/features/shell/shell";
import { Sessions } from "@/features/auth/security";
import { Form } from "@/features/shared/form";
import { api, ApiFailure } from "@/lib/api/client";

vi.mock("next/navigation", () => ({
  usePathname: () => "/",
  useRouter: () => ({ push: vi.fn() }),
}));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function cache() {
  return new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
}
function page(data: unknown[]) {
  return { pages: [{ data }], pageParams: [0] };
}

function user(id: number, username: string, extra: Record<string, unknown>) {
  return {
    id,
    username,
    name: username,
    email: username + "@example.org",
    is_admin: false,
    state: "active",
    is_bot: false,
    totp_enabled: false,
    two_factor_enabled: false,
    avatar_path: null,
    created_at: "2026-12-01T00:00:00Z",
    last_sign_in_at: null,
    ...extra,
  };
}

it("requires confirmation and only offers impersonation for active non-admin users", async () => {
  const client = cache();
  client.setQueryData(["user"], { id: 7, is_admin: true });
  client.setQueryData(
    ["admin", "users", "all", "", "desc"],
    page([
      user(7, "me", { is_admin: true }),
      user(8, "admin", { is_admin: true }),
      user(9, "invited", { state: "pending" }),
      user(10, "blocked", { state: "blocked" }),
      user(11, "member", {}),
    ]),
  );
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(403));
  render(
    <QueryClientProvider client={client}>
      <UsersList />
    </QueryClientProvider>,
  );
  const menus = screen.getAllByRole("button", { name: /^User actions for/ });
  // Not offered for yourself, other administrators, pending or blocked users.
  for (const trigger of menus) {
    fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
    const items = screen
      .getAllByRole("menuitem")
      .map((item) => item.textContent);
    expect(items.includes("Impersonate")).toBe(
      trigger.textContent.endsWith("@member"),
    );
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
  }
  const member = screen.getByRole("button", {
    name: "User actions for @member",
  });
  fireEvent.pointerDown(member, { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole("menuitem", { name: "Impersonate" }));
  expect(screen.getByText("Impersonate @member?")).toBeDefined();
  expect(screen.getByText(/at most 10 minutes/)).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(post).not.toHaveBeenCalled();
  fireEvent.pointerDown(member, { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole("menuitem", { name: "Impersonate" }));
  fireEvent.click(
    screen.getByRole("button", { name: "Start read-only session" }),
  );
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post).toHaveBeenCalledWith("/api/v1/admin/users/{id}/impersonate", {
    params: { path: { id: 11 } },
  });
});

it("identifies the administrator in the user's list of sessions", () => {
  const client = cache();
  const now = new Date().toISOString();
  client.setQueryData(
    ["sessions"],
    page([
      {
        id: 1,
        impersonator_id: 7,
        last_seen_at: now,
        expires_at: now,
        current: false,
      },
    ]),
  );
  render(
    <QueryClientProvider client={client}>
      <Sessions />
    </QueryClientProvider>,
  );
  expect(
    screen.getByText(/Read-only impersonation by administrator #7/),
  ).toBeDefined();
  expect(screen.getByRole("button", { name: "Revoke" })).toBeDefined();
});

it("shows the exit action, blocks form submissions and reports errors during impersonation", async () => {
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: {
      id: 11,
      username: "member",
      name: "Member",
      is_admin: false,
      email: "member@example.org",
      default_visibility: "private",
      enrollment_required: false,
      totp_enabled: false,
      impersonator_id: 7,
    },
  });
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(500));
  const save = vi.fn();
  render(
    <Shell>
      <Form submit="Save changes" onSave={save} />
    </Shell>,
  );
  const banner = await screen.findByRole("region", { name: "Impersonation" });
  expect(banner.textContent).toContain("Impersonating @member");
  expect(screen.queryByRole("button", { name: "Create new" })).toBeNull();
  const button = screen.getByRole<HTMLButtonElement>("button", {
    name: "Save changes",
  });
  expect(button.matches(":disabled")).toBe(true);
  if (button.form) fireEvent.submit(button.form);
  expect(save).not.toHaveBeenCalled();
  fireEvent.click(
    within(banner).getByRole("button", {
      name: "Sign out and end impersonation",
    }),
  );
  expect(await within(banner).findByRole("alert")).toBeDefined();
  expect(post).toHaveBeenCalledWith("/api/v1/auth/logout");
});
