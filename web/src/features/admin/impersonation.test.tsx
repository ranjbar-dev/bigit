import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, it, expect, vi } from "vitest";
import { Directory } from "./area";
import { Shell } from "@/features/shell/shell";
import { Sessions } from "@/features/auth/security";
import { Form } from "@/features/shared/form";
import { api, ApiFailure } from "@/lib/api/client";

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));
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

it("requires confirmation and only offers impersonation for active non-admin users", async () => {
  const client = cache();
  client.setQueryData(["user"], { id: 7, is_admin: true });
  client.setQueryData(
    ["admin", "users"],
    page([
      { id: 7, username: "me", is_admin: true, state: "active" },
      { id: 8, username: "admin", is_admin: true, state: "active" },
      { id: 9, username: "invited", is_admin: false, state: "pending" },
      { id: 10, username: "blocked", is_admin: false, state: "blocked" },
      { id: 11, username: "member", is_admin: false, state: "active" },
    ]),
  );
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(403));
  render(
    <QueryClientProvider client={client}>
      <Directory />
    </QueryClientProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Impersonate" }));
  expect(screen.getByText("Impersonate @member?")).toBeDefined();
  expect(screen.getByText(/at most 15 minutes/)).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(post).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Impersonate" }));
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
