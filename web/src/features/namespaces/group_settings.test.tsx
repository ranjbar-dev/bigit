import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { navigate } from "@/features/shared/navigate";
import { buildNav } from "@/features/shell/nav";
import { GroupGeneralSettings } from "./group_settings";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/features/shared/navigate", () => ({ navigate: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

const group: Models["Group"] = {
  id: 7,
  namespace_id: 12,
  name: "Team",
  full_path: "org/team",
  parent_id: 2,
  description: "Our team",
  access_level: 50,
  grace_days: 3,
  require_2fa: false,
};

function mount(properties: Partial<Models["Group"]> = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  const item = { ...group, ...properties };
  client.setQueryData(["resource", item.full_path], item);
  render(
    <QueryClientProvider client={client}>
      <GroupGeneralSettings group={item} />
    </QueryClientProvider>,
  );
  return client;
}
function click(name: string | RegExp) {
  fireEvent.click(screen.getByRole("button", { name }));
}
function fill(name: string, value: string) {
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
}
function ok<T>(data: T) {
  return { response: new Response(), data };
}

describe("group General settings", () => {
  it.each([0, 10, 20, 30, 40])(
    "is not found for access level %i",
    (access_level) => {
      const get = vi.spyOn(api, "GET");
      mount({ access_level });
      expect(
        screen.getByRole("heading", { name: "Page not found" }),
      ).toBeDefined();
      expect(get).not.toHaveBeenCalled();
    },
  );

  it("opens for Owners with the current values", () => {
    mount();
    expect(
      screen.getByRole("heading", { level: 1, name: "General settings" }),
    ).toBeDefined();
    expect(screen.getByLabelText<HTMLInputElement>("Group name").value).toBe(
      "Team",
    );
    expect(
      screen.getByLabelText<HTMLTextAreaElement>("Group description (optional)")
        .value,
    ).toBe("Our team");
    expect(screen.getByLabelText<HTMLInputElement>("Group ID").value).toBe("7");
  });

  it("saves only the changed fields, toasts and updates the cache", async () => {
    const updated = { ...group, name: "Team A" };
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(updated));
    const client = mount();
    fill("Group name", "Team A");
    fireEvent.click(
      screen
        .getAllByRole("button", { name: "Save changes" })
        .at(0) as HTMLElement,
    );
    await waitFor(() => {
      expect(toast.success).toHaveBeenCalledWith("Group 'Team A' was updated.");
    });
    expect(patch).toHaveBeenCalledWith("/api/v1/groups/{id}", {
      params: { path: { id: 7 } },
      body: { name: "Team A" },
    });
    expect(client.getQueryData(["resource", "org/team"])).toEqual(updated);
  });

  it("refuses control characters in the description", async () => {
    const patch = vi.spyOn(api, "PATCH");
    mount();
    fill("Group description (optional)", "a\u0007b");
    fireEvent.click(
      screen
        .getAllByRole("button", { name: "Save changes" })
        .at(0) as HTMLElement,
    );
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /control characters/,
    );
    expect(patch).not.toHaveBeenCalled();
  });

  it("changes the path under Advanced and moves to the new URL", async () => {
    const moved = { ...group, full_path: "org/crew" };
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(moved));
    const client = mount();
    click(/Expand\s+Advanced/);
    expect(screen.getByRole("note").textContent).toMatch(/redirect/);
    fill("Group URL", "crew");
    click("Change group URL");
    await waitFor(() => {
      expect(navigate).toHaveBeenCalledWith("/org/crew/-/settings/general");
    });
    expect(patch).toHaveBeenCalledWith("/api/v1/groups/{id}", {
      params: { path: { id: 7 } },
      body: { path: "crew" },
    });
    expect(client.getQueryData(["resource", "org/crew"])).toEqual(moved);
  });

  it("explains a taken path and validates the format", async () => {
    const patch = vi.spyOn(api, "PATCH").mockRejectedValue(new ApiFailure(409));
    mount();
    click(/Expand\s+Advanced/);
    fill("Group URL", "Bad Path");
    click("Change group URL");
    expect((await screen.findByRole("alert")).textContent).toMatch(/lowercase/);
    expect(patch).not.toHaveBeenCalled();
    fill("Group URL", "taken");
    click("Change group URL");
    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toMatch(/already taken/);
    });
    expect(navigate).not.toHaveBeenCalled();
  });
});

describe("Permissions and group features", () => {
  function save() {
    fireEvent.click(
      screen
        .getAllByRole("button", { name: "Save changes" })
        .at(1) as HTMLElement,
    );
  }
  it("shows the current two-factor policy", () => {
    mount({ require_2fa: true, grace_days: 5 });
    click(/Expand\s+Permissions/);
    expect(
      screen.getByLabelText<HTMLSelectElement>("Two-factor authentication")
        .value,
    ).toBe("yes");
    expect(
      screen.getByLabelText<HTMLInputElement>("Grace period in days").value,
    ).toBe("5");
  });

  it("confirms the password, saves the policy and updates the cache", async () => {
    const updated = { ...group, require_2fa: true, grace_days: 0 };
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 204 }),
      data: undefined,
    });
    vi.spyOn(api, "GET").mockResolvedValue(ok({ sudo_expires_at: null }));
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(updated));
    const client = mount();
    click(/Expand\s+Permissions/);
    fill("Two-factor authentication", "yes");
    fill("Grace period in days", "0");
    fill("Current password", crypto.randomUUID());
    save();
    await waitFor(() => {
      expect(toast.success).toHaveBeenCalledWith("Group policy updated.");
    });
    expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
    expect(patch).toHaveBeenCalledWith("/api/v1/groups/{id}", {
      params: { path: { id: 7 } },
      body: { require_2fa: true, grace_days: 0 },
    });
    expect(client.getQueryData(["resource", "org/team"])).toEqual(updated);
  });

  it("does not save when the password is wrong", async () => {
    vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
    const patch = vi.spyOn(api, "PATCH");
    mount();
    click(/Expand\s+Permissions/);
    fill("Two-factor authentication", "yes");
    fill("Current password", crypto.randomUUID());
    save();
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /credentials or session/,
    );
    expect(patch).not.toHaveBeenCalled();
  });
});

describe("group Settings in the sidebar", () => {
  const user = { is_admin: false, enrollment_required: false };
  function settings(access_level: number) {
    return buildNav({
      pathname: "/org/team",
      user,
      group: { ...group, access_level },
    }).sections.find((section) => section.id === "settings");
  }
  it("lists General first, for Owners only", () => {
    expect(settings(50)?.items[0]).toMatchObject({
      label: "General",
      href: "/org/team/-/settings/general",
    });
    expect(settings(40)?.items.some((item) => item.label === "General")).toBe(
      false,
    );
  });
});
