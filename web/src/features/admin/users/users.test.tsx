import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import UsersPage from "@/app/-/admin/users/page";
import { actionsFor, Confirm } from "./actions";
import { accessLevelLock, UserEdit } from "./detail";
import { UsersList } from "./list";

const push = vi.fn();
vi.mock("next/navigation", () => ({
  usePathname: () => "/-/admin/users",
  useRouter: () => ({ push }),
}));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const soon = () => new Date(Date.now() + 5 * 60_000).toISOString();
function wrap(children: ReactNode, client: QueryClient) {
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}
function admin() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  client.setQueryData(["user"], {
    id: 7,
    username: "root",
    is_admin: true,
    sudo_expires_at: soon(),
  });
  return client;
}
function row(id: number, username: string, extra: object = {}) {
  return {
    id,
    username,
    name: username.toUpperCase(),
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
function listResponse(rows: unknown[]) {
  return { response: new Response(), data: rows } as never;
}

it("opens /-/admin/users on the user list, with inviting as a secondary action", async () => {
  const get = vi
    .spyOn(api, "GET")
    .mockResolvedValue(listResponse([row(8, "alice")]));
  render(wrap(<UsersPage />, admin()));
  expect(await screen.findByRole("list", { name: "Users" })).toBeDefined();
  expect(
    screen.getByRole("link", { name: "alice".toUpperCase() }),
  ).toBeDefined();
  expect(screen.getByRole("searchbox", { name: "Search users" })).toBeDefined();
  // The invite form is not on this page; "New user" leads to it.
  expect(screen.queryByRole("button", { name: "Send invitation" })).toBeNull();
  expect(screen.queryByLabelText("Username")).toBeNull();
  expect(
    screen.getByRole("link", { name: "New user" }).getAttribute("href"),
  ).toBe("/-/admin/users/new");
  expect(get.mock.calls[0]?.[0]).toBe("/api/v1/admin/users");
});

it("filters by tab, searches and sorts through the API", async () => {
  const get = vi
    .spyOn(api, "GET")
    .mockResolvedValue(listResponse([row(8, "alice")]));
  render(wrap(<UsersList />, admin()));
  await screen.findByRole("list", { name: "Users" });
  const queries = () =>
    get.mock.calls.map(
      (call) =>
        (call[1] as { params: { query: Record<string, unknown> } }).params
          .query,
    );
  expect(queries()[0]).toMatchObject({ sort: "desc", per_page: 50 });
  fireEvent.click(screen.getByRole("button", { name: "Admins" }));
  expect(
    screen.getByRole("button", { name: "Admins" }).getAttribute("aria-pressed"),
  ).toBe("true");
  await screen.findByRole("list", { name: "Users" });
  expect(queries().at(-1)).toMatchObject({ admins: true });
  fireEvent.click(screen.getByRole("button", { name: "2FA disabled" }));
  await screen.findByRole("list", { name: "Users" });
  expect(queries().at(-1)).toMatchObject({ two_factor: "disabled" });
  fireEvent.change(screen.getByRole("searchbox", { name: "Search users" }), {
    target: { value: "  ali " },
  });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  await screen.findByRole("list", { name: "Users" });
  expect(queries().at(-1)).toMatchObject({
    two_factor: "disabled",
    search: "ali",
  });
  fireEvent.change(screen.getByRole("combobox", { name: "Sort by" }), {
    target: { value: "asc" },
  });
  await screen.findByRole("list", { name: "Users" });
  expect(queries().at(-1)).toMatchObject({ sort: "asc" });
});

it("shows badges and offers only the actions that apply", () => {
  const viewer = { id: 7, impersonating: false };
  expect(actionsFor(row(7, "me", { is_admin: true }), viewer)).toEqual([]);
  expect(actionsFor(row(8, "bot", { is_bot: true }), viewer)).toEqual([]);
  expect(actionsFor(row(9, "inv", { state: "pending" }), viewer)).toEqual([
    "resend_invite",
    "delete",
  ]);
  expect(actionsFor(row(10, "b", { state: "blocked" }), viewer)).toEqual([
    "unblock",
    "delete",
  ]);
  expect(actionsFor(row(11, "a", { is_admin: true }), viewer)).toEqual([
    "block",
    "reset_2fa",
    "delete",
  ]);
  expect(actionsFor(row(12, "m"), viewer)).toContain("impersonate");
  expect(
    actionsFor(row(12, "m"), { id: 7, impersonating: true }),
  ).not.toContain("impersonate");
});

it("explains why the access level can't be changed", () => {
  const base = { id: 8, is_admin: true, is_bot: false, state: "active" };
  expect(accessLevelLock(base, 8, 3)).toMatch(/your own administrator access/);
  expect(accessLevelLock(base, 7, 1)).toMatch(/last active administrator/);
  expect(accessLevelLock({ ...base, is_bot: true }, 7, 3)).toMatch(/Bot/);
  expect(accessLevelLock(base, 7, 2)).toBeUndefined();
  expect(accessLevelLock({ ...base, is_admin: false }, 7, 1)).toBeUndefined();
});

it("disables the access level radios with the reason on your own account", async () => {
  const client = admin();
  client.setQueryData(["admin", "user", "root"], {
    ...row(7, "root", { is_admin: true }),
    is_ghost: false,
    last_activity_at: null,
    passkeys: 0,
    ssh_keys: 0,
    gpg_keys: 0,
    personal_access_tokens: 0,
    invitation_expires_at: null,
    memberships: [],
    memberships_truncated: false,
    deletion_blockers: [],
  });
  vi.spyOn(api, "GET").mockResolvedValue(
    listResponse([row(7, "root"), row(8, "other")]),
  );
  render(wrap(<UserEdit username="root" />, client));
  const regular = await screen.findByRole<HTMLInputElement>("radio", {
    name: /^Regular/,
  });
  const administrator = screen.getByRole<HTMLInputElement>("radio", {
    name: /^Administrator/,
  });
  expect(regular.matches(":disabled")).toBe(true);
  expect(administrator.checked).toBe(true);
  expect(
    screen
      .getByRole("group", { name: "Access level" })
      .getAttribute("aria-describedby"),
  ).toBe("access-level-lock");
  expect(
    screen.getByText(/You can’t remove your own administrator access/),
  ).toBeDefined();
  // Profile fields stay editable.
  expect(
    screen.getByRole<HTMLInputElement>("textbox", { name: "Name" }).disabled,
  ).toBe(false);
});

it("asks for the username before deleting and explains what blocks a deletion", () => {
  const user = row(9, "carol");
  const remove = vi.spyOn(api, "DELETE");
  const { rerender } = render(
    <Confirm user={user} action="delete" onDone={vi.fn()} onCancel={vi.fn()} />,
  );
  const button = screen.getByRole<HTMLButtonElement>("button", {
    name: "Delete user",
  });
  expect(button.disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: /to confirm/ }), {
    target: { value: "Carol" },
  });
  expect(button.disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: /to confirm/ }), {
    target: { value: "carol" },
  });
  expect(button.disabled).toBe(false);
  expect(screen.getByText(/Ghost User/)).toBeDefined();
  rerender(
    <Confirm
      user={user}
      action="delete"
      blockers={[{ kind: "group", id: 3, full_path: "team" }]}
      onDone={vi.fn()}
      onCancel={vi.fn()}
    />,
  );
  expect(screen.getByText(/only Owner/)).toBeDefined();
  expect(screen.getByText("Group team")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Delete user" })).toBeNull();
  expect(remove).not.toHaveBeenCalled();
});
