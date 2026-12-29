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
import { avatarSource, initials } from "./avatar";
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

it("renders the server's versioned avatar paths and nothing foreign", () => {
  // The server's avatar_path carries a content version (see PATCH /user).
  const versioned = "/-/avatars/4?v=0123456789abcdef";
  expect(avatarSource(versioned, 0)).toBe(versioned);
  expect(avatarSource(versioned, 3)).toBe(versioned);
  expect(avatarSource("/-/avatars/4", 0)).toBe("/-/avatars/4");
  expect(avatarSource("/-/avatars/4", 2)).toBe("/-/avatars/4?v=2");
  for (const foreign of [
    null,
    "",
    "https://evil.example/-/avatars/4",
    "//evil.example/-/avatars/4",
    "/-/avatars/4?v=XYZ",
    "/-/avatars/4?v=0123456789abcdef&x=1",
    "/-/avatars/../user",
    "javascript:alert(1)",
  ])
    expect(avatarSource(foreign, 1)).toBeUndefined();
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
    ["Your profile", "/ada"],
    ["Edit profile", "/-/profile"],
    ["Account", "/-/profile/account"],
    ["Password", "/-/profile/password"],
    ["Preferences", "/-/profile/appearance"],
    ["Notifications", "/-/profile/notifications"],
    ["Telegram", "/-/profile/telegram"],
    ["Access tokens", "/-/profile/tokens"],
    ["MCP server", "/-/profile/mcp"],
    ["SSH keys", "/-/profile/ssh-keys"],
    ["GPG keys", "/-/profile/gpg-keys"],
    ["Security", "/-/profile/security"],
    ["Active sessions", "/-/profile/sessions"],
    ["Help", "/-/help"],
    ["Sign out", null],
  ]);
  await waitFor(() => {
    expect(document.activeElement?.textContent).toBe("Your profile");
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
    "Password",
    "Preferences",
    "Notifications",
    "Telegram",
    "Access tokens",
    "MCP server",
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

it("scrolls the narrow settings strip so the current page is visible", () => {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity } },
  });
  client.setQueryData(["user"], makeUser());
  // jsdom has no layout: a 300 px strip of 100 px items, 1000 px wide.
  const sizes = {
    scrollWidth: () => 1000,
    clientWidth: () => 300,
    offsetWidth: () => 100,
    offsetLeft(this: HTMLElement) {
      return this.tagName === "LI"
        ? Array.from(this.parentElement?.children ?? []).indexOf(this) * 100
        : 0;
    },
  };
  for (const [name, get] of Object.entries(sizes))
    vi.spyOn(
      HTMLElement.prototype,
      name as "scrollWidth",
      "get",
    ).mockImplementation(get);
  render(
    <QueryClientProvider client={client}>
      <ProfileLayout>
        <p>Page body</p>
      </ProfileLayout>
    </QueryClientProvider>,
  );
  const strip = screen
    .getByRole("navigation", { name: "User settings" })
    .querySelector("ul");
  // "SSH keys" is the ninth item (left edge 800 px), centered in 300 px.
  expect(strip?.scrollLeft).toBe(700);
});
