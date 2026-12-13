import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { Shell } from "@/features/shell/shell";
import { api } from "@/lib/api/client";
import { UserMenu } from "./user-menu";
import { ProfileLayout } from "./layout";
import { initials } from "./avatar";
import { makeUser } from "./testing";

vi.mock("next/navigation", () => ({
  usePathname: () => "/-/profile/ssh-keys",
}));
beforeAll(() => {
  // Radix positions menus with ResizeObserver, which jsdom lacks.
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function openMenu() {
  const trigger = screen.getByRole("button", { name: "User menu for @ada" });
  trigger.focus();
  fireEvent.keyDown(trigger, { key: "Enter" });
  return { trigger, menu: screen.getByRole("menu") };
}

it("derives initials for the avatar fallback", () => {
  expect(initials({ name: "Ada  King Lovelace", username: "ada" })).toBe("AL");
  expect(initials({ name: "  ", username: "zed" })).toBe("Z");
  expect(initials({ name: "émile", username: "e" })).toBe("É");
});

it("opens from the keyboard, lists every user settings page and returns focus on Escape", async () => {
  const signOut = vi.fn();
  render(<UserMenu user={makeUser()} onSignOut={signOut} />);
  const { trigger, menu } = openMenu();
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  expect(menu.textContent).toContain("Ada Lovelace");
  expect(menu.textContent).toContain("@ada");
  const links = within(menu)
    .getAllByRole("menuitem")
    .map((item) => [item.textContent, item.getAttribute("href")]);
  expect(links).toEqual([
    ["Edit profile", "/-/profile"],
    ["Account", "/-/profile/account"],
    ["Preferences", "/-/profile/appearance"],
    ["Notifications", "/-/profile/notifications"],
    ["Access tokens", "/-/profile/tokens"],
    ["SSH keys", "/-/profile/ssh-keys"],
    ["GPG keys", "/-/profile/gpg-keys"],
    ["Security", "/-/profile/security"],
    ["Active sessions", "/-/profile/sessions"],
    ["Sign out", null],
  ]);
  await waitFor(() => {
    expect(document.activeElement?.textContent).toBe("Edit profile");
  });
  fireEvent.keyDown(document.activeElement ?? menu, { key: "Escape" });
  await waitFor(() => {
    expect(screen.queryByRole("menu")).toBeNull();
  });
  expect(document.activeElement).toBe(trigger);
  expect(signOut).not.toHaveBeenCalled();
});

it("shows the admin area only to administrators and signs out", () => {
  const signOut = vi.fn();
  const { unmount } = render(
    <UserMenu user={makeUser()} onSignOut={signOut} />,
  );
  expect(
    within(openMenu().menu).queryByRole("menuitem", { name: "Admin area" }),
  ).toBeNull();
  unmount();
  render(
    <UserMenu
      user={makeUser({ is_admin: true, avatar_path: "/-/avatars/4" })}
      onSignOut={signOut}
    />,
  );
  const { menu } = openMenu();
  expect(
    within(menu)
      .getByRole("menuitem", { name: "Admin area" })
      .getAttribute("href"),
  ).toBe("/-/admin/users");
  expect(
    screen
      .getByRole("button", { name: "User menu for @ada" })
      .querySelector("img")
      ?.getAttribute("src"),
  ).toMatch(/\/-\/avatars\/4$/);
  fireEvent.click(within(menu).getByRole("menuitem", { name: "Sign out" }));
  expect(signOut).toHaveBeenCalledOnce();
});

it("limits the menu to Security while two-factor enrollment is required", () => {
  render(
    <UserMenu
      user={makeUser({ enrollment_required: true, is_admin: true })}
      onSignOut={vi.fn()}
    />,
  );
  const items = within(openMenu().menu)
    .getAllByRole("menuitem")
    .map((item) => item.textContent);
  expect(items).toEqual(["Security", "Sign out"]);
});

it("renders the avatar menu in the top bar and signs out through the API", async () => {
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: makeUser(),
  });
  const post = vi.spyOn(api, "POST").mockResolvedValue({
    response: new Response(null, { status: 204 }),
    data: undefined,
  });
  render(
    <Shell>
      <p>Content</p>
    </Shell>,
  );
  await screen.findByText("Content");
  const { menu } = openMenu();
  fireEvent.click(within(menu).getByRole("menuitem", { name: "Sign out" }));
  await waitFor(() => {
    expect(post).toHaveBeenCalledWith("/api/v1/auth/logout");
  });
});

it("wraps profile pages in the user settings navigation", () => {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity } },
  });
  client.setQueryData(["user"], makeUser());
  render(
    <QueryClientProvider client={client}>
      <ProfileLayout>
        <p>Page body</p>
      </ProfileLayout>
    </QueryClientProvider>,
  );
  const nav = screen.getByRole("navigation", { name: "User settings" });
  const links = within(nav).getAllByRole("link");
  expect(links.map((link) => link.textContent)).toEqual([
    "Profile",
    "Account",
    "Preferences",
    "Notifications",
    "Access tokens",
    "SSH keys",
    "GPG keys",
    "Security",
    "Active sessions",
  ]);
  expect(
    within(nav)
      .getByRole("link", { name: "SSH keys" })
      .getAttribute("aria-current"),
  ).toBe("page");
  expect(screen.getByText("Page body")).toBeDefined();
});
