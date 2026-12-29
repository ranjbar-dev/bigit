import {
  render,
  screen,
  fireEvent,
  cleanup,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { navigate } from "@/features/shared/navigate";
import { Overview } from "./resources";
import { Restore } from "./settings";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/features/shared/navigate", () => ({ navigate: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});
const project: Models["Project"] = {
  id: 7,
  namespace_id: 12,
  name: "Release",
  full_path: "team/release",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  access_level: 50,
  visibility: "private",
};
function setup({
  members = false,
  archived = false,
  access_level = 50,
  group = false,
  own = 1,
  path = project.full_path,
} = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  const item = group
    ? {
        id: 7,
        namespace_id: 12,
        name: "Team",
        full_path: "team",
        access_level,
        grace_days: 1,
        require_2fa: false,
      }
    : { ...project, full_path: path, access_level, archived };
  const endpoint = group
    ? "/api/v1/groups/{id}/members"
    : "/api/v1/projects/{id}/members";
  client.setQueryData(["resource", item.full_path], item);
  client.setQueryData(["user"], { id: own });
  client.setQueryData(["members", endpoint, 7], {
    pages: [
      {
        data: [
          {
            user_id: 1,
            username: "owner",
            name: "Olive Owner",
            avatar_path: null,
            is_bot: false,
            access_level: 50,
          },
          {
            user_id: 2,
            username: "dev",
            name: "Dev Eloper",
            avatar_path: null,
            is_bot: false,
            access_level: 30,
          },
        ],
      },
    ],
    pageParams: [0],
  });
  client.setQueryData(["group", "list"], {
    pages: [
      {
        data: [
          { id: 2, namespace_id: 12, full_path: "team", access_level: 50 },
          { id: 3, namespace_id: 13, full_path: "other", access_level: 40 },
          { id: 4, namespace_id: 14, full_path: "next", access_level: 50 },
        ],
      },
    ],
    pageParams: [0],
  });
  render(
    <QueryClientProvider client={client}>
      <Overview path={item.full_path} members={members} settings={!members} />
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
function advanced() {
  click("Expand Advanced");
}
function ok<T>(data: T) {
  return { response: new Response(), data };
}
it.each([10, 20, 30])(
  "does not expose project settings to access level %i",
  (access_level) => {
    setup({ access_level });
    expect(
      screen.getByRole("heading", { name: "Page not found" }),
    ).toBeDefined();
    expect(screen.queryByRole("button")).toBeNull();
  },
);
it("shows Maintainers the page without the Owner-only blocks", () => {
  setup({ access_level: 40 });
  expect(
    screen.getByRole("heading", { level: 1, name: "General settings" }),
  ).toBeDefined();
  expect(screen.getByText("Release")).toBeDefined();
  expect(screen.queryByLabelText("Project name")).toBeNull();
  expect(screen.getByLabelText<HTMLInputElement>("Project ID").value).toBe("7");
  expect(screen.queryByRole("button", { name: "Expand Advanced" })).toBeNull();
  expect(screen.queryByText("Project visibility")).toBeNull();
});
it("shows the read-only description", () => {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(["resource", project.full_path], {
    ...project,
    description: "Ships releases",
  });
  render(
    <QueryClientProvider client={client}>
      <Overview path={project.full_path} members={false} settings />
    </QueryClientProvider>,
  );
  expect(screen.getByText("Ships releases")).toBeDefined();
});
it("offers an archived project Unarchive and Delete only", () => {
  setup({ archived: true });
  expect(screen.queryByLabelText("Project name")).toBeNull();
  advanced();
  expect(
    screen.getByRole("button", { name: "Unarchive project" }),
  ).toBeDefined();
  expect(screen.getByRole("button", { name: "Delete project" })).toBeDefined();
  expect(screen.queryByRole("button", { name: "Change path" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Transfer project" })).toBeNull();
});
it("saves the name on the page with a toast and a cache update", async () => {
  const updated = { ...project, name: "Releases" };
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(updated));
  const client = setup();
  fill("Project name", "Releases");
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Save changes" })
      .at(0) as HTMLElement,
  );
  await waitFor(() => {
    expect(toast.success).toHaveBeenCalledWith(
      "Project 'Releases' was updated.",
    );
  });
  expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
    params: { path: { id: 7 } },
    body: { name: "Releases" },
  });
  expect(client.getQueryData(["resource", "team/release"])).toEqual(updated);
  expect(navigate).not.toHaveBeenCalled();
});
it("changes the visibility", async () => {
  const patch = vi
    .spyOn(api, "PATCH")
    .mockResolvedValue(ok({ ...project, visibility: "internal" }));
  setup();
  click("Expand Visibility, project features, permissions");
  fill("Project visibility", "internal");
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Save changes" })
      .at(1) as HTMLElement,
  );
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
      params: { path: { id: 7 } },
      body: { visibility: "internal" },
    });
  });
});
it("blocks all archived project membership changes", () => {
  setup({ archived: true, members: true });
  expect(screen.queryByRole("button")).toBeNull();
});
it.each([false, true])(
  "updates roles with numeric IDs and blocks self changes for group=%s",
  async (group) => {
    const patch = vi.spyOn(api, "PATCH").mockRejectedValue(new ApiFailure(404));
    setup({ group, members: true });
    expect(screen.queryByRole("button", { name: "Remove @owner" })).toBeNull();
    click("Edit role for @dev");
    fill("Role for @dev", "40");
    click("Save role");
    expect(await screen.findByRole("alert")).toBeDefined();
    expect(patch).toHaveBeenCalledWith(
      group
        ? "/api/v1/groups/{id}/members/{user_id}"
        : "/api/v1/projects/{id}/members/{user_id}",
      { params: { path: { id: 7, user_id: 2 } }, body: { access_level: 40 } },
    );
  },
);
it.each([false, true])(
  "adds a member chosen from the user list for group=%s",
  async (group) => {
    const get = vi.spyOn(api, "GET").mockImplementation(((url: string) =>
      Promise.resolve({
        response: new Response(null, { status: 200 }),
        data: url.endsWith("/inherited")
          ? []
          : [
              { id: 9, username: "grace", name: "Grace Hopper", is_bot: false },
              { id: 10, username: "linus", name: "Linus T", is_bot: false },
            ],
      })) as typeof api.GET);
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 200 }),
      data: { user_id: 9, username: "grace", access_level: 30 },
    });
    setup({ group, members: true });
    // Nothing chosen yet: the form says so instead of sending a request.
    click("Add member");
    expect((await screen.findByRole("alert")).textContent).toBe(
      "Select a user to add.",
    );
    fireEvent.focus(screen.getByRole("combobox", { name: "User" }));
    const grace = await screen.findByRole("option", { name: /@grace/ });
    expect(get).toHaveBeenCalledWith("/api/v1/users", {
      params: {
        query: {
          search: undefined,
          cursor: undefined,
          per_page: 20,
          exclude_project_id: group ? undefined : 7,
          exclude_group_id: group ? 7 : undefined,
        },
      },
    });
    fireEvent.click(grace);
    fill("Access level", "30");
    click("Add member");
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith(
        group ? "/api/v1/groups/{id}/members" : "/api/v1/projects/{id}/members",
        {
          params: { path: { id: "7" } },
          body: { user_id: 9, access_level: 30 },
        },
      );
    });
  },
);
it("protects the last direct owner even for an inherited owner", () => {
  setup({ own: 3, members: true });
  expect(
    screen.queryByRole("button", { name: "Edit role for @owner" }),
  ).toBeNull();
});
it("never offers to change the owner of a personal project", () => {
  setup({ own: 3, members: true });
  expect(
    screen.getByRole("button", { name: "Edit role for @dev" }),
  ).toBeDefined();
  cleanup();
  setup({ own: 3, members: true, path: "dev/release" });
  expect(
    screen.queryByRole("button", { name: "Edit role for @dev" }),
  ).toBeNull();
});
it("confirms removal before sending DELETE", async () => {
  const remove = vi.spyOn(api, "DELETE").mockRejectedValue(new ApiFailure(404));
  setup({ members: true });
  click("Remove @dev");
  expect(remove).not.toHaveBeenCalled();
  click("Confirm removal");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(remove).toHaveBeenCalledWith(
    "/api/v1/projects/{id}/members/{user_id}",
    { params: { path: { id: 7, user_id: 2 } } },
  );
});
it("asks again before changing the path, then moves to the new URL", async () => {
  const patch = vi
    .spyOn(api, "PATCH")
    .mockRejectedValueOnce(new ApiFailure(409))
    .mockResolvedValueOnce(ok({ ...project, full_path: "team/renamed" }));
  setup();
  advanced();
  fill("Path", "Renamed");
  click("Change path");
  expect((await screen.findByRole("alert")).textContent).toMatch(/lowercase/);
  fill("Path", "renamed");
  click("Change path");
  await screen.findByRole("button", { name: "Confirm path change" });
  expect(patch).not.toHaveBeenCalled();
  click("Confirm path change");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /path may be taken/,
  );
  click("Confirm path change");
  await waitFor(() => {
    expect(navigate).toHaveBeenCalledWith("/team/renamed/-/settings/general");
  });
  expect(patch).toHaveBeenLastCalledWith("/api/v1/projects/{id}", {
    params: { path: { id: 7 } },
    body: { path: "renamed" },
  });
});
it("archives on the page", async () => {
  const post = vi
    .spyOn(api, "POST")
    .mockResolvedValue(ok({ ...project, archived: true }));
  const client = setup();
  advanced();
  click("Archive project");
  await waitFor(() => {
    expect(toast.success).toHaveBeenCalledWith("Project archived.");
  });
  expect(post).toHaveBeenCalledWith("/api/v1/projects/{id}/archive", {
    params: { path: { id: 7 } },
  });
  expect(
    client.getQueryData<Models["Project"]>(["resource", "team/release"])
      ?.archived,
  ).toBe(true);
});
it("requires the full project path then sudo before deletion", async () => {
  const remove = vi.spyOn(api, "DELETE");
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
  setup();
  advanced();
  const confirm = () =>
    screen.getAllByLabelText("Confirm project path").at(-1) as HTMLElement;
  fireEvent.change(confirm(), { target: { value: "other/release" } });
  fill("Current password", crypto.randomUUID());
  click("Delete project");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /full project path/,
  );
  expect(post).not.toHaveBeenCalled();
  fireEvent.change(confirm(), { target: { value: project.full_path } });
  click("Delete project");
  expect(await screen.findByText(/credentials or session/)).toBeDefined();
  expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
  expect(remove).not.toHaveBeenCalled();
});
it("only transfers to a different owned namespace", async () => {
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(409));
  setup();
  advanced();
  const options = screen.getAllByRole("option").map((opt) => opt.textContent);
  expect(options).not.toContain("other");
  expect(options).not.toContain("team");
  fill("Destination namespace", "14");
  const confirms = screen.getAllByLabelText("Confirm project path");
  fireEvent.change(confirms[0], {
    target: { value: project.full_path },
  });
  click("Transfer project");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /already have a project/,
  );
  expect(post).toHaveBeenCalledWith("/api/v1/projects/{id}/transfer", {
    params: { path: { id: 7 } },
    body: { namespace_id: 14 },
  });
});
it("requires explicit restoration even with a valid link", async () => {
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(404));
  render(<Restore projectId="7" />);
  expect(post).not.toHaveBeenCalled();
  click("Restore project");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post).toHaveBeenCalledWith("/api/v1/projects/{id}/restore", {
    params: { path: { id: 7 } },
  });
});
